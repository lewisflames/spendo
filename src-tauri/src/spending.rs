//! Spending report: expense activity grouped into the categories one level
//! below a chosen expense account, month by month, against a previous window.
//! Shares the P&L monthly-bucket engine (and month-end FX), so its totals
//! always match the P&L statement for the same period. Accounts with a tax
//! role (`tax::tax_accounts`) are taxes, not spending: they are left out and
//! reported as one figure beside the total.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tauri::State;

use crate::db::{run_read_blocking, AppError, AppState};
use crate::fx;
use crate::reports::{self, ConvertedBucket};
use crate::tax;
use crate::tree;
use crate::units::Units;
use crate::utils;

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SpendingInput {
    pub date_from: String,
    pub date_to: String,
    #[serde(default)]
    pub prev_date_from: Option<String>,
    #[serde(default)]
    pub prev_date_to: Option<String>,
    /// Expense account whose children become the categories; `None` starts
    /// at the top of the expense tree.
    #[serde(default)]
    pub parent_guid: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SpendingCategory {
    pub account_guid: String,
    pub account_name: String,
    /// Whether the category has expense sub-accounts to drill into.
    pub has_children: bool,
    /// The parent's own splits, shown beside its children.
    pub own_splits: bool,
    /// One amount per entry of `SpendingReport::months`.
    pub monthly: Vec<Units>,
    pub total: Units,
    pub previous_total: Units,
    pub change_pct: Option<f64>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SpendingCrumb {
    pub account_guid: String,
    pub account_name: String,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SpendingReport {
    pub date_from: String,
    pub date_to: String,
    pub prev_date_from: String,
    pub prev_date_to: String,
    pub report_currency: String,
    /// Expense accounts from the top level down to the current parent, empty
    /// at the top level.
    pub path: Vec<SpendingCrumb>,
    /// `YYYY-MM`, every month of the window (zero-filled).
    pub months: Vec<String>,
    /// Largest total first.
    pub categories: Vec<SpendingCategory>,
    pub total: Units,
    pub total_prev: Units,
    pub change_pct: Option<f64>,
    /// Taxes paid from the accounts shown, left out of every figure above:
    /// with them, `total` is the P&L's total expenses. Zero when the parent is
    /// a tax account itself, since the report then lists its taxes.
    pub excluded_taxes: Units,
    pub missing_fx: Vec<String>,
}

/// The category level: the account whose children are listed (`None` lists
/// the expense roots themselves) and the category GUIDs at that level.
struct Level {
    parent: Option<String>,
    categories: HashSet<String>,
}

fn is_expense(guid: &str, hierarchy: &tree::AccountHierarchy) -> bool {
    hierarchy
        .get(guid)
        .is_some_and(|m| m.account_type == "EXPENSE")
}

/// Expense accounts passing `keep`, as a tree.
fn expense_index(
    hierarchy: &tree::AccountHierarchy,
    keep: impl Fn(&str) -> bool,
) -> tree::TreeIndex {
    tree::build_index(
        hierarchy
            .as_map()
            .iter()
            .filter(|(guid, m)| m.account_type == "EXPENSE" && keep(guid))
            .map(|(guid, m)| (guid.clone(), m.parent_guid.clone(), m.name.clone())),
    )
}

/// Expense accounts spending can sit in: all but the tax accounts and the
/// groups (placeholders, never posted to) with nothing but taxes below them,
/// which would otherwise count as a second top-level category.
fn spending_accounts<'a>(
    hierarchy: &'a tree::AccountHierarchy,
    tax_accounts: &HashSet<String>,
) -> HashSet<&'a str> {
    let mut above_taxes: HashSet<&str> = HashSet::new();
    let mut above_spending: HashSet<&str> = HashSet::new();
    for (guid, m) in hierarchy.as_map() {
        if tax_accounts.contains(guid) {
            above_taxes.extend(hierarchy.ancestors(guid));
        } else if m.account_type == "EXPENSE" && !m.placeholder {
            above_spending.extend(hierarchy.ancestors(guid));
        }
    }
    hierarchy
        .as_map()
        .iter()
        .filter(|(guid, m)| {
            let only_taxes = m.placeholder
                && above_taxes.contains(guid.as_str())
                && !above_spending.contains(guid.as_str());
            m.account_type == "EXPENSE" && !tax_accounts.contains(*guid) && !only_taxes
        })
        .map(|(guid, _)| guid.as_str())
        .collect()
}

fn has_expense_children(guid: &str, index: &tree::TreeIndex) -> bool {
    index.children.get(guid).is_some_and(|c| !c.is_empty())
}

/// Expense accounts without an expense parent. A single root (the
/// `Expenses` placeholder) is the implicit top, so the top level lists its
/// children instead of one lonely bar.
fn top_level(index: &tree::TreeIndex) -> Level {
    if let [root] = index.roots.as_slice() {
        if has_expense_children(root, index) {
            return level_below(root, index);
        }
    }
    Level {
        parent: None,
        categories: index.roots.iter().cloned().collect(),
    }
}

fn level_below(parent: &str, index: &tree::TreeIndex) -> Level {
    Level {
        parent: Some(parent.to_string()),
        categories: index
            .children
            .get(parent)
            .map(|c| c.iter().cloned().collect())
            .unwrap_or_default(),
    }
}

/// The category a bucket's account rolls into: itself or its nearest
/// ancestor at this level, or the parent's own row. `None` = outside the level.
fn category_of(guid: &str, level: &Level, hierarchy: &tree::AccountHierarchy) -> Option<String> {
    if level.parent.as_deref() == Some(guid) || level.categories.contains(guid) {
        return Some(guid.to_string());
    }
    hierarchy
        .ancestors(guid)
        .find(|a| level.categories.contains(*a))
        .map(str::to_string)
}

/// Per-category, per-month expense totals for one window.
fn group_buckets(
    buckets: &[ConvertedBucket],
    level: &Level,
    hierarchy: &tree::AccountHierarchy,
) -> HashMap<String, HashMap<String, Units>> {
    let mut out: HashMap<String, HashMap<String, Units>> = HashMap::new();
    let mut resolved: HashMap<&str, Option<String>> = HashMap::new();
    for b in buckets {
        if b.account_type != "EXPENSE" {
            continue;
        }
        let category = resolved
            .entry(b.guid.as_str())
            .or_insert_with(|| category_of(&b.guid, level, hierarchy));
        if let Some(category) = category {
            *out.entry(category.clone())
                .or_default()
                .entry(b.month.clone())
                .or_default() += b.amount;
        }
    }
    out
}

/// Collect `root` and all its expense descendants from `index` (cycle-safe) so
/// drill-down queries filter `splits` to that subtree in SQL.
fn subtree_expense_guids(root: &str, index: &tree::TreeIndex) -> Vec<String> {
    let mut visited = HashSet::new();
    let mut stack = vec![root.to_string()];
    let mut out = Vec::new();
    while let Some(guid) = stack.pop() {
        if !visited.insert(guid.clone()) {
            continue;
        }
        if let Some(children) = index.children.get(&guid) {
            for child in children {
                stack.push(child.clone());
            }
        }
        out.push(guid);
    }
    out
}

fn window_months(date_from: &str, date_to: &str) -> Result<Vec<String>, AppError> {
    let start = utils::month_number(date_from)?;
    let end = utils::month_number(date_to)?;
    Ok((start..=end).map(utils::format_month).collect())
}

pub(crate) fn fetch_spending_report_inner(
    conn: &Connection,
    input: &SpendingInput,
) -> Result<SpendingReport, AppError> {
    let date_from = utils::validate_iso_date(&input.date_from)?;
    let date_to = utils::validate_iso_date(&input.date_to)?;
    let prev_date_from = utils::validate_optional_iso_date(input.prev_date_from.as_deref())?;
    let prev_date_to = utils::validate_optional_iso_date(input.prev_date_to.as_deref())?;
    if date_from > date_to {
        return Err(AppError::Validation(
            "Start date is after end date. Flip them around".to_string(),
        ));
    }
    let (prev_from, prev_to) = reports::resolve_pnl_prev_window(
        &date_from,
        &date_to,
        prev_date_from.as_deref(),
        prev_date_to.as_deref(),
    )?;

    let hierarchy = tree::AccountHierarchy::load(conn)?;
    let tax_accounts = tax::tax_accounts(conn, &hierarchy)?;
    // A link straight to a tax account still answers, with its taxes.
    let in_taxes = input
        .parent_guid
        .as_ref()
        .is_some_and(|guid| tax_accounts.contains(guid));
    let spending_accounts = spending_accounts(&hierarchy, &tax_accounts);
    let spending_index = expense_index(&hierarchy, |guid| spending_accounts.contains(guid));
    let top = top_level(&spending_index);
    let index = if in_taxes {
        expense_index(&hierarchy, |guid| tax_accounts.contains(guid))
    } else {
        spending_index
    };
    let top_parent = top.parent.clone();
    let level = match input.parent_guid.as_deref() {
        None => top,
        Some(guid) => {
            if !is_expense(guid, &hierarchy) {
                return Err(AppError::NotFound(
                    "That expense category no longer exists".to_string(),
                ));
            }
            level_below(guid, &index)
        }
    };

    // Crumbs run from the top level down to the parent; the implicit single
    // root is the top itself, so it never shows.
    let mut path = Vec::new();
    if let (Some(parent), Some(_)) = (level.parent.as_deref(), input.parent_guid.as_deref()) {
        let mut chain: Vec<&str> = hierarchy
            .ancestors(parent)
            .take_while(|a| is_expense(a, &hierarchy) && Some(*a) != top_parent.as_deref())
            .collect();
        chain.reverse();
        chain.push(parent);
        path = chain
            .into_iter()
            .filter_map(|guid| {
                hierarchy.get(guid).map(|m| SpendingCrumb {
                    account_guid: guid.to_string(),
                    account_name: m.name.clone(),
                })
            })
            .collect();
    }

    // Taxes below the parent are read too, for `excluded_taxes`.
    let scoped_accounts = input
        .parent_guid
        .as_deref()
        .map(|guid| subtree_expense_guids(guid, &expense_index(&hierarchy, |_| true)));
    let report_currency = fx::report_currency_or_empty(conn)?;
    let current_raw = reports::fetch_monthly_buckets_for_accounts(
        conn,
        &date_from,
        &date_to,
        &["EXPENSE"],
        scoped_accounts.as_deref(),
    )?;
    let prev_raw = reports::fetch_monthly_buckets_for_accounts(
        conn,
        &prev_from,
        &prev_to,
        &["EXPENSE"],
        scoped_accounts.as_deref(),
    )?;
    let foreign = reports::foreign_bucket_currencies(
        current_raw.iter().chain(prev_raw.iter()),
        &report_currency,
    );
    let fx_history = fx::FxHistory::load_for_currencies(conn, &foreign)?;
    let (current, missing_cur) =
        reports::convert_buckets_with_fx(&current_raw, &report_currency, &fx_history)?;
    let (prev, missing_prev) =
        reports::convert_buckets_with_fx(&prev_raw, &report_currency, &fx_history)?;

    let shown = |b: &ConvertedBucket| tax_accounts.contains(&b.guid) == in_taxes;
    let (current, excluded): (Vec<_>, Vec<_>) = current.into_iter().partition(shown);
    let prev: Vec<_> = prev.into_iter().filter(shown).collect();
    let excluded_taxes: Units = excluded.iter().map(|b| b.amount).sum();

    let months = window_months(&date_from, &date_to)?;
    let current = group_buckets(&current, &level, &hierarchy);
    let prev = group_buckets(&prev, &level, &hierarchy);

    let guids: HashSet<&String> = current.keys().chain(prev.keys()).collect();
    let mut categories: Vec<SpendingCategory> = guids
        .into_iter()
        .filter_map(|guid| {
            let m = hierarchy.get(guid)?;
            let per_month = current.get(guid);
            let monthly: Vec<Units> = months
                .iter()
                .map(|month| {
                    per_month
                        .and_then(|p| p.get(month))
                        .copied()
                        .unwrap_or_default()
                })
                .collect();
            let total: Units = monthly.iter().sum();
            let previous_total: Units =
                prev.get(guid).map(|p| p.values().sum()).unwrap_or_default();
            if total.is_zero() && previous_total.is_zero() {
                return None;
            }
            let own_splits = level.parent.as_deref() == Some(guid.as_str());
            Some(SpendingCategory {
                account_guid: guid.clone(),
                account_name: m.name.clone(),
                has_children: !own_splits && has_expense_children(guid.as_str(), &index),
                own_splits,
                monthly,
                total,
                previous_total,
                change_pct: reports::pnl_change_pct(total, previous_total),
            })
        })
        .collect();
    categories.sort_by(|a, b| {
        b.total
            .cmp(&a.total)
            .then(b.previous_total.cmp(&a.previous_total))
            .then_with(|| a.account_name.cmp(&b.account_name))
    });

    let total: Units = categories.iter().map(|c| c.total).sum();
    let total_prev: Units = categories.iter().map(|c| c.previous_total).sum();
    let mut missing_fx: Vec<String> = missing_cur
        .into_iter()
        .chain(missing_prev)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    missing_fx.sort();

    Ok(SpendingReport {
        date_from,
        date_to,
        prev_date_from: prev_from,
        prev_date_to: prev_to,
        report_currency,
        path,
        months,
        categories,
        total,
        total_prev,
        change_pct: reports::pnl_change_pct(total, total_prev),
        excluded_taxes,
        missing_fx,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_spending_report(
    state: State<'_, AppState>,
    input: SpendingInput,
) -> Result<SpendingReport, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_spending_report_inner(conn, &input)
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

    fn input(from: &str, to: &str, parent: Option<&str>) -> SpendingInput {
        SpendingInput {
            date_from: from.to_string(),
            date_to: to.to_string(),
            prev_date_from: None,
            prev_date_to: None,
            parent_guid: parent.map(str::to_string),
        }
    }

    /// Expenses (placeholder) → Food (with own splits) → Groceries, Dining;
    /// Expenses → Rent. Everything paid from checking in EUR.
    fn setup() -> Connection {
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
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur'),
                    ('salary', 'Salary', 'INCOME', 'root', 0, 'c-eur'),
                    ('expenses', 'Expenses', 'EXPENSE', 'root', 1, 'c-eur'),
                    ('food', 'Food', 'EXPENSE', 'expenses', 0, 'c-eur'),
                    ('groceries', 'Groceries', 'EXPENSE', 'food', 0, 'c-eur'),
                    ('dining', 'Dining', 'EXPENSE', 'food', 0, 'c-eur'),
                    ('rent', 'Rent', 'EXPENSE', 'expenses', 0, 'c-eur')",
            [],
        )
        .unwrap();
        for (tag, date, debit, credit, cents) in [
            ("t1", "2024-01-05", "rent", "checking", 80_000i64),
            ("t2", "2024-01-10", "groceries", "checking", 12_000),
            ("t3", "2024-02-10", "dining", "checking", 4_000),
            ("t4", "2024-02-12", "food", "checking", 1_000),
            ("t5", "2024-02-20", "checking", "groceries", 2_000), // refund
            ("t6", "2024-02-25", "checking", "salary", 300_000),
            ("t7", "2023-12-10", "groceries", "checking", 9_000), // previous window
        ] {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
                params![tag, date],
            )
            .unwrap();
            for (side, account, amount) in [("d", debit, cents), ("c", credit, -cents)] {
                conn.execute(
                    "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                     VALUES (?1, ?2, ?3, ?4 * 100, ?4 * 1000000)",
                    params![format!("s-{tag}-{side}"), tag, account, amount],
                )
                .unwrap();
            }
        }
        conn
    }

    fn find<'a>(report: &'a SpendingReport, guid: &str) -> &'a SpendingCategory {
        report
            .categories
            .iter()
            .find(|c| c.account_guid == guid)
            .unwrap_or_else(|| panic!("missing category {guid}"))
    }

    #[test]
    fn top_level_skips_the_single_root_and_rolls_up_children() {
        let conn = setup();
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", None)).unwrap();
        assert!(r.path.is_empty());
        assert_eq!(r.months, vec!["2024-01", "2024-02"]);
        let guids: Vec<&str> = r
            .categories
            .iter()
            .map(|c| c.account_guid.as_str())
            .collect();
        assert_eq!(
            guids,
            vec!["rent", "food"],
            "largest first, income excluded"
        );
        let food = find(&r, "food");
        // 120 groceries in Jan; 40 dining + 10 own − 20 refund in Feb.
        assert_eq!(food.monthly, vec![u("120"), u("30")]);
        assert!(food.has_children && !food.own_splits);
        assert_eq!(r.total, u("950"));
        // Two-month default previous window: Nov–Dec 2023.
        assert_eq!(r.prev_date_from, "2023-11-01");
        assert_eq!(food.previous_total, u("90"));
        assert_eq!(r.total_prev, u("90"));
    }

    #[test]
    fn drill_down_lists_children_and_the_parents_own_splits() {
        let conn = setup();
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", Some("food")))
                .unwrap();
        assert_eq!(r.path.len(), 1);
        assert_eq!(r.path[0].account_name, "Food");
        assert_eq!(find(&r, "groceries").monthly, vec![u("120"), u("-20")]);
        assert_eq!(find(&r, "dining").total, u("40"));
        let own = find(&r, "food");
        assert!(own.own_splits && !own.has_children);
        assert_eq!(own.total, u("10"));
        assert_eq!(r.total, u("150"), "matches the Food total one level up");
    }

    #[test]
    fn previous_only_categories_still_show() {
        let conn = setup();
        let r =
            fetch_spending_report_inner(&conn, &input("2024-03-01", "2024-03-31", Some("food")))
                .unwrap();
        // March has no spending; February (the default previous window) does.
        let groceries = find(&r, "groceries");
        assert_eq!(groceries.total, u("0"));
        assert_eq!(groceries.previous_total, u("-20"));
        assert_eq!(r.months, vec!["2024-03"]);
    }

    #[test]
    fn rejects_non_expense_parents_and_bad_ranges() {
        let conn = setup();
        assert!(matches!(
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", Some("salary"))),
            Err(AppError::NotFound(_))
        ));
        assert!(
            fetch_spending_report_inner(&conn, &input("2024-03-01", "2024-01-01", None)).is_err()
        );
        assert!(
            fetch_spending_report_inner(&conn, &input("2024-1-01", "2024-02-01", None)).is_err()
        );
    }

    #[test]
    fn ignores_missing_rates_outside_expense_accounts() {
        let conn = setup();
        // A security bought from checking, with no price: its mnemonic has no
        // rate to EUR, but it isn't an expense, so it must not warn.
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-etf', 'IWDA.AS', 'ETF');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('etf', 'IWDA', 'STOCK', 'root', 0, 'c-etf');
             INSERT INTO transactions (guid, post_date) VALUES ('t-etf', '2024-01-15');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-etf-d', 't-etf', 'etf', 5000000, 500000000),
                    ('s-etf-c', 't-etf', 'checking', -5000000, -50000000000);",
        )
        .unwrap();
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", None)).unwrap();
        assert!(r.missing_fx.is_empty(), "got {:?}", r.missing_fx);
        assert_eq!(r.total, u("950"));
    }

    #[test]
    fn several_expense_roots_are_the_top_level() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('taxes', 'Taxes', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", None)).unwrap();
        let guids: Vec<&str> = r
            .categories
            .iter()
            .map(|c| c.account_guid.as_str())
            .collect();
        assert_eq!(guids, vec!["expenses"]);
        assert!(find(&r, "expenses").has_children);
    }

    /// [`setup`] plus Expenses → Payroll → Income tax (200 in January, 210 in
    /// February, 190 the December before) and Payroll → Canteen (30 in
    /// January), with the withholding role on `role_on`.
    fn setup_with_taxes(role_on: &str) -> Connection {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('payroll', 'Payroll', 'EXPENSE', 'expenses', 1, 'c-eur'),
                    ('irpf', 'Income tax', 'EXPENSE', 'payroll', 0, 'c-eur'),
                    ('canteen', 'Canteen', 'EXPENSE', 'payroll', 0, 'c-eur');
             INSERT INTO transactions (guid, post_date) VALUES
               ('x1', '2024-01-31'), ('x2', '2024-02-29'), ('x3', '2023-12-31'), ('x4', '2024-01-20');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
               ('x1-d', 'x1', 'irpf', 2000000, 20000000000), ('x1-c', 'x1', 'checking', -2000000, -20000000000),
               ('x2-d', 'x2', 'irpf', 2100000, 21000000000), ('x2-c', 'x2', 'checking', -2100000, -21000000000),
               ('x3-d', 'x3', 'irpf', 1900000, 19000000000), ('x3-c', 'x3', 'checking', -1900000, -19000000000),
               ('x4-d', 'x4', 'canteen', 300000, 3000000000), ('x4-c', 'x4', 'checking', -300000, -3000000000);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tax_roles (account_guid, role) VALUES (?1, 'employment_withholding')",
            [role_on],
        )
        .unwrap();
        conn
    }

    #[test]
    fn taxes_are_left_out_and_reported_beside_the_total() {
        let conn = setup_with_taxes("irpf");
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", None)).unwrap();
        // The 950 of `setup` plus the canteen, in both the total and the rows.
        assert_eq!(r.total, u("980"));
        assert_eq!(r.excluded_taxes, u("410"));
        assert_eq!(r.total_prev, u("90"), "last year's tax is left out too");
        let payroll = find(&r, "payroll");
        assert_eq!(payroll.monthly, vec![u("30"), u("0")]);
        assert!(payroll.has_children);

        // Drilling in keeps the split: the level above's figure, and the
        // taxes under this parent only.
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", Some("payroll")))
                .unwrap();
        assert_eq!(r.categories.len(), 1);
        assert_eq!(find(&r, "canteen").total, u("30"));
        assert_eq!((r.total, r.excluded_taxes), (u("30"), u("410")));
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", Some("food")))
                .unwrap();
        assert_eq!((r.total, r.excluded_taxes), (u("150"), u("0")));
    }

    #[test]
    fn a_tax_role_covers_sub_accounts() {
        let conn = setup_with_taxes("payroll");
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", None)).unwrap();
        assert!(r.categories.iter().all(|c| c.account_guid != "payroll"));
        assert_eq!((r.total, r.excluded_taxes), (u("950"), u("440")));
    }

    #[test]
    fn a_tax_account_still_opens_with_its_own_taxes() {
        let conn = setup_with_taxes("payroll");
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", Some("payroll")))
                .unwrap();
        assert_eq!(r.path.len(), 1);
        assert_eq!(r.path[0].account_name, "Payroll");
        assert_eq!(find(&r, "irpf").total, u("410"));
        assert_eq!((r.total, r.excluded_taxes), (u("440"), u("0")));
    }

    #[test]
    fn a_separate_tax_root_leaves_the_other_root_as_the_top() {
        let conn = setup_with_taxes("irpf");
        conn.execute(
            "UPDATE accounts SET parent_guid = 'root' WHERE guid = 'irpf'",
            [],
        )
        .unwrap();
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", None)).unwrap();
        // One spending root left, so its children are the categories again.
        assert_eq!(find(&r, "rent").total, u("800"));
        assert_eq!((r.total, r.excluded_taxes), (u("980"), u("410")));
    }

    #[test]
    fn a_group_with_nothing_but_taxes_is_no_category() {
        let conn = setup_with_taxes("irpf");
        // Taxes → Income tax beside Expenses, with the role on the child only.
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('taxes', 'Taxes', 'EXPENSE', 'root', 1, 'c-eur');
             UPDATE accounts SET parent_guid = 'taxes' WHERE guid = 'irpf';",
        )
        .unwrap();
        let top = |conn: &Connection| {
            fetch_spending_report_inner(conn, &input("2024-01-01", "2024-02-29", None)).unwrap()
        };
        let r = top(&conn);
        assert_eq!(find(&r, "rent").total, u("800"));
        assert_eq!((r.total, r.excluded_taxes), (u("980"), u("410")));

        // Some spending in the group makes it a top-level category again.
        conn.execute(
            "UPDATE accounts SET parent_guid = 'taxes' WHERE guid = 'canteen'",
            [],
        )
        .unwrap();
        let r = top(&conn);
        assert_eq!(find(&r, "taxes").total, u("30"));
        assert_eq!(find(&r, "expenses").total, u("950"));
        assert_eq!((r.total, r.excluded_taxes), (u("980"), u("410")));
    }

    #[test]
    fn income_roles_change_nothing() {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO tax_roles (account_guid, role) VALUES ('salary', 'employment_income');",
        )
        .unwrap();
        let r =
            fetch_spending_report_inner(&conn, &input("2024-01-01", "2024-02-29", None)).unwrap();
        assert_eq!((r.total, r.excluded_taxes), (u("950"), u("0")));
    }
}
