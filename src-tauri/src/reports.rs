use crate::db::AppError;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use tauri::State;

use crate::db::{run_read_blocking, AppState};
use crate::fx;
use crate::tax;
use crate::tree;
use crate::units::{Units, VALUE_UNITS};
use crate::utils;

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProfitLossRow {
    pub account_guid: String,
    pub account_name: String,
    pub account_description: Option<String>,
    pub account_code: Option<String>,
    pub indent: i32,
    pub current_amount: Units,
    pub previous_amount: Units,
    pub change_pct: Option<f64>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProfitLossReport {
    pub date_from: String,
    pub date_to: String,
    pub prev_date_from: String,
    pub prev_date_to: String,
    pub report_currency: String,
    pub income_rows: Vec<ProfitLossRow>,
    pub income_root_guid: Option<String>,
    pub total_income: Units,
    pub total_income_prev: Units,
    pub expense_rows: Vec<ProfitLossRow>,
    pub expense_root_guid: Option<String>,
    pub total_expenses: Units,
    pub total_expenses_prev: Units,
    /// The part of `total_expenses` in accounts with a tax role.
    pub total_taxes: Units,
    pub total_taxes_prev: Units,
    /// Expenses less taxes: the Spending report's total.
    pub total_spending: Units,
    pub total_spending_prev: Units,
    /// `expense_rows` told apart; `None` in a book without tax accounts.
    pub tax_split: Option<TaxSplit>,
    pub net_income: Units,
    pub net_income_prev: Units,
    pub net_income_change_pct: Option<f64>,
    pub missing_fx: Vec<String>,
}

/// The expense tree split into taxes and everything else, each rolled up on
/// its own: a parent holding both shows only its spending in `spending_rows`.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaxSplit {
    pub tax_rows: Vec<ProfitLossRow>,
    pub spending_rows: Vec<ProfitLossRow>,
}

#[derive(Clone)]
struct RawAccountBalance {
    guid: String,
    name: String,
    description: Option<String>,
    code: Option<String>,
    account_type: String,
    parent_guid: Option<String>,
    placeholder: bool,
    balance: Units,
}

fn is_pnl_type(account_type: &str) -> bool {
    account_type == "INCOME" || account_type == "EXPENSE"
}

/// Expand P&L row sets so inactive placeholder parents render with rolled-up
/// totals instead of flattening children to roots. Only ancestors of active
/// INCOME/EXPENSE accounts are added (zero-only branches stay hidden). Both
/// windows are expanded to the union of active guids so prev-only accounts
/// still render with a zero current amount (and vice versa); per-window
/// balances stay intact and root sums are unchanged.
fn augment_pnl_rows(
    current: Vec<RawAccountBalance>,
    prev: Vec<RawAccountBalance>,
    hierarchy: &tree::AccountHierarchy,
) -> (Vec<RawAccountBalance>, Vec<RawAccountBalance>) {
    let mut wanted: HashSet<String> = HashSet::new();
    for r in current.iter().chain(prev.iter()) {
        if is_pnl_type(&r.account_type) {
            wanted.insert(r.guid.clone());
        }
    }
    let active: Vec<String> = wanted.iter().cloned().collect();
    for guid in &active {
        wanted.extend(hierarchy.ancestors(guid).map(str::to_string));
    }

    let mut cur_map: HashMap<String, RawAccountBalance> =
        current.into_iter().map(|r| (r.guid.clone(), r)).collect();
    let mut prev_map: HashMap<String, RawAccountBalance> =
        prev.into_iter().map(|r| (r.guid.clone(), r)).collect();
    for guid in &wanted {
        for map in [&mut cur_map, &mut prev_map] {
            if !map.contains_key(guid) {
                if let Some(m) = hierarchy.get(guid) {
                    map.insert(
                        guid.clone(),
                        RawAccountBalance {
                            guid: guid.clone(),
                            name: m.name.clone(),
                            description: m.description.clone(),
                            code: m.code.clone(),
                            account_type: m.account_type.clone(),
                            parent_guid: m.parent_guid.clone(),
                            placeholder: m.placeholder,
                            balance: Units::ZERO,
                        },
                    );
                }
            }
        }
    }

    let mut current: Vec<RawAccountBalance> = cur_map.into_values().collect();
    let mut prev: Vec<RawAccountBalance> = prev_map.into_values().collect();
    current.sort_by(|a, b| a.name.cmp(&b.name));
    prev.sort_by(|a, b| a.name.cmp(&b.name));
    (current, prev)
}

fn build_tree_adjacency(rows: &[RawAccountBalance], account_types: &[&str]) -> tree::TreeIndex {
    let included: Vec<&RawAccountBalance> = rows
        .iter()
        .filter(|r| account_types.contains(&r.account_type.as_str()))
        .collect();

    // Drop top-level placeholders whose parent is outside the filtered set:
    // they only group children and would render as empty roots otherwise.
    let guids: HashSet<&str> = included.iter().map(|r| r.guid.as_str()).collect();
    let filtered: Vec<&RawAccountBalance> = included
        .into_iter()
        .filter(|r| {
            !(r.placeholder
                && r.parent_guid
                    .as_ref()
                    .is_none_or(|p| !guids.contains(p.as_str())))
        })
        .collect();

    let triples = filtered
        .iter()
        .map(|r| (r.guid.clone(), r.parent_guid.clone(), r.name.clone()));
    tree::build_index(triples)
}

/// One account's signed activity in one calendar month. Sign follows
/// `signed_amount_expr` (credit-normal types negated, so INCOME reads
/// positive like everywhere else).
pub(crate) struct MonthlyBucket {
    guid: String,
    name: String,
    description: Option<String>,
    code: Option<String>,
    pub(crate) account_type: String,
    parent_guid: Option<String>,
    placeholder: bool,
    commodity: Option<String>,
    month: String,
    raw: Units,
}

pub(crate) const PNL_ACCOUNT_TYPES: &[&str] = &["INCOME", "EXPENSE"];

/// Per-account activity per calendar month within `[date_from, date_to]`
/// (half-open, visibility-capped like every money query), scoped to
/// `account_types` (e.g. `INCOME`/`EXPENSE` for P&L & tax, `EXPENSE` for
/// spending) so balance-sheet splits are never scanned. Only accounts with
/// in-window splits appear — zero-activity accounts contribute nothing to P&L
/// trees, so omitting them just drops €0 rows.
pub(crate) fn fetch_monthly_buckets(
    conn: &Connection,
    date_from: &str,
    date_to: &str,
    account_types: &[&str],
) -> Result<Vec<MonthlyBucket>, AppError> {
    fetch_monthly_buckets_for_accounts(conn, date_from, date_to, account_types, None)
}

/// [`fetch_monthly_buckets`] optionally restricted to `account_guids` (chunked
/// by `sql::MAX_IN_PARAMS`) so drill-down views (e.g. spending with a
/// `parent_guid`) skip splits outside the chosen subtree in SQL.
pub(crate) fn fetch_monthly_buckets_for_accounts(
    conn: &Connection,
    date_from: &str,
    date_to: &str,
    account_types: &[&str],
    account_guids: Option<&[String]>,
) -> Result<Vec<MonthlyBucket>, AppError> {
    if account_types.is_empty() || matches!(account_guids, Some([])) {
        return Ok(vec![]);
    }
    let types_sql = account_types
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let amount = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let visible_now = utils::VISIBLE_NOW_EXPR;

    let read_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<MonthlyBucket> {
        Ok(MonthlyBucket {
            guid: row.get(0)?,
            name: row.get(1)?,
            description: row.get(2)?,
            code: row.get(3)?,
            account_type: row.get(4)?,
            parent_guid: row.get(5)?,
            placeholder: row.get::<_, i64>(6)? != 0,
            commodity: row.get(7)?,
            month: row.get(8)?,
            raw: row.get(9)?,
        })
    };

    let Some(guids) = account_guids else {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT a.guid, a.name, a.description, a.code, a.account_type, a.parent_guid,
                    a.placeholder, c.mnemonic as commodity, substr(t.post_date, 1, 7) as month,
                    SUM({amount}) as total
             FROM splits s
             JOIN transactions t ON t.guid = s.tx_guid
             JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             WHERE a.account_type IN ({types_sql})
               AND t.post_date >= ?1
               AND t.post_date < min(date(?2, '+1 day'), {visible_now})
             GROUP BY a.guid, a.name, a.description, a.code, a.account_type, a.parent_guid,
                      a.placeholder, c.mnemonic, month
             ORDER BY month, a.name"
        ))?;
        let rows = stmt
            .query_map([date_from, date_to], read_row)?
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(rows);
    };

    let mut out = Vec::new();
    for chunk in guids.chunks(crate::sql::MAX_IN_PARAMS) {
        let placeholders = (3..3 + chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT a.guid, a.name, a.description, a.code, a.account_type, a.parent_guid,
                    a.placeholder, c.mnemonic as commodity, substr(t.post_date, 1, 7) as month,
                    SUM({amount}) as total
             FROM splits s
             JOIN transactions t ON t.guid = s.tx_guid
             JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             WHERE a.account_type IN ({types_sql})
               AND s.account_guid IN ({placeholders})
               AND t.post_date >= ?1
               AND t.post_date < min(date(?2, '+1 day'), {visible_now})
             GROUP BY a.guid, a.name, a.description, a.code, a.account_type, a.parent_guid,
                      a.placeholder, c.mnemonic, month
             ORDER BY month, a.name"
        );
        let mut stmt = conn.prepare(&sql)?;
        let from_p: &dyn rusqlite::ToSql = &date_from;
        let to_p: &dyn rusqlite::ToSql = &date_to;
        let params: Vec<&dyn rusqlite::ToSql> = std::iter::once(from_p)
            .chain(std::iter::once(to_p))
            .chain(chunk.iter().map(|g| g as &dyn rusqlite::ToSql))
            .collect();
        for row in stmt.query_map(params.as_slice(), read_row)? {
            out.push(row?);
        }
    }
    if guids.len() > crate::sql::MAX_IN_PARAMS {
        out.sort_by(|a, b| a.month.cmp(&b.month).then_with(|| a.name.cmp(&b.name)));
    }
    Ok(out)
}

/// Distinct non-zero foreign currency mnemonics referenced across `buckets`,
/// ready for [`fx::FxHistory::load_for_currencies`] (empty for single-currency
/// books, avoiding any `prices` query).
pub(crate) fn foreign_bucket_currencies<'a>(
    buckets: impl IntoIterator<Item = &'a MonthlyBucket>,
    report_currency: &str,
) -> Vec<&'a str> {
    if report_currency.is_empty() {
        return Vec::new();
    }
    let mut foreign: Vec<&'a str> = buckets
        .into_iter()
        .filter(|b| !b.raw.is_zero())
        .filter_map(|b| b.commodity.as_deref())
        .filter(|m| *m != report_currency)
        .collect();
    foreign.sort_unstable();
    foreign.dedup();
    foreign
}

/// A monthly bucket converted to report currency at its month-end rate.
pub(crate) struct ConvertedBucket {
    pub(crate) guid: String,
    name: String,
    description: Option<String>,
    code: Option<String>,
    pub(crate) account_type: String,
    parent_guid: Option<String>,
    placeholder: bool,
    commodity: Option<String>,
    pub(crate) month: String,
    pub(crate) amount: Units,
}

/// Convert buckets at month-end rates using a pre-loaded `FxHistory` via
/// zero-allocation per-date lookups. Returns converted buckets and the sorted
/// missing-FX list. Zero buckets convert to zero at any rate and never warn.
pub(crate) fn convert_buckets_with_fx(
    buckets: &[MonthlyBucket],
    report: &str,
    fx_history: &fx::FxHistory,
) -> Result<(Vec<ConvertedBucket>, Vec<String>), AppError> {
    let mut missing = HashSet::new();
    let mut month_ends: HashMap<&str, String> = HashMap::new();
    let mut out = Vec::with_capacity(buckets.len());
    for b in buckets {
        if b.raw.is_zero() {
            continue;
        }
        let amount = match b.commodity.as_deref() {
            Some(m) if !report.is_empty() && m != report => {
                let end = match month_ends.get(b.month.as_str()) {
                    Some(e) => e.as_str(),
                    None => {
                        let e = utils::month_end(&b.month)?;
                        month_ends.entry(b.month.as_str()).or_insert(e).as_str()
                    }
                };
                fx_history.convert_units_on_date_tracked(b.raw, m, report, end, Some(&mut missing))
            }
            _ => b.raw,
        };
        out.push(ConvertedBucket {
            guid: b.guid.clone(),
            name: b.name.clone(),
            description: b.description.clone(),
            code: b.code.clone(),
            account_type: b.account_type.clone(),
            parent_guid: b.parent_guid.clone(),
            placeholder: b.placeholder,
            commodity: b.commodity.clone(),
            month: b.month.clone(),
            amount,
        });
    }
    let mut missing: Vec<String> = missing.into_iter().collect();
    missing.sort();
    Ok((out, missing))
}

/// Roll converted buckets up to per-account totals for the tree walker,
/// ordered by account name like the old balance query.
fn roll_up_buckets(buckets: &[ConvertedBucket]) -> Vec<RawAccountBalance> {
    struct Acc<'a> {
        name: &'a str,
        description: Option<&'a str>,
        code: Option<&'a str>,
        account_type: &'a str,
        parent_guid: Option<&'a str>,
        placeholder: bool,
        total: Units,
    }
    let mut map: HashMap<&str, Acc> = HashMap::new();
    for b in buckets {
        let entry = map.entry(b.guid.as_str()).or_insert(Acc {
            name: b.name.as_str(),
            description: b.description.as_deref(),
            code: b.code.as_deref(),
            account_type: b.account_type.as_str(),
            parent_guid: b.parent_guid.as_deref(),
            placeholder: b.placeholder,
            total: Units::ZERO,
        });
        entry.total += b.amount;
    }
    let mut rows: Vec<RawAccountBalance> = map
        .into_iter()
        .map(|(guid, a)| RawAccountBalance {
            guid: guid.to_string(),
            name: a.name.to_string(),
            description: a.description.map(|d| d.to_string()),
            code: a.code.map(|c| c.to_string()),
            account_type: a.account_type.to_string(),
            parent_guid: a.parent_guid.map(|p| p.to_string()),
            placeholder: a.placeholder,
            balance: a.total,
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

fn walk_tree<T>(
    rows_by_guid: &HashMap<&str, &RawAccountBalance>,
    children: &HashMap<String, Vec<String>>,
    guid: &str,
    indent: i32,
    result: &mut Vec<T>,
    push_row: &impl Fn(&RawAccountBalance, i32, Units) -> T,
    visited: &mut HashSet<String>,
) -> Units {
    if !visited.insert(guid.to_string()) {
        return Units::ZERO;
    }
    let Some(r) = rows_by_guid.get(guid) else {
        return Units::ZERO;
    };
    // Pre-order: parents precede children so the frontend can rebuild the
    // tree in one forward pass (`report-tree.ts:buildTree` contract). Children
    // accumulate into a scratch vec, then the rolled-up parent is emitted
    // first followed by its subtree.
    let mut total = r.balance;
    let mut child_rows = Vec::new();
    if let Some(kids) = children.get(guid) {
        for kid in kids {
            total += walk_tree(
                rows_by_guid,
                children,
                kid,
                indent + 1,
                &mut child_rows,
                push_row,
                visited,
            );
        }
    }
    result.push(push_row(r, indent, total));
    result.extend(child_rows);
    total
}

fn build_tree<R>(
    rows: &[RawAccountBalance],
    account_types: &[&str],
    push_row: impl Fn(&RawAccountBalance, i32, Units) -> R,
) -> Vec<R> {
    let index = build_tree_adjacency(rows, account_types);
    let rows_by_guid: HashMap<&str, &RawAccountBalance> =
        rows.iter().map(|r| (r.guid.as_str(), r)).collect();
    let mut result = Vec::new();
    let mut visited = HashSet::new();
    for root in &index.roots {
        walk_tree(
            &rows_by_guid,
            &index.children,
            root,
            0,
            &mut result,
            &push_row,
            &mut visited,
        );
    }
    result
}

/// Percent change for P&L rows. `None` when both periods are zero; a new
/// account with no prior balance reports 100% (matches the frontend
/// `changePct` in `pnl-utils.ts` — keep the two in sync). A ratio is
/// display-only, so it may be a float.
pub(crate) fn pnl_change_pct(current: Units, previous: Units) -> Option<f64> {
    if !previous.is_zero() {
        Some((current - previous).percent_of(previous))
    } else if !current.is_zero() {
        Some(100.0)
    } else {
        None
    }
}

/// One P&L window in report currency: converted monthly buckets, the
/// per-account rollup for the tree walker and missing-FX mnemonics.
struct PnlWindow {
    rows: Vec<RawAccountBalance>,
    converted: Vec<ConvertedBucket>,
    missing: Vec<String>,
}

/// Convert raw monthly buckets into one P&L window in report currency.
fn build_pnl_window(
    buckets: &[MonthlyBucket],
    report_currency: &str,
    fx_history: &fx::FxHistory,
) -> Result<PnlWindow, AppError> {
    let (converted, missing) = convert_buckets_with_fx(buckets, report_currency, fx_history)?;
    let rows = roll_up_buckets(&converted);
    Ok(PnlWindow {
        rows,
        converted,
        missing,
    })
}

pub(crate) fn resolve_pnl_prev_window(
    date_from: &str,
    date_to: &str,
    prev_date_from: Option<&str>,
    prev_date_to: Option<&str>,
) -> Result<(String, String), AppError> {
    Ok(match (prev_date_from, prev_date_to) {
        (Some(pf), Some(pt)) => (pf.to_string(), pt.to_string()),
        (Some(pf), None) => (pf.to_string(), date_from.to_string()),
        (None, Some(pt)) => (date_from.to_string(), pt.to_string()),
        (None, None) => {
            let f = utils::month_number(date_from)?;
            let t = utils::month_number(date_to)?;
            let span = t - f;
            let prev_start = utils::format_month(f - span - 1);
            let prev_end = utils::format_month(f - 1);
            // Full dates: `date('2024-01', '+1 day')` is NULL in SQLite, which
            // would silently empty the previous window (every change = 100%).
            (format!("{prev_start}-01"), utils::month_end(&prev_end)?)
        }
    })
}

fn merge_prev_amount(mut r: ProfitLossRow, prev_map: &HashMap<String, Units>) -> ProfitLossRow {
    r.previous_amount = prev_map.get(&r.account_guid).copied().unwrap_or_default();
    r.change_pct = pnl_change_pct(r.current_amount, r.previous_amount);
    r
}

/// Merge previous-window row totals into current rows by account guid.
fn merge_pnl_prev_amounts(
    current_rows: Vec<ProfitLossRow>,
    prev_rows: &[ProfitLossRow],
) -> Vec<ProfitLossRow> {
    let mut prev_map: HashMap<String, Units> = HashMap::new();
    for r in prev_rows {
        prev_map.insert(r.account_guid.clone(), r.current_amount);
    }
    current_rows
        .into_iter()
        .map(|r| merge_prev_amount(r, &prev_map))
        .collect()
}

/// One section of the statement: its account tree with both windows' amounts,
/// and the totals of its top rows.
struct PnlSection {
    rows: Vec<ProfitLossRow>,
    total: Units,
    total_prev: Units,
}

/// Build one section from both windows' rows (already expanded by
/// [`augment_pnl_rows`]), keeping accounts of `account_type`.
fn build_pnl_section(
    current: &[RawAccountBalance],
    prev: &[RawAccountBalance],
    account_type: &str,
) -> PnlSection {
    let push_pnl = |r: &RawAccountBalance, indent: i32, total: Units| -> ProfitLossRow {
        ProfitLossRow {
            account_guid: r.guid.clone(),
            account_name: r.name.clone(),
            account_description: r.description.clone(),
            account_code: r.code.clone(),
            indent,
            current_amount: total,
            previous_amount: Units::ZERO,
            change_pct: None,
        }
    };
    let rows = merge_pnl_prev_amounts(
        build_tree(current, &[account_type], push_pnl),
        &build_tree(prev, &[account_type], push_pnl),
    );
    let top = || rows.iter().filter(|r| r.indent == 0);
    let total = top().map(|r| r.current_amount).sum();
    let total_prev = top().map(|r| r.previous_amount).sum();
    PnlSection {
        rows,
        total,
        total_prev,
    }
}

/// Split both windows' expense rows by `tax_accounts` into a tax and a
/// spending section. Tax rows start at the tax accounts themselves, so the
/// expense account above them doesn't show up holding only its taxes.
fn split_expense_sections(
    current: &[RawAccountBalance],
    prev: &[RawAccountBalance],
    tax_accounts: &HashSet<String>,
    hierarchy: &tree::AccountHierarchy,
) -> (PnlSection, PnlSection) {
    let pick = |rows: &[RawAccountBalance], tax: bool| -> Vec<RawAccountBalance> {
        rows.iter()
            .filter(|r| r.account_type == "EXPENSE" && tax_accounts.contains(&r.guid) == tax)
            .cloned()
            .collect()
    };
    let (mut tax, mut tax_prev) =
        augment_pnl_rows(pick(current, true), pick(prev, true), hierarchy);
    tax.retain(|r| tax_accounts.contains(&r.guid));
    tax_prev.retain(|r| tax_accounts.contains(&r.guid));
    let (spending, spending_prev) =
        augment_pnl_rows(pick(current, false), pick(prev, false), hierarchy);
    (
        build_pnl_section(&tax, &tax_prev, "EXPENSE"),
        build_pnl_section(&spending, &spending_prev, "EXPENSE"),
    )
}

pub(crate) fn fetch_pnl_report_inner(
    conn: &Connection,
    date_from: &str,
    date_to: &str,
    prev_date_from: Option<&str>,
    prev_date_to: Option<&str>,
) -> Result<ProfitLossReport, AppError> {
    let date_from = utils::validate_iso_date(date_from)?;
    let date_to = utils::validate_iso_date(date_to)?;
    let prev_date_from = utils::validate_optional_iso_date(prev_date_from)?;
    let prev_date_to = utils::validate_optional_iso_date(prev_date_to)?;
    if date_from > date_to {
        return Err(AppError::Validation(
            "Start date is after end date. Flip them around".to_string(),
        ));
    }
    // Previous period — subtract span to get same-length prior window
    let (prev_date_from_owned, prev_date_to_owned) = resolve_pnl_prev_window(
        &date_from,
        &date_to,
        prev_date_from.as_deref(),
        prev_date_to.as_deref(),
    )?;
    let report_currency = fx::report_currency_or_empty(conn)?;
    let current_buckets = fetch_monthly_buckets(conn, &date_from, &date_to, PNL_ACCOUNT_TYPES)?;
    let prev_buckets = fetch_monthly_buckets(
        conn,
        &prev_date_from_owned,
        &prev_date_to_owned,
        PNL_ACCOUNT_TYPES,
    )?;
    let foreign = foreign_bucket_currencies(
        current_buckets.iter().chain(prev_buckets.iter()),
        &report_currency,
    );
    let fx_history = fx::FxHistory::load_for_currencies(conn, &foreign)?;

    let current = build_pnl_window(&current_buckets, &report_currency, &fx_history)?;
    let prev = build_pnl_window(&prev_buckets, &report_currency, &fx_history)?;

    let hierarchy = tree::AccountHierarchy::load(conn)?;
    let tax_accounts = tax::tax_accounts(conn, &hierarchy)?;
    let split = (!tax_accounts.is_empty())
        .then(|| split_expense_sections(&current.rows, &prev.rows, &tax_accounts, &hierarchy));

    // Re-attach inactive placeholder parents (and union prev-only accounts)
    // so the trees keep their hierarchy instead of promoting children to
    // roots. Totals are unaffected: injected rows carry zero balances.
    let (current_rows, prev_rows) = augment_pnl_rows(current.rows, prev.rows, &hierarchy);
    let income = build_pnl_section(&current_rows, &prev_rows, "INCOME");
    let expenses = build_pnl_section(&current_rows, &prev_rows, "EXPENSE");

    // Union of currencies missing in either window; either window converts at
    // 1.0 parity, so either can skew its totals. Buckets are already filtered
    // to INCOME/EXPENSE in SQL, so non-P&L mnemonics never warn.
    let mut missing_set: HashSet<String> = current.missing.into_iter().collect();
    missing_set.extend(prev.missing);
    let pnl_currencies: HashSet<&str> = current
        .converted
        .iter()
        .chain(prev.converted.iter())
        .filter_map(|b| b.commodity.as_deref())
        .collect();
    let mut missing_fx: Vec<String> = missing_set
        .into_iter()
        .filter(|m| pnl_currencies.contains(m.as_str()))
        .collect();
    missing_fx.sort();

    let first_root = |section: &PnlSection| {
        section
            .rows
            .iter()
            .find(|r| r.indent == 0)
            .map(|r| r.account_guid.clone())
    };
    let income_root_guid = first_root(&income);
    let expense_root_guid = first_root(&expenses);

    let net_income = income.total - expenses.total;
    let net_income_prev = income.total_prev - expenses.total_prev;
    // Spending is what taxes leave of the expenses, so the two always add up.
    let (total_taxes, total_taxes_prev) = split
        .as_ref()
        .map(|(tax, _)| (tax.total, tax.total_prev))
        .unwrap_or_default();
    Ok(ProfitLossReport {
        date_from: date_from.to_string(),
        date_to: date_to.to_string(),
        prev_date_from: prev_date_from_owned,
        prev_date_to: prev_date_to_owned,
        report_currency,
        income_rows: income.rows,
        income_root_guid,
        total_income: income.total,
        total_income_prev: income.total_prev,
        expense_rows: expenses.rows,
        expense_root_guid,
        total_expenses: expenses.total,
        total_expenses_prev: expenses.total_prev,
        total_taxes,
        total_taxes_prev,
        total_spending: expenses.total - total_taxes,
        total_spending_prev: expenses.total_prev - total_taxes_prev,
        tax_split: split.map(|(tax, spending)| TaxSplit {
            tax_rows: tax.rows,
            spending_rows: spending.rows,
        }),
        net_income,
        net_income_prev,
        net_income_change_pct: pnl_change_pct(net_income, net_income_prev),
        missing_fx,
    })
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PnlTrendPoint {
    pub month: String,
    pub income: Units,
    pub expenses: Units,
    /// The part of `expenses` in accounts with a tax role.
    pub taxes: Units,
}

/// Monthly income/expense totals over `[date_from, date_to]` for the P&L
/// trend chart. Shares the monthly-bucket engine (and month-end FX) with the
/// statement, so chart and table always agree. Months without activity are
/// zero-filled for a continuous series.
pub(crate) fn fetch_pnl_trend_inner(
    conn: &Connection,
    date_from: &str,
    date_to: &str,
) -> Result<Vec<PnlTrendPoint>, AppError> {
    let date_from = utils::validate_iso_date(date_from)?;
    let date_to = utils::validate_iso_date(date_to)?;
    if date_from > date_to {
        return Err(AppError::Validation(
            "Start date is after end date. Flip them around".to_string(),
        ));
    }
    let buckets = fetch_monthly_buckets(conn, &date_from, &date_to, PNL_ACCOUNT_TYPES)?;
    let report_currency = fx::report_currency_or_empty(conn)?;
    let foreign = foreign_bucket_currencies(buckets.iter(), &report_currency);
    let fx_history = fx::FxHistory::load_for_currencies(conn, &foreign)?;
    let (converted, _) = convert_buckets_with_fx(&buckets, &report_currency, &fx_history)?;
    let tax_accounts = tax::tax_accounts(conn, &tree::AccountHierarchy::load(conn)?)?;
    let mut per_month: HashMap<&str, (Units, Units, Units)> = HashMap::new();
    for b in &converted {
        let (income, expenses, taxes) = per_month.entry(b.month.as_str()).or_default();
        if b.account_type == "INCOME" {
            *income += b.amount;
        } else if b.account_type == "EXPENSE" {
            *expenses += b.amount;
            if tax_accounts.contains(&b.guid) {
                *taxes += b.amount;
            }
        }
    }
    let start = utils::month_number(&date_from)?;
    let end = utils::month_number(&date_to)?;
    let mut points = Vec::with_capacity((end - start + 1).max(0) as usize);
    for m in start..=end {
        let month = utils::format_month(m);
        let (income, expenses, taxes) = per_month.get(month.as_str()).copied().unwrap_or_default();
        points.push(PnlTrendPoint {
            month,
            income,
            expenses,
            taxes,
        });
    }
    Ok(points)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_pnl_report(
    state: State<'_, AppState>,
    date_from: String,
    date_to: String,
    prev_date_from: Option<String>,
    prev_date_to: Option<String>,
) -> Result<ProfitLossReport, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_pnl_report_inner(
            conn,
            &date_from,
            &date_to,
            prev_date_from.as_deref(),
            prev_date_to.as_deref(),
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_pnl_trend(
    state: State<'_, AppState>,
    date_from: String,
    date_to: String,
) -> Result<Vec<PnlTrendPoint>, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_pnl_trend_inner(conn, &date_from, &date_to)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::units::Units;

    /// Exact units for a decimal literal.
    fn u(text: &str) -> Units {
        Units::parse_decimal(text).unwrap()
    }
    use crate::db::init_db;
    use rusqlite::params;

    /// Regression: the `(None, None)` fallback returned month-only strings
    /// (`2023-12`), which SQLite's `date(?, '+1 day')` turns into NULL — the
    /// whole previous window silently read as zero.
    #[test]
    fn prev_window_fallback_uses_full_dates() {
        let (from, to) = resolve_pnl_prev_window("2024-03-01", "2024-05-31", None, None).unwrap();
        assert_eq!(from, "2023-12-01");
        assert_eq!(to, "2024-02-29");
        // The bounds must survive SQLite date math (non-NULL).
        let conn = Connection::open_in_memory().unwrap();
        let advanced: Option<String> = conn
            .query_row("SELECT date(?1, '+1 day')", params![to], |r| r.get(0))
            .unwrap();
        assert!(advanced.is_some(), "month-end must be a full date");
    }

    /// Regression: the P&L commands did no date validation, so `2024-1-5`
    /// compared lexicographically / emptied the window silently.
    #[test]
    fn pnl_rejects_malformed_dates() {
        let conn = setup_pnl_fixture();
        assert!(fetch_pnl_trend_inner(&conn, "2024-1-5", "2024-02-01").is_err());
        assert!(fetch_pnl_report_inner(&conn, "2024-01-01", "2024-2-01", None, None).is_err());
    }

    fn setup_pnl_fixture() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
             ('c-eur', 'EUR', 'CURRENCY'), ('c-usd', 'USD', 'CURRENCY'),
             ('c-aapl', 'AAPL', 'NASDAQ')",
            [],
        )
        .unwrap();
        // ROOT commodity sets the report currency to EUR.
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur'),
                    ('loan', 'Loan', 'LIABILITY', 'root', 0, 'c-eur'),
                    ('equity', 'Opening', 'EQUITY', 'root', 0, 'c-eur'),
                    ('salary', 'Salary', 'INCOME', 'root', 0, 'c-eur'),
                    ('rent', 'Rent', 'EXPENSE', 'root', 0, 'c-eur'),
                    ('broker', 'Broker', 'STOCK', 'root', 0, 'c-aapl')",
            [],
        )
        .unwrap();
        // Opening equity 1000 -> checking; salary 2000 -> checking; rent 500.
        for (tag, date, debit, credit, amount) in [
            ("t0", "2024-01-01", "checking", "equity", 100_000i64),
            ("t1", "2024-02-01", "checking", "salary", 200_000i64),
            ("t2", "2024-03-01", "rent", "checking", 50_000i64),
        ] {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
                params![tag, date],
            )
            .unwrap();
            // Double entry: debit positive, credit negative.
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, ?3, ?4 * 100, ?4 * 1000000)",
                params![format!("s-{tag}-d"), tag, debit, amount],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, ?3, ?4 * 100, ?4 * 1000000)",
                params![format!("s-{tag}-c"), tag, credit, -amount],
            )
            .unwrap();
        }
        // Buy 10 AAPL @ 100 (value +1000, quantity +10) funded from checking.
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t3', '2024-04-01')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-t3-d', 't3', 'broker', 10000000, 1000000000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-t3-c', 't3', 'checking', -10000000, -100000000000)",
            [],
        )
        .unwrap();
        // AAPL marked at 120: 10 shares -> market 1200, cost 1000.
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('c-aapl-2024-06-01', 'c-aapl', 'c-eur', 12000, 100, '2024-06-01')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn pnl_rejects_inverted_range() {
        let conn = setup_pnl_fixture();
        assert!(fetch_pnl_report_inner(&conn, "2024-04-01", "2024-01-01", None, None).is_err());
    }

    #[test]
    fn pnl_converts_each_month_at_its_month_end_rate() {
        let conn = setup_pnl_fixture();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('consult', 'Consulting', 'INCOME', 'root', 0, 'c-usd')",
            [],
        )
        .unwrap();
        for (tag, date) in [("t-jan", "2024-01-15"), ("t-feb", "2024-02-15")] {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
                params![tag, date],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, 'checking', 1000000, 10000000000)",
                params![format!("s-{tag}-d"), tag],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, 'consult', -1000000, -10000000000)",
                params![format!("s-{tag}-c"), tag],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('p-usd-jan', 'c-usd', 'c-eur', 50, 100, '2024-01-31'),
                    ('p-usd-feb', 'c-usd', 'c-eur', 100, 100, '2024-02-28')",
            [],
        )
        .unwrap();
        // January's 100 USD converts at 0.5, February's at 1.0. A single
        // period-end rate (1.0) would report 2200 with the fixture salary;
        // month-end bucketing reports 2150. Fixture salary adds 2000 EUR in
        // February on top of the 150 USD consulting income.
        let report = fetch_pnl_report_inner(
            &conn,
            "2024-01-01",
            "2024-02-29",
            Some("2023-12-01"),
            Some("2023-12-31"),
        )
        .unwrap();
        assert_eq!(report.total_income, u("2150"));
        let consult = report
            .income_rows
            .iter()
            .find(|r| r.account_name == "Consulting")
            .expect("consulting line");
        assert_eq!(consult.current_amount, u("150"));
        assert!(report.missing_fx.is_empty());
    }

    #[test]
    fn pnl_trend_buckets_months_and_zero_fills() {
        let conn = setup_pnl_fixture();
        let points = fetch_pnl_trend_inner(&conn, "2024-01-01", "2024-03-31").unwrap();
        assert_eq!(points.len(), 3);
        assert_eq!(points[0].month, "2024-01");
        assert_eq!(points[0].income, u("0"));
        assert_eq!(points[0].expenses, u("0"));
        assert_eq!(points[1].month, "2024-02");
        assert_eq!(points[1].income, u("2000"));
        assert_eq!(points[2].month, "2024-03");
        assert_eq!(points[2].expenses, u("500"));
    }

    #[test]
    fn pnl_trend_rejects_inverted_range() {
        let conn = setup_pnl_fixture();
        assert!(fetch_pnl_trend_inner(&conn, "2024-04-01", "2024-01-01").is_err());
    }

    #[test]
    fn pnl_change_pct_matches_frontend_convention() {
        assert_eq!(pnl_change_pct(u("150"), u("100")), Some(50.0));
        assert_eq!(pnl_change_pct(Units::ZERO, Units::ZERO), None);
        // New account with no prior balance reports 100%.
        assert_eq!(pnl_change_pct(u("200"), Units::ZERO), Some(100.0));
    }

    #[test]
    fn pnl_totals_and_prev_merge() {
        let conn = setup_pnl_fixture();
        let report = fetch_pnl_report_inner(
            &conn,
            "2024-02-01",
            "2024-03-31",
            Some("2024-01-01"),
            Some("2024-01-31"),
        )
        .unwrap();
        // Salary 2000 in Feb, rent 500 in Mar; January has neither.
        assert_eq!(report.total_income, u("2000"));
        assert_eq!(report.total_expenses, u("500"));
        assert_eq!(report.net_income, u("1500"));
        assert_eq!(report.total_income_prev, u("0"));
        assert_eq!(report.total_expenses_prev, u("0"));
        assert_eq!(report.net_income_prev, u("0"));
        assert_eq!(report.net_income_change_pct, Some(100.0));
        assert_eq!(report.income_rows.len(), 1);
        assert_eq!(report.income_rows[0].current_amount, u("2000"));
        assert_eq!(report.income_rows[0].previous_amount, u("0"));
        assert_eq!(report.income_rows[0].change_pct, Some(100.0));
        assert_eq!(report.expense_rows[0].change_pct, Some(100.0));
        assert_eq!(report.report_currency, "EUR");
        assert!(report.missing_fx.is_empty());
    }

    #[test]
    fn pnl_reports_missing_fx_from_either_window() {
        let conn = setup_pnl_fixture();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('consult', 'Consulting', 'INCOME', 'root', 0, 'c-usd')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-usd', '2024-02-15')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-t-usd-d', 't-usd', 'checking', 1000000, 10000000000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-t-usd-c', 't-usd', 'consult', -1000000, -10000000000)",
            [],
        )
        .unwrap();
        let report = fetch_pnl_report_inner(
            &conn,
            "2024-02-01",
            "2024-03-31",
            Some("2024-01-01"),
            Some("2024-01-31"),
        )
        .unwrap();
        // No USD->EUR price exists, so the book degrades to parity and flags it.
        assert!(report.missing_fx.contains(&"USD".to_string()));
    }

    #[test]
    fn pnl_keeps_placeholder_ancestors_and_prev_only_accounts() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
                    ('inc-top', 'Income Top', 'INCOME', 'root', 1, 'c-eur'),
                    ('wages', 'Wages', 'INCOME', 'inc-top', 1, 'c-eur'),
                    ('salary', 'Salary', 'INCOME', 'wages', 0, 'c-eur'),
                    ('bonus', 'Bonus', 'INCOME', 'wages', 0, 'c-eur'),
                    ('other-top', 'Other Top', 'INCOME', 'root', 1, 'c-eur'),
                    ('other-leaf', 'Other Leaf', 'INCOME', 'other-top', 0, 'c-eur'),
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        // Salary in the current window (Feb), bonus only in the previous
        // window (Jan). Other Leaf has no activity in either window.
        for (tag, date, amount, income) in [
            ("p1", "2024-02-10", 200_000i64, "salary"),
            ("p0", "2024-01-10", 50_000i64, "bonus"),
        ] {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
                params![tag, date],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, 'checking', ?3 * 100, ?3 * 1000000)",
                params![format!("s-{tag}-d"), tag, amount],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, ?3, ?4 * 100, ?4 * 1000000)",
                params![format!("s-{tag}-c"), tag, income, -amount],
            )
            .unwrap();
        }
        let report = fetch_pnl_report_inner(
            &conn,
            "2024-02-01",
            "2024-02-29",
            Some("2024-01-01"),
            Some("2024-01-31"),
        )
        .unwrap();
        // Intermediate placeholder renders as the root (the top grouping row
        // is covered by the Income total row) with rolled-up totals.
        assert_eq!(report.income_rows.len(), 3);
        assert_eq!(report.income_rows[0].account_name, "Wages");
        assert_eq!(report.income_rows[0].indent, 0);
        assert_eq!(report.income_rows[0].current_amount, u("2000"));
        assert_eq!(report.income_rows[0].previous_amount, u("500"));
        // Name-sorted children: Bonus before Salary.
        assert_eq!(report.income_rows[1].account_name, "Bonus");
        assert_eq!(report.income_rows[1].indent, 1);
        assert_eq!(report.income_rows[1].current_amount, u("0"));
        assert_eq!(report.income_rows[1].previous_amount, u("500"));
        assert_eq!(report.income_rows[2].account_name, "Salary");
        assert_eq!(report.income_rows[2].indent, 1);
        assert_eq!(report.income_rows[2].current_amount, u("2000"));
        assert_eq!(report.income_rows[2].previous_amount, u("0"));
        assert_eq!(report.total_income, u("2000"));
        assert_eq!(report.total_income_prev, u("500"));
        // Zero-only branches stay hidden.
        assert!(report
            .income_rows
            .iter()
            .all(|r| r.account_name != "Other Leaf" && r.account_name != "Other Top"));
    }

    /// Insert one transaction from `(account, num, denom)` splits, stored the
    /// way the v4 migration converts an imported fraction.
    fn insert_tx(conn: &Connection, guid: &str, date: &str, splits: &[(&str, i64, i64)]) {
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
            params![guid, date],
        )
        .unwrap();
        for (i, (account, num, denom)) in splits.iter().enumerate() {
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    format!("{guid}-{i}"),
                    guid,
                    account,
                    Units::from_fraction(*num, *denom),
                    crate::units::Quantity::from_fraction(*num, *denom)
                ],
            )
            .unwrap();
        }
    }

    /// A EUR book whose amounts don't add up in floats: a salary of
    /// 1,234.57 and groceries of 0.10, 0.20, 0.70 and 19.99 every month, plus
    /// a quarterly fee imported as 1000/3 (rounded per split, the way account
    /// balances read it). December 2023 seeds the opening balances.
    fn setup_awkward_book() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
               ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
               ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur'),
               ('salary', 'Salary', 'INCOME', 'root', 0, 'c-eur'),
               ('expenses', 'Expenses', 'EXPENSE', 'root', 1, 'c-eur'),
               ('food', 'Food', 'EXPENSE', 'expenses', 0, 'c-eur'),
               ('fees', 'Fees', 'EXPENSE', 'expenses', 0, 'c-eur');",
        )
        .unwrap();
        let months = std::iter::once((2023, 12)).chain((1..=12).map(|m| (2024, m)));
        for (year, month) in months {
            let day = |d: u32| format!("{year:04}-{month:02}-{d:02}");
            let tag = format!("{year}{month:02}");
            insert_tx(
                &conn,
                &format!("pay-{tag}"),
                &day(25),
                &[("checking", 123_457, 100), ("salary", -123_457, 100)],
            );
            for (i, cents) in [10i64, 20, 70, 1_999].into_iter().enumerate() {
                insert_tx(
                    &conn,
                    &format!("food-{tag}-{i}"),
                    &day(3 + i as u32),
                    &[("food", cents, 100), ("checking", -cents, 100)],
                );
            }
            if month % 3 == 0 {
                insert_tx(
                    &conn,
                    &format!("fee-{tag}"),
                    &day(28),
                    &[("fees", 1_000, 3), ("checking", -1_000, 3)],
                );
            }
        }
        conn
    }

    fn row_amounts(report: &ProfitLossReport) -> HashMap<String, Units> {
        report
            .income_rows
            .iter()
            .chain(&report.expense_rows)
            .map(|r| (r.account_guid.clone(), r.current_amount))
            .collect()
    }

    /// Account → balance over the whole valued tree.
    fn balances(result: &crate::accounts::AccountsResult) -> HashMap<String, Units> {
        fn walk(nodes: &[crate::accounts::AccountNode], out: &mut HashMap<String, Units>) {
            for n in nodes {
                out.insert(n.guid.clone(), n.balance);
                walk(&n.children, out);
            }
        }
        let mut out = HashMap::new();
        walk(&result.trees, &mut out);
        out
    }

    #[test]
    fn a_years_pnl_equals_the_sum_of_its_months_exactly() {
        let conn = setup_awkward_book();
        // A USD expense converted at two different month-end rates: each
        // month converts on its own, so the months still add up to the year.
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-usd', 'USD', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('travel', 'Travel', 'EXPENSE', 'expenses', 0, 'c-usd');
             INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date) VALUES
               ('p-usd-feb', 'c-usd', 'c-eur', 9137, 10000, '2024-02-29'),
               ('p-usd-jul', 'c-usd', 'c-eur', 9241, 10000, '2024-07-31');",
        )
        .unwrap();
        for (tag, date) in [("feb", "2024-02-11"), ("jul", "2024-07-11")] {
            insert_tx(
                &conn,
                &format!("trip-{tag}"),
                date,
                &[("travel", 3_333, 100), ("checking", -3_333, 100)],
            );
        }

        let year = fetch_pnl_report_inner(&conn, "2024-01-01", "2024-12-31", None, None).unwrap();
        let mut income = Units::ZERO;
        let mut expenses = Units::ZERO;
        let mut rows: HashMap<String, Units> = HashMap::new();
        for month in 1..=12 {
            let ym = format!("2024-{month:02}");
            let (from, to) = (format!("{ym}-01"), utils::month_end(&ym).unwrap());
            let r = fetch_pnl_report_inner(&conn, &from, &to, None, None).unwrap();
            income += r.total_income;
            expenses += r.total_expenses;
            for (guid, amount) in row_amounts(&r) {
                *rows.entry(guid).or_default() += amount;
            }
        }
        assert_eq!(year.total_income, income);
        assert_eq!(year.total_expenses, expenses);
        assert_eq!(year.net_income, income - expenses);
        assert_eq!(row_amounts(&year), rows);
        assert_eq!(year.total_income, u("14814.84"));
        // 33.33 USD at 0.9137 and at 0.9241, each rounded to the unit.
        assert_eq!(rows["travel"], u("30.4536") + u("30.8003"));

        let trend = fetch_pnl_trend_inner(&conn, "2024-01-01", "2024-12-31").unwrap();
        assert_eq!(trend.iter().map(|p| p.income).sum::<Units>(), income);
        assert_eq!(trend.iter().map(|p| p.expenses).sum::<Units>(), expenses);
    }

    #[test]
    fn same_currency_totals_equal_account_balance_changes() {
        let conn = setup_awkward_book();
        let pnl = fetch_pnl_report_inner(&conn, "2024-01-01", "2024-12-31", None, None).unwrap();
        let before = crate::accounts::accounts_as_of(&conn, Some("2023-12-31")).unwrap();
        let after = crate::accounts::accounts_as_of(&conn, Some("2024-12-31")).unwrap();
        let (b, a) = (balances(&before), balances(&after));
        let change = |guid: &str| a[guid] - b[guid];
        let rows = row_amounts(&pnl);
        for leaf in ["salary", "food", "fees"] {
            assert_eq!(rows[leaf], change(leaf), "{leaf}");
        }
        // Four 1000/3 fees, each read as 333.3333 like the account balance.
        assert_eq!(rows["fees"], u("1333.3332"));
        let type_change =
            |t: &str| after.by_type[t].total_balance - before.by_type[t].total_balance;
        assert_eq!(pnl.total_income, type_change("INCOME"));
        assert_eq!(pnl.total_expenses, type_change("EXPENSE"));
        assert_eq!(
            pnl.net_income,
            after.retained_earnings - before.retained_earnings
        );
        // Every flow goes through checking.
        assert_eq!(pnl.net_income, change("checking"));
    }

    /// The amounts, indented by depth, of one section's rows.
    fn outline(rows: &[ProfitLossRow]) -> Vec<(i32, &str, Units, Units)> {
        rows.iter()
            .map(|r| {
                (
                    r.indent,
                    r.account_guid.as_str(),
                    r.current_amount,
                    r.previous_amount,
                )
            })
            .collect()
    }

    #[test]
    fn taxes_split_off_the_expenses_without_moving_the_net() {
        let conn = setup_awkward_book();
        // Taxes sit beside spending under one parent, and the parent's role-less
        // sibling group holds nothing but a tax account.
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
               ('payroll', 'Payroll', 'EXPENSE', 'expenses', 1, 'c-eur'),
               ('irpf', 'Income tax', 'EXPENSE', 'payroll', 0, 'c-eur'),
               ('canteen', 'Canteen', 'EXPENSE', 'payroll', 0, 'c-eur'),
               ('state', 'State', 'EXPENSE', 'expenses', 1, 'c-eur'),
               ('return', 'Annual return', 'EXPENSE', 'state', 0, 'c-eur');",
        )
        .unwrap();
        for (tag, date, account, cents) in [
            ("w1", "2024-01-25", "irpf", 20_010),
            ("w2", "2024-02-25", "irpf", 20_020),
            ("c1", "2024-02-08", "canteen", 3_030),
            ("r1", "2024-02-20", "return", -5_005), // a refund
        ] {
            insert_tx(
                &conn,
                tag,
                date,
                &[(account, cents, 100), ("checking", -cents, 100)],
            );
        }
        let report = || {
            fetch_pnl_report_inner(
                &conn,
                "2024-02-01",
                "2024-02-29",
                Some("2024-01-01"),
                Some("2024-01-31"),
            )
            .unwrap()
        };

        let before = report();
        assert!(before.tax_split.is_none());
        assert_eq!(before.total_taxes, Units::ZERO);
        assert_eq!(before.total_spending, before.total_expenses);

        conn.execute_batch(
            "INSERT INTO tax_roles (account_guid, role) VALUES
               ('irpf', 'employment_withholding'), ('return', 'tax_settlement');",
        )
        .unwrap();
        let after = report();
        assert_eq!(after.total_expenses, before.total_expenses);
        assert_eq!(after.net_income, before.net_income);
        assert_eq!(outline(&after.expense_rows), outline(&before.expense_rows));

        assert_eq!(after.total_taxes, u("150.15"));
        assert_eq!(after.total_taxes_prev, u("200.10"));
        assert_eq!(after.total_spending, u("20.99") + u("30.30"));
        assert_eq!(after.total_spending_prev, u("20.99"));
        let split = after.tax_split.unwrap();
        // Tax accounts lead their own list, without the accounts above them.
        assert_eq!(
            outline(&split.tax_rows),
            vec![
                (0, "return", u("-50.05"), u("0")),
                (0, "irpf", u("200.20"), u("200.10")),
            ]
        );
        // Payroll keeps only its canteen; State, all taxes, is gone.
        assert_eq!(
            outline(&split.spending_rows),
            vec![
                (0, "food", u("20.99"), u("20.99")),
                (0, "payroll", u("30.30"), u("0")),
                (1, "canteen", u("30.30"), u("0")),
            ]
        );

        let trend = fetch_pnl_trend_inner(&conn, "2024-01-01", "2024-02-29").unwrap();
        assert_eq!(trend[0].taxes, u("200.10"));
        assert_eq!(trend[1].taxes, after.total_taxes);
        assert_eq!(trend[1].expenses, after.total_expenses);
    }

    #[test]
    fn a_book_with_tax_accounts_but_no_taxes_paid_still_splits() {
        let conn = setup_awkward_book();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('irpf', 'Income tax', 'EXPENSE', 'expenses', 0, 'c-eur');
             INSERT INTO tax_roles (account_guid, role) VALUES ('irpf', 'employment_withholding');",
        )
        .unwrap();
        let r = fetch_pnl_report_inner(&conn, "2024-02-01", "2024-02-29", None, None).unwrap();
        assert_eq!(r.total_spending, r.total_expenses);
        assert!(r.tax_split.is_some_and(|s| s.tax_rows.is_empty()));
    }

    #[test]
    fn spending_and_tax_match_the_cash_flow_report_to_the_unit() {
        let conn = setup_awkward_book();
        conn.execute_batch(
            "INSERT INTO tax_roles (account_guid, role) VALUES
               ('salary', 'employment_income'), ('fees', 'social_contributions');",
        )
        .unwrap();
        let pnl = fetch_pnl_report_inner(&conn, "2024-01-01", "2024-12-31", None, None).unwrap();
        let rows = row_amounts(&pnl);

        let spending = crate::spending::fetch_spending_report_inner(
            &conn,
            &crate::spending::SpendingInput {
                date_from: "2024-01-01".into(),
                date_to: "2024-12-31".into(),
                prev_date_from: None,
                prev_date_to: None,
                parent_guid: None,
            },
        )
        .unwrap();
        assert_eq!(spending.total, pnl.total_spending);
        assert_eq!(spending.excluded_taxes, pnl.total_taxes);
        assert_eq!(spending.total + spending.excluded_taxes, pnl.total_expenses);
        for c in &spending.categories {
            assert_eq!(c.total, rows[&c.account_guid], "{}", c.account_name);
            assert_eq!(c.monthly.iter().sum::<Units>(), c.total);
        }

        let tax = crate::tax::fetch_tax_summary_inner(&conn, 2024).unwrap();
        assert_eq!(tax.employment_income.total, rows["salary"]);
        assert_eq!(tax.social_contributions.total, rows["fees"]);
        assert_eq!(tax.social_contributions.total, pnl.total_taxes);
    }
}
