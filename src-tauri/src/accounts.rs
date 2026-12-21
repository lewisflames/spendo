use crate::db::AppError;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use tauri::State;

use crate::db::{run_read_blocking, AppState};
use crate::fx;
use crate::prices::get_security_prices_as_of;
use crate::sql;
use crate::tree;
use crate::units::{Units, VALUE_UNITS};
use crate::utils;

/// Lightweight account tree node for pickers and path maps: carries account
/// metadata and hierarchy only (zero splits, prices, or FX valuation).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountListNode {
    pub guid: String,
    pub name: String,
    pub account_type: String,
    pub code: Option<String>,
    pub description: Option<String>,
    pub placeholder: bool,
    pub commodity: Option<String>,
    pub commodity_guid: Option<String>,
    pub children: Vec<AccountListNode>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountListResult {
    pub trees: Vec<AccountListNode>,
    pub total_accounts: i64,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountNode {
    pub guid: String,
    pub name: String,
    pub account_type: String,
    pub code: Option<String>,
    pub description: Option<String>,
    pub placeholder: bool,
    pub commodity: Option<String>,
    pub commodity_guid: Option<String>,
    /// In the report currency: exact for accounts held in it, rounded from the
    /// FX or market value otherwise.
    pub balance: Units,
    pub tx_count: i64,
    pub children: Vec<AccountNode>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TypeSummary {
    pub count: i64,
    pub total_balance: Units,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountsResult {
    pub trees: Vec<AccountNode>,
    pub by_type: HashMap<String, TypeSummary>,
    pub total_accounts: i64,
    pub report_currency: String,
    /// Cumulative income minus expenses as of the requested date.
    pub retained_earnings: Units,
    /// Market minus cost for priced investments (0 for unpriced holdings,
    /// which contribute zero and are listed in `missing_prices`).
    pub unrealized_gains: Units,
    /// `assets - (liabilities + equity + unrealized + retained)`; exactly zero
    /// for a balanced book in one currency. Missing FX rates, unpriced
    /// securities and currency translation can leave it off.
    pub balance_check: Units,
    pub missing_fx: Vec<String>,
    pub missing_prices: Vec<fx::MissingPrice>,
}

struct AccountRow {
    guid: String,
    name: String,
    account_type: String,
    parent_guid: Option<String>,
    code: Option<String>,
    description: Option<String>,
    placeholder: bool,
    commodity_mnemonic: Option<String>,
    commodity_guid: Option<String>,
    balance: Units,
    quantity: f64,
    tx_count: i64,
}

fn read_account_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AccountRow> {
    Ok(AccountRow {
        guid: row.get(0)?,
        name: row.get(1)?,
        account_type: row.get(2)?,
        parent_guid: row.get(3)?,
        code: row.get(4)?,
        description: row.get(5)?,
        placeholder: row.get::<_, i64>(6)? != 0,
        commodity_mnemonic: row.get(7)?,
        commodity_guid: row.get(8)?,
        balance: row.get(9)?,
        quantity: row.get(10)?,
        tx_count: row.get(11)?,
    })
}

/// Load every account (excluding ROOT) with its balance, quantity and
/// transaction count through `as_of` (inclusive; `None` means today), always
/// capped by the shared visibility window so a future date never reveals
/// future-dated transactions.
fn load_account_rows(conn: &Connection, as_of: Option<&str>) -> Result<Vec<AccountRow>, AppError> {
    if as_of.is_none() && !utils::has_future_transactions(conn)? {
        let sql = format!(
            "SELECT a.guid, a.name, a.account_type, a.parent_guid, a.code, a.description, a.placeholder,
                    c.mnemonic as commodity_mnemonic, c.guid as commodity_guid,
                    COALESCE(b.balance, 0) as balance,
                    COALESCE(b.quantity, 0) as quantity,
                    COALESCE(b.tx_count, 0) as tx_count
             FROM accounts a
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             LEFT JOIN (
               SELECT s.account_guid,
                      SUM({}) as balance,
                      SUM({}) as quantity,
                      COUNT(DISTINCT s.tx_guid) as tx_count
               FROM splits s
               GROUP BY s.account_guid
             ) b ON b.account_guid = a.guid
             WHERE a.account_type != 'ROOT'
             ORDER BY a.account_type, a.name",
            VALUE_UNITS,
            utils::QUANTITY_AMOUNT,
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows: Vec<AccountRow> = stmt
            .query_map([], read_account_row)?
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(rows);
    }

    let sql = format!(
        "SELECT a.guid, a.name, a.account_type, a.parent_guid, a.code, a.description, a.placeholder,
                c.mnemonic as commodity_mnemonic, c.guid as commodity_guid,
                COALESCE(b.balance, 0) as balance,
                COALESCE(b.quantity, 0) as quantity,
                COALESCE(b.tx_count, 0) as tx_count
         FROM accounts a
         LEFT JOIN commodities c ON c.guid = a.commodity_guid
         LEFT JOIN (
           SELECT s.account_guid,
                  SUM({}) as balance,
                  SUM({}) as quantity,
                  COUNT(DISTINCT s.tx_guid) as tx_count
           FROM splits s
           JOIN transactions t ON t.guid = s.tx_guid
           WHERE t.post_date < MIN(COALESCE(date(?1, '+1 day'), {now}), {now})
           GROUP BY s.account_guid
         ) b ON b.account_guid = a.guid
         WHERE a.account_type != 'ROOT'
         ORDER BY a.account_type, a.name",
        VALUE_UNITS,
        utils::QUANTITY_AMOUNT,
        now = utils::VISIBLE_NOW_EXPR
    );

    let mut stmt = conn.prepare_cached(&sql)?;
    let rows: Vec<AccountRow> = stmt
        .query_map([as_of], read_account_row)?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

/// Load balances, quantities, and transaction counts for two balance-sheet
/// dates in a single conditional-aggregation pass over `splits`.
fn load_account_rows_pair(
    conn: &Connection,
    as_of: Option<&str>,
    compare_to: &str,
) -> Result<(Vec<AccountRow>, Vec<AccountRow>), AppError> {
    let sql = format!(
        "SELECT a.guid, a.name, a.account_type, a.parent_guid, a.code, a.description, a.placeholder,
                c.mnemonic as commodity_mnemonic, c.guid as commodity_guid,
                COALESCE(b.bal1, 0), COALESCE(b.qty1, 0), COALESCE(b.cnt1, 0),
                COALESCE(b.bal2, 0), COALESCE(b.qty2, 0), COALESCE(b.cnt2, 0)
         FROM accounts a
         LEFT JOIN commodities c ON c.guid = a.commodity_guid
         LEFT JOIN (
           SELECT s.account_guid,
                  COALESCE(SUM(CASE WHEN t.post_date < MIN(COALESCE(date(?1, '+1 day'), {now}), {now}) THEN {val} END), 0) AS bal1,
                  COALESCE(SUM(CASE WHEN t.post_date < MIN(COALESCE(date(?1, '+1 day'), {now}), {now}) THEN {qty} END), 0) AS qty1,
                  COUNT(DISTINCT CASE WHEN t.post_date < MIN(COALESCE(date(?1, '+1 day'), {now}), {now}) THEN s.tx_guid END) AS cnt1,
                  COALESCE(SUM(CASE WHEN t.post_date < MIN(date(?2, '+1 day'), {now}) THEN {val} END), 0) AS bal2,
                  COALESCE(SUM(CASE WHEN t.post_date < MIN(date(?2, '+1 day'), {now}) THEN {qty} END), 0) AS qty2,
                  COUNT(DISTINCT CASE WHEN t.post_date < MIN(date(?2, '+1 day'), {now}) THEN s.tx_guid END) AS cnt2
           FROM splits s
           JOIN transactions t ON t.guid = s.tx_guid
           WHERE t.post_date < MAX(
                   MIN(COALESCE(date(?1, '+1 day'), {now}), {now}),
                   MIN(date(?2, '+1 day'), {now})
                 )
           GROUP BY s.account_guid
         ) b ON b.account_guid = a.guid
         WHERE a.account_type != 'ROOT'
         ORDER BY a.account_type, a.name",
        val = VALUE_UNITS,
        qty = utils::QUANTITY_AMOUNT,
        now = utils::VISIBLE_NOW_EXPR
    );

    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows1 = Vec::new();
    let mut rows2 = Vec::new();
    let mapped = stmt.query_map(rusqlite::params![as_of, compare_to], |row| {
        let guid: String = row.get(0)?;
        let name: String = row.get(1)?;
        let account_type: String = row.get(2)?;
        let parent_guid: Option<String> = row.get(3)?;
        let code: Option<String> = row.get(4)?;
        let description: Option<String> = row.get(5)?;
        let placeholder = row.get::<_, i64>(6)? != 0;
        let commodity_mnemonic: Option<String> = row.get(7)?;
        let commodity_guid: Option<String> = row.get(8)?;
        let r1 = AccountRow {
            guid: guid.clone(),
            name: name.clone(),
            account_type: account_type.clone(),
            parent_guid: parent_guid.clone(),
            code: code.clone(),
            description: description.clone(),
            placeholder,
            commodity_mnemonic: commodity_mnemonic.clone(),
            commodity_guid: commodity_guid.clone(),
            balance: row.get(9)?,
            quantity: row.get(10)?,
            tx_count: row.get(11)?,
        };
        let r2 = AccountRow {
            guid,
            name,
            account_type,
            parent_guid,
            code,
            description,
            placeholder,
            commodity_mnemonic,
            commodity_guid,
            balance: row.get(12)?,
            quantity: row.get(13)?,
            tx_count: row.get(14)?,
        };
        Ok((r1, r2))
    })?;
    for pair in mapped {
        let (r1, r2) = pair?;
        rows1.push(r1);
        rows2.push(r2);
    }
    Ok((rows1, rows2))
}

/// Load current-state rows for a specific subset of accounts (chunked by
/// `sql::MAX_IN_PARAMS`), scanning only their splits instead of the whole book.
fn load_scoped_account_rows(
    conn: &Connection,
    scope_guids: &[String],
) -> Result<Vec<AccountRow>, AppError> {
    let has_future = utils::has_future_transactions(conn)?;
    let mut rows = Vec::with_capacity(scope_guids.len());
    for chunk in scope_guids.chunks(sql::MAX_IN_PARAMS) {
        let in_list = sql::in_clause(chunk.len());
        let query = if has_future {
            format!(
                "SELECT a.guid, a.name, a.account_type, a.parent_guid, a.code, a.description, a.placeholder,
                        c.mnemonic as commodity_mnemonic, c.guid as commodity_guid,
                        COALESCE(b.balance, 0) as balance,
                        COALESCE(b.quantity, 0) as quantity,
                        COALESCE(b.tx_count, 0) as tx_count
                 FROM accounts a
                 LEFT JOIN commodities c ON c.guid = a.commodity_guid
                 LEFT JOIN (
                   SELECT s.account_guid,
                          SUM({val}) as balance,
                          SUM({qty}) as quantity,
                          COUNT(DISTINCT s.tx_guid) as tx_count
                   FROM splits s
                   JOIN transactions t ON t.guid = s.tx_guid
                   WHERE s.account_guid IN ({in_list})
                     AND {vis}
                   GROUP BY s.account_guid
                 ) b ON b.account_guid = a.guid
                 WHERE a.guid IN ({in_list}) AND a.account_type != 'ROOT'
                 ORDER BY a.account_type, a.name",
                val = VALUE_UNITS,
                qty = utils::QUANTITY_AMOUNT,
                in_list = in_list,
                vis = utils::VISIBLE_TX_FILTER,
            )
        } else {
            format!(
                "SELECT a.guid, a.name, a.account_type, a.parent_guid, a.code, a.description, a.placeholder,
                        c.mnemonic as commodity_mnemonic, c.guid as commodity_guid,
                        COALESCE(b.balance, 0) as balance,
                        COALESCE(b.quantity, 0) as quantity,
                        COALESCE(b.tx_count, 0) as tx_count
                 FROM accounts a
                 LEFT JOIN commodities c ON c.guid = a.commodity_guid
                 LEFT JOIN (
                   SELECT s.account_guid,
                          SUM({val}) as balance,
                          SUM({qty}) as quantity,
                          COUNT(DISTINCT s.tx_guid) as tx_count
                   FROM splits s
                   WHERE s.account_guid IN ({in_list})
                   GROUP BY s.account_guid
                 ) b ON b.account_guid = a.guid
                 WHERE a.guid IN ({in_list}) AND a.account_type != 'ROOT'
                 ORDER BY a.account_type, a.name",
                val = VALUE_UNITS,
                qty = utils::QUANTITY_AMOUNT,
                in_list = in_list,
            )
        };
        let mut stmt = conn.prepare(&query)?;
        let refs = sql::string_param_refs(chunk);
        let chunk_rows = stmt
            .query_map(refs.as_slice(), read_account_row)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.extend(chunk_rows);
    }
    Ok(rows)
}

fn investment_commodity_guids(rows: &[AccountRow]) -> Vec<&str> {
    let mut guids: Vec<&str> = rows
        .iter()
        .filter(|r| {
            utils::INVESTMENT_TYPES.contains(&r.account_type.as_str())
                && r.commodity_mnemonic.is_some()
        })
        .filter_map(|r| r.commodity_guid.as_deref())
        .collect();
    guids.sort_unstable();
    guids.dedup();
    guids
}

fn foreign_mnemonics<'a>(rows: &'a [AccountRow], report_currency: &str) -> Vec<&'a str> {
    if report_currency.is_empty() {
        return Vec::new();
    }
    let mut foreign: Vec<&'a str> = rows
        .iter()
        .filter_map(|r| r.commodity_mnemonic.as_deref())
        .filter(|m| *m != report_currency)
        .collect();
    foreign.sort_unstable();
    foreign.dedup();
    foreign
}

/// Value `rows` as of `as_of` (`None` = latest) using targeted indexed `LIMIT 1`
/// security-price and FX lookups for the single requested date instead of
/// loading full `PriceHistory` and `FxHistory`.
fn value_accounts_for_date(
    conn: &Connection,
    rows: &[AccountRow],
    as_of: Option<&str>,
    report_currency: &str,
) -> Result<AccountValuation, AppError> {
    let inv_guids = investment_commodity_guids(rows);
    let prices = if inv_guids.is_empty() {
        HashMap::new()
    } else {
        get_security_prices_as_of(conn, &inv_guids, as_of, report_currency)?
    };
    let foreign = foreign_mnemonics(rows, report_currency);
    let fx_map = if foreign.is_empty() {
        HashMap::new()
    } else {
        fx::get_fx_map_for(conn, as_of, Some(&foreign))?
    };
    Ok(value_account_rows(rows, &prices, report_currency, |m| {
        fx_map.get(m).copied()
    }))
}

/// Account nodes plus the aggregates accumulated while valuing each row.
struct AccountValuation {
    node_map: HashMap<String, AccountNode>,
    by_type: HashMap<String, TypeSummary>,
    missing_fx_set: HashSet<String>,
    missing_prices_map: HashMap<String, Option<String>>,
    unrealized_gains: Units,
}

/// Apply credit-normal signs, investment mark-to-market and FX conversion to
/// every row, collecting nodes, type summaries and missing-price/FX warnings.
fn value_account_rows(
    rows: &[AccountRow],
    unified_prices: &HashMap<String, f64>,
    report_currency: &str,
    rate_of: impl Fn(&str) -> Option<f64>,
) -> AccountValuation {
    let mut node_map: HashMap<String, AccountNode> = HashMap::new();
    let mut by_type: HashMap<String, TypeSummary> = HashMap::new();
    let mut missing_fx_set: HashSet<String> = HashSet::new();
    let mut missing_prices_map: HashMap<String, Option<String>> = HashMap::new();
    let mut unrealized_gains = Units::ZERO;

    for row in rows {
        let mut balance = if utils::is_credit_normal(&row.account_type) {
            -row.balance
        } else {
            row.balance
        };

        if utils::INVESTMENT_TYPES.contains(&row.account_type.as_str())
            && row.commodity_mnemonic.is_some()
        {
            if let Some(ref mnemonic) = row.commodity_mnemonic {
                let price = row
                    .commodity_guid
                    .as_deref()
                    .and_then(|guid| unified_prices.get(guid))
                    .copied();
                if let Some(price) = price {
                    let adjusted = if utils::is_credit_normal(&row.account_type) {
                        -row.quantity
                    } else {
                        row.quantity
                    };
                    let market = Units::from_f64(adjusted * price);
                    // Cost leg converts silently (never an FX warning): the
                    // holding is either priced (market dominates) or flagged
                    // via `missing_prices`.
                    let cost =
                        fx::convert_units_with(balance, mnemonic, report_currency, &rate_of, None);
                    unrealized_gains += market - cost;
                    balance = market;
                } else {
                    // An empty holding is worth zero at any price; only flag
                    // the ones whose shares are being left out.
                    if row.quantity != 0.0 {
                        missing_prices_map
                            .entry(mnemonic.clone())
                            .or_insert(row.commodity_guid.clone());
                    }
                    // Unpriced securities contribute zero (matching home net
                    // worth and portfolio market value): cost basis is excluded
                    // until a cached price exists, and the holding is flagged
                    // via `missing_prices`.
                    balance = Units::ZERO;
                }
            }
        } else if let Some(ref mnemonic) = row.commodity_mnemonic {
            // Cash-type (and income/expense/equity) accounts hold their own currency:
            // convert to the report currency for aggregation.
            balance = fx::convert_units_with(
                balance,
                mnemonic,
                report_currency,
                &rate_of,
                Some(&mut missing_fx_set),
            );
        }

        let node = AccountNode {
            guid: row.guid.clone(),
            name: row.name.clone(),
            account_type: row.account_type.clone(),
            code: row.code.clone(),
            description: row.description.clone(),
            placeholder: row.placeholder,
            commodity: row.commodity_mnemonic.clone(),
            commodity_guid: row.commodity_guid.clone(),
            balance,
            tx_count: row.tx_count,
            children: vec![],
        };
        node_map.insert(row.guid.clone(), node);

        let category = utils::category_for_type(&row.account_type).to_string();
        let entry = by_type.entry(category).or_insert(TypeSummary {
            count: 0,
            total_balance: Units::ZERO,
        });
        entry.count += 1;
        entry.total_balance += balance;
    }

    AccountValuation {
        node_map,
        by_type,
        missing_fx_set,
        missing_prices_map,
        unrealized_gains,
    }
}

/// Recursively clone the subtree for `guid`, stopping at already-visited nodes
/// so corrupt `parent_guid` cycles cannot recurse forever.
fn build_subtree(
    node_map: &HashMap<String, AccountNode>,
    children: &HashMap<String, Vec<String>>,
    guid: &str,
    visited: &mut HashSet<String>,
) -> Option<AccountNode> {
    if !visited.insert(guid.to_string()) {
        return None;
    }
    let mut node = node_map.get(guid)?.clone();
    if let Some(kids) = children.get(guid) {
        for child_guid in kids {
            if let Some(child) = build_subtree(node_map, children, child_guid, visited) {
                node.children.push(child);
            }
        }
    }
    Some(node)
}

/// Roll child balances and transaction counts up into placeholder parents.
/// Non-placeholder accounts keep the values from their direct splits.
fn propagate_placeholder(nodes: &mut [AccountNode]) {
    for node in nodes.iter_mut() {
        propagate_placeholder(&mut node.children);
        if node.placeholder {
            for child in &node.children {
                node.balance += child.balance;
                node.tx_count += child.tx_count;
            }
        }
    }
}

/// Assemble the name-sorted account forest from the valued node map.
fn build_account_tree(
    rows: &[AccountRow],
    node_map: &HashMap<String, AccountNode>,
) -> Vec<AccountNode> {
    // Build the parent→children index (name-sorted, orphans become roots).
    let index = {
        let triples = rows
            .iter()
            .map(|r| (r.guid.clone(), r.parent_guid.clone(), r.name.clone()));
        tree::build_index(triples)
    };

    let mut root_nodes: Vec<AccountNode> = vec![];
    let mut visited = HashSet::new();
    for guid in &index.roots {
        if let Some(node) = build_subtree(node_map, &index.children, guid, &mut visited) {
            root_nodes.push(node);
        }
    }

    propagate_placeholder(&mut root_nodes);

    root_nodes
}

/// Compute retained earnings, the balance check and the sorted missing
/// FX/price warning lists, then pack everything into the response.
fn assemble_accounts_result(
    total_accounts: i64,
    trees: Vec<AccountNode>,
    report_currency: String,
    valuation: AccountValuation,
) -> AccountsResult {
    let AccountValuation {
        by_type,
        missing_fx_set,
        missing_prices_map,
        unrealized_gains,
        ..
    } = valuation;

    let total_of = |key: &str| {
        by_type
            .get(key)
            .map(|s| s.total_balance)
            .unwrap_or(Units::ZERO)
    };
    let retained_earnings = total_of("INCOME") - total_of("EXPENSE");
    let balance_check = total_of("ASSET")
        - (total_of("LIABILITY") + total_of("EQUITY") + unrealized_gains + retained_earnings);
    let mut missing_fx: Vec<String> = missing_fx_set.into_iter().collect();
    missing_fx.sort();
    let mut missing_prices: Vec<fx::MissingPrice> = missing_prices_map
        .into_iter()
        .map(|(mnemonic, commodity_guid)| fx::MissingPrice {
            mnemonic,
            commodity_guid,
        })
        .collect();
    missing_prices.sort_by(|a, b| a.mnemonic.cmp(&b.mnemonic));

    AccountsResult {
        trees,
        by_type,
        total_accounts,
        report_currency,
        retained_earnings,
        unrealized_gains,
        balance_check,
        missing_fx,
        missing_prices,
    }
}

fn build_list_subtree(
    node_map: &HashMap<String, AccountListNode>,
    children: &HashMap<String, Vec<String>>,
    guid: &str,
    visited: &mut HashSet<String>,
) -> Option<AccountListNode> {
    if !visited.insert(guid.to_string()) {
        return None;
    }
    let mut node = node_map.get(guid)?.clone();
    if let Some(kids) = children.get(guid) {
        for child_guid in kids {
            if let Some(child) = build_list_subtree(node_map, children, child_guid, visited) {
                node.children.push(child);
            }
        }
    }
    Some(node)
}

/// Lightweight account tree for pickers and path maps: queries only
/// `accounts LEFT JOIN commodities` with zero split/price/FX scans.
pub(crate) fn fetch_account_list_inner(conn: &Connection) -> Result<AccountListResult, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT a.guid, a.name, a.account_type, a.parent_guid, a.code, a.description,
                a.placeholder, c.mnemonic, c.guid
         FROM accounts a
         LEFT JOIN commodities c ON c.guid = a.commodity_guid
         WHERE a.account_type != 'ROOT'
         ORDER BY a.account_type, a.name",
    )?;
    let mut node_map: HashMap<String, AccountListNode> = HashMap::new();
    let mut triples: Vec<(String, Option<String>, String)> = Vec::new();
    let rows = stmt.query_map([], |row| {
        Ok((
            AccountListNode {
                guid: row.get(0)?,
                name: row.get(1)?,
                account_type: row.get(2)?,
                code: row.get(4)?,
                description: row.get(5)?,
                placeholder: row.get::<_, i64>(6)? != 0,
                commodity: row.get(7)?,
                commodity_guid: row.get(8)?,
                children: Vec::new(),
            },
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    for row in rows {
        let (node, parent_guid) = row?;
        triples.push((node.guid.clone(), parent_guid, node.name.clone()));
        node_map.insert(node.guid.clone(), node);
    }
    let total_accounts = node_map.len() as i64;
    let index = tree::build_index(triples);
    let mut trees = Vec::with_capacity(index.roots.len());
    let mut visited = HashSet::new();
    for guid in &index.roots {
        if let Some(node) = build_list_subtree(&node_map, &index.children, guid, &mut visited) {
            trees.push(node);
        }
    }
    Ok(AccountListResult {
        trees,
        total_accounts,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_account_list(state: State<'_, AppState>) -> Result<AccountListResult, AppError> {
    run_read_blocking(state.db.clone(), fetch_account_list_inner).await
}

pub(crate) fn fetch_accounts_inner(conn: &Connection) -> Result<AccountsResult, AppError> {
    accounts_as_of(conn, None)
}

/// The valued account tree through `as_of` (inclusive). `None` is "now":
/// latest cached prices and FX rates, exactly what the accounts page shows;
/// a date values holdings and currencies as of that day.
pub(crate) fn accounts_as_of(
    conn: &Connection,
    as_of: Option<&str>,
) -> Result<AccountsResult, AppError> {
    let rows = load_account_rows(conn, as_of)?;
    let report_currency = fx::report_currency_or_empty(conn)?;
    let valuation = value_accounts_for_date(conn, &rows, as_of, &report_currency)?;
    let trees = build_account_tree(&rows, &valuation.node_map);

    Ok(assemble_accounts_result(
        rows.len() as i64,
        trees,
        report_currency,
        valuation,
    ))
}

pub fn get_subaccount_guids(conn: &Connection, guid: &str) -> Result<Vec<String>, AppError> {
    let mut stmt = conn.prepare_cached(
        "WITH RECURSIVE sub AS (
                SELECT guid FROM accounts WHERE guid = ?1
                UNION
                SELECT a.guid FROM accounts a JOIN sub ON a.parent_guid = sub.guid
            )
            SELECT guid FROM sub",
    )?;

    let result: Vec<_> = stmt
        .query_map([guid], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(result)
}

/// Direct child of one account with the same balance semantics as the
/// accounts tree (credit-normal signs, investment mark-to-market, FX
/// conversion). Carries everything the account-detail child table renders,
/// so that view needs no second full-tree fetch.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChildAccountInfo {
    pub guid: String,
    pub name: String,
    pub description: Option<String>,
    pub code: Option<String>,
    pub commodity: Option<String>,
    pub commodity_guid: Option<String>,
    pub account_type: String,
    pub balance: Units,
    pub tx_count: i64,
}

/// Slim view of the parent account for the balance-composition pie: enough to
/// label it and express this account's share of its balance. `None` for
/// top-level accounts whose parent is the (excluded) ROOT node.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ParentAccountInfo {
    pub guid: String,
    pub name: String,
    pub description: Option<String>,
    pub balance: Units,
}

/// Find an account node together with its direct parent; the first tuple
/// element is the parent, the second the node itself.
fn find_account_with_parent<'a>(
    trees: &'a [AccountNode],
    guid: &str,
) -> (Option<&'a AccountNode>, Option<&'a AccountNode>) {
    for tree in trees {
        if tree.guid == guid {
            return (None, Some(tree));
        }
        let (parent, node) = find_account_with_parent(&tree.children, guid);
        if node.is_some() {
            return (Some(parent.unwrap_or(tree)), node);
        }
    }
    (None, None)
}

/// Tree slices of one account: direct children, the node with its subtree,
/// and its parent.
type AccountTreeSlice = (
    Vec<ChildAccountInfo>,
    Option<AccountNode>,
    Option<ParentAccountInfo>,
);

/// Direct children (for the child table), the whole subtree (for the
/// balance-composition chart) and the parent (for the pie's parent-ratio
/// label) of one account, valued strictly over the account's parent/subtree
/// instead of scanning the entire book. Empty/`None` when the account is
/// missing or is ROOT.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "kept as public entry point alongside fetch_children_and_subtree_scoped"
    )
)]
pub fn fetch_children_and_subtree(
    conn: &Connection,
    parent_guid: &str,
) -> Result<AccountTreeSlice, AppError> {
    let header: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT account_type, parent_guid FROM accounts WHERE guid = ?1",
            [parent_guid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((account_type, direct_parent)) = header else {
        return Ok((Vec::new(), None, None));
    };
    if account_type == "ROOT" {
        return Ok((Vec::new(), None, None));
    }
    let sub_guids = get_subaccount_guids(conn, parent_guid)?;
    let report_currency = fx::report_currency_or_empty(conn)?;
    let mut fx_cache: Option<HashMap<String, f64>> = None;
    fetch_children_and_subtree_scoped(
        conn,
        parent_guid,
        direct_parent.as_deref(),
        &sub_guids,
        &report_currency,
        &mut fx_cache,
    )
}

/// Scoped variant for `account_detail.rs`, reusing its already-resolved
/// `sub_guids`, `direct_parent`, `report_currency`, and lazy `fx_map` cache.
pub(crate) fn fetch_children_and_subtree_scoped(
    conn: &Connection,
    guid: &str,
    direct_parent: Option<&str>,
    sub_guids: &[String],
    report_currency: &str,
    fx_cache: &mut Option<HashMap<String, f64>>,
) -> Result<AccountTreeSlice, AppError> {
    if sub_guids.is_empty() {
        return Ok((Vec::new(), None, None));
    }
    // Check if the target is ROOT (excluded from the valued tree).
    let target_type: Option<String> = conn
        .query_row(
            "SELECT account_type FROM accounts WHERE guid = ?1",
            [guid],
            |row| row.get(0),
        )
        .optional()?;
    if target_type.as_deref().is_none_or(|t| t == "ROOT") {
        return Ok((Vec::new(), None, None));
    }

    // Determine minimal account scope needed for exact tree-consistent balances:
    // - Placeholder parent: needs parent's full subtree so parent's rolled-up
    //   balance matches the full tree.
    // - Non-placeholder parent: only needs parent itself + target's subtree.
    // - ROOT / no parent: only needs target's subtree.
    let scope_guids: Vec<String> = match direct_parent {
        Some(pg) => {
            let parent_meta: Option<(String, bool)> = conn
                .query_row(
                    "SELECT account_type, COALESCE(placeholder, 0) FROM accounts WHERE guid = ?1",
                    [pg],
                    |row| Ok((row.get(0)?, row.get::<_, i64>(1)? != 0)),
                )
                .optional()?;
            match parent_meta {
                Some((pt, true)) if pt != "ROOT" => get_subaccount_guids(conn, pg)?,
                Some((pt, false)) if pt != "ROOT" => {
                    let mut v = Vec::with_capacity(sub_guids.len() + 1);
                    if !sub_guids.iter().any(|g| g == pg) {
                        v.push(pg.to_string());
                    }
                    v.extend(sub_guids.iter().cloned());
                    v
                }
                _ => sub_guids.to_vec(),
            }
        }
        None => sub_guids.to_vec(),
    };

    let rows = load_scoped_account_rows(conn, &scope_guids)?;
    let inv_guids = investment_commodity_guids(&rows);
    let foreign = foreign_mnemonics(&rows, report_currency);
    let unified_prices = if inv_guids.is_empty() {
        HashMap::new()
    } else {
        get_security_prices_as_of(conn, &inv_guids, None, report_currency)?
    };
    if !foreign.is_empty() && fx_cache.is_none() {
        *fx_cache = Some(fx::get_fx_map(conn, None)?);
    }

    let valuation = value_account_rows(&rows, &unified_prices, report_currency, |m| {
        fx_cache.as_ref().and_then(|map| map.get(m).copied())
    });
    let trees = build_account_tree(&rows, &valuation.node_map);
    let (parent, node) = find_account_with_parent(&trees, guid);
    let Some(node) = node else {
        return Ok((Vec::new(), None, None));
    };
    let children = node
        .children
        .iter()
        .map(|c| ChildAccountInfo {
            guid: c.guid.clone(),
            name: c.name.clone(),
            description: c.description.clone(),
            code: c.code.clone(),
            commodity: c.commodity.clone(),
            commodity_guid: c.commodity_guid.clone(),
            account_type: c.account_type.clone(),
            balance: c.balance,
            tx_count: c.tx_count,
        })
        .collect();
    let parent_info = parent.map(|p| ParentAccountInfo {
        guid: p.guid.clone(),
        name: p.name.clone(),
        description: p.description.clone(),
        balance: p.balance,
    });
    Ok((children, Some(node.clone()), parent_info))
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_accounts(state: State<'_, AppState>) -> Result<AccountsResult, AppError> {
    run_read_blocking(state.db.clone(), fetch_accounts_inner).await
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BalanceSheetInput {
    /// `YYYY-MM-DD`; `None` is today, valued like the accounts page.
    #[serde(default)]
    pub as_of: Option<String>,
    /// Optional second date for a comparison column.
    #[serde(default)]
    pub compare_to: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BalanceSheetResult {
    /// The resolved valuation date (today when the input had none).
    pub as_of: String,
    pub current: AccountsResult,
    pub compare_to: Option<String>,
    pub compare: Option<AccountsResult>,
}

pub(crate) fn fetch_balance_sheet_inner(
    conn: &Connection,
    input: BalanceSheetInput,
) -> Result<BalanceSheetResult, AppError> {
    let as_of = input
        .as_of
        .as_deref()
        .map(utils::validate_iso_date)
        .transpose()?;
    let compare_to = input
        .compare_to
        .as_deref()
        .map(utils::validate_iso_date)
        .transpose()?;

    let (current, compare) = match compare_to.as_deref() {
        None => (accounts_as_of(conn, as_of.as_deref())?, None),
        Some(cmp_date) => {
            // Single-pass conditional aggregation over splits, paired with
            // targeted `LIMIT 1` price/FX lookups for the two requested dates.
            let (rows1, rows2) = load_account_rows_pair(conn, as_of.as_deref(), cmp_date)?;
            let report_currency = fx::report_currency_or_empty(conn)?;

            let val1 = value_accounts_for_date(conn, &rows1, as_of.as_deref(), &report_currency)?;
            let trees1 = build_account_tree(&rows1, &val1.node_map);
            let cur =
                assemble_accounts_result(rows1.len() as i64, trees1, report_currency.clone(), val1);

            let val2 = value_accounts_for_date(conn, &rows2, Some(cmp_date), &report_currency)?;
            let trees2 = build_account_tree(&rows2, &val2.node_map);
            let cmp = assemble_accounts_result(rows2.len() as i64, trees2, report_currency, val2);

            (cur, Some(cmp))
        }
    };

    Ok(BalanceSheetResult {
        as_of: as_of.unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string()),
        current,
        compare_to,
        compare,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_balance_sheet(
    state: State<'_, AppState>,
    input: BalanceSheetInput,
) -> Result<BalanceSheetResult, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_balance_sheet_inner(conn, input)
    })
    .await
}

/// One ACCOUNTS-group destination: the top-level account representing a
/// category. `guid`/`name` are `None` only while a book has no account of
/// that category (healed by `init::ensure_default_roots` on book open).
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NavRoot {
    pub category: String,
    pub guid: Option<String>,
    pub name: Option<String>,
}

/// Resolve the ACCOUNTS sidebar entries: one top-level account (child of any
/// ROOT) per category, preferring the canonical name when several share a
/// category. Always returns the five categories in balance-sheet order.
pub(crate) fn nav_roots_inner(conn: &Connection) -> Result<Vec<NavRoot>, AppError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT guid, name, account_type FROM accounts
             WHERE parent_guid IN (SELECT guid FROM accounts WHERE account_type = 'ROOT')
               AND account_type IN ({})
             ORDER BY name",
        utils::category_types_all_sql()
    ))?;

    // category -> (guid, name), preferring the canonical default-root name.
    let mut best: HashMap<String, (String, String)> = HashMap::new();
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (guid, name, account_type) = row?;
        let category = utils::category_for_type(&account_type).to_string();
        let canonical_name = crate::init::DEFAULT_ROOTS
            .iter()
            .find(|(_, cat)| *cat == category)
            .map(|(canonical, _)| *canonical);
        // Prefer the canonical root name; more than one top-level account of
        // the same category is possible in imported books.
        let replace = match best.get(&category) {
            None => true,
            Some((_, current)) => {
                let current_is_canonical = canonical_name == Some(current.as_str());
                let candidate_is_canonical = canonical_name == Some(name.as_str());
                !current_is_canonical && candidate_is_canonical
            }
        };
        if replace {
            best.insert(category, (guid, name));
        }
    }

    Ok(utils::CATEGORY_ORDER
        .iter()
        .map(|category| {
            let found = best.get(*category);
            NavRoot {
                category: category.to_string(),
                guid: found.map(|(guid, _)| guid.clone()),
                name: found.map(|(_, name)| name.clone()),
            }
        })
        .collect())
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_nav_roots(state: State<'_, AppState>) -> Result<Vec<NavRoot>, AppError> {
    run_read_blocking(state.db.clone(), nav_roots_inner).await
}

/// Book currencies for the account commodity picker. Thin wrapper over the
/// existing `fx::list_book_currencies` helper (previously backend-only).
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BookCurrency {
    pub guid: String,
    pub mnemonic: String,
}

pub(crate) fn fetch_book_currencies_inner(
    conn: &Connection,
) -> Result<Vec<BookCurrency>, AppError> {
    Ok(fx::list_book_currencies(conn)?
        .into_iter()
        .map(|(guid, mnemonic)| BookCurrency { guid, mnemonic })
        .collect())
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_book_currencies(
    state: State<'_, AppState>,
) -> Result<Vec<BookCurrency>, AppError> {
    run_read_blocking(state.db.clone(), fetch_book_currencies_inner).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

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
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES
             ('t-cash', '2024-01-10'), ('t-aapl', '2024-02-01'), ('t-xyz', '2024-02-15')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
             ('s-cash', 't-cash', 'checking', 5000000, 50000000000),
             ('s-aapl', 't-aapl', 'broker', 10000000, 1000000000),
             ('s-xyz', 't-xyz', 'vault', 7000000, 500000000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('c-aapl-2024-03-01', 'c-aapl', 'c-eur', 15000, 100, '2024-03-01')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn priced_investments_use_market_and_unpriced_contribute_zero() {
        let conn = setup_investments();
        let result = fetch_accounts_inner(&conn).unwrap();

        // Cash 500 + AAPL market 1500 + unpriced XYZ 0.
        assert_eq!(
            result.by_type.get("ASSET").unwrap().total_balance,
            Units::from_f64(2000.0)
        );
        // Market 1500 - cost 1000.
        assert_eq!(result.unrealized_gains, Units::from_f64(500.0));
        assert_eq!(result.missing_prices.len(), 1);
        assert_eq!(result.missing_prices[0].mnemonic, "XYZ");

        let (_, subtree, _) = fetch_children_and_subtree(&conn, "assets").unwrap();
        assert_eq!(subtree.unwrap().balance, Units::from_f64(2000.0));
    }

    /// A holding no source lists (XYZ) is valued from a manual price, now
    /// and on the balance sheet, and stops counting as missing a price.
    #[test]
    fn manual_prices_value_holdings_no_source_lists() {
        let conn = setup_investments();
        crate::manual_prices::set_manual_prices_only_inner(&conn, "c-xyz", true).unwrap();
        crate::manual_prices::save_manual_price_inner(
            &conn,
            crate::manual_prices::ManualPriceInput {
                commodity_guid: "c-xyz".to_string(),
                guid: None,
                date: "2024-02-20".to_string(),
                price: "16".to_string(),
            },
        )
        .unwrap();

        // Cash 500 + AAPL 1500 + 5 XYZ at 16.
        let now = fetch_accounts_inner(&conn).unwrap();
        assert_eq!(
            now.by_type.get("ASSET").unwrap().total_balance,
            Units::from_f64(2080.0)
        );
        assert!(now.missing_prices.is_empty());
        // Market 80 - cost 700 for XYZ, 1500 - 1000 for AAPL.
        assert_eq!(now.unrealized_gains, Units::from_f64(-120.0));

        let sheet = fetch_balance_sheet_inner(
            &conn,
            BalanceSheetInput {
                as_of: Some("2024-02-25".into()),
                compare_to: None,
            },
        )
        .unwrap();
        // 25 Feb: cash 500 + AAPL at its only price, from March (150) + XYZ 80.
        assert_eq!(
            sheet.current.by_type.get("ASSET").unwrap().total_balance,
            Units::from_f64(2080.0)
        );
        assert!(sheet.current.missing_prices.is_empty());
    }

    #[test]
    fn balance_sheet_values_each_date_with_its_own_splits_and_prices() {
        let conn = setup_investments();
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('c-aapl-2024-02-10', 'c-aapl', 'c-eur', 12000, 100, '2024-02-10')",
            [],
        )
        .unwrap();
        let sheet = fetch_balance_sheet_inner(
            &conn,
            BalanceSheetInput {
                as_of: Some("2024-02-20".into()),
                compare_to: Some("2024-01-31".into()),
            },
        )
        .unwrap();

        // 20 Feb: cash 500 + 10 AAPL at the 10 Feb price (120); XYZ unpriced.
        assert_eq!(sheet.as_of, "2024-02-20");
        let asset = |r: &AccountsResult| r.by_type.get("ASSET").unwrap().total_balance;
        assert_eq!(asset(&sheet.current), Units::from_f64(1700.0));
        assert_eq!(sheet.current.unrealized_gains, Units::from_f64(200.0));
        // 31 Jan: only the cash deposit had happened.
        let compare = sheet.compare.unwrap();
        assert_eq!(sheet.compare_to.as_deref(), Some("2024-01-31"));
        assert_eq!(asset(&compare), Units::from_f64(500.0));
        assert!(compare.missing_prices.is_empty());
        // No date: today, latest price (150).
        let today = fetch_balance_sheet_inner(
            &conn,
            BalanceSheetInput {
                as_of: None,
                compare_to: None,
            },
        )
        .unwrap();
        assert_eq!(asset(&today.current), Units::from_f64(2000.0));
        assert!(today.compare.is_none());
    }

    #[test]
    fn balance_sheet_never_shows_future_transactions() {
        let conn = setup_investments();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-future', '2999-01-01')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-future', 't-future', 'checking', 1000000, 10000000000)",
            [],
        )
        .unwrap();
        let sheet = fetch_balance_sheet_inner(
            &conn,
            BalanceSheetInput {
                as_of: Some("2999-12-31".into()),
                compare_to: None,
            },
        )
        .unwrap();
        let checking = sheet.current.trees[0]
            .children
            .iter()
            .find(|c| c.guid == "checking")
            .unwrap();
        assert_eq!(checking.balance, Units::from_f64(500.0));
    }

    #[test]
    fn balance_sheet_rejects_malformed_dates() {
        let conn = setup_investments();
        let err = fetch_balance_sheet_inner(
            &conn,
            BalanceSheetInput {
                as_of: Some("2024-13-01".into()),
                compare_to: None,
            },
        )
        .unwrap_err();
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[test]
    fn nav_roots_resolve_one_account_per_category() {
        let conn = setup_investments();
        let roots = nav_roots_inner(&conn).unwrap();
        assert_eq!(roots.len(), 5);

        let asset = roots.iter().find(|r| r.category == "ASSET").unwrap();
        assert_eq!(asset.name.as_deref(), Some("Assets"));
        assert_eq!(asset.guid.as_deref(), Some("assets"));

        // Categories the book doesn't cover stay represented but unresolved.
        let equity = roots.iter().find(|r| r.category == "EQUITY").unwrap();
        assert!(equity.guid.is_none());
    }

    #[test]
    fn nav_roots_prefer_canonical_name() {
        let conn = setup_investments();
        // A non-canonical top-level ASSET account that sorts before "Assets".
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('investments', 'A Investments', 'ASSET', 'root', 1, 'c-eur')",
            [],
        )
        .unwrap();

        let roots = nav_roots_inner(&conn).unwrap();
        let asset = roots.iter().find(|r| r.category == "ASSET").unwrap();
        assert_eq!(asset.guid.as_deref(), Some("assets"));
    }

    #[test]
    fn account_list_returns_metadata_tree_without_root() {
        let conn = setup_investments();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('bare', 'Bare Placeholder', 'EXPENSE', 'root', 1, NULL)",
            [],
        )
        .unwrap();

        let list = fetch_account_list_inner(&conn).unwrap();
        assert_eq!(list.total_accounts, 5);
        assert_eq!(list.trees.len(), 2);
        assert_eq!(list.trees[0].guid, "assets");
        assert_eq!(list.trees[0].children.len(), 3);
        assert_eq!(list.trees[1].guid, "bare");
        assert_eq!(list.trees[1].commodity, None);
    }

    #[test]
    fn balance_sheet_single_pass_handles_now_and_reversed_compare_dates() {
        let conn = setup_investments();
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('c-aapl-2024-02-10', 'c-aapl', 'c-eur', 12000, 100, '2024-02-10')",
            [],
        )
        .unwrap();

        // as_of = None (now: 2000) compared to 2024-02-20 (1700).
        let now_vs_feb = fetch_balance_sheet_inner(
            &conn,
            BalanceSheetInput {
                as_of: None,
                compare_to: Some("2024-02-20".into()),
            },
        )
        .unwrap();
        let asset = |r: &AccountsResult| r.by_type.get("ASSET").unwrap().total_balance;
        assert_eq!(asset(&now_vs_feb.current), Units::from_f64(2000.0));
        assert_eq!(
            asset(now_vs_feb.compare.as_ref().unwrap()),
            Units::from_f64(1700.0)
        );

        // Reversed dates: as_of earlier than compare_to (MAX(c1, c2) covers both).
        let jan_vs_feb = fetch_balance_sheet_inner(
            &conn,
            BalanceSheetInput {
                as_of: Some("2024-01-31".into()),
                compare_to: Some("2024-02-20".into()),
            },
        )
        .unwrap();
        assert_eq!(asset(&jan_vs_feb.current), Units::from_f64(500.0));
        assert_eq!(
            asset(jan_vs_feb.compare.as_ref().unwrap()),
            Units::from_f64(1700.0)
        );
    }

    #[test]
    fn scoped_children_and_subtree_handles_non_placeholder_parent() {
        let conn = setup_investments();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('sub-chk', 'Sub Checking', 'BANK', 'checking', 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-sub', '2024-01-20')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-sub', 't-sub', 'sub-chk', 1000000, 10000000000)",
            [],
        )
        .unwrap();

        let (children, subtree, parent) = fetch_children_and_subtree(&conn, "sub-chk").unwrap();
        assert!(children.is_empty());
        assert_eq!(subtree.unwrap().balance, Units::from_f64(100.0));
        let parent = parent.unwrap();
        assert_eq!(parent.guid, "checking");
        // Non-placeholder parent keeps its own direct splits (500), not rolled up.
        assert_eq!(parent.balance, Units::from_f64(500.0));
    }
}
