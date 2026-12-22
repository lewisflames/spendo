//! Tax-year summary: income, withholding and gains for one calendar year.
//!
//! Accounts carry a tax role (`tax_roles`, inherited by descendants). Income
//! and withholding are the year's activity in role accounts, taken from the
//! cash-flow monthly buckets so totals match that report. The annual return
//! (`tax_settlement`) is paid or refunded the year after, so settlement
//! postings in year Y+1 count toward year Y. Realized gains come from the
//! portfolio lots (`realized_gains_inner`), so they match Realized gains.
//! Expenses deducted from the base are the transactions carrying the book's
//! deductible tag (book setting `tax_deductible_tag`).

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::db::{run_blocking, run_read_blocking, with_tx_err, AppError, AppState};
use crate::fx;
use crate::reports;
use crate::tree;
use crate::units::{Units, VALUE_UNITS};
use crate::{portfolio, settings, tags, utils};

/// Years between a tax year and the postings that settle its return.
pub const SETTLEMENT_LAG_YEARS: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TaxRole {
    /// Gross wages (INCOME).
    EmploymentIncome,
    /// Income tax withheld from wages (EXPENSE).
    EmploymentWithholding,
    /// Employee social security (EXPENSE).
    SocialContributions,
    /// Interest, dividends and other savings income, gross (INCOME).
    SavingsIncome,
    /// Tax withheld on savings income (EXPENSE).
    SavingsWithholding,
    /// Annual return payments (positive) and refunds (negative) (EXPENSE).
    TaxSettlement,
    /// Income that isn't taxed, e.g. gifts (INCOME).
    Exempt,
}

impl TaxRole {
    const ALL: [TaxRole; 7] = [
        TaxRole::EmploymentIncome,
        TaxRole::EmploymentWithholding,
        TaxRole::SocialContributions,
        TaxRole::SavingsIncome,
        TaxRole::SavingsWithholding,
        TaxRole::TaxSettlement,
        TaxRole::Exempt,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TaxRole::EmploymentIncome => "employment_income",
            TaxRole::EmploymentWithholding => "employment_withholding",
            TaxRole::SocialContributions => "social_contributions",
            TaxRole::SavingsIncome => "savings_income",
            TaxRole::SavingsWithholding => "savings_withholding",
            TaxRole::TaxSettlement => "tax_settlement",
            TaxRole::Exempt => "exempt",
        }
    }

    pub fn parse(value: &str) -> Option<TaxRole> {
        TaxRole::ALL.into_iter().find(|r| r.as_str() == value)
    }

    /// Account type the role applies to: income roles on INCOME accounts,
    /// the rest on EXPENSE accounts.
    fn account_type(self) -> &'static str {
        match self {
            TaxRole::EmploymentIncome | TaxRole::SavingsIncome | TaxRole::Exempt => "INCOME",
            _ => "EXPENSE",
        }
    }

    /// Whether the role marks tax paid: every EXPENSE role does.
    fn is_tax(self) -> bool {
        self.account_type() == "EXPENSE"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaxRoleAssignment {
    pub account_guid: String,
    pub role: TaxRole,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SaveTaxRolesInput {
    pub roles: Vec<TaxRoleAssignment>,
}

#[derive(Debug, Clone, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaxLine {
    pub account_guid: String,
    pub account_name: String,
    pub account_code: Option<String>,
    pub amount: Units,
}

#[derive(Debug, Default, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaxSection {
    /// Ordered by account code, then name.
    pub lines: Vec<TaxLine>,
    pub total: Units,
}

#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RealizedTotals {
    pub gains: Units,
    pub losses: Units,
    pub net: Units,
    /// Lots consumed by sales in the year.
    pub disposals: i64,
}

#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeductibleTotals {
    pub tag_guid: String,
    pub tag_name: String,
    /// Expense splits of the year's tagged transactions.
    pub total: Units,
    pub transactions: i64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaxSummary {
    pub year: i32,
    /// Years with tax-relevant activity, ascending.
    pub years: Vec<i32>,
    pub report_currency: String,
    /// The year hasn't ended yet, so totals are year to date.
    pub is_partial: bool,
    /// Year whose postings settle this year's return.
    pub settlement_year: i32,
    #[specta(type = crate::settings::CostBasisMethod)]
    pub cost_basis_method: String,
    pub employment_income: TaxSection,
    pub employment_withholding: TaxSection,
    pub social_contributions: TaxSection,
    pub savings_income: TaxSection,
    pub savings_withholding: TaxSection,
    pub settlement: TaxSection,
    pub exempt: TaxSection,
    pub realized: RealizedTotals,
    /// `None` while no deductible tag is set (or it was deleted).
    pub deductible: Option<DeductibleTotals>,
    /// Income accounts with activity this year and no tax role.
    pub untagged: Vec<TaxLine>,
    /// Employment + savings income + net realized gains when positive.
    pub gross_income: Units,
    /// Income tax: withholding on both bases plus the settlement.
    pub income_tax: Units,
    pub effective_rate: Option<f64>,
    pub missing_fx: Vec<String>,
}

/// Explicit role rows, account → role. Unknown role strings are skipped so a
/// newer book still opens in an older build.
fn load_roles(conn: &Connection) -> Result<HashMap<String, TaxRole>, AppError> {
    let mut stmt = conn.prepare("SELECT account_guid, role FROM tax_roles")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (guid, role) = row?;
        if let Some(role) = TaxRole::parse(&role) {
            out.insert(guid, role);
        }
    }
    Ok(out)
}

/// Role of `guid`: its own, else the nearest ancestor's.
fn effective_role(
    guid: &str,
    roles: &HashMap<String, TaxRole>,
    hierarchy: &tree::AccountHierarchy,
) -> Option<TaxRole> {
    if let Some(role) = roles.get(guid) {
        return Some(*role);
    }
    hierarchy
        .ancestors(guid)
        .find_map(|a| roles.get(a).copied())
}

/// EXPENSE accounts whose own or inherited role marks tax paid. Cash flow and
/// Spending count them as taxes instead of spending; empty in a book that
/// assigned no such role.
pub(crate) fn tax_accounts(
    conn: &Connection,
    hierarchy: &tree::AccountHierarchy,
) -> Result<HashSet<String>, AppError> {
    let roles = load_roles(conn)?;
    if !roles.values().any(|r| r.is_tax()) {
        return Ok(HashSet::new());
    }
    Ok(hierarchy
        .as_map()
        .iter()
        .filter(|(guid, m)| {
            m.account_type == "EXPENSE"
                && effective_role(guid, &roles, hierarchy).is_some_and(TaxRole::is_tax)
        })
        .map(|(guid, _)| guid.clone())
        .collect())
}

pub(crate) fn fetch_tax_roles_inner(conn: &Connection) -> Result<Vec<TaxRoleAssignment>, AppError> {
    let mut roles: Vec<TaxRoleAssignment> = load_roles(conn)?
        .into_iter()
        .map(|(account_guid, role)| TaxRoleAssignment { account_guid, role })
        .collect();
    roles.sort_by(|a, b| a.account_guid.cmp(&b.account_guid));
    Ok(roles)
}

/// Replace every role assignment. Each account must exist and have the type
/// its role applies to.
fn save_tax_roles_inner(
    conn: &Connection,
    input: &SaveTaxRolesInput,
) -> Result<Vec<TaxRoleAssignment>, AppError> {
    let mut seen = HashSet::new();
    for r in &input.roles {
        if !seen.insert(r.account_guid.as_str()) {
            return Err(AppError::Validation(
                "Each account can have one tax role".to_string(),
            ));
        }
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT name, account_type FROM accounts WHERE guid = ?1",
                params![r.account_guid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((name, account_type)) = row else {
            return Err(AppError::NotFound(
                "One of those accounts is gone. Reload and try again".to_string(),
            ));
        };
        if account_type != r.role.account_type() {
            let kind = if r.role.account_type() == "INCOME" {
                "income"
            } else {
                "expense"
            };
            return Err(AppError::Validation(format!(
                "{name} can't take that role: it's for {kind} accounts"
            )));
        }
    }
    with_tx_err(conn, || {
        conn.execute("DELETE FROM tax_roles", [])?;
        let mut insert =
            conn.prepare_cached("INSERT INTO tax_roles (account_guid, role) VALUES (?1, ?2)")?;
        for r in &input.roles {
            insert.execute(params![r.account_guid, r.role.as_str()])?;
        }
        Ok::<_, AppError>(())
    })?;
    fetch_tax_roles_inner(conn)
}

/// Converted activity per account for one calendar year.
struct YearActivity {
    by_account: HashMap<String, Units>,
    missing_fx: Vec<String>,
}

/// Convert raw monthly buckets into [`YearActivity`].
fn convert_year_activity(
    buckets: &[reports::MonthlyBucket],
    report_currency: &str,
    fx_history: &fx::FxHistory,
) -> Result<YearActivity, AppError> {
    let (converted, missing) =
        reports::convert_buckets_with_fx(buckets, report_currency, fx_history)?;
    let mut by_account: HashMap<String, Units> = HashMap::new();
    for b in converted {
        *by_account.entry(b.guid).or_default() += b.amount;
    }
    Ok(YearActivity {
        by_account,
        missing_fx: missing,
    })
}

fn line(guid: &str, amount: Units, hierarchy: &tree::AccountHierarchy) -> TaxLine {
    let m = hierarchy.get(guid);
    TaxLine {
        account_guid: guid.to_string(),
        account_name: m
            .map(|m| m.name.clone())
            .unwrap_or_else(|| guid.to_string()),
        account_code: m.and_then(|m| m.code.clone()),
        amount,
    }
}

fn sort_lines(lines: &mut [TaxLine]) {
    lines.sort_by(|a, b| {
        (
            a.account_code.is_none(),
            &a.account_code,
            &a.account_name,
            &a.account_guid,
        )
            .cmp(&(
                b.account_code.is_none(),
                &b.account_code,
                &b.account_name,
                &b.account_guid,
            ))
    });
}

fn section(mut lines: Vec<TaxLine>) -> TaxSection {
    sort_lines(&mut lines);
    let total = lines.iter().map(|l| l.amount).sum();
    TaxSection { lines, total }
}

/// Expense total and transaction count of the year's transactions carrying
/// `tag_guid`, converted at month-end like the buckets.
fn deductible_totals(
    conn: &Connection,
    tag_guid: &str,
    year: i32,
    report: &str,
    history: &mut fx::FxHistory,
    missing: &mut HashSet<String>,
) -> Result<(Units, i64), AppError> {
    let from = format!("{year:04}-01-01");
    let to = format!("{year:04}-12-31");
    let visible_now = utils::VISIBLE_NOW_EXPR;
    let window =
        format!("t.post_date >= ?2 AND t.post_date < min(date(?3, '+1 day'), {visible_now})");
    let tagged =
        "EXISTS(SELECT 1 FROM transaction_tags tt WHERE tt.tx_guid = t.guid AND tt.tag_guid = ?1)";

    let mut stmt = conn.prepare_cached(&format!(
        "SELECT c.mnemonic, substr(t.post_date, 1, 7) AS month, SUM({amount})
         FROM splits s
         JOIN transactions t ON t.guid = s.tx_guid
         JOIN accounts a ON a.guid = s.account_guid
         LEFT JOIN commodities c ON c.guid = a.commodity_guid
         WHERE a.account_type = 'EXPENSE' AND {window} AND {tagged}
         GROUP BY c.mnemonic, month",
        amount = utils::signed_amount_expr(VALUE_UNITS, "a.account_type"),
    ))?;
    let rows = stmt
        .query_map(params![tag_guid, from, to], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Units>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    if !report.is_empty() {
        let extra: Vec<&str> = rows
            .iter()
            .filter(|(_, _, raw)| !raw.is_zero())
            .filter_map(|(c, _, _)| c.as_deref())
            .filter(|m| *m != report)
            .collect();
        if !extra.is_empty() {
            history.ensure_currencies(conn, &extra)?;
        }
    }

    let mut month_ends: HashMap<String, String> = HashMap::new();
    let mut total = Units::ZERO;
    for (commodity, month, raw) in rows {
        total += match commodity.as_deref() {
            Some(m) if !report.is_empty() && m != report => {
                let end = match month_ends.get(&month) {
                    Some(e) => e.as_str(),
                    None => {
                        let e = utils::month_end(&month)?;
                        month_ends.entry(month).or_insert(e).as_str()
                    }
                };
                history.convert_units_on_date_tracked(raw, m, report, end, Some(missing))
            }
            _ => raw,
        };
    }
    let mut count_stmt = conn.prepare_cached(&format!(
        "SELECT COUNT(*) FROM transactions t WHERE {window} AND {tagged}"
    ))?;
    let count: i64 = count_stmt.query_row(params![tag_guid, from, to], |row| row.get(0))?;
    Ok((total, count))
}

/// Years with a posting in a role account (settlements shifted back to the
/// year they settle) or a realized sale.
fn activity_years(
    conn: &Connection,
    roles: &HashMap<String, TaxRole>,
    hierarchy: &tree::AccountHierarchy,
    realized_years: &[i32],
) -> Result<Vec<i32>, AppError> {
    let mut years: BTreeSet<i32> = realized_years.iter().copied().collect();
    if roles.is_empty() {
        return Ok(years.into_iter().collect());
    }

    // Pre-compute the role-bearing accounts (explicit + inherited) in memory so
    // SQL seeks only those few accounts instead of scanning every split.
    let mut role_by_account: HashMap<&str, TaxRole> = HashMap::new();
    for guid in hierarchy.as_map().keys().chain(roles.keys()) {
        if role_by_account.contains_key(guid.as_str()) {
            continue;
        }
        if let Some(role) = effective_role(guid, roles, hierarchy) {
            role_by_account.insert(guid.as_str(), role);
        }
    }
    if role_by_account.is_empty() {
        return Ok(years.into_iter().collect());
    }

    let guids: Vec<&str> = role_by_account.keys().copied().collect();
    for chunk in guids.chunks(crate::sql::MAX_IN_PARAMS) {
        let placeholders = (1..=chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT DISTINCT s.account_guid, CAST(substr(t.post_date, 1, 4) AS INTEGER)
             FROM splits s JOIN transactions t ON t.guid = s.tx_guid
             WHERE {} AND s.account_guid IN ({placeholders})",
            utils::VISIBLE_TX_FILTER
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<i32>>(1)?))
        })?;
        for row in rows {
            let (guid, year) = row?;
            let Some(year) = year else { continue };
            match role_by_account.get(guid.as_str()) {
                Some(TaxRole::TaxSettlement) => {
                    years.insert(year - SETTLEMENT_LAG_YEARS);
                }
                Some(_) => {
                    years.insert(year);
                }
                None => {}
            }
        }
    }
    Ok(years.into_iter().collect())
}

pub(crate) fn fetch_tax_summary_inner(
    conn: &Connection,
    year: i32,
) -> Result<TaxSummary, AppError> {
    if !(1900..=2200).contains(&year) {
        return Err(AppError::Validation(format!(
            "That year doesn't look right: {year}"
        )));
    }
    let hierarchy = tree::AccountHierarchy::load(conn)?;
    let roles = load_roles(conn)?;
    let settlement_year = year + SETTLEMENT_LAG_YEARS;
    let report_currency = fx::report_currency_or_empty(conn)?;
    let cur_from = format!("{year:04}-01-01");
    let cur_to = format!("{year:04}-12-31");
    let set_from = format!("{settlement_year:04}-01-01");
    let set_to = format!("{settlement_year:04}-12-31");
    let current_buckets =
        reports::fetch_monthly_buckets(conn, &cur_from, &cur_to, reports::PNL_ACCOUNT_TYPES)?;
    let settling_buckets =
        reports::fetch_monthly_buckets(conn, &set_from, &set_to, reports::PNL_ACCOUNT_TYPES)?;
    let foreign = reports::foreign_bucket_currencies(
        current_buckets.iter().chain(settling_buckets.iter()),
        &report_currency,
    );
    let mut fx_history = fx::FxHistory::load_for_currencies(conn, &foreign)?;

    let current = convert_year_activity(&current_buckets, &report_currency, &fx_history)?;
    let settling = convert_year_activity(&settling_buckets, &report_currency, &fx_history)?;
    let mut missing: HashSet<String> = current
        .missing_fx
        .into_iter()
        .chain(settling.missing_fx)
        .collect();

    let mut by_role: HashMap<TaxRole, Vec<TaxLine>> = HashMap::new();
    let mut untagged = Vec::new();
    for (guid, amount) in &current.by_account {
        if amount.is_zero() {
            continue;
        }
        match effective_role(guid, &roles, &hierarchy) {
            // A settlement posted this year belongs to the previous year.
            Some(TaxRole::TaxSettlement) => {}
            Some(role) => by_role
                .entry(role)
                .or_default()
                .push(line(guid, *amount, &hierarchy)),
            None => {
                if hierarchy
                    .get(guid)
                    .is_some_and(|m| m.account_type == "INCOME")
                {
                    untagged.push(line(guid, *amount, &hierarchy));
                }
            }
        }
    }
    let settlement_lines: Vec<TaxLine> = settling
        .by_account
        .iter()
        .filter(|(guid, amount)| {
            !amount.is_zero()
                && effective_role(guid, &roles, &hierarchy) == Some(TaxRole::TaxSettlement)
        })
        .map(|(guid, amount)| line(guid, *amount, &hierarchy))
        .collect();
    sort_lines(&mut untagged);
    let mut take = |role: TaxRole| section(by_role.remove(&role).unwrap_or_default());

    let gains = portfolio::realized_gains_with_fx(conn, year, Some(&mut fx_history))?;
    // Lot gains are market estimates: round each total to the nearest unit
    // and derive the net from the rounded parts, so it adds up exactly.
    let realized_gains = Units::from_f64(gains.total_gains);
    let realized_losses = Units::from_f64(gains.total_losses);
    let realized = RealizedTotals {
        gains: realized_gains,
        losses: realized_losses,
        net: realized_gains + realized_losses,
        disposals: gains.rows.len() as i64,
    };

    let book = settings::get_book_settings_inner(conn)?;
    let deductible = match book.tax_deductible_tag.as_str() {
        "" => None,
        guid => match tags::tag_name(conn, guid)? {
            Some(tag_name) => {
                let (total, transactions) = deductible_totals(
                    conn,
                    guid,
                    year,
                    &report_currency,
                    &mut fx_history,
                    &mut missing,
                )?;
                Some(DeductibleTotals {
                    tag_guid: guid.to_string(),
                    tag_name,
                    total,
                    transactions,
                })
            }
            None => None,
        },
    };

    let employment_income = take(TaxRole::EmploymentIncome);
    let employment_withholding = take(TaxRole::EmploymentWithholding);
    let social_contributions = take(TaxRole::SocialContributions);
    let savings_income = take(TaxRole::SavingsIncome);
    let savings_withholding = take(TaxRole::SavingsWithholding);
    let exempt = take(TaxRole::Exempt);
    let settlement = section(settlement_lines);

    let gross_income =
        employment_income.total + savings_income.total + realized.net.max(Units::ZERO);
    let income_tax = employment_withholding.total + savings_withholding.total + settlement.total;
    let effective_rate =
        (gross_income > Units::ZERO).then(|| income_tax.raw() as f64 / gross_income.raw() as f64);
    let this_year: i32 = chrono::Datelike::year(&chrono::Local::now().date_naive());

    let mut missing_fx: Vec<String> = missing.into_iter().collect();
    missing_fx.sort();
    Ok(TaxSummary {
        year,
        years: activity_years(conn, &roles, &hierarchy, &gains.years)?,
        report_currency,
        is_partial: year >= this_year,
        settlement_year,
        cost_basis_method: book.cost_basis_method,
        employment_income,
        employment_withholding,
        social_contributions,
        savings_income,
        savings_withholding,
        settlement,
        exempt,
        realized,
        deductible,
        untagged,
        gross_income,
        income_tax,
        effective_rate,
        missing_fx,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_tax_summary(
    state: State<'_, AppState>,
    year: i32,
) -> Result<TaxSummary, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_tax_summary_inner(conn, year)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_tax_roles(
    state: State<'_, AppState>,
) -> Result<Vec<TaxRoleAssignment>, AppError> {
    run_read_blocking(state.db.clone(), fetch_tax_roles_inner).await
}

#[tauri::command]
#[specta::specta]
pub async fn save_tax_roles(
    state: State<'_, AppState>,
    input: SaveTaxRolesInput,
) -> Result<Vec<TaxRoleAssignment>, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        save_tax_roles_inner(conn, &input)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    /// The shape of a Spanish payroll book: gross salary with IRPF and
    /// social security split out, interest with its withholding, a gift, and
    /// the annual return settled the following June.
    /// (guid, post date, splits as (account, value in cents)).
    type SeedTx<'a> = (&'a str, &'a str, &'a [(&'a str, i64)]);

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, code, placeholder, commodity_guid) VALUES
               ('root', 'Root', 'ROOT', NULL, NULL, 0, 'c-eur'),
               ('bank', 'bank', 'BANK', 'root', '1150', 0, 'c-eur'),
               ('income', 'income', 'INCOME', 'root', '4000', 1, 'c-eur'),
               ('payroll', 'payroll', 'INCOME', 'income', '4400', 0, 'c-eur'),
               ('interests', 'interests', 'INCOME', 'income', '4300', 1, 'c-eur'),
               ('revolut', 'revolut', 'INCOME', 'interests', '4330', 0, 'c-eur'),
               ('gifts', 'gifts', 'INCOME', 'income', '4200', 0, 'c-eur'),
               ('other', 'other', 'INCOME', 'income', '4900', 0, 'c-eur'),
               ('taxes', 'taxes', 'EXPENSE', 'root', '5600', 1, 'c-eur'),
               ('irpf', 'payroll-irpf', 'EXPENSE', 'taxes', '5640', 0, 'c-eur'),
               ('ss', 'payroll-ss', 'EXPENSE', 'taxes', '5650', 0, 'c-eur'),
               ('rev-irpf', 'revolut-irpf', 'EXPENSE', 'taxes', '5660', 0, 'c-eur'),
               ('settle', 'irpf-settlement', 'EXPENSE', 'taxes', '5670', 0, 'c-eur'),
               ('food', 'food', 'EXPENSE', 'root', '5300', 0, 'c-eur');",
        )
        .unwrap();
        let txs: &[SeedTx] = &[
            // Payroll: gross 2,260.62 = net 1,703.33 + IRPF 384.53 + SS 172.76.
            (
                "pay1",
                "2025-01-27",
                &[
                    ("bank", 170_333),
                    ("payroll", -226_062),
                    ("irpf", 38_453),
                    ("ss", 17_276),
                ],
            ),
            (
                "pay2",
                "2025-02-26",
                &[
                    ("bank", 170_333),
                    ("payroll", -226_062),
                    ("irpf", 38_453),
                    ("ss", 17_276),
                ],
            ),
            (
                "int1",
                "2025-03-22",
                &[("bank", 562), ("revolut", -694), ("rev-irpf", 132)],
            ),
            ("gift", "2025-05-01", &[("bank", 5_000), ("gifts", -5_000)]),
            ("misc", "2025-06-01", &[("bank", 1_000), ("other", -1_000)]),
            // 2024's return paid in 2025: must not count toward 2025.
            (
                "ret24",
                "2025-06-30",
                &[("bank", -63_577), ("settle", 63_577)],
            ),
            // 2025's return paid in 2026.
            (
                "ret25",
                "2026-06-30",
                &[("bank", -7_743), ("settle", 7_743)],
            ),
            ("lunch", "2025-07-01", &[("bank", -2_000), ("food", 2_000)]),
            ("lunch2", "2025-08-01", &[("bank", -500), ("food", 500)]),
        ];
        for (guid, date, splits) in txs {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
                params![guid, date],
            )
            .unwrap();
            for (i, (account, value)) in splits.iter().enumerate() {
                conn.execute(
                    "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                     VALUES (?1, ?2, ?3, ?4 * 100, ?4 * 1000000)",
                    params![format!("{guid}-{i}"), guid, account, value],
                )
                .unwrap();
            }
        }
        let roles = [
            ("payroll", TaxRole::EmploymentIncome),
            ("irpf", TaxRole::EmploymentWithholding),
            ("ss", TaxRole::SocialContributions),
            // Set on the parent: `revolut` inherits it.
            ("interests", TaxRole::SavingsIncome),
            ("rev-irpf", TaxRole::SavingsWithholding),
            ("settle", TaxRole::TaxSettlement),
            ("gifts", TaxRole::Exempt),
        ];
        save_tax_roles_inner(
            &conn,
            &SaveTaxRolesInput {
                roles: roles
                    .iter()
                    .map(|(guid, role)| TaxRoleAssignment {
                        account_guid: guid.to_string(),
                        role: *role,
                    })
                    .collect(),
            },
        )
        .unwrap();
        conn
    }

    /// Exact units for a decimal literal.
    fn u(text: &str) -> Units {
        Units::parse_decimal(text).unwrap()
    }

    #[test]
    fn summarizes_one_year_with_next_years_settlement() {
        let conn = setup();
        let s = fetch_tax_summary_inner(&conn, 2025).unwrap();

        assert_eq!(s.employment_income.total, u("4521.24"));
        assert_eq!(s.employment_withholding.total, u("769.06"));
        assert_eq!(s.social_contributions.total, u("345.52"));
        assert_eq!(s.savings_income.total, u("6.94"));
        assert_eq!(s.savings_income.lines[0].account_name, "revolut");
        assert_eq!(s.savings_withholding.total, u("1.32"));
        assert_eq!(s.exempt.total, u("50"));
        // The 2026-06-30 payment settles 2025; the 2025-06-30 one doesn't.
        assert_eq!(s.settlement_year, 2026);
        assert_eq!(s.settlement.total, u("77.43"));
        assert_eq!(s.income_tax, u("769.06") + u("1.32") + u("77.43"));
        assert_eq!(s.gross_income, u("4521.24") + u("6.94"));
        assert_eq!(
            s.effective_rate,
            Some(s.income_tax.raw() as f64 / s.gross_income.raw() as f64)
        );
        // Untagged income is flagged; expenses never are.
        assert_eq!(s.untagged.len(), 1);
        assert_eq!(s.untagged[0].account_name, "other");
        assert_eq!(s.years, vec![2024, 2025]);
        assert!(s.deductible.is_none());
    }

    #[test]
    fn refund_reduces_the_settlement() {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO transactions (guid, post_date) VALUES ('ret23', '2024-04-16');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
               ('ret23-0', 'ret23', 'bank', 4015200, 40152000000),
               ('ret23-1', 'ret23', 'settle', -4015200, -40152000000);",
        )
        .unwrap();
        let s = fetch_tax_summary_inner(&conn, 2023).unwrap();
        assert_eq!(s.settlement.total, u("-401.52"));
        assert_eq!(s.income_tax, u("-401.52"));
        assert_eq!(s.effective_rate, None, "no income recorded for 2023");
    }

    #[test]
    fn deductible_tag_sums_expense_splits_of_tagged_transactions() {
        let conn = setup();
        tags::set_transaction_tags(&conn, "lunch", &["deductible".into()]).unwrap();
        let tag = tags::ensure_tag(&conn, "deductible").unwrap();
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('tax_deductible_tag', ?1)",
            [&tag],
        )
        .unwrap();
        let s = fetch_tax_summary_inner(&conn, 2025).unwrap();
        let d = s.deductible.unwrap();
        assert_eq!(d.tag_name, "deductible");
        assert_eq!(d.total, u("20"));
        assert_eq!(d.transactions, 1);

        // A deleted tag reads as unset instead of failing the page.
        conn.execute("DELETE FROM tags", []).unwrap();
        assert!(fetch_tax_summary_inner(&conn, 2025)
            .unwrap()
            .deductible
            .is_none());
    }

    #[test]
    fn save_rejects_roles_on_the_wrong_account_type() {
        let conn = setup();
        let err = save_tax_roles_inner(
            &conn,
            &SaveTaxRolesInput {
                roles: vec![TaxRoleAssignment {
                    account_guid: "food".into(),
                    role: TaxRole::EmploymentIncome,
                }],
            },
        )
        .unwrap_err();
        assert!(matches!(err, AppError::Validation(_)));
        // The failed save left the previous roles alone.
        assert_eq!(fetch_tax_roles_inner(&conn).unwrap().len(), 7);
    }

    #[test]
    fn investment_accounts_never_warn_about_fx() {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-etf', 'IWDA.AS', 'ETF');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
               ('etf', 'ibkr-iwda', 'STOCK', 'root', 0, 'c-etf');
             INSERT INTO transactions (guid, post_date) VALUES ('buy', '2025-04-01');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
               ('buy-0', 'buy', 'bank', -1000000, -10000000000),
               ('buy-1', 'buy', 'etf', 1000000, 100000000);",
        )
        .unwrap();
        let s = fetch_tax_summary_inner(&conn, 2025).unwrap();
        assert!(s.missing_fx.is_empty(), "got {:?}", s.missing_fx);
    }

    #[test]
    fn future_rows_stay_out() {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO transactions (guid, post_date) VALUES ('fut', '2099-01-01');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
               ('fut-0', 'fut', 'bank', 10000000, 100000000000),
               ('fut-1', 'fut', 'payroll', -10000000, -100000000000);",
        )
        .unwrap();
        let s = fetch_tax_summary_inner(&conn, 2099).unwrap();
        assert_eq!(s.employment_income.total, Units::ZERO);
        assert!(!s.years.contains(&2099));
    }
}
