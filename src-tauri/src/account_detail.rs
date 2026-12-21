use chrono::Local;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};

use tauri::State;

use crate::accounts;
use crate::accounts::{AccountNode, ChildAccountInfo, ParentAccountInfo};
use crate::db::{run_read_blocking, AppError, AppState};
use crate::fx;
use crate::payees::{self, PayeeRef};
use crate::prices::get_cached_prices_map;
use crate::reconcile;
use crate::sql;
use crate::units::{Units, VALUE_UNITS};
use crate::utils;
use crate::utils::{SortDir, TxSortKey};

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DetailSplit {
    pub guid: String,
    pub account_guid: String,
    pub account_name: String,
    pub account_description: Option<String>,
    pub account_type: String,
    pub amount: Units,
    pub memo: Option<String>,
    // Internal only: aggregated into `DetailTransaction.reconcile_state`
    // (y wins over c). Skipped on the wire; the per-tx status is what the UI consumes.
    #[serde(skip)]
    pub reconcile_state: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DetailTransaction {
    pub guid: String,
    pub post_date: String,
    pub description: Option<String>,
    pub num: Option<String>,
    pub notes: Option<String>,
    pub payee: Option<PayeeRef>,
    pub splits: Vec<DetailSplit>,
    /// Names of the accounts on the other side of the transaction (outside
    /// the viewed account's subtree), largest-magnitude split first.
    pub counter_accounts: Vec<String>,
    /// Signed effect on the viewed subtree, converted to the report currency
    /// at the transaction's date (the delta of `running_balance`). Exact for
    /// effects in the report currency; converted ones are rounded per
    /// currency before they're added, so the running balance is always the
    /// exact sum of the amounts above it.
    pub amount: Units,
    pub running_balance: Units,
    /// Reconcile state ('n'/'c'/'y') of the transaction's splits
    /// within the viewed subtree ('y' wins over 'c').
    pub reconcile_state: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountDetailInfo {
    pub guid: String,
    pub name: String,
    pub account_type: String,
    pub code: Option<String>,
    pub description: Option<String>,
    pub placeholder: bool,
    pub commodity: Option<String>,
    pub commodity_guid: Option<String>,
    pub parent_guid: Option<String>,
    pub balance: Units,
    /// Whole subtree size minus self (`subaccount_guids` includes the account
    /// itself), i.e. the number of descendants — not direct children.
    pub descendants_count: i64,
    /// Direct children with tree-consistent balances, for the child table.
    pub child_accounts: Vec<ChildAccountInfo>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountSummary {
    /// Every visible transaction touching the subtree, whatever the ledger's
    /// filters: the header and KPI cards describe the account, not the page.
    pub total_transactions: i64,
    /// Inflows in the current local calendar month, in the report currency
    /// (refunds on an EXPENSE subtree).
    pub month_in: Units,
    /// Outflows in the current local calendar month (spending on an EXPENSE
    /// subtree), as a positive amount.
    pub month_out: Units,
    /// Balance of the cleared and reconciled splits, signed like `balance` and
    /// in the report currency; `None` unless the account itself can be
    /// reconciled (a cash-like or liability leaf that isn't a placeholder).
    pub cleared_balance: Option<Units>,
    /// Through date of the last reconciliation, or the latest split
    /// reconciled outside Spendo; `None` when never reconciled or not
    /// reconcilable.
    pub last_reconciled_date: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountOverviewResult {
    pub account: AccountDetailInfo,
    pub summary: AccountSummary,
    /// The account node with its full subtree (tree-consistent balances), for
    /// the balance-composition chart; `None` when the account is missing.
    pub subtree: Option<AccountNode>,
    /// The account's parent, for the pie's parent-ratio label; `None` for
    /// top-level accounts (the ROOT node is excluded from the tree).
    pub parent: Option<ParentAccountInfo>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountTransactionsResult {
    pub transactions: Vec<DetailTransaction>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub total_pages: i64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountDetailResult {
    pub account: AccountDetailInfo,
    pub summary: AccountSummary,
    pub transactions: Vec<DetailTransaction>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub total_pages: i64,
    /// The account node with its full subtree (tree-consistent balances), for
    /// the balance-composition chart; `None` when the account is missing.
    pub subtree: Option<AccountNode>,
    /// The account's parent, for the pie's parent-ratio label; `None` for
    /// top-level accounts (the ROOT node is excluded from the tree).
    pub parent: Option<ParentAccountInfo>,
}

/// Ledger query parameters shared by the count and page queries. Balance
/// views (header, summary, children, pie) always reflect current state; the
/// transaction ledger keeps its own `date_from`/`date_to` filters.
pub(crate) struct TxQuery<'a> {
    pub(crate) page: i64,
    pub(crate) page_size: i64,
    pub(crate) date_from: Option<&'a str>,
    pub(crate) date_to: Option<&'a str>,
    pub(crate) search: Option<&'a str>,
    pub(crate) sort_by: Option<TxSortKey>,
    pub(crate) sort_dir: Option<SortDir>,
}

/// Grouped per-transaction effects keyed by GUID: `(post_date, description,
/// num, [(currency, signed effect)])`, in ascending (post_date, guid) order.
/// `None` currency means a bare account without a commodity (treated as report currency).
type TxGroups = HashMap<
    String,
    (
        String,
        Option<String>,
        Option<String>,
        Vec<(Option<String>, Units)>,
    ),
>;

/// Per-request currency context shared by the balance, summary, and ledger
/// passes so FX data is loaded lazily and strictly per encountered currency.
struct FxCtx {
    report_currency: String,
    report_guid: Option<Option<String>>,
    fx_map: Option<HashMap<String, f64>>,
    fx_history: fx::FxHistory,
}

impl FxCtx {
    fn load(conn: &Connection) -> Result<Self, AppError> {
        Ok(Self {
            report_currency: fx::report_currency_or_empty(conn)?,
            report_guid: None,
            fx_map: None,
            fx_history: fx::FxHistory::empty(),
        })
    }

    fn convert_current(
        &mut self,
        conn: &Connection,
        amount: Units,
        commodity: Option<&str>,
    ) -> Result<Units, AppError> {
        if amount.is_zero() || self.report_currency.is_empty() {
            return Ok(amount);
        }
        let Some(mn) = commodity else {
            return Ok(amount);
        };
        if mn == self.report_currency {
            return Ok(amount);
        }
        let fx_map = match self.fx_map {
            Some(ref m) => m,
            None => self.fx_map.insert(fx::get_fx_map(conn, None)?),
        };
        Ok(fx::convert_units(amount, mn, &self.report_currency, fx_map))
    }

    fn convert_effects_on_date(
        &mut self,
        conn: &Connection,
        post_date: &str,
        effects: &[(Option<String>, Units)],
    ) -> Result<Units, AppError> {
        let needs_fx = !self.report_currency.is_empty()
            && effects.iter().any(|(mn, v)| {
                !v.is_zero() && mn.as_deref().is_some_and(|m| m != self.report_currency)
            });
        if !needs_fx {
            return Ok(effects.iter().map(|(_, v)| *v).sum());
        }
        let report_guid = match self.report_guid {
            Some(ref cached) => cached.as_deref(),
            None => self
                .report_guid
                .insert(fx::get_report_currency_guid(conn)?)
                .as_deref(),
        };
        if let Some(rg) = report_guid {
            for (mn, v) in effects {
                if !v.is_zero() {
                    if let Some(m) = mn.as_deref().filter(|m| *m != self.report_currency) {
                        self.fx_history.ensure_currency(conn, rg, m)?;
                    }
                }
            }
        }
        Ok(effects
            .iter()
            .map(|(mn, v)| match mn.as_deref() {
                Some(m) => {
                    self.fx_history
                        .convert_units_on_date(*v, m, &self.report_currency, post_date)
                }
                None => *v,
            })
            .sum())
    }
}

struct AccountHeader {
    guid: String,
    name: String,
    account_type: String,
    code: Option<String>,
    description: Option<String>,
    placeholder: bool,
    commodity: Option<String>,
    commodity_guid: Option<String>,
    parent_guid: Option<String>,
}

fn load_account_header(conn: &Connection, guid: &str) -> Result<AccountHeader, AppError> {
    conn.query_row(
        "SELECT a.guid, a.name, a.account_type, a.code, a.description, a.placeholder,
                c.mnemonic, a.commodity_guid, a.parent_guid
         FROM accounts a
         LEFT JOIN commodities c ON c.guid = a.commodity_guid
         WHERE a.guid = ?1",
        [guid],
        |row| {
            Ok(AccountHeader {
                guid: row.get(0)?,
                name: row.get(1)?,
                account_type: row.get(2)?,
                code: row.get(3)?,
                description: row.get(4)?,
                placeholder: row.get::<_, i64>(5)? != 0,
                commodity: row.get(6)?,
                commodity_guid: row.get(7)?,
                parent_guid: row.get(8)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| AppError::NotFound(format!("Account not found: {}", guid)))
}

/// Shared transaction-filter WHERE builder for this module's queries, always
/// inside the visibility window. All queries here alias `transactions` as `t`;
/// date/search semantics come from `sql::push_tx_date_search`.
fn filter_clauses(
    date_from: Option<&str>,
    date_to: Option<&str>,
    search: Option<&str>,
    param_offset: usize,
) -> Result<sql::WhereBuilder, AppError> {
    let mut w = sql::WhereBuilder::new(param_offset);
    w.visible();
    let from = utils::validate_optional_iso_date(date_from)?;
    let to = utils::validate_optional_iso_date(date_to)?;
    sql::push_tx_date_search(&mut w, from.as_deref(), to.as_deref(), search);
    Ok(w)
}

/// First day of the current local month (`YYYY-MM-01`), the lower bound of
/// the summary's month figures; matches the local-time visibility window.
fn month_start() -> String {
    Local::now().date_naive().format("%Y-%m-01").to_string()
}

/// This month's in/out across the subtree. Restricted to `post_date >= month_start`
/// so historical splits outside the current month are never scanned here;
/// `total_transactions` comes from the ledger's `all_order.len()`. Effects are
/// converted to the report currency and bucketed by the split account's
/// category: EXPENSE is debit-normal, so spending (a positive signed effect)
/// counts as money out there, while balance-sheet/income accounts keep the
/// sign heuristic (inflow = in). Ignores the ledger's search and dates.
fn compute_summary(
    conn: &Connection,
    ctx: &mut FxCtx,
    sub_guids: &[String],
    month_start: &str,
) -> Result<(Units, Units), AppError> {
    // Accumulate across chunks in case a transaction touches subaccounts in
    // different chunks of a >500-account subtree.
    let mut grouped: HashMap<(String, Option<String>, String), Units> = HashMap::new();
    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");

    for chunk in sub_guids.chunks(sql::MAX_IN_PARAMS) {
        let in_list = sql::in_clause(chunk.len());
        let sub_params = sql::string_param_refs(chunk);
        let w = filter_clauses(None, None, None, chunk.len())?;
        let month_idx = chunk.len() + w.params.len() + 1;

        let summary_sql = format!(
            "SELECT t.guid, c.mnemonic, a.account_type,
                    SUM({signed}) as effect
             FROM transactions t
             JOIN splits s ON s.tx_guid = t.guid
             JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             WHERE s.account_guid IN ({in_list})
               AND t.post_date >= ?{month_idx}
               AND {}
             GROUP BY t.guid, c.mnemonic, a.account_type",
            w.joined()
        );

        let mut summary_stmt = conn.prepare(&summary_sql)?;
        let month_param: &dyn rusqlite::types::ToSql = &month_start;
        let summary_params: Vec<&dyn rusqlite::types::ToSql> = sub_params
            .iter()
            .copied()
            .chain(w.params.iter().map(|p| p.as_ref()))
            .chain(std::iter::once(month_param))
            .collect();

        let rows = summary_stmt.query_map(summary_params.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Units>(3)?,
            ))
        })?;
        for row in rows {
            let (tx_guid, mnemonic, account_type, effect) = row?;
            *grouped
                .entry((tx_guid, mnemonic, account_type))
                .or_insert(Units::ZERO) += effect;
        }
    }

    let mut month_in = Units::ZERO;
    let mut month_out = Units::ZERO;
    for ((_tx_guid, mnemonic, account_type), effect) in grouped {
        let converted = ctx.convert_current(conn, effect, mnemonic.as_deref())?;
        if utils::category_for_type(&account_type) == "EXPENSE" {
            // Debit-normal: a spend increases the expense, a refund reverses it.
            if converted >= Units::ZERO {
                month_out += converted;
            } else {
                month_in += -converted;
            }
        } else if converted >= Units::ZERO {
            month_in += converted;
        } else {
            month_out += -converted;
        }
    }

    Ok((month_in, month_out))
}

/// Cleared balance and last reconciled date for a reconcilable leaf account,
/// in the report currency like the tree balance; `(None, None)` otherwise.
fn reconcile_status(
    conn: &Connection,
    ctx: &mut FxCtx,
    header: &AccountHeader,
    descendants_count: i64,
) -> Result<(Option<Units>, Option<String>), AppError> {
    if header.placeholder
        || descendants_count > 0
        || !reconcile::is_reconcilable_type(&header.account_type)
    {
        return Ok((None, None));
    }
    let cleared = reconcile::cleared_balance(conn, &header.guid)?;
    let converted = ctx.convert_current(conn, cleared, header.commodity.as_deref())?;
    let last = reconcile::last_reconciled_date(conn, &header.guid)?;
    Ok((Some(converted), last))
}

/// Count distinct visible transactions touching `sub_guids` without loading
/// every transaction into Rust. Uses a `splits`-only covering scan when the
/// book has no future-dated transactions.
fn count_subtree_transactions(conn: &Connection, sub_guids: &[String]) -> Result<i64, AppError> {
    let has_future = utils::has_future_transactions(conn)?;
    if sub_guids.len() <= sql::MAX_IN_PARAMS {
        let in_list = sql::in_clause(sub_guids.len());
        let query = if has_future {
            format!(
                "SELECT COUNT(DISTINCT s.tx_guid)
                 FROM splits s
                 JOIN transactions t ON t.guid = s.tx_guid
                 WHERE s.account_guid IN ({in_list})
                   AND {}",
                utils::VISIBLE_TX_FILTER
            )
        } else {
            format!(
                "SELECT COUNT(DISTINCT s.tx_guid)
                 FROM splits s
                 WHERE s.account_guid IN ({in_list})"
            )
        };
        let mut stmt = conn.prepare(&query)?;
        let refs = sql::string_param_refs(sub_guids);
        let count: i64 = stmt.query_row(refs.as_slice(), |row| row.get(0))?;
        return Ok(count);
    }

    let mut seen: HashSet<String> = HashSet::new();
    for chunk in sub_guids.chunks(sql::MAX_IN_PARAMS) {
        let in_list = sql::in_clause(chunk.len());
        let query = if has_future {
            format!(
                "SELECT DISTINCT s.tx_guid
                 FROM splits s
                 JOIN transactions t ON t.guid = s.tx_guid
                 WHERE s.account_guid IN ({in_list})
                   AND {}",
                utils::VISIBLE_TX_FILTER
            )
        } else {
            format!(
                "SELECT DISTINCT s.tx_guid
                 FROM splits s
                 WHERE s.account_guid IN ({in_list})"
            )
        };
        let mut stmt = conn.prepare(&query)?;
        let refs = sql::string_param_refs(chunk);
        for row in stmt.query_map(refs.as_slice(), |row| row.get::<_, String>(0))? {
            seen.insert(row?);
        }
    }
    Ok(seen.len() as i64)
}

/// Whether every account in `sub_guids` uses either no commodity (`NULL`) or
/// `report_currency`, so per-transaction effects need no historical FX lookup.
fn subtree_is_single_currency(
    conn: &Connection,
    sub_guids: &[String],
    report_currency: &str,
) -> Result<bool, AppError> {
    if report_currency.is_empty() {
        return Ok(true);
    }
    if sub_guids.len() > sql::MAX_IN_PARAMS {
        return Ok(false);
    }
    let in_list = sql::in_clause(sub_guids.len());
    let rc_idx = sub_guids.len() + 1;
    let query = format!(
        "SELECT EXISTS (
             SELECT 1 FROM accounts a
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             WHERE a.guid IN ({in_list})
               AND c.mnemonic IS NOT NULL
               AND c.mnemonic != ?{rc_idx}
         )"
    );
    let mut stmt = conn.prepare(&query)?;
    let rc_param: &dyn rusqlite::types::ToSql = &report_currency;
    let mut refs = sql::string_param_refs(sub_guids);
    refs.push(rc_param);
    let has_foreign: bool = stmt.query_row(refs.as_slice(), |row| row.get(0))?;
    Ok(!has_foreign)
}

pub(crate) fn fetch_account_overview_inner(
    conn: &Connection,
    guid: &str,
) -> Result<AccountOverviewResult, AppError> {
    let header = load_account_header(conn, guid)?;
    let sub_guids = accounts::get_subaccount_guids(conn, guid)?;

    if sub_guids.is_empty() {
        return Err(AppError::NotFound(
            "Account has no sub-account entries".to_string(),
        ));
    }

    let mut ctx = FxCtx::load(conn)?;
    build_account_overview(conn, &mut ctx, header, &sub_guids, None)
}

fn build_account_overview(
    conn: &Connection,
    ctx: &mut FxCtx,
    header: AccountHeader,
    sub_guids: &[String],
    known_total_transactions: Option<i64>,
) -> Result<AccountOverviewResult, AppError> {
    let descendants_count = (sub_guids.len() as i64) - 1;
    let (child_accounts, subtree, parent) = accounts::fetch_children_and_subtree_scoped(
        conn,
        &header.guid,
        header.parent_guid.as_deref(),
        sub_guids,
        &ctx.report_currency,
        &mut ctx.fx_map,
    )?;

    // Single source of truth: the KPI balance is the tree-consistent subtree
    // balance (same valuation as the Accounts list, pie and child table), so
    // the three can never diverge. `None` only happens for accounts missing
    // from the tree (e.g. ROOT, which the tree excludes).
    let balance = subtree.as_ref().map(|n| n.balance).unwrap_or(Units::ZERO);

    let total_transactions = match known_total_transactions {
        Some(n) => n,
        // For a single leaf account in the tree, `subtree.tx_count` is already
        // `COUNT(DISTINCT s.tx_guid)` from `load_scoped_account_rows`.
        None if descendants_count == 0 => match subtree.as_ref() {
            Some(node) => node.tx_count,
            None => count_subtree_transactions(conn, sub_guids)?,
        },
        None => count_subtree_transactions(conn, sub_guids)?,
    };

    let (month_in, month_out) = compute_summary(conn, ctx, sub_guids, &month_start())?;
    let (cleared_balance, last_reconciled_date) =
        reconcile_status(conn, ctx, &header, descendants_count)?;

    Ok(AccountOverviewResult {
        account: AccountDetailInfo {
            guid: header.guid,
            name: header.name,
            account_type: header.account_type,
            code: header.code,
            description: header.description,
            placeholder: header.placeholder,
            commodity: header.commodity,
            commodity_guid: header.commodity_guid,
            parent_guid: header.parent_guid,
            balance,
            descendants_count,
            child_accounts,
        },
        summary: AccountSummary {
            total_transactions,
            month_in,
            month_out,
            cleared_balance,
            last_reconciled_date,
        },
        subtree,
        parent,
    })
}

pub(crate) fn fetch_account_transactions_inner(
    conn: &Connection,
    guid: &str,
    query: TxQuery<'_>,
) -> Result<AccountTransactionsResult, AppError> {
    let sub_guids = accounts::get_subaccount_guids(conn, guid)?;
    if sub_guids.is_empty() {
        return Err(AppError::NotFound(format!("Account not found: {}", guid)));
    }
    let mut ctx = FxCtx::load(conn)?;
    let tx_page = load_tx_page(conn, &mut ctx, &sub_guids, &query, None)?;
    Ok(AccountTransactionsResult {
        transactions: tx_page.transactions,
        total: tx_page.total,
        page: tx_page.safe_page,
        page_size: tx_page.page_size,
        total_pages: tx_page.total_pages,
    })
}

pub(crate) fn fetch_account_detail_inner(
    conn: &Connection,
    guid: &str,
    query: TxQuery<'_>,
) -> Result<AccountDetailResult, AppError> {
    let header = load_account_header(conn, guid)?;
    let sub_guids = accounts::get_subaccount_guids(conn, guid)?;

    if sub_guids.is_empty() {
        return Err(AppError::NotFound(
            "Account has no sub-account entries".to_string(),
        ));
    }

    let mut ctx = FxCtx::load(conn)?;
    let overview = build_account_overview(conn, &mut ctx, header, &sub_guids, None)?;
    let tx_page = load_tx_page(
        conn,
        &mut ctx,
        &sub_guids,
        &query,
        Some(overview.summary.total_transactions),
    )?;

    Ok(AccountDetailResult {
        account: overview.account,
        summary: AccountSummary {
            total_transactions: tx_page.total_transactions,
            ..overview.summary
        },
        transactions: tx_page.transactions,
        total: tx_page.total,
        page: tx_page.safe_page,
        page_size: tx_page.page_size,
        total_pages: tx_page.total_pages,
        subtree: overview.subtree,
        parent: overview.parent,
    })
}

/// One page of subtree transactions with running balances, counter-accounts,
/// reconcile state and split details.
struct TxPage {
    transactions: Vec<DetailTransaction>,
    total: i64,
    total_transactions: i64,
    safe_page: i64,
    total_pages: i64,
    page_size: i64,
}

#[derive(Debug, Clone)]
struct TxEffect {
    guid: String,
    post_date: String,
    description: Option<String>,
    num: Option<String>,
    currency: Option<String>,
    balance_effect: Units,
}

fn load_tx_page(
    conn: &Connection,
    ctx: &mut FxCtx,
    sub_guids: &[String],
    query: &TxQuery<'_>,
    known_total_transactions: Option<i64>,
) -> Result<TxPage, AppError> {
    let sort_key = query.sort_by.unwrap_or(TxSortKey::Date);
    let has_search = query
        .search
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some();

    // O(page_size) SQL LIMIT/OFFSET + scalar prefix-sum fast path for
    // single-currency Date-sorted accounts without a text search (both
    // unfiltered and date-range slices are contiguous in chronological order).
    if sort_key == TxSortKey::Date
        && !has_search
        && sub_guids.len() <= sql::MAX_IN_PARAMS
        && subtree_is_single_currency(conn, sub_guids, &ctx.report_currency)?
    {
        return load_tx_page_fast(conn, sub_guids, query, known_total_transactions);
    }

    load_tx_page_general(conn, ctx, sub_guids, query)
}

/// O(page_size) single-currency Date-sorted ledger loader: paginates directly
/// in SQL and computes the page's running balances from one scalar anchor sum.
fn load_tx_page_fast(
    conn: &Connection,
    sub_guids: &[String],
    query: &TxQuery<'_>,
    known_total_transactions: Option<i64>,
) -> Result<TxPage, AppError> {
    let from = utils::validate_optional_iso_date(query.date_from)?;
    let to = utils::validate_optional_iso_date(query.date_to)?;
    let ascending = matches!(query.sort_dir, Some(SortDir::Asc));
    let has_future = utils::has_future_transactions(conn)?;
    let in_list = sql::in_clause(sub_guids.len());
    let sub_refs = sql::string_param_refs(sub_guids);

    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let single_credit_normal: Option<bool> = if sub_guids.len() == 1 {
        let acct_type: String = conn.query_row(
            "SELECT account_type FROM accounts WHERE guid = ?1",
            [&sub_guids[0]],
            |row| row.get(0),
        )?;
        Some(utils::is_credit_normal(&acct_type))
    } else {
        None
    };

    // Count matching rows; reuse `known_total_transactions` when unfiltered.
    // On unfiltered DESC without future rows, fetch both the count and the
    // full subtree sum in one `splits` pass so page 1 avoids a second scan.
    let mut prefetched_full_balance: Option<Units> = None;
    let (total, total_transactions) = if from.is_none() && to.is_none() {
        let all_count = match known_total_transactions {
            Some(n) => n,
            None if !has_future && !ascending => {
                let (cnt, sum) = if let Some(credit_normal) = single_credit_normal {
                    let (c, raw): (i64, Units) = conn
                        .prepare_cached(
                            "SELECT COUNT(DISTINCT tx_guid), COALESCE(SUM(value_units), 0)
                             FROM splits
                             WHERE account_guid = ?1",
                        )?
                        .query_row([&sub_guids[0]], |row| Ok((row.get(0)?, row.get(1)?)))?;
                    (c, if credit_normal { -raw } else { raw })
                } else {
                    let q = format!(
                        "SELECT COUNT(DISTINCT s.tx_guid), COALESCE(SUM({signed}), 0)
                         FROM splits s
                         JOIN accounts a ON a.guid = s.account_guid
                         WHERE s.account_guid IN ({in_list})"
                    );
                    let mut stmt = conn.prepare(&q)?;
                    stmt.query_row(sub_refs.as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))?
                };
                prefetched_full_balance = Some(sum);
                cnt
            }
            None => count_subtree_transactions(conn, sub_guids)?,
        };
        (all_count, all_count)
    } else {
        let mut w = sql::WhereBuilder::new(sub_guids.len());
        w.visible();
        sql::push_tx_date_search(&mut w, from.as_deref(), to.as_deref(), None);
        let count_sql = format!(
            "SELECT COUNT(DISTINCT t.guid)
             FROM transactions t
             JOIN splits s ON s.tx_guid = t.guid
             WHERE s.account_guid IN ({in_list})
               AND {}",
            w.joined()
        );
        let mut stmt = conn.prepare(&count_sql)?;
        let params: Vec<&dyn rusqlite::types::ToSql> = sub_refs
            .iter()
            .copied()
            .chain(w.params.iter().map(|p| p.as_ref()))
            .collect();
        let filtered: i64 = stmt.query_row(params.as_slice(), |row| row.get(0))?;
        let all_count = match known_total_transactions {
            Some(n) => n,
            None => count_subtree_transactions(conn, sub_guids)?,
        };
        (filtered, all_count)
    };

    let (page_size, total_pages, safe_page, offset) =
        utils::paginate(total, query.page, query.page_size);
    if total == 0 {
        return Ok(TxPage {
            transactions: Vec::new(),
            total: 0,
            total_transactions,
            safe_page,
            total_pages,
            page_size,
        });
    }

    struct FastTxRow {
        guid: String,
        post_date: String,
        description: Option<String>,
        num: Option<String>,
        notes: Option<String>,
    }

    let dir = if ascending { "ASC" } else { "DESC" };
    let mut w = sql::WhereBuilder::new(sub_guids.len());
    if has_future || from.is_some() || to.is_some() {
        w.visible();
        sql::push_tx_date_search(&mut w, from.as_deref(), to.as_deref(), None);
    }
    let limit_idx = sub_guids.len() + w.params.len() + 1;
    let offset_idx = limit_idx + 1;

    // Sparse accounts (<= 500 matching txs) drive from `splits` to avoid
    // scanning unrelated rows in `transactions`; dense accounts stream in
    // `idx_transactions_post_date_guid` order via `EXISTS` and stop at LIMIT.
    let where_extra = if w.is_empty() {
        String::new()
    } else {
        format!(" AND {}", w.joined())
    };
    let page_sql = if total <= 500 {
        format!(
            "SELECT t.guid, t.post_date, t.description, t.num, t.notes
             FROM transactions t
             WHERE t.guid IN (
                 SELECT DISTINCT s.tx_guid FROM splits s WHERE s.account_guid IN ({in_list})
             ){where_extra}
             ORDER BY t.post_date {dir}, t.guid {dir}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
        )
    } else {
        let mut pred = format!(
            "EXISTS (SELECT 1 FROM splits s WHERE s.tx_guid = t.guid AND s.account_guid IN ({in_list}))"
        );
        if !w.is_empty() {
            pred = format!("{} AND {pred}", w.joined());
        }
        format!(
            "SELECT t.guid, t.post_date, t.description, t.num, t.notes
             FROM transactions t
             WHERE {pred}
             ORDER BY t.post_date {dir}, t.guid {dir}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
        )
    };

    let limit_param: &dyn rusqlite::types::ToSql = &page_size;
    let offset_param: &dyn rusqlite::types::ToSql = &offset;
    let page_params: Vec<&dyn rusqlite::types::ToSql> = sub_refs
        .iter()
        .copied()
        .chain(w.params.iter().map(|p| p.as_ref()))
        .chain([limit_param, offset_param])
        .collect();
    let mut stmt = conn.prepare(&page_sql)?;
    let page_rows: Vec<FastTxRow> = stmt
        .query_map(page_params.as_slice(), |row| {
            Ok(FastTxRow {
                guid: row.get(0)?,
                post_date: row.get(1)?,
                description: row.get(2)?,
                num: row.get(3)?,
                notes: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let page_guids: Vec<String> = page_rows.iter().map(|r| r.guid.clone()).collect();
    let mut payee_map = payees::payees_for_txns(conn, &page_guids)?;
    let mut splits_by_guid = load_page_splits(conn, &page_guids)?;
    let sub_set: HashSet<&str> = sub_guids.iter().map(|s| s.as_str()).collect();

    // Per-row signed subtree amount comes straight from the page's loaded splits.
    let row_amounts: Vec<Units> = page_rows
        .iter()
        .map(|row| {
            splits_by_guid
                .get(&row.guid)
                .map(|splits| {
                    splits
                        .iter()
                        .filter(|s| sub_set.contains(s.account_guid.as_str()))
                        .map(|s| {
                            if utils::is_credit_normal(&s.account_type) {
                                -s.amount
                            } else {
                                s.amount
                            }
                        })
                        .sum()
                })
                .unwrap_or(Units::ZERO)
        })
        .collect();

    // Anchor running balance from one scalar prefix sum.
    let first = &page_rows[0];
    let mut running_cursor: Units = if ascending {
        if safe_page == 1 && from.is_none() {
            Units::ZERO
        } else {
            let p_date_idx = sub_guids.len() + 1;
            let p_guid_idx = sub_guids.len() + 2;
            let prefix_sql = format!(
                "SELECT COALESCE(SUM({signed}), 0)
                 FROM splits s
                 JOIN accounts a ON a.guid = s.account_guid
                 JOIN transactions t ON t.guid = s.tx_guid
                 WHERE s.account_guid IN ({in_list})
                   AND {vis}
                   AND (t.post_date < ?{p_date_idx}
                        OR (t.post_date = ?{p_date_idx} AND t.guid < ?{p_guid_idx}))",
                vis = utils::VISIBLE_TX_FILTER,
            );
            let mut stmt = conn.prepare(&prefix_sql)?;
            let d_ref: &dyn rusqlite::types::ToSql = &first.post_date;
            let g_ref: &dyn rusqlite::types::ToSql = &first.guid;
            let mut params = sub_refs.clone();
            params.push(d_ref);
            params.push(g_ref);
            stmt.query_row(params.as_slice(), |row| row.get(0))?
        }
    } else if safe_page == 1 && to.is_none() && !has_future {
        // Page 1 DESC without an upper date filter: the newest row's running
        // balance equals the full subtree sum straight off `splits`.
        if let Some(sum) = prefetched_full_balance {
            sum
        } else if let Some(credit_normal) = single_credit_normal {
            let raw: Units = conn
                .prepare_cached(
                    "SELECT COALESCE(SUM(value_units), 0)
                     FROM splits
                     WHERE account_guid = ?1",
                )?
                .query_row([&sub_guids[0]], |row| row.get(0))?;
            if credit_normal {
                -raw
            } else {
                raw
            }
        } else {
            let total_sql = format!(
                "SELECT COALESCE(SUM({signed}), 0)
                 FROM splits s
                 JOIN accounts a ON a.guid = s.account_guid
                 WHERE s.account_guid IN ({in_list})"
            );
            let mut stmt = conn.prepare(&total_sql)?;
            stmt.query_row(sub_refs.as_slice(), |row| row.get(0))?
        }
    } else {
        let p_date_idx = sub_guids.len() + 1;
        let p_guid_idx = sub_guids.len() + 2;
        let prefix_sql = format!(
            "SELECT COALESCE(SUM({signed}), 0)
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             JOIN transactions t ON t.guid = s.tx_guid
             WHERE s.account_guid IN ({in_list})
               AND {vis}
               AND (t.post_date < ?{p_date_idx}
                    OR (t.post_date = ?{p_date_idx} AND t.guid <= ?{p_guid_idx}))",
            vis = utils::VISIBLE_TX_FILTER,
        );
        let mut stmt = conn.prepare(&prefix_sql)?;
        let d_ref: &dyn rusqlite::types::ToSql = &first.post_date;
        let g_ref: &dyn rusqlite::types::ToSql = &first.guid;
        let mut params = sub_refs.clone();
        params.push(d_ref);
        params.push(g_ref);
        stmt.query_row(params.as_slice(), |row| row.get(0))?
    };

    let mut transactions = Vec::with_capacity(page_rows.len());
    for (row, amount) in page_rows.into_iter().zip(row_amounts) {
        let running_balance = if ascending {
            running_cursor += amount;
            running_cursor
        } else {
            let bal = running_cursor;
            running_cursor -= amount;
            bal
        };
        let splits = splits_by_guid.remove(&row.guid).unwrap_or_default();
        let (counter_accounts, reconcile_state) =
            split_counter_and_reconcile_state(&splits, &sub_set);
        let payee = payee_map.remove(&row.guid);
        transactions.push(DetailTransaction {
            guid: row.guid,
            post_date: row.post_date,
            description: row.description,
            num: row.num,
            notes: row.notes,
            payee,
            splits,
            counter_accounts,
            amount,
            running_balance,
            reconcile_state,
        });
    }

    Ok(TxPage {
        transactions,
        total,
        total_transactions,
        safe_page,
        total_pages,
        page_size,
    })
}

fn load_tx_page_general(
    conn: &Connection,
    ctx: &mut FxCtx,
    sub_guids: &[String],
    query: &TxQuery<'_>,
) -> Result<TxPage, AppError> {
    let TxQuery {
        page,
        page_size,
        sort_by,
        sort_dir,
        ..
    } = *query;

    // Validate date bounds and resolve filtered GUIDs up front so malformed
    // dates fail fast and we never run a duplicate COUNT(*) query.
    let matching = filtered_tx_guids(conn, sub_guids, query)?;

    // The running balance accumulates over every visible transaction, so a
    // search or date range shows each row's true balance, not a sum of the
    // matches; the filters only pick which rows are listed.
    let (tx_map, all_order) = group_tx_effects(fetch_tx_effects(conn, sub_guids)?);
    let total_transactions = all_order.len() as i64;
    let balances = accumulate_running_balances(conn, ctx, &all_order, &tx_map)?;
    let tx_order: Vec<String> = match matching {
        Some(matching) => all_order
            .into_iter()
            .filter(|g| matching.contains(g))
            .collect(),
        None => all_order,
    };

    let total = tx_order.len() as i64;
    let (page_size, total_pages, safe_page, _) = utils::paginate(total, page, page_size);

    let page_guids = order_page_guids(
        &tx_order,
        &tx_map,
        &balances.amount_by_guid,
        sort_by,
        sort_dir,
        safe_page,
        page_size,
    );

    let transactions = enrich_page_transactions(
        conn,
        &page_guids,
        &tx_map,
        &balances.running_by_guid,
        &balances.amount_by_guid,
        sub_guids,
    )?;

    Ok(TxPage {
        transactions,
        total,
        total_transactions,
        safe_page,
        total_pages,
        page_size,
    })
}

/// GUIDs of the subtree transactions matching the ledger's search and date
/// filters; `None` when there are none, so every visible transaction lists.
fn filtered_tx_guids(
    conn: &Connection,
    sub_guids: &[String],
    query: &TxQuery<'_>,
) -> Result<Option<HashSet<String>>, AppError> {
    if query.date_from.is_none() && query.date_to.is_none() && query.search.is_none() {
        return Ok(None);
    }
    let mut guids = HashSet::new();
    for chunk in sub_guids.chunks(sql::MAX_IN_PARAMS) {
        let sub_params = sql::string_param_refs(chunk);
        let w = filter_clauses(query.date_from, query.date_to, query.search, chunk.len())?;
        let guids_sql = format!(
            "SELECT DISTINCT t.guid
             FROM transactions t
             JOIN splits s ON s.tx_guid = t.guid
             WHERE s.account_guid IN ({})
               AND {}",
            sql::in_clause(chunk.len()),
            w.joined()
        );
        let mut stmt = conn.prepare(&guids_sql)?;
        let params: Vec<&dyn rusqlite::types::ToSql> = sub_params
            .iter()
            .copied()
            .chain(w.params.iter().map(|p| p.as_ref()))
            .collect();
        let rows = stmt.query_map(params.as_slice(), |row| row.get::<_, String>(0))?;
        for row in rows {
            guids.insert(row?);
        }
    }
    Ok(Some(guids))
}

/// Per-currency effects of every visible subtree transaction, in
/// (post_date, guid) order. Uses pre-resolved `sub_guids` directly (no
/// duplicate recursive CTE) and `LEFT JOIN commodities` so bare accounts
/// (`commodity_guid IS NULL`) are included as report-currency amounts.
fn fetch_tx_effects(conn: &Connection, sub_guids: &[String]) -> Result<Vec<TxEffect>, AppError> {
    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let single_chunk = sub_guids.len() <= sql::MAX_IN_PARAMS;
    let mut effects: Vec<TxEffect> = Vec::new();
    // Used only when `sub_guids` spans multiple chunks (>500 accounts) so a
    // transaction touching two chunks merges cleanly before sorting.
    let mut merged: HashMap<(String, Option<String>), TxEffect> = HashMap::new();

    for chunk in sub_guids.chunks(sql::MAX_IN_PARAMS) {
        let tx_sql = format!(
            "SELECT t.guid, t.post_date, t.description, t.num, c.mnemonic,
                    SUM({signed}) as balance_effect
             FROM transactions t
             JOIN splits s ON s.tx_guid = t.guid
             JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             WHERE s.account_guid IN ({})
               AND {}
             GROUP BY t.guid, t.post_date, t.description, t.num, c.mnemonic
             ORDER BY t.post_date ASC, t.guid ASC",
            sql::in_clause(chunk.len()),
            utils::VISIBLE_TX_FILTER,
        );
        let mut tx_stmt = conn.prepare(&tx_sql)?;
        let tx_refs = sql::string_param_refs(chunk);
        let rows = tx_stmt.query_map(tx_refs.as_slice(), |row| {
            Ok(TxEffect {
                guid: row.get(0)?,
                post_date: row.get(1)?,
                description: row.get(2)?,
                num: row.get(3)?,
                currency: row.get(4)?,
                balance_effect: row.get(5)?,
            })
        })?;
        for row in rows {
            let eff = row?;
            if single_chunk {
                effects.push(eff);
            } else {
                let key = (eff.guid.clone(), eff.currency.clone());
                match merged.get_mut(&key) {
                    Some(existing) => existing.balance_effect += eff.balance_effect,
                    None => {
                        merged.insert(key, eff);
                    }
                }
            }
        }
    }

    if !single_chunk {
        effects = merged.into_values().collect();
        effects.sort_by(|a, b| {
            a.post_date
                .cmp(&b.post_date)
                .then_with(|| a.guid.cmp(&b.guid))
        });
    }
    Ok(effects)
}

/// Group per transaction, preserving (post_date, guid) order.
fn group_tx_effects(tx_effects: Vec<TxEffect>) -> (TxGroups, Vec<String>) {
    let mut tx_map: TxGroups = HashMap::new();
    let mut tx_order: Vec<String> = vec![];
    for e in tx_effects {
        match tx_map.get_mut(&e.guid) {
            Some(entry) => entry.3.push((e.currency, e.balance_effect)),
            None => {
                tx_order.push(e.guid.clone());
                tx_map.insert(
                    e.guid.clone(),
                    (
                        e.post_date.clone(),
                        e.description.clone(),
                        e.num.clone(),
                        vec![(e.currency, e.balance_effect)],
                    ),
                );
            }
        }
    }
    (tx_map, tx_order)
}

/// Report-currency running balance and per-transaction delta, keyed by GUID.
struct RunningBalances {
    running_by_guid: HashMap<String, Units>,
    amount_by_guid: HashMap<String, Units>,
}

/// Running balance in report currency: convert each currency at the transaction date.
fn accumulate_running_balances(
    conn: &Connection,
    ctx: &mut FxCtx,
    tx_order: &[String],
    tx_map: &TxGroups,
) -> Result<RunningBalances, AppError> {
    let mut running = Units::ZERO;
    let mut running_by_guid: HashMap<String, Units> = HashMap::with_capacity(tx_order.len());
    let mut amount_by_guid: HashMap<String, Units> = HashMap::with_capacity(tx_order.len());
    for guid in tx_order {
        let (post_date, _, _, effects) = &tx_map[guid];
        let amount = ctx.convert_effects_on_date(conn, post_date, effects)?;
        running += amount;
        running_by_guid.insert(guid.clone(), running);
        amount_by_guid.insert(guid.clone(), amount);
    }
    Ok(RunningBalances {
        running_by_guid,
        amount_by_guid,
    })
}

/// Sort transaction GUIDs and select the requested page. Default order is
/// date descending (running balance accumulates ascending, reversed for
/// newest-first display).
fn order_page_guids(
    tx_order: &[String],
    tx_map: &TxGroups,
    amount_by_guid: &HashMap<String, Units>,
    sort_by: Option<TxSortKey>,
    sort_dir: Option<SortDir>,
    safe_page: i64,
    page_size: i64,
) -> Vec<String> {
    let offset = ((safe_page - 1) * page_size) as usize;
    let take = page_size as usize;

    let key = sort_by.unwrap_or(TxSortKey::Date);
    let ascending = match (key, sort_dir) {
        (TxSortKey::Date, Some(SortDir::Asc)) => true,
        (TxSortKey::Date, _) => false,
        (TxSortKey::Description, Some(SortDir::Desc)) => false,
        (TxSortKey::Description, _) => true,
        (TxSortKey::Amount, Some(SortDir::Desc)) => false,
        (TxSortKey::Amount, _) => true,
    };

    // Precompute lowercase keys once instead of allocating per comparison.
    let desc_keys: HashMap<&String, String> = match key {
        TxSortKey::Description => tx_order
            .iter()
            .map(|g| (g, tx_map[g].1.as_deref().unwrap_or("").to_lowercase()))
            .collect(),
        _ => HashMap::new(),
    };

    let mut ordered: Vec<&String> = tx_order.iter().collect();
    ordered.sort_by(|a, b| {
        let cmp = match key {
            TxSortKey::Date => tx_map[*a].0.cmp(&tx_map[*b].0).then_with(|| a.cmp(b)),
            TxSortKey::Description => desc_keys[a].cmp(&desc_keys[b]).then_with(|| a.cmp(b)),
            TxSortKey::Amount => amount_by_guid[*a]
                .cmp(&amount_by_guid[*b])
                .then_with(|| a.cmp(b)),
        };
        if ascending {
            cmp
        } else {
            cmp.reverse()
        }
    });

    ordered
        .into_iter()
        .skip(offset)
        .take(take)
        .map(|s| s.to_string())
        .collect()
}

fn enrich_page_transactions(
    conn: &Connection,
    page_guids: &[String],
    tx_map: &TxGroups,
    running_by_guid: &HashMap<String, Units>,
    amount_by_guid: &HashMap<String, Units>,
    sub_guids: &[String],
) -> Result<Vec<DetailTransaction>, AppError> {
    let notes_map = load_page_notes(conn, page_guids)?;
    let mut payee_map = payees::payees_for_txns(conn, page_guids)?;
    let mut splits_by_guid = load_page_splits(conn, page_guids)?;

    let sub_set: HashSet<&str> = sub_guids.iter().map(|s| s.as_str()).collect();

    let mut transactions: Vec<DetailTransaction> = vec![];
    for tx_guid in page_guids {
        let (post_date, description, num, _) = &tx_map[tx_guid];
        let splits = splits_by_guid.remove(tx_guid).unwrap_or_default();

        let (counter_accounts, reconcile_state) =
            split_counter_and_reconcile_state(&splits, &sub_set);

        transactions.push(DetailTransaction {
            guid: tx_guid.clone(),
            post_date: post_date.clone(),
            description: description.clone(),
            num: num.clone(),
            notes: notes_map.get(tx_guid).cloned().flatten(),
            payee: payee_map.remove(tx_guid),
            splits,
            counter_accounts,
            amount: amount_by_guid[tx_guid],
            running_balance: running_by_guid[tx_guid],
            reconcile_state,
        });
    }

    Ok(transactions)
}

/// Notes for the page's transactions (kept out of the main query to avoid
/// widening the grouping query).
fn load_page_notes(
    conn: &Connection,
    page_guids: &[String],
) -> Result<HashMap<String, Option<String>>, AppError> {
    let mut notes_map: HashMap<String, Option<String>> = HashMap::new();
    for chunk in page_guids.chunks(sql::MAX_IN_PARAMS) {
        let notes_sql = format!(
            "SELECT guid, notes FROM transactions WHERE guid IN ({})",
            sql::in_clause(chunk.len())
        );
        let mut notes_stmt = conn.prepare(&notes_sql)?;
        let rows: Vec<(String, Option<String>)> = notes_stmt
            .query_map(sql::string_param_refs(chunk).as_slice(), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        notes_map.extend(rows);
    }
    Ok(notes_map)
}

/// Split details for the page's transactions in one chunked query instead of
/// one query per row.
fn load_page_splits(
    conn: &Connection,
    page_guids: &[String],
) -> Result<HashMap<String, Vec<DetailSplit>>, AppError> {
    let mut splits_by_guid: HashMap<String, Vec<DetailSplit>> = HashMap::new();
    for chunk in page_guids.chunks(sql::MAX_IN_PARAMS) {
        let split_sql = format!(
            "SELECT s.guid, s.account_guid, a.name as account_name, a.description as account_description,
                    a.account_type,
                    s.memo,
                    {} as amount,
                    s.reconcile_state,
                    s.tx_guid
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             WHERE s.tx_guid IN ({})
             ORDER BY s.tx_guid, ABS(s.value_units) DESC, s.guid ASC",
            VALUE_UNITS,
            sql::in_clause(chunk.len()),
        );
        let mut split_stmt = conn.prepare(&split_sql)?;
        let rows = split_stmt
            .query_map(sql::string_param_refs(chunk).as_slice(), |row| {
                Ok((
                    row.get::<_, String>(8)?, // tx_guid
                    DetailSplit {
                        guid: row.get(0)?,
                        account_guid: row.get(1)?,
                        account_name: row.get(2)?,
                        account_description: row.get(3)?,
                        account_type: row.get(4)?,
                        amount: row.get(6)?,
                        memo: row.get(5)?,
                        reconcile_state: row.get(7)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (tx_guid, split) in rows {
            splits_by_guid.entry(tx_guid).or_default().push(split);
        }
    }
    Ok(splits_by_guid)
}

/// Counter-account labels and aggregated reconcile state for one transaction:
/// distinct descriptions (falling back to name) of splits outside the viewed
/// subtree in largest-magnitude-first order, plus the subtree's state
/// ('y' wins over 'c').
fn split_counter_and_reconcile_state(
    splits: &[DetailSplit],
    sub_set: &HashSet<&str>,
) -> (Vec<String>, Option<String>) {
    let mut counter_accounts: Vec<String> = vec![];
    let mut seen_accounts: HashSet<&str> = HashSet::new();
    let mut has_y = false;
    let mut has_c = false;
    for s in splits {
        if sub_set.contains(s.account_guid.as_str()) {
            match s.reconcile_state.as_deref() {
                Some("y") => has_y = true,
                Some("c") => has_c = true,
                _ => {}
            }
        } else if seen_accounts.insert(s.account_guid.as_str()) {
            let label = s.account_description.as_deref().unwrap_or(&s.account_name);
            counter_accounts.push(label.to_string());
        }
    }
    let reconcile_state = if has_y {
        Some("y".to_string())
    } else if has_c {
        Some("c".to_string())
    } else {
        splits
            .iter()
            .filter(|s| sub_set.contains(s.account_guid.as_str()))
            .find_map(|s| s.reconcile_state.clone())
    };
    (counter_accounts, reconcile_state)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_account_overview(
    state: State<'_, AppState>,
    guid: String,
) -> Result<AccountOverviewResult, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_account_overview_inner(conn, &guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "flat argument list is the IPC contract (individual camelCase keys)"
)]
pub async fn fetch_account_transactions(
    state: State<'_, AppState>,
    guid: String,
    page: i64,
    page_size: i64,
    date_from: Option<String>,
    date_to: Option<String>,
    search: Option<String>,
    sort_by: Option<TxSortKey>,
    sort_dir: Option<SortDir>,
) -> Result<AccountTransactionsResult, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_account_transactions_inner(
            conn,
            &guid,
            TxQuery {
                page,
                page_size,
                date_from: date_from.as_deref(),
                date_to: date_to.as_deref(),
                search: search.as_deref(),
                sort_by,
                sort_dir,
            },
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "flat argument list is the IPC contract (individual camelCase keys)"
)]
pub async fn fetch_account_detail(
    state: State<'_, AppState>,
    guid: String,
    page: i64,
    page_size: i64,
    date_from: Option<String>,
    date_to: Option<String>,
    search: Option<String>,
    sort_by: Option<TxSortKey>,
    sort_dir: Option<SortDir>,
) -> Result<AccountDetailResult, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_account_detail_inner(
            conn,
            &guid,
            TxQuery {
                page,
                page_size,
                date_from: date_from.as_deref(),
                date_to: date_to.as_deref(),
                search: search.as_deref(),
                sort_by,
                sort_dir,
            },
        )
    })
    .await
}

#[derive(Debug, Clone, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountBalancePoint {
    /// Day as `YYYY-MM-DD` (named `date` like the other trend points).
    pub date: String,
    pub balance: f64,
}

/// Per-(day, kind, commodity) signed split deltas for the account subtree in a
/// single `CASE WHEN` pass. Investment accounts with a commodity aggregate
/// share quantities; everything else (including bare accounts with
/// `commodity_guid IS NULL`) aggregates cash value deltas.
type TrendDeltaMaps = (
    HashMap<String, Vec<(Option<String>, f64)>>,
    HashMap<String, Vec<(String, f64)>>,
);

fn subtree_trend_deltas(
    conn: &Connection,
    sub_guids: &[String],
) -> Result<TrendDeltaMaps, AppError> {
    let inv_types = utils::investment_types_sql();
    let signed_cash = utils::signed_amount_expr(utils::RAW_AMOUNT, "a.account_type");
    let signed_shares = utils::signed_amount_expr(utils::QUANTITY_AMOUNT, "a.account_type");

    let mut cash_by_day: HashMap<String, Vec<(Option<String>, f64)>> = HashMap::new();
    let mut shares_by_day: HashMap<String, Vec<(String, f64)>> = HashMap::new();

    for chunk in sub_guids.chunks(sql::MAX_IN_PARAMS) {
        let query = format!(
            "SELECT substr(t.post_date, 1, 10) AS day,
                    CASE WHEN a.account_type IN ({inv_types}) AND c.guid IS NOT NULL THEN 1 ELSE 0 END AS is_inv,
                    c.guid,
                    c.mnemonic,
                    COALESCE(SUM(CASE WHEN a.account_type IN ({inv_types}) AND c.guid IS NOT NULL
                                      THEN {signed_shares}
                                      ELSE {signed_cash} END), 0) AS delta
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             JOIN transactions t ON t.guid = s.tx_guid
             WHERE s.account_guid IN ({in_list})
               AND {vis}
             GROUP BY day, is_inv, c.guid, c.mnemonic
             ORDER BY day ASC",
            in_list = sql::in_clause(chunk.len()),
            vis = utils::VISIBLE_TX_FILTER,
        );
        let mut stmt = conn.prepare(&query)?;
        let params = sql::string_param_refs(chunk);
        let rows = stmt.query_map(params.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? != 0,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, f64>(4)?,
            ))
        })?;
        for row in rows {
            let (day, is_inv, comm_guid, mnemonic, delta) = row?;
            if is_inv {
                if let Some(guid) = comm_guid {
                    shares_by_day.entry(day).or_default().push((guid, delta));
                }
            } else {
                cash_by_day.entry(day).or_default().push((mnemonic, delta));
            }
        }
    }
    Ok((cash_by_day, shares_by_day))
}

/// Cap daily balance trend series to ~1 year of points while preserving first,
/// last, and per-bucket min/max extrema so multi-year accounts stay snappy to
/// serialize and plot without flattening peaks or troughs.
const MAX_BALANCE_TREND_POINTS: usize = 365;

fn downsample_balance_trend(
    points: Vec<AccountBalancePoint>,
    max_points: usize,
) -> Vec<AccountBalancePoint> {
    if points.len() <= max_points || max_points < 4 {
        return points;
    }
    let interior = &points[1..points.len() - 1];
    let buckets = (max_points - 2) / 2;
    let mut out = Vec::with_capacity(max_points);
    out.push(points[0].clone());
    for b in 0..buckets {
        let start = b * interior.len() / buckets;
        let end = (b + 1) * interior.len() / buckets;
        if start >= end {
            continue;
        }
        let slice = &interior[start..end];
        let mut min_idx = 0usize;
        let mut max_idx = 0usize;
        for (i, p) in slice.iter().enumerate().skip(1) {
            if p.balance < slice[min_idx].balance {
                min_idx = i;
            }
            if p.balance > slice[max_idx].balance {
                max_idx = i;
            }
        }
        if min_idx == max_idx {
            out.push(slice[min_idx].clone());
        } else if min_idx < max_idx {
            out.push(slice[min_idx].clone());
            out.push(slice[max_idx].clone());
        } else {
            out.push(slice[max_idx].clone());
            out.push(slice[min_idx].clone());
        }
    }
    out.push(points[points.len() - 1].clone());
    out
}

/// End-of-day balance history for an account and its sub-accounts. Mirrors
/// the net worth trend approach in `home.rs`: all-time daily deltas are
/// accumulated per currency; share quantities are valued at the latest cached
/// prices and cash currencies converted with historical FX rates.
pub(crate) fn fetch_account_balance_trend_inner(
    conn: &Connection,
    guid: &str,
) -> Result<Vec<AccountBalancePoint>, AppError> {
    let sub_guids = accounts::get_subaccount_guids(conn, guid)?;
    if sub_guids.is_empty() {
        return Err(AppError::NotFound(format!("Account not found: {}", guid)));
    }

    let (cash_by_day, shares_by_day) = subtree_trend_deltas(conn, &sub_guids)?;

    let days: BTreeSet<String> = cash_by_day
        .keys()
        .chain(shares_by_day.keys())
        .cloned()
        .collect();

    if days.is_empty() {
        let end_date = Local::now().format("%Y-%m-%d").to_string();
        return Ok(vec![AccountBalancePoint {
            date: end_date,
            balance: 0.0,
        }]);
    }

    let report_currency = fx::report_currency_or_empty(conn)?;
    let unified_prices = if shares_by_day.is_empty() {
        HashMap::new()
    } else {
        get_cached_prices_map(conn)?
    };
    let mut fx_history = fx::FxHistory::empty();
    let mut report_guid: Option<Option<String>> = None;

    let mut cash_running: HashMap<Option<String>, f64> = HashMap::new();
    let mut shares_running: HashMap<String, f64> = HashMap::new();
    let mut trend: Vec<AccountBalancePoint> = Vec::with_capacity(days.len());

    for day in days {
        if let Some(deltas) = cash_by_day.get(&day) {
            for (mn, d) in deltas {
                *cash_running.entry(mn.clone()).or_insert(0.0) += d;
            }
        }
        if let Some(deltas) = shares_by_day.get(&day) {
            for (guid, d) in deltas {
                *shares_running.entry(guid.clone()).or_insert(0.0) += d;
            }
        }
        let needs_fx = !report_currency.is_empty()
            && cash_running
                .iter()
                .any(|(mn, v)| *v != 0.0 && mn.as_deref().is_some_and(|m| m != report_currency));
        let cash_total: f64 = if needs_fx {
            let rg = match report_guid {
                Some(ref cached) => cached.as_deref(),
                None => report_guid
                    .insert(fx::get_report_currency_guid(conn)?)
                    .as_deref(),
            };
            if let Some(rg) = rg {
                for (mn, v) in &cash_running {
                    if *v != 0.0 {
                        if let Some(m) = mn.as_deref().filter(|m| *m != report_currency) {
                            fx_history.ensure_currency(conn, rg, m)?;
                        }
                    }
                }
            }
            cash_running
                .iter()
                .map(|(mn, v)| match mn.as_deref() {
                    Some(m) => fx_history.convert_on_date(*v, m, &report_currency, &day),
                    None => *v,
                })
                .sum()
        } else {
            cash_running.values().sum()
        };
        let shares_total: f64 = shares_running
            .iter()
            .map(|(guid, q)| unified_prices.get(guid).unwrap_or(&0.0) * q)
            .sum();
        trend.push(AccountBalancePoint {
            date: day,
            balance: cash_total + shares_total,
        });
    }

    Ok(downsample_balance_trend(trend, MAX_BALANCE_TREND_POINTS))
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_account_balance_trend(
    state: State<'_, AppState>,
    guid: String,
) -> Result<Vec<AccountBalancePoint>, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_account_balance_trend_inner(conn, &guid)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;
    use rusqlite::params;

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
             ('c-eur', 'EUR', 'CURRENCY'), ('c-usd', 'USD', 'CURRENCY')",
            [],
        )
        .unwrap();
        // ROOT account pins the report currency to EUR.
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('assets',   'Assets',      'ASSET',  'root', 1, 'c-eur'),
             ('checking', 'Checking',    'BANK',   'assets', 0, 'c-eur'),
             ('card',     'Credit Card', 'CREDIT', 'root', 0, 'c-eur'),
             ('empty',    'Empty',       'BANK',   'root', 0, 'c-eur')",
            [],
        )
        .unwrap();

        add_split(&conn, "t1", "2024-01-10", "checking", 10_000);
        add_split(&conn, "t2", "2024-02-05", "checking", -3_000);
        // Credit-normal account: a 40 spend must display as -40.
        add_split(&conn, "t3", "2024-02-20", "card", 4_000);
        conn
    }

    fn add_split(conn: &Connection, tag: &str, date: &str, account: &str, value_num: i64) {
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
            params![tag, date],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES (?1, ?2, ?3, ?4 * 100, ?4 * 1000000)",
            params![format!("s-{tag}"), tag, account, value_num],
        )
        .unwrap();
    }

    /// Regression: EXPENSE is debit-normal, so a spend's signed effect is
    /// positive — it must count as an expense, not as income.
    #[test]
    fn expense_accounts_bucket_spending_as_expenses() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('groceries', 'Groceries', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        add_split(&conn, "e1", "2024-03-01", "groceries", 4_210);
        add_split(&conn, "e2", "2024-03-02", "groceries", -500);

        let result = fetch_account_detail_inner(
            &conn,
            "groceries",
            TxQuery {
                page: 1,
                page_size: 50,
                date_from: None,
                date_to: None,
                search: None,
                sort_by: None,
                sort_dir: None,
            },
        )
        .unwrap();

        assert_eq!(result.summary.total_transactions, 2);
        // Both are older than this month, so the month figures stay zero.
        assert_eq!(result.summary.month_out, Units::ZERO);
        assert_eq!(result.summary.month_in, Units::ZERO);
        // Expense accounts can't be reconciled.
        assert_eq!(result.summary.cleared_balance, None);

        let mut ctx = FxCtx {
            report_currency: "EUR".into(),
            report_guid: None,
            fx_map: None,
            fx_history: fx::FxHistory::empty(),
        };
        let subtree = accounts::get_subaccount_guids(&conn, "groceries").unwrap();
        let (month_in, month_out) =
            compute_summary(&conn, &mut ctx, &subtree, "2024-03-01").unwrap();
        assert_eq!(month_out, Units::from_f64(42.10));
        assert_eq!(month_in, Units::from_f64(5.0));
    }

    fn query<'a>(search: Option<&'a str>, date_from: Option<&'a str>) -> TxQuery<'a> {
        TxQuery {
            page: 1,
            page_size: 50,
            date_from,
            date_to: None,
            search,
            sort_by: None,
            sort_dir: None,
        }
    }

    #[test]
    fn month_figures_start_on_the_first_of_the_month() {
        let conn = setup();
        let mut ctx = FxCtx {
            report_currency: "EUR".into(),
            report_guid: None,
            fx_map: None,
            fx_history: fx::FxHistory::empty(),
        };
        let subtree = accounts::get_subaccount_guids(&conn, "checking").unwrap();
        // t1 (+100, 2024-01-10) is before February; t2 (-30, 2024-02-05) is in it.
        let (month_in, month_out) =
            compute_summary(&conn, &mut ctx, &subtree, "2024-02-01").unwrap();
        assert_eq!(month_in, Units::ZERO);
        assert_eq!(month_out, Units::from_f64(30.0));
    }

    /// The running balance is the account's, not a sum of the rows a search
    /// or date range lists; the summary ignores both filters.
    #[test]
    fn filters_keep_the_true_running_balance() {
        let conn = setup();
        conn.execute(
            "UPDATE transactions SET description = 'Rent' WHERE guid = 't2'",
            [],
        )
        .unwrap();

        let searched =
            fetch_account_detail_inner(&conn, "checking", query(Some("rent"), None)).unwrap();
        assert_eq!(searched.total, 1);
        assert_eq!(searched.transactions.len(), 1);
        assert_eq!(searched.transactions[0].guid, "t2");
        assert_eq!(searched.transactions[0].amount, Units::from_f64(-30.0));
        assert_eq!(
            searched.transactions[0].running_balance,
            Units::from_f64(70.0)
        );
        assert_eq!(searched.summary.total_transactions, 2);

        let dated =
            fetch_account_detail_inner(&conn, "checking", query(None, Some("2024-02-01"))).unwrap();
        assert_eq!(dated.total, 1);
        assert_eq!(dated.transactions[0].running_balance, Units::from_f64(70.0));
        assert_eq!(dated.summary.total_transactions, 2);
    }

    #[test]
    fn cleared_balance_counts_cleared_and_reconciled_splits() {
        let conn = setup();
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y' WHERE guid = 's-t1'",
            [],
        )
        .unwrap();
        let detail = fetch_account_detail_inner(&conn, "checking", query(None, None)).unwrap();
        assert_eq!(detail.summary.cleared_balance, Some(Units::from_f64(100.0)));
        // Reconciled outside Spendo: the latest reconciled split's day.
        assert_eq!(
            detail.summary.last_reconciled_date.as_deref(),
            Some("2024-01-10")
        );

        conn.execute(
            "UPDATE splits SET reconcile_state = 'c' WHERE guid = 's-t2'",
            [],
        )
        .unwrap();
        let detail = fetch_account_detail_inner(&conn, "checking", query(None, None)).unwrap();
        assert_eq!(detail.summary.cleared_balance, Some(Units::from_f64(70.0)));

        // Credit-normal: a cleared 40 spend reads as -40, like the balance.
        conn.execute(
            "UPDATE splits SET reconcile_state = 'c' WHERE guid = 's-t3'",
            [],
        )
        .unwrap();
        let card = fetch_account_detail_inner(&conn, "card", query(None, None)).unwrap();
        assert_eq!(card.summary.cleared_balance, Some(Units::from_f64(-40.0)));
        assert_eq!(card.summary.last_reconciled_date, None);

        // A parent groups accounts; reconciliation is per account.
        let parent = fetch_account_detail_inner(&conn, "assets", query(None, None)).unwrap();
        assert_eq!(parent.summary.cleared_balance, None);
    }

    /// Regression: malformed ledger filter dates used to silently return an
    /// empty page instead of an error.
    #[test]
    fn detail_rejects_malformed_date_filters() {
        let conn = setup();
        let err = fetch_account_detail_inner(
            &conn,
            "checking",
            TxQuery {
                page: 1,
                page_size: 50,
                date_from: Some("2024-1-5"),
                date_to: None,
                search: None,
                sort_by: None,
                sort_dir: None,
            },
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("Invalid date"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn trend_accumulates_subtree_with_display_signs() {
        let conn = setup();

        let sub = accounts::get_subaccount_guids(&conn, "assets").unwrap();
        assert_eq!(sub, vec!["assets".to_string(), "checking".to_string()]);

        // Parent placeholder aggregates only its own subtree (checking).
        let trend = fetch_account_balance_trend_inner(&conn, "assets").unwrap();
        assert_eq!(
            trend,
            vec![
                AccountBalancePoint {
                    date: "2024-01-10".into(),
                    balance: 100.0
                },
                AccountBalancePoint {
                    date: "2024-02-05".into(),
                    balance: 70.0
                },
            ]
        );

        // Root includes the credit card; its spend shows as negative.
        let trend = fetch_account_balance_trend_inner(&conn, "root").unwrap();
        let last = trend.last().unwrap();
        assert_eq!(last.date, "2024-02-20");
        assert_eq!(last.balance, 30.0);
    }

    /// Regression: imported books keep `HH:MM:SS` in `post_date`; the trend
    /// must group by calendar day, not by timestamp.
    #[test]
    fn trend_groups_timed_imported_rows_by_day() {
        let conn = setup();
        add_split(&conn, "t-timed", "2024-01-10 14:30:00", "checking", 2_500);

        let trend = fetch_account_balance_trend_inner(&conn, "checking").unwrap();
        assert_eq!(
            trend,
            vec![
                AccountBalancePoint {
                    date: "2024-01-10".into(),
                    balance: 125.0
                },
                AccountBalancePoint {
                    date: "2024-02-05".into(),
                    balance: 95.0
                },
            ]
        );
    }

    #[test]
    fn account_without_activity_returns_single_zero_point() {
        let conn = setup();
        let trend = fetch_account_balance_trend_inner(&conn, "empty").unwrap();
        assert_eq!(trend.len(), 1);
        assert_eq!(trend[0].balance, 0.0);
    }

    #[test]
    fn detail_parent_links_to_parent_and_none_at_root() {
        let conn = setup();

        // 'checking' sits under 'assets', whose subtree balance is 70 (100 - 30).
        let (_, _, parent) = accounts::fetch_children_and_subtree(&conn, "checking").unwrap();
        let parent = parent.unwrap();
        assert_eq!(parent.guid, "assets");
        assert_eq!(parent.balance, Units::from_f64(70.0));

        // 'assets' is top-level: its parent is the excluded ROOT node.
        let (_, _, parent) = accounts::fetch_children_and_subtree(&conn, "assets").unwrap();
        assert!(parent.is_none());

        let (_, subtree, parent) = accounts::fetch_children_and_subtree(&conn, "nope").unwrap();
        assert!(subtree.is_none());
        assert!(parent.is_none());
    }

    #[test]
    fn unknown_account_errors() {
        let conn = setup();
        assert!(fetch_account_balance_trend_inner(&conn, "nope").is_err());
    }

    #[test]
    fn tx_page_amounts_match_running_balance_deltas() {
        let conn = setup();
        let mut ctx = FxCtx {
            report_currency: "EUR".into(),
            report_guid: None,
            fx_map: None,
            fx_history: fx::FxHistory::empty(),
        };

        let page = load_tx_page(
            &conn,
            &mut ctx,
            &accounts::get_subaccount_guids(&conn, "assets").unwrap(),
            &TxQuery {
                page: 1,
                page_size: 50,
                date_from: None,
                date_to: None,
                search: None,
                sort_by: None,
                sort_dir: None,
            },
            None,
        )
        .unwrap();

        // Default sort is date descending: t2 (2024-02-05) first, then t1 (2024-01-10).
        assert_eq!(page.transactions.len(), 2);
        let (t2, t1) = (&page.transactions[0], &page.transactions[1]);
        assert_eq!(t1.amount, Units::from_f64(100.0));
        assert_eq!(t1.running_balance, Units::from_f64(100.0));
        assert_eq!(t2.amount, Units::from_f64(-30.0));
        assert_eq!(t2.running_balance, Units::from_f64(70.0));

        // Credit-normal card spend shows as a negative amount under root.
        let page = load_tx_page(
            &conn,
            &mut ctx,
            &accounts::get_subaccount_guids(&conn, "root").unwrap(),
            &TxQuery {
                page: 1,
                page_size: 50,
                date_from: None,
                date_to: None,
                search: None,
                sort_by: None,
                sort_dir: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(page.transactions.len(), 3);
        let t3 = &page.transactions[0]; // 2024-02-20, newest
        assert_eq!(t3.amount, Units::from_f64(-40.0));
        assert_eq!(t3.running_balance, Units::from_f64(30.0));
    }

    #[test]
    fn detail_children_match_tree_and_trend_spans_full_history() {
        let conn = setup();

        // Child balances agree with the tree-consistent subtree balance.
        let (children, subtree, _) = accounts::fetch_children_and_subtree(&conn, "assets").unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].guid, "checking");
        assert_eq!(children[0].balance, Units::from_f64(70.0));
        assert_eq!(subtree.unwrap().balance, Units::from_f64(70.0));

        // The trend always spans the full history.
        let trend = fetch_account_balance_trend_inner(&conn, "assets").unwrap();
        assert_eq!(
            trend,
            vec![
                AccountBalancePoint {
                    date: "2024-01-10".into(),
                    balance: 100.0
                },
                AccountBalancePoint {
                    date: "2024-02-05".into(),
                    balance: 70.0
                },
            ]
        );
    }

    #[test]
    fn tx_page_sorts_by_amount() {
        let conn = setup();
        let mut ctx = FxCtx {
            report_currency: "EUR".into(),
            report_guid: None,
            fx_map: None,
            fx_history: fx::FxHistory::empty(),
        };

        let page = load_tx_page(
            &conn,
            &mut ctx,
            &accounts::get_subaccount_guids(&conn, "assets").unwrap(),
            &TxQuery {
                page: 1,
                page_size: 50,
                date_from: None,
                date_to: None,
                search: None,
                sort_by: Some(TxSortKey::Amount),
                sort_dir: Some(SortDir::Desc),
            },
            None,
        )
        .unwrap();

        // Largest effect first: t1 (+100) before t2 (-30).
        let amounts: Vec<f64> = page
            .transactions
            .iter()
            .map(|t| t.amount.to_f64())
            .collect();
        assert_eq!(amounts, vec![100.0, -30.0]);

        let page = load_tx_page(
            &conn,
            &mut ctx,
            &accounts::get_subaccount_guids(&conn, "assets").unwrap(),
            &TxQuery {
                page: 1,
                page_size: 50,
                date_from: None,
                date_to: None,
                search: None,
                sort_by: Some(TxSortKey::Amount),
                sort_dir: Some(SortDir::Asc),
            },
            None,
        )
        .unwrap();
        let amounts: Vec<f64> = page
            .transactions
            .iter()
            .map(|t| t.amount.to_f64())
            .collect();
        assert_eq!(amounts, vec![-30.0, 100.0]);
    }

    fn setup_investments() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
             ('c-eur', 'EUR', 'CURRENCY'),
             ('c-aapl', 'AAPL', 'NASDAQ'),
             ('c-xyz', 'XYZ', 'NASDAQ')",
            [],
        )
        .unwrap();
        // ROOT pins the report currency to EUR.
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
             ('assets', 'Assets', 'ASSET', 'root', 1, 'c-eur'),
             ('checking', 'Checking', 'BANK', 'assets', 0, 'c-eur'),
             ('broker', 'Broker', 'STOCK', 'assets', 0, 'c-aapl'),
             ('vault', 'Vault', 'STOCK', 'assets', 0, 'c-xyz')",
            [],
        )
        .unwrap();
        // Cash 500.
        add_split(&conn, "t-cash", "2024-01-10", "checking", 50_000);
        // Buy 10 AAPL for 1000 (value) and 5 XYZ for 700.
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-aapl', '2024-02-01'), ('t-xyz', '2024-02-15')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
             ('s-aapl', 't-aapl', 'broker', 10000000, 1000000000),
             ('s-xyz', 't-xyz', 'vault', 7000000, 500000000)",
            [],
        )
        .unwrap();
        // Only AAPL is priced: 10 shares @ 150 EUR = 1500 market.
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('c-aapl-2024-03-01', 'c-aapl', 'c-eur', 15000, 100, '2024-03-01')",
            [],
        )
        .unwrap();
        conn
    }

    fn detail_query() -> TxQuery<'static> {
        TxQuery {
            page: 1,
            page_size: 50,
            date_from: None,
            date_to: None,
            search: None,
            sort_by: None,
            sort_dir: None,
        }
    }

    #[test]
    fn detail_kpi_matches_tree_for_priced_investments() {
        let conn = setup_investments();

        // Cash 500 + AAPL market 1500 + unpriced XYZ 0.
        let result = fetch_account_detail_inner(&conn, "assets", detail_query()).unwrap();
        assert_eq!(result.account.balance, Units::from_f64(2000.0));
        assert_eq!(
            result.subtree.as_ref().unwrap().balance,
            Units::from_f64(2000.0)
        );

        let by_guid: HashMap<&str, f64> = result
            .account
            .child_accounts
            .iter()
            .map(|c| (c.guid.as_str(), c.balance.to_f64()))
            .collect();
        assert_eq!(by_guid["checking"], 500.0);
        assert_eq!(by_guid["broker"], 1500.0);
        assert_eq!(by_guid["vault"], 0.0);

        // Leaf pages agree with the tree as well.
        let broker = fetch_account_detail_inner(&conn, "broker", detail_query()).unwrap();
        assert_eq!(broker.account.balance, Units::from_f64(1500.0));
        let vault = fetch_account_detail_inner(&conn, "vault", detail_query()).unwrap();
        assert_eq!(vault.account.balance, Units::from_f64(0.0));
    }

    #[test]
    fn detail_kpi_excludes_unpriced_cost_from_total() {
        // Regression for the old `raw - cost + market` helper, which reported
        // cash + (market - cost) = 500 + 500 = 1000 here instead of 2000.
        let conn = setup_investments();
        let result = fetch_account_detail_inner(&conn, "assets", detail_query()).unwrap();
        assert_eq!(result.account.balance, Units::from_f64(2000.0));
        assert!(
            (result.account.balance.to_f64() - 1000.0).abs() > 0.01,
            "must not be the old market-minus-cost total"
        );
    }

    /// Bare imported accounts (`commodity_guid IS NULL`) must appear in the
    /// ledger, summary, and balance trend (matching `accounts.rs` LEFT JOIN).
    #[test]
    fn bare_account_without_commodity_appears_in_detail_summary_and_trend() {
        let conn = setup();
        let today = Local::now().format("%Y-%m-%d").to_string();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('bare', 'Bare Cash', 'BANK', 'root', 0, NULL)",
            [],
        )
        .unwrap();
        add_split(&conn, "t-bare", &today, "bare", 25_000);

        let detail = fetch_account_detail_inner(&conn, "bare", detail_query()).unwrap();
        assert_eq!(detail.account.balance, Units::from_f64(250.0));
        assert_eq!(detail.total, 1);
        assert_eq!(detail.summary.total_transactions, 1);
        assert_eq!(detail.summary.month_in, Units::from_f64(250.0));
        assert_eq!(detail.transactions.len(), 1);
        assert_eq!(detail.transactions[0].amount, Units::from_f64(250.0));
        assert_eq!(
            detail.transactions[0].running_balance,
            Units::from_f64(250.0)
        );

        let trend = fetch_account_balance_trend_inner(&conn, "bare").unwrap();
        assert_eq!(
            trend,
            vec![AccountBalancePoint {
                date: today,
                balance: 250.0
            }]
        );
    }

    #[test]
    fn fast_tx_page_matches_general_path_across_pages_dates_and_directions() {
        let conn = setup();
        // Add several more rows including same-day ties and timed timestamps.
        add_split(&conn, "t4", "2024-02-10 09:00:00", "checking", 12_000);
        add_split(&conn, "t5", "2024-02-10 15:30:00", "checking", -4_500);
        add_split(&conn, "t6", "2024-02-10 15:30:00", "checking", 2_000);
        add_split(&conn, "t7", "2024-03-01", "checking", -1_000);
        add_split(&conn, "t8", "2024-03-15", "checking", 8_000);

        for account in ["checking", "assets", "root"] {
            let sub_guids = accounts::get_subaccount_guids(&conn, account).unwrap();
            for (dir, date_from, date_to) in [
                (Some(SortDir::Desc), None, None),
                (Some(SortDir::Asc), None, None),
                (Some(SortDir::Desc), Some("2024-02-05"), Some("2024-03-01")),
                (Some(SortDir::Asc), Some("2024-02-05"), Some("2024-03-01")),
                (Some(SortDir::Desc), Some("2024-02-10"), None),
                (Some(SortDir::Asc), None, Some("2024-02-10")),
            ] {
                for page in 1..=4 {
                    let q = TxQuery {
                        page,
                        page_size: 2,
                        date_from,
                        date_to,
                        search: None,
                        sort_by: Some(TxSortKey::Date),
                        sort_dir: dir,
                    };
                    let mut ctx_fast = FxCtx::load(&conn).unwrap();
                    let mut ctx_gen = FxCtx::load(&conn).unwrap();
                    let fast = load_tx_page_fast(&conn, &sub_guids, &q, None).unwrap();
                    let gen = load_tx_page_general(&conn, &mut ctx_gen, &sub_guids, &q).unwrap();
                    let _ = &mut ctx_fast;
                    assert_eq!(fast.total, gen.total, "{account} {dir:?} p{page}");
                    assert_eq!(
                        fast.total_transactions, gen.total_transactions,
                        "{account} {dir:?} p{page}"
                    );
                    assert_eq!(fast.safe_page, gen.safe_page);
                    assert_eq!(fast.total_pages, gen.total_pages);
                    assert_eq!(
                        serde_json::to_value(&fast.transactions).unwrap(),
                        serde_json::to_value(&gen.transactions).unwrap(),
                        "mismatch for {account} {dir:?} {date_from:?}..{date_to:?} page {page}"
                    );
                }
            }

            // Overview + transactions split agrees with monolithic fetch_account_detail.
            let overview = fetch_account_overview_inner(&conn, account).unwrap();
            let txs = fetch_account_transactions_inner(&conn, account, detail_query()).unwrap();
            let detail = fetch_account_detail_inner(&conn, account, detail_query()).unwrap();
            assert_eq!(
                serde_json::to_value(&overview.account).unwrap(),
                serde_json::to_value(&detail.account).unwrap()
            );
            assert_eq!(
                serde_json::to_value(&overview.summary).unwrap(),
                serde_json::to_value(&detail.summary).unwrap()
            );
            assert_eq!(
                serde_json::to_value(&txs.transactions).unwrap(),
                serde_json::to_value(&detail.transactions).unwrap()
            );
        }
    }

    #[test]
    fn downsample_balance_trend_preserves_endpoints_extrema_and_order() {
        let short: Vec<AccountBalancePoint> = (0..100)
            .map(|i| AccountBalancePoint {
                date: format!("2024-01-{:02}", (i % 28) + 1),
                balance: i as f64,
            })
            .collect();
        assert_eq!(
            downsample_balance_trend(short.clone(), MAX_BALANCE_TREND_POINTS),
            short
        );

        let mut long: Vec<AccountBalancePoint> = (0..1200)
            .map(|i| AccountBalancePoint {
                date: format!("d-{i:04}"),
                balance: (i as f64 * 0.1).sin() * 100.0,
            })
            .collect();
        long[333].balance = 9999.0; // sharp spike
        long[777].balance = -8888.0; // sharp dip

        let sampled = downsample_balance_trend(long.clone(), MAX_BALANCE_TREND_POINTS);
        assert!(sampled.len() <= MAX_BALANCE_TREND_POINTS);
        assert_eq!(sampled.first(), long.first());
        assert_eq!(sampled.last(), long.last());
        assert!(sampled
            .iter()
            .any(|p| p.date == "d-0333" && p.balance == 9999.0));
        assert!(sampled
            .iter()
            .any(|p| p.date == "d-0777" && p.balance == -8888.0));
        for pair in sampled.windows(2) {
            assert!(pair[0].date < pair[1].date, "strictly chronological");
        }
    }
}
