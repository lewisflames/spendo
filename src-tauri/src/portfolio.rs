use chrono::{NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tauri::State;

use crate::db::{run_blocking, with_tx_err, AppError, AppState};
use crate::dividends;
use crate::fx;
use crate::lots;
use crate::manual_prices;
use crate::prices::{
    get_cached_price_maps, get_last_refresh_timestamp, get_price_history, latest_quote_currencies,
    list_commodities, PriceHistoryEntry, DAY_PRICES,
};
use crate::settings;
use crate::sql;
use crate::utils;

/// Approximate number of points targeted when sampling the portfolio value trend.
const TREND_SAMPLE_TARGET: i64 = 180;

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HoldingAccount {
    pub account_guid: String,
    pub account_name: String,
    pub account_description: Option<String>,
    pub account_code: Option<String>,
    pub shares: f64,
    pub cost_basis: f64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioHolding {
    pub commodity_guid: String,
    pub mnemonic: String,
    pub full_name: Option<String>,
    pub namespace: String,
    pub shares: f64,
    /// Net cash invested: buys minus sale proceeds, fees excluded.
    pub cost_basis: f64,
    /// Basis of the shares still held (lot engine, fees included).
    pub open_cost_basis: f64,
    pub market_value: f64,
    /// `open_cost_basis` per open share.
    pub avg_cost_per_share: f64,
    pub gain_loss: f64,
    /// Market value minus open basis; `None` for unpriced open positions.
    pub unrealized_gain: Option<f64>,
    /// Proceeds minus matched basis over every sale, fees included.
    pub realized_gain: f64,
    /// Dividends received, net of withholding.
    pub dividends: f64,
    /// Unrealized + realized + dividends; `None` when unrealized is.
    pub total_return: Option<f64>,
    pub basis_warning: Option<String>,
    pub xirr: Option<f64>,
    pub allocation_pct: f64,
    pub price: Option<f64>,
    pub prev_price: Option<f64>,
    pub price_date: Option<String>,
    pub accounts: Vec<HoldingAccount>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioValuePoint {
    pub date: String,
    pub market_value: f64,
    pub cost_basis: f64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioData {
    pub total_market_value: f64,
    pub total_cost_basis: f64,
    pub total_gain_loss: f64,
    pub total_open_cost_basis: f64,
    /// Sum over priced holdings only.
    pub total_unrealized_gain: f64,
    pub total_realized_gain: f64,
    pub total_dividends: f64,
    pub total_return: f64,
    pub total_xirr: Option<f64>,
    pub last_refreshed: Option<String>,
    pub holdings: Vec<PortfolioHolding>,
    pub value_trend: Vec<PortfolioValuePoint>,
}

/// Saved rebalance target for one commodity. Book-scoped user config like
/// `import_rules`.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AllocationTarget {
    pub commodity_guid: String,
    pub target_pct: f64,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AllocationTargetInput {
    pub commodity_guid: String,
    pub target_pct: f64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HoldingTransaction {
    pub guid: String,
    pub post_date: String,
    pub description: Option<String>,
    pub num: Option<String>,
    pub notes: Option<String>,
    pub account_name: String,
    pub account_description: Option<String>,
    pub account_code: Option<String>,
    pub shares_delta: f64,
    pub value_delta: f64,
    /// Cumulative share balance after this transaction (ascending date order),
    /// so paged newest-first rows still carry a globally correct balance.
    pub running_shares: f64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenLot {
    pub acquired: String,
    pub shares: f64,
    pub basis: f64,
    /// `None` while the holding has no price.
    pub market_value: Option<f64>,
    pub unrealized_gain: Option<f64>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RealizedGainRow {
    pub date: String,
    pub commodity_guid: String,
    pub mnemonic: String,
    pub full_name: Option<String>,
    /// `None` for average-cost sales and shares sold beyond what was held.
    pub acquired: Option<String>,
    pub shares: f64,
    pub proceeds: f64,
    pub basis: f64,
    pub gain: f64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RealizedGainsReport {
    pub year: i32,
    /// Sale date order; one row per lot a sale consumed.
    pub rows: Vec<RealizedGainRow>,
    pub total_proceeds: f64,
    pub total_basis: f64,
    pub total_gains: f64,
    pub total_losses: f64,
    pub net_gain: f64,
    /// Dividends received in the year, net of withholding.
    pub dividends: f64,
    /// Years with a sale or a dividend, ascending.
    pub years: Vec<i32>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HoldingDividend {
    pub tx_guid: String,
    pub post_date: String,
    pub description: Option<String>,
    pub amount: f64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HoldingDetail {
    pub holding: PortfolioHolding,
    /// Newest first, in the report currency.
    pub dividend_history: Vec<HoldingDividend>,
    /// Income accounts linked to this holding in `dividend_links`.
    pub dividend_accounts: Vec<dividends::DividendAccount>,
    /// Lots still held, oldest first.
    pub open_lots: Vec<OpenLot>,
    pub price_history: Vec<PriceHistoryEntry>,
    /// Priced by hand only: a refresh skips it (`manual_price_commodities`).
    pub manual_prices_only: bool,
    pub value_trend: Vec<PortfolioValuePoint>,
    pub transactions: Vec<HoldingTransaction>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub total_pages: i64,
}

struct HoldingSplit {
    commodity_guid: String,
    mnemonic: String,
    full_name: Option<String>,
    namespace: String,
    account_guid: String,
    account_name: String,
    account_description: Option<String>,
    account_code: Option<String>,
    shares: f64,
    cost: f64,
}

struct SplitEvent {
    commodity_guid: String,
    post_date: String,
    shares_delta: f64,
    cost_delta: f64,
}

struct PriceEvent {
    commodity_guid: String,
    date: String,
    price: f64,
    quote: String,
}

/// Commodity GUIDs that have at least one stored price row.
fn priced_commodity_guids(conn: &Connection) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn.prepare("SELECT DISTINCT commodity_guid FROM prices")?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>();
    rows.map_err(AppError::from)
}

/// Aggregated investment-account splits grouped by (commodity, account),
/// optionally restricted to a single commodity GUID.
fn load_holding_splits(
    conn: &Connection,
    filter: Option<&str>,
) -> Result<Vec<HoldingSplit>, AppError> {
    let mut sql = format!(
        "SELECT a.commodity_guid, c.mnemonic, c.fullname, c.namespace,
				s.account_guid, a.name AS account_name, a.description AS account_description,
				a.code AS account_code,
				SUM({}) AS shares,
				SUM({}) AS cost
		 FROM splits s
		 JOIN accounts a ON a.guid = s.account_guid
		 JOIN commodities c ON c.guid = a.commodity_guid
		 JOIN transactions t ON t.guid = s.tx_guid
		 WHERE a.account_type IN ({})
		   AND a.placeholder = 0
		   AND {}",
        utils::QUANTITY_AMOUNT,
        utils::RAW_AMOUNT,
        utils::investment_types_sql(),
        utils::VISIBLE_TX_FILTER
    );
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(g) = filter {
        sql.push_str(" AND a.commodity_guid = ?1");
        params.push(Box::new(g.to_string()));
    }
    sql.push_str(" GROUP BY a.commodity_guid, s.account_guid ORDER BY c.mnemonic");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(sql::param_refs(&params).as_slice(), |row| {
            Ok(HoldingSplit {
                commodity_guid: row.get(0)?,
                mnemonic: row.get(1)?,
                full_name: row.get(2)?,
                namespace: row.get(3)?,
                account_guid: row.get(4)?,
                account_name: row.get(5)?,
                account_description: row.get(6)?,
                account_code: row.get(7)?,
                shares: row.get(8)?,
                cost: row.get(9)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

#[derive(Clone)]
struct CommodityMeta {
    mnemonic: String,
    full_name: Option<String>,
    namespace: String,
}

struct CommodityGroup {
    mnemonic: String,
    full_name: Option<String>,
    namespace: String,
    total_shares: f64,
    total_cost: f64,
    accounts: Vec<HoldingAccount>,
}

/// Commodity metadata plus the GUID sets used to seed the holding groups.
struct HoldingUniverse {
    meta_by_guid: HashMap<String, CommodityMeta>,
    with_splits: HashSet<String>,
    priced: HashSet<String>,
}

/// Build one entry per tracked commodity: every non-currency commodity that has
/// either splits in investment accounts or at least one stored price. Commodities
/// without positions surface as zero-share rows so sold-out / watch-only
/// securities remain visible (and their price history reachable).
fn build_holdings(
    conn: &Connection,
    filter: Option<&str>,
) -> Result<Vec<PortfolioHolding>, AppError> {
    let rows = load_holding_splits(conn, filter)?;
    let universe = resolve_holding_universe(conn, &rows, filter)?;
    let commodity_map = build_commodity_groups(conn, &rows, &universe)?;
    value_commodity_groups(conn, commodity_map)
}

/// Universe of displayable commodities. When filtering for one GUID, the
/// split row itself carries the metadata; otherwise enumerate the book.
fn resolve_holding_universe(
    conn: &Connection,
    rows: &[HoldingSplit],
    filter: Option<&str>,
) -> Result<HoldingUniverse, AppError> {
    let mut meta_by_guid: HashMap<String, CommodityMeta> = HashMap::new();
    let mut with_splits: HashSet<String> = HashSet::new();
    for r in rows {
        with_splits.insert(r.commodity_guid.clone());
        meta_by_guid
            .entry(r.commodity_guid.clone())
            .or_insert_with(|| CommodityMeta {
                mnemonic: r.mnemonic.clone(),
                full_name: r.full_name.clone(),
                namespace: r.namespace.clone(),
            });
    }
    if let Some(guid) = filter {
        // Filtered mode starts from a single GUID that may have no splits at
        // all, so its metadata comes straight from the commodities table.
        let meta: CommodityMeta = conn
            .query_row(
                "SELECT mnemonic, fullname, namespace FROM commodities WHERE guid = ?1",
                [guid],
                |row| {
                    Ok(CommodityMeta {
                        mnemonic: row.get(0)?,
                        full_name: row.get(1)?,
                        namespace: row.get(2)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("Commodity not found: {guid}")))?;
        meta_by_guid.insert(guid.to_string(), meta);
    } else {
        for c in list_commodities(conn)? {
            meta_by_guid
                .entry(c.guid.clone())
                .or_insert_with(|| CommodityMeta {
                    mnemonic: c.mnemonic,
                    full_name: c.full_name,
                    namespace: c.namespace,
                });
        }
    }

    let priced = priced_commodity_guids(conn)?;

    Ok(HoldingUniverse {
        meta_by_guid,
        with_splits,
        priced,
    })
}

/// Seed one group per displayable commodity and fold each split row into its
/// group, converting cost to the report currency.
fn build_commodity_groups(
    conn: &Connection,
    rows: &[HoldingSplit],
    universe: &HoldingUniverse,
) -> Result<HashMap<String, CommodityGroup>, AppError> {
    let report_currency = fx::report_currency_or_empty(conn)?;
    let fx_map = fx::get_fx_map(conn, None)?;
    // Cost-basis currency per commodity: its latest price quote currency.
    let quote_currencies = latest_quote_currencies(conn)?;

    let mut commodity_map: HashMap<String, CommodityGroup> = HashMap::new();

    // Seed groups: everything with splits, plus priced-only commodities.
    for guid in universe.meta_by_guid.keys() {
        if !universe.with_splits.contains(guid) && !universe.priced.contains(guid) {
            continue;
        }
        let meta = &universe.meta_by_guid[guid];
        commodity_map.insert(
            guid.clone(),
            CommodityGroup {
                mnemonic: meta.mnemonic.clone(),
                full_name: meta.full_name.clone(),
                namespace: meta.namespace.clone(),
                total_shares: 0.0,
                total_cost: 0.0,
                accounts: vec![],
            },
        );
    }

    for r in rows {
        let quote_currency = quote_currencies
            .get(&r.commodity_guid)
            .cloned()
            .unwrap_or_else(|| report_currency.clone());
        let cost_converted = fx::convert(r.cost, &quote_currency, &report_currency, &fx_map);
        let entry = commodity_map
            .entry(r.commodity_guid.clone())
            .or_insert_with(|| CommodityGroup {
                mnemonic: r.mnemonic.clone(),
                full_name: r.full_name.clone(),
                namespace: r.namespace.clone(),
                total_shares: 0.0,
                total_cost: 0.0,
                accounts: vec![],
            });
        entry.total_shares += r.shares;
        entry.total_cost += cost_converted;
        entry.accounts.push(HoldingAccount {
            account_guid: r.account_guid.clone(),
            account_name: r.account_name.clone(),
            account_description: r.account_description.clone(),
            account_code: r.account_code.clone(),
            shares: r.shares,
            cost_basis: cost_converted,
        });
    }

    Ok(commodity_map)
}

/// Valuation pass: value each group at its latest cached price and derive the
/// per-holding metrics (allocation is finalized later by `finalize_totals`).
fn value_commodity_groups(
    conn: &Connection,
    commodity_map: HashMap<String, CommodityGroup>,
) -> Result<Vec<PortfolioHolding>, AppError> {
    let (prices_with_date_map, prev_prices_map) = get_cached_price_maps(conn)?;

    let holdings: Vec<PortfolioHolding> = commodity_map
        .into_iter()
        .map(|(guid, group)| {
            let price_info = prices_with_date_map.get(&guid);
            let price = price_info.map(|p| p.0);
            let price_date = price_info.map(|p| p.1.clone());
            let prev_price = prev_prices_map
                .get(&guid)
                .map(|p| p.0)
                .filter(|_| price.is_some());
            let market_value = group.total_shares * price.unwrap_or(0.0);
            let gain_loss = market_value - group.total_cost;

            PortfolioHolding {
                commodity_guid: guid,
                mnemonic: group.mnemonic,
                full_name: group.full_name,
                namespace: group.namespace,
                shares: group.total_shares,
                cost_basis: group.total_cost,
                // Return fields are filled by `attach_returns` once dated
                // events are loaded.
                open_cost_basis: 0.0,
                market_value,
                avg_cost_per_share: 0.0,
                gain_loss,
                unrealized_gain: None,
                realized_gain: 0.0,
                dividends: 0.0,
                total_return: None,
                basis_warning: None,
                xirr: None,
                allocation_pct: 0.0,
                price,
                prev_price,
                price_date,
                accounts: group.accounts,
            }
        })
        .collect();

    Ok(holdings)
}

fn build_value_trend(
    conn: &Connection,
    filter: Option<&str>,
) -> Result<Vec<PortfolioValuePoint>, AppError> {
    let inputs = load_trend_inputs(conn, filter)?;
    if inputs.events.is_empty() {
        return Ok(vec![]);
    }
    let first_date_str = inputs.events[0].post_date.get(..10).ok_or_else(|| {
        AppError::Validation(format!(
            "Invalid first date: {}",
            inputs.events[0].post_date
        ))
    })?;
    let first_date = NaiveDate::parse_from_str(first_date_str, "%Y-%m-%d")
        .map_err(|e| AppError::Validation(format!("Invalid first date: {e}")))?;
    let end_date = Utc::now().date_naive();
    accumulate_trend(&inputs, sample_trend_dates(first_date, end_date))
}

/// Ordered inputs for the value trend: dated split/price events plus the maps
/// to value them in the report currency.
struct TrendInputs {
    events: Vec<SplitEvent>,
    price_events: Vec<PriceEvent>,
    fx_history: fx::FxHistory,
    report_currency: String,
    guid_to_quote: HashMap<String, String>,
}

fn load_trend_inputs(conn: &Connection, filter: Option<&str>) -> Result<TrendInputs, AppError> {
    // Load split events ordered by date (optionally one commodity only)
    let mut events_sql = format!(
        "SELECT a.commodity_guid, t.post_date,
				{} AS shares_delta,
				{} AS cost_delta
		 FROM splits s
		 JOIN accounts a ON a.guid = s.account_guid
		 JOIN transactions t ON t.guid = s.tx_guid
		 WHERE a.account_type IN ({})
		   AND a.placeholder = 0
		   AND {}",
        utils::QUANTITY_AMOUNT,
        utils::RAW_AMOUNT,
        utils::investment_types_sql(),
        utils::VISIBLE_TX_FILTER
    );
    let mut event_params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(g) = filter {
        events_sql.push_str(" AND a.commodity_guid = ?1");
        event_params.push(Box::new(g.to_string()));
    }
    events_sql.push_str(" ORDER BY t.post_date ASC");

    let mut stmt = conn.prepare(&events_sql)?;
    let events: Vec<SplitEvent> = stmt
        .query_map(sql::param_refs(&event_params).as_slice(), |row| {
            Ok(SplitEvent {
                commodity_guid: row.get(0)?,
                post_date: row.get(1)?,
                shares_delta: row.get(2)?,
                cost_delta: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    // Load price records ordered by date (with their quote currency), one per
    // day (a manual price over a fetched one, `DAY_PRICES`). Keyed by
    // commodity GUID: mnemonics can repeat across namespaces, so the trend must
    // never collapse two commodities onto one price.
    let mut prices_sql = format!(
        "SELECT p.commodity_guid, p.date,
				{} as price,
				cur.mnemonic as quote
		 FROM {} p
		 JOIN commodities c ON c.guid = p.commodity_guid
		 JOIN commodities cur ON cur.guid = p.currency_guid
		 WHERE c.namespace != 'CURRENCY'",
        utils::PRICE_AMOUNT,
        DAY_PRICES
    );
    let mut price_params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(g) = filter {
        prices_sql.push_str(" AND p.commodity_guid = ?1");
        price_params.push(Box::new(g.to_string()));
    }
    prices_sql.push_str(" ORDER BY p.date ASC");

    let mut price_stmt = conn.prepare(&prices_sql)?;
    let price_events: Vec<PriceEvent> = price_stmt
        .query_map(sql::param_refs(&price_params).as_slice(), |row| {
            Ok(PriceEvent {
                commodity_guid: row.get(0)?,
                date: row.get(1)?,
                price: row.get(2)?,
                quote: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    // FX rate history per currency (quoted in the report currency), for normalizing
    // prices and cost basis per date. Same source `account_detail.rs` uses.
    let report_currency = fx::report_currency_or_empty(conn)?;
    let fx_history = fx::FxHistory::load(conn)?;

    // Get commodity_guid → mnemonic for market value computation
    let mut guid_sql = format!(
        "SELECT a.commodity_guid, c.mnemonic
		 FROM accounts a
		 JOIN commodities c ON c.guid = a.commodity_guid
		 WHERE a.account_type IN ({}) AND a.placeholder = 0",
        utils::investment_types_sql()
    );
    let mut guid_params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(g) = filter {
        guid_sql.push_str(" AND a.commodity_guid = ?1");
        guid_params.push(Box::new(g.to_string()));
    }

    let mut guid_stmt = conn.prepare(&guid_sql)?;
    let mut guid_to_mnemonic: HashMap<String, String> = HashMap::new();
    let mappings: Vec<(String, String)> = guid_stmt
        .query_map(sql::param_refs(&guid_params).as_slice(), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (guid, mnemonic) in mappings {
        guid_to_mnemonic.insert(guid, mnemonic);
    }

    // Cost-basis currency per commodity (its price quote currency)
    let quote_currencies = latest_quote_currencies(conn)?;
    let mut guid_to_quote: HashMap<String, String> = HashMap::new();
    for guid in guid_to_mnemonic.keys() {
        let quote = quote_currencies
            .get(guid)
            .cloned()
            .unwrap_or_else(|| report_currency.clone());
        guid_to_quote.insert(guid.clone(), quote);
    }

    Ok(TrendInputs {
        events,
        price_events,
        fx_history,
        report_currency,
        guid_to_quote,
    })
}

/// Sample long histories instead of emitting one point per day: the per-day
/// work is O(commodities) but the unbounded payload dominates. Always ends at
/// `end` so the trend stops at the current value.
fn sample_trend_dates(first: NaiveDate, end: NaiveDate) -> Vec<NaiveDate> {
    let total_days = (end - first).num_days().max(0);
    let stride = i64::max(
        1,
        (total_days as f64 / TREND_SAMPLE_TARGET as f64).ceil() as i64,
    );

    let mut sample_dates: Vec<NaiveDate> = Vec::new();
    let mut cursor = first;
    while cursor <= end {
        sample_dates.push(cursor);
        cursor += chrono::Duration::days(stride);
    }
    // Always include today so the trend ends at the current value.
    if sample_dates.last().copied() != Some(end) {
        sample_dates.push(end);
    }
    sample_dates
}

/// Walk the sampled dates, advancing splits/prices and valuing the running
/// position in the report currency per date.
fn accumulate_trend(
    inputs: &TrendInputs,
    sample_dates: Vec<NaiveDate>,
) -> Result<Vec<PortfolioValuePoint>, AppError> {
    let events = &inputs.events;
    let price_events = &inputs.price_events;
    let fx_history = &inputs.fx_history;
    let report_currency = inputs.report_currency.as_str();
    let guid_to_quote = &inputs.guid_to_quote;

    let mut running_shares: HashMap<String, f64> = HashMap::new();
    let mut running_cost: HashMap<String, f64> = HashMap::new();
    let mut running_prices: HashMap<String, f64> = HashMap::new();
    let mut event_idx: usize = 0;
    let mut price_idx: usize = 0;
    let mut trend: Vec<PortfolioValuePoint> = vec![];

    for day in sample_dates {
        let date_str = day.format("%Y-%m-%d").to_string();

        // Advance splits on or before this date (cost accumulates in the
        // commodity's own quote currency)
        while event_idx < events.len() {
            let prefix = events[event_idx].post_date.get(..10).ok_or_else(|| {
                AppError::Validation(format!(
                    "Invalid post_date: {}",
                    events[event_idx].post_date
                ))
            })?;
            if prefix > date_str.as_str() {
                break;
            }
            let e = &events[event_idx];
            *running_shares
                .entry(e.commodity_guid.clone())
                .or_insert(0.0) += e.shares_delta;
            *running_cost.entry(e.commodity_guid.clone()).or_insert(0.0) += e.cost_delta;
            event_idx += 1;
        }

        // FX rates effective on this date
        let fx_at = fx_history.map_for_date(&date_str);

        // Advance prices on or before this date, normalized to the report
        // currency. Compare day prefixes: stored price dates may carry a time.
        while price_idx < price_events.len() {
            let p = &price_events[price_idx];
            let price_day = p.date.get(..10).unwrap_or(p.date.as_str());
            if price_day > date_str.as_str() {
                break;
            }
            let rate = if p.quote == report_currency {
                1.0
            } else {
                fx_at.get(&p.quote).copied().unwrap_or(1.0)
            };
            running_prices.insert(p.commodity_guid.clone(), p.price * rate);
            price_idx += 1;
        }

        // Compute market value (report currency)
        let mut market_value = 0.0;
        for (guid, shares) in &running_shares {
            if *shares == 0.0 {
                continue;
            }
            let price = running_prices.get(guid).copied().unwrap_or(0.0);
            market_value += shares * price;
        }

        // Cost basis converted to the report currency at this date's FX
        let cost_basis: f64 = running_cost
            .iter()
            .map(|(guid, cost)| {
                let quote = guid_to_quote.get(guid).map(|q| q.as_str()).unwrap_or("");
                let rate = if quote == report_currency {
                    1.0
                } else {
                    fx_at.get(quote).copied().unwrap_or(1.0)
                };
                cost * rate
            })
            .sum();

        trend.push(PortfolioValuePoint {
            date: date_str,
            market_value,
            cost_basis,
        });
    }

    Ok(trend)
}

/// Dust below which cash flows and terminal values are ignored for XIRR
/// (matches the display-level zero snap in `format.svelte.ts`).
const XIRR_DUST: f64 = 0.005;

/// Net share moves below this don't count as a trade when sharing out fees
/// or computing average cost.
const SHARE_DUST: f64 = 1e-9;

/// Dated inputs for XIRR and the lot engine: one event per transaction and
/// commodity, plus the maps to value them in the report currency at each
/// event's own date.
struct ReturnInputs {
    events: Vec<SplitEvent>,
    dividends: Vec<dividends::DividendEvent>,
    fx_history: fx::FxHistory,
    report_currency: String,
    guid_to_quote: HashMap<String, String>,
}

/// Investment events netted per (transaction, commodity), so moving shares
/// between accounts nets out, with the transaction's expense splits (fees)
/// added to the cost of its trades. Fees are shared across a transaction's
/// trades by traded value. The fee split needs every commodity in the
/// transaction, so events load unfiltered and `filter` applies afterwards.
fn load_return_inputs(conn: &Connection, filter: Option<&str>) -> Result<ReturnInputs, AppError> {
    let events_sql = format!(
        "SELECT a.commodity_guid, t.guid, t.post_date,
				SUM({}) AS shares_delta,
				SUM({}) AS cost_delta
		 FROM splits s
		 JOIN accounts a ON a.guid = s.account_guid
		 JOIN transactions t ON t.guid = s.tx_guid
		 WHERE a.account_type IN ({})
		   AND a.placeholder = 0
		   AND {}
		 GROUP BY t.guid, a.commodity_guid
		 ORDER BY t.post_date ASC, t.guid ASC",
        utils::QUANTITY_AMOUNT,
        utils::RAW_AMOUNT,
        utils::investment_types_sql(),
        utils::VISIBLE_TX_FILTER
    );
    let mut stmt = conn.prepare(&events_sql)?;
    let rows: Vec<(String, SplitEvent)> = stmt
        .query_map([], |row| {
            Ok((
                row.get(1)?,
                SplitEvent {
                    commodity_guid: row.get(0)?,
                    post_date: row.get(2)?,
                    shares_delta: row.get(3)?,
                    cost_delta: row.get(4)?,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let fees_sql = format!(
        "SELECT s.tx_guid, SUM({})
		 FROM splits s
		 JOIN accounts a ON a.guid = s.account_guid
		 WHERE a.account_type = 'EXPENSE'
		   AND s.tx_guid IN (
		     SELECT s2.tx_guid FROM splits s2
		     JOIN accounts a2 ON a2.guid = s2.account_guid
		     WHERE a2.account_type IN ({}) AND a2.placeholder = 0
		   )
		 GROUP BY s.tx_guid",
        utils::RAW_AMOUNT,
        utils::investment_types_sql()
    );
    let mut fee_stmt = conn.prepare(&fees_sql)?;
    let mut fees: HashMap<String, f64> = fee_stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<HashMap<_, _>, _>>()?;

    let legs: Vec<dividends::TradeLeg> = rows
        .iter()
        .map(|(tx, e)| dividends::TradeLeg {
            tx_guid: tx.clone(),
            commodity_guid: e.commodity_guid.clone(),
            shares: e.shares_delta,
            value: e.cost_delta,
        })
        .collect();
    let mut dividends = dividends::detect(conn, &legs)?;
    // A dividend's expenses are withholding, already netted from the
    // dividend, not a cost of the shares it reinvests.
    let dividend_txs: HashSet<&str> = dividends.iter().map(|d| d.tx_guid.as_str()).collect();
    fees.retain(|tx, _| !dividend_txs.contains(tx.as_str()));
    dividends.retain(|d| filter.is_none_or(|g| d.commodity_guid == g));

    let events = allocate_fees(rows, &fees)
        .into_iter()
        .filter(|e| filter.is_none_or(|g| e.commodity_guid == g))
        .collect();

    let report_currency = fx::report_currency_or_empty(conn)?;
    let fx_history = fx::FxHistory::load(conn)?;

    // Cost-basis currency per commodity: its latest price quote currency.
    let mut guid_sql = format!(
        "SELECT DISTINCT a.commodity_guid
		 FROM accounts a
		 WHERE a.account_type IN ({}) AND a.placeholder = 0",
        utils::investment_types_sql()
    );
    let mut guid_params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(g) = filter {
        guid_sql.push_str(" AND a.commodity_guid = ?1");
        guid_params.push(Box::new(g.to_string()));
    }
    let mut guid_stmt = conn.prepare(&guid_sql)?;
    let guids: Vec<String> = guid_stmt
        .query_map(sql::param_refs(&guid_params).as_slice(), |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;

    let quote_currencies = latest_quote_currencies(conn)?;
    let mut guid_to_quote: HashMap<String, String> = HashMap::new();
    for guid in guids {
        let quote = quote_currencies
            .get(&guid)
            .cloned()
            .unwrap_or_else(|| report_currency.clone());
        guid_to_quote.insert(guid, quote);
    }

    Ok(ReturnInputs {
        events,
        dividends,
        fx_history,
        report_currency,
        guid_to_quote,
    })
}

/// Fold each transaction's fee into the cost of its trades (events that move
/// shares), weighted by traded value. `rows` arrive grouped by transaction.
fn allocate_fees(rows: Vec<(String, SplitEvent)>, fees: &HashMap<String, f64>) -> Vec<SplitEvent> {
    let mut events = Vec::with_capacity(rows.len());
    let mut start = 0;
    while start < rows.len() {
        let tx = rows[start].0.clone();
        let end = start + rows[start..].iter().take_while(|(t, _)| *t == tx).count();
        let fee = fees.get(&tx).copied().unwrap_or(0.0);
        let group = &rows[start..end];
        let is_trade = |e: &SplitEvent| e.shares_delta.abs() >= SHARE_DUST;
        let trades = group.iter().filter(|(_, e)| is_trade(e)).count();
        let weight: f64 = group
            .iter()
            .filter(|(_, e)| is_trade(e))
            .map(|(_, e)| e.cost_delta.abs())
            .sum();
        for (_, e) in group {
            let share = if fee == 0.0 || !is_trade(e) {
                0.0
            } else if weight > 0.0 {
                fee * e.cost_delta.abs() / weight
            } else {
                fee / trades as f64
            };
            events.push(SplitEvent {
                commodity_guid: e.commodity_guid.clone(),
                post_date: e.post_date.clone(),
                shares_delta: e.shares_delta,
                cost_delta: e.cost_delta + share,
            });
        }
        start = end;
    }
    events
}

/// Rate converting a commodity's quote currency to the report currency on
/// `date` (1.0 when they match or no rate is known).
fn quote_rate(inputs: &ReturnInputs, commodity_guid: &str, date: &str) -> f64 {
    let quote = inputs
        .guid_to_quote
        .get(commodity_guid)
        .map(|s| s.as_str())
        .unwrap_or(&inputs.report_currency);
    if quote == inputs.report_currency {
        return 1.0;
    }
    inputs
        .fx_history
        .map_for_date(date)
        .get(quote)
        .copied()
        .unwrap_or(1.0)
}

/// Annualized money-weighted return, percent scale (like `fmtPct`), for
/// irregular dated cash flows. `None` when undefined: fewer than two flows,
/// no sign change, all flows on one date, or no convergence.
fn xirr_percent(flows: &[(NaiveDate, f64)]) -> Option<f64> {
    if flows.len() < 2 {
        return None;
    }
    let mut sorted: Vec<(NaiveDate, f64)> = flows.to_vec();
    sorted.sort_by_key(|f| f.0);
    if !sorted.iter().any(|(_, a)| *a > 0.0) || !sorted.iter().any(|(_, a)| *a < 0.0) {
        return None;
    }
    let d0 = sorted[0].0;
    if sorted.iter().all(|(d, _)| *d == d0) {
        return None;
    }
    let years: Vec<f64> = sorted
        .iter()
        .map(|(d, _)| (*d - d0).num_days() as f64 / 365.0)
        .collect();
    let amounts: Vec<f64> = sorted.iter().map(|(_, a)| *a).collect();
    let scale: f64 = amounts.iter().map(|a| a.abs()).sum();
    let tol = 1e-9 * scale.max(1.0);

    let npv = |r: f64| -> f64 {
        let base = 1.0 + r;
        if base <= 0.0 {
            return f64::NAN;
        }
        let mut sum = 0.0;
        for (t, cf) in years.iter().zip(amounts.iter()) {
            let disc = base.powf(*t);
            if !disc.is_finite() || disc == 0.0 {
                return f64::NAN;
            }
            sum += cf / disc;
        }
        sum
    };

    // Newton–Raphson from 10%; only accept a verified root.
    let mut r: f64 = 0.1;
    for _ in 0..100 {
        let base = 1.0 + r;
        if base <= 0.0 {
            break;
        }
        let mut pv = 0.0;
        let mut deriv = 0.0;
        let mut ok = true;
        for (t, cf) in years.iter().zip(amounts.iter()) {
            let disc = base.powf(*t);
            if !disc.is_finite() || disc == 0.0 {
                ok = false;
                break;
            }
            pv += cf / disc;
            deriv += -t * cf / (disc * base);
        }
        if !ok || !pv.is_finite() || !deriv.is_finite() {
            break;
        }
        if pv.abs() <= tol {
            return Some(r * 100.0);
        }
        if deriv.abs() < 1e-12 {
            break;
        }
        let next = (r - pv / deriv).clamp(-0.999_999, 1e6);
        if !next.is_finite() {
            break;
        }
        if (next - r).abs() < 1e-12 {
            r = next;
            if npv(r).abs() <= tol * 10.0 {
                return Some(r * 100.0);
            }
            break;
        }
        r = next;
    }
    if npv(r).abs() <= tol {
        return Some(r * 100.0);
    }

    // Bisection fallback: investor outflows precede inflows, so NPV runs from
    // +inf near -100% down to the (negative) early flows at high rates.
    let mut lo = -0.9999;
    let mut hi = 10.0;
    let mut npv_lo = npv(lo);
    let mut npv_hi = npv(hi);
    for _ in 0..50 {
        if !npv_lo.is_finite() || !npv_hi.is_finite() {
            return None;
        }
        if npv_lo == 0.0 {
            return Some(lo * 100.0);
        }
        if npv_hi == 0.0 {
            return Some(hi * 100.0);
        }
        if npv_lo.signum() != npv_hi.signum() {
            break;
        }
        hi = hi * 2.0 + 1.0;
        if hi > 1e6 {
            return None;
        }
        npv_hi = npv(hi);
    }
    if !npv_lo.is_finite() || !npv_hi.is_finite() || npv_lo.signum() == npv_hi.signum() {
        return None;
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        let v = npv(mid);
        if !v.is_finite() {
            return None;
        }
        if v.abs() <= tol || (hi - lo) < 1e-12 {
            return Some(mid * 100.0);
        }
        if v.signum() == npv_lo.signum() {
            lo = mid;
            npv_lo = v;
        } else {
            hi = mid;
        }
    }
    Some(0.5 * (lo + hi) * 100.0)
}

/// Investor-signed cash flows in the report currency: buys (positive cost)
/// are outflows, sells and dividends are inflows. Converted at each flow's
/// own date.
fn cash_flows_from_events(
    inputs: &ReturnInputs,
    filter_guid: Option<&str>,
) -> Vec<(NaiveDate, f64)> {
    let mut flows = Vec::new();
    for e in &inputs.events {
        if let Some(g) = filter_guid {
            if e.commodity_guid != g {
                continue;
            }
        }
        if e.cost_delta.abs() < XIRR_DUST {
            continue;
        }
        let date_str = e.post_date.get(..10).unwrap_or("");
        let Ok(date) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
            continue;
        };
        let flow = -e.cost_delta * quote_rate(inputs, &e.commodity_guid, date_str);
        if flow.abs() < XIRR_DUST {
            continue;
        }
        flows.push((date, flow));
    }
    for d in &inputs.dividends {
        if filter_guid.is_some_and(|g| d.commodity_guid != g) {
            continue;
        }
        let Ok(date) = NaiveDate::parse_from_str(&d.post_date, "%Y-%m-%d") else {
            continue;
        };
        flows.push((
            date,
            d.amount * quote_rate(inputs, &d.commodity_guid, &d.post_date),
        ));
    }
    flows
}

/// Per-holding XIRR: flows plus terminal market value today. Unpriced open
/// positions would show a realized-only return, so they report `None`;
/// closed positions solve from realized flows alone.
fn holding_xirr(
    inputs: &ReturnInputs,
    holding: &PortfolioHolding,
    end_date: NaiveDate,
) -> Option<f64> {
    if holding.price.is_none() && holding.shares != 0.0 {
        return None;
    }
    let mut flows = cash_flows_from_events(inputs, Some(&holding.commodity_guid));
    if flows.is_empty() {
        return None;
    }
    if holding.shares == 0.0 {
        return xirr_percent(&flows);
    }
    if holding.market_value.abs() < XIRR_DUST {
        return None;
    }
    flows.push((end_date, holding.market_value));
    xirr_percent(&flows)
}

/// Portfolio-level XIRR over all flows plus total market value. Keeps the
/// conservative "unpriced = 0" convention inherited from gain/loss; unpriced
/// open rows still show a dash individually.
fn total_xirr(inputs: &ReturnInputs, total_market_value: f64, end_date: NaiveDate) -> Option<f64> {
    let mut flows = cash_flows_from_events(inputs, None);
    if flows.is_empty() {
        return None;
    }
    if total_market_value.abs() >= XIRR_DUST {
        flows.push((end_date, total_market_value));
    }
    xirr_percent(&flows)
}

/// Replay one holding's events through the lot engine, in the report
/// currency at each event's own date (so realized gains include FX moves).
fn holding_lots(
    inputs: &ReturnInputs,
    commodity_guid: &str,
    method: lots::CostMethod,
) -> lots::LotSummary {
    let events: Vec<lots::LotEvent> = inputs
        .events
        .iter()
        .filter(|e| e.commodity_guid == commodity_guid)
        .filter_map(|e| {
            let date = e.post_date.get(..10)?;
            Some(lots::LotEvent {
                date: date.to_string(),
                shares: e.shares_delta,
                cost: e.cost_delta * quote_rate(inputs, commodity_guid, date),
            })
        })
        .collect();
    lots::replay(&events, method)
}

/// One holding's dividends in the report currency at each payment's date.
fn holding_dividends<'a>(
    inputs: &'a ReturnInputs,
    commodity_guid: &'a str,
) -> impl Iterator<Item = HoldingDividend> + 'a {
    inputs
        .dividends
        .iter()
        .filter(move |d| d.commodity_guid == commodity_guid)
        .map(move |d| HoldingDividend {
            tx_guid: d.tx_guid.clone(),
            post_date: d.post_date.clone(),
            description: d.description.clone(),
            amount: d.amount * quote_rate(inputs, commodity_guid, &d.post_date),
        })
}

/// Fill the return fields (`xirr`, open basis, realized / unrealized gains,
/// average cost) that need dated events rather than aggregated splits, and
/// hand back the lots they came from.
fn attach_returns(
    holding: &mut PortfolioHolding,
    inputs: &ReturnInputs,
    method: lots::CostMethod,
    end_date: NaiveDate,
) -> lots::LotSummary {
    holding.xirr = holding_xirr(inputs, holding, end_date);
    let lots = holding_lots(inputs, &holding.commodity_guid, method);
    let open_shares = lots.open_shares();
    holding.open_cost_basis = lots.open_basis();
    holding.avg_cost_per_share = if open_shares >= SHARE_DUST {
        holding.open_cost_basis / open_shares
    } else {
        0.0
    };
    holding.realized_gain = lots.realized_gain();
    // An unpriced open position has no meaningful unrealized figure.
    holding.unrealized_gain = (holding.price.is_some() || holding.shares == 0.0)
        .then_some(holding.market_value - holding.open_cost_basis);
    holding.dividends = holding_dividends(inputs, &holding.commodity_guid)
        .map(|d| d.amount)
        .sum();
    holding.total_return = holding
        .unrealized_gain
        .map(|u| u + holding.realized_gain + holding.dividends);
    holding.basis_warning = lots.warning.clone();
    lots
}

fn finalize_totals(mut holdings: Vec<PortfolioHolding>) -> (f64, f64, f64, Vec<PortfolioHolding>) {
    let total_market_value: f64 = holdings.iter().map(|h| h.market_value).sum();
    let total_cost_basis: f64 = holdings.iter().map(|h| h.cost_basis).sum();
    let total_gain_loss = total_market_value - total_cost_basis;

    for h in &mut holdings {
        h.allocation_pct = if total_market_value != 0.0 {
            (h.market_value / total_market_value) * 100.0
        } else {
            0.0
        };
    }

    // Value desc; zero-value (closed/watch) holdings trail alphabetically.
    holdings.sort_by(|a, b| {
        b.market_value
            .partial_cmp(&a.market_value)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.mnemonic.cmp(&b.mnemonic))
    });

    (
        total_market_value,
        total_cost_basis,
        total_gain_loss,
        holdings,
    )
}

pub(crate) fn fetch_portfolio_data_inner(conn: &Connection) -> Result<PortfolioData, AppError> {
    let mut holdings = build_holdings(conn, None)?;
    let inputs = load_return_inputs(conn, None)?;
    let method = settings::cost_basis_method(conn)?;
    let end_date = Utc::now().date_naive();
    for h in holdings.iter_mut() {
        attach_returns(h, &inputs, method, end_date);
    }
    let (total_market_value, total_cost_basis, total_gain_loss, holdings) =
        finalize_totals(holdings);
    let total_xirr = total_xirr(&inputs, total_market_value, end_date);
    let total_open_cost_basis = holdings.iter().map(|h| h.open_cost_basis).sum();
    let total_unrealized_gain: f64 = holdings.iter().filter_map(|h| h.unrealized_gain).sum();
    let total_realized_gain: f64 = holdings.iter().map(|h| h.realized_gain).sum();
    let total_dividends: f64 = holdings.iter().map(|h| h.dividends).sum();
    let value_trend = build_value_trend(conn, None)?;
    let last_refreshed = get_last_refresh_timestamp(conn)?;

    Ok(PortfolioData {
        total_market_value,
        total_cost_basis,
        total_gain_loss,
        total_open_cost_basis,
        total_unrealized_gain,
        total_realized_gain,
        total_dividends,
        total_return: total_unrealized_gain + total_realized_gain + total_dividends,
        total_xirr,
        last_refreshed,
        holdings,
        value_trend,
    })
}

/// The holding's open lots valued at its current price.
fn open_lot_rows(holding: &PortfolioHolding, lots: lots::LotSummary) -> Vec<OpenLot> {
    lots.open_lots
        .into_iter()
        .map(|lot| {
            let market_value = holding.price.map(|p| p * lot.shares);
            OpenLot {
                unrealized_gain: market_value.map(|v| v - lot.basis),
                market_value,
                acquired: lot.acquired,
                shares: lot.shares,
                basis: lot.basis,
            }
        })
        .collect()
}

/// Every sale matched against its lots, plus dividends, for one calendar
/// year, in the report currency.
pub(crate) fn realized_gains_inner(
    conn: &Connection,
    year: i32,
) -> Result<RealizedGainsReport, AppError> {
    if !(1900..=2200).contains(&year) {
        return Err(AppError::Validation(format!(
            "That year doesn't look right: {year}"
        )));
    }
    let inputs = load_return_inputs(conn, None)?;
    let method = settings::cost_basis_method(conn)?;
    let year_of = |date: &str| date.get(..4).and_then(|y| y.parse::<i32>().ok());

    let mut meta: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut stmt = conn.prepare("SELECT guid, mnemonic, fullname FROM commodities")?;
    for row in stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))? {
        let (guid, mnemonic, full_name): (String, String, Option<String>) = row?;
        meta.insert(guid, (mnemonic, full_name));
    }

    let commodities: HashSet<&str> = inputs
        .events
        .iter()
        .map(|e| e.commodity_guid.as_str())
        .collect();
    let mut years: HashSet<i32> = HashSet::new();
    let mut rows = Vec::new();
    for guid in commodities {
        let (mnemonic, full_name) = meta
            .get(guid)
            .cloned()
            .unwrap_or_else(|| (guid.to_string(), None));
        for d in holding_lots(&inputs, guid, method).disposals {
            let Some(y) = year_of(&d.date) else { continue };
            years.insert(y);
            if y != year {
                continue;
            }
            rows.push(RealizedGainRow {
                gain: d.gain(),
                date: d.date,
                commodity_guid: guid.to_string(),
                mnemonic: mnemonic.clone(),
                full_name: full_name.clone(),
                acquired: d.acquired,
                shares: d.shares,
                proceeds: d.proceeds,
                basis: d.basis,
            });
        }
    }
    rows.sort_by(|a, b| {
        a.date
            .cmp(&b.date)
            .then_with(|| a.mnemonic.cmp(&b.mnemonic))
            .then_with(|| a.acquired.cmp(&b.acquired))
    });

    let mut dividends = 0.0;
    for d in &inputs.dividends {
        let Some(y) = year_of(&d.post_date) else {
            continue;
        };
        years.insert(y);
        if y == year {
            dividends += d.amount * quote_rate(&inputs, &d.commodity_guid, &d.post_date);
        }
    }
    let mut years: Vec<i32> = years.into_iter().collect();
    years.sort_unstable();

    let total_gains: f64 = rows.iter().map(|r| r.gain).filter(|g| *g > 0.0).sum();
    let total_losses: f64 = rows.iter().map(|r| r.gain).filter(|g| *g < 0.0).sum();
    Ok(RealizedGainsReport {
        year,
        total_proceeds: rows.iter().map(|r| r.proceeds).sum(),
        total_basis: rows.iter().map(|r| r.basis).sum(),
        total_gains,
        total_losses,
        net_gain: total_gains + total_losses,
        dividends,
        years,
        rows,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_realized_gains(
    state: State<'_, AppState>,
    year: i32,
) -> Result<RealizedGainsReport, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        realized_gains_inner(conn, year)
    })
    .await
}

// ── Rebalance allocation targets (book-scoped config) ────────────────────────

/// Percentage-point slack that absorbs floating-point dust when validating the
/// target sum (e.g. 33.4 + 33.3 + 33.3).
const TARGET_SUM_EPSILON: f64 = 1e-6;

pub(crate) fn fetch_allocation_targets_inner(
    conn: &Connection,
) -> Result<Vec<AllocationTarget>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT t.commodity_guid, t.target_pct
             FROM allocation_targets t
             JOIN commodities c ON c.guid = t.commodity_guid
             ORDER BY c.mnemonic ASC, t.commodity_guid ASC",
        )
        .map_err(AppError::from)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(AllocationTarget {
                commodity_guid: row.get(0)?,
                target_pct: row.get(1)?,
            })
        })
        .map_err(AppError::from)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(AppError::from)?;
    Ok(rows)
}

/// Reject values that could never describe an allocation: out-of-range or
/// non-finite percentages, duplicates, sums above 100%, unknown commodities.
fn validate_allocation_targets(
    conn: &Connection,
    targets: &[AllocationTargetInput],
) -> Result<(), AppError> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut total = 0.0;
    for t in targets {
        if !t.target_pct.is_finite() || !(0.0..=100.0).contains(&t.target_pct) {
            return Err(AppError::Validation(format!(
                "Keep the target for {} between 0 and 100",
                t.commodity_guid
            )));
        }
        if !seen.insert(t.commodity_guid.as_str()) {
            return Err(AppError::Validation(format!(
                "You listed {} twice. Keep one row per holding",
                t.commodity_guid
            )));
        }
        total += t.target_pct;
    }
    if total > 100.0 + TARGET_SUM_EPSILON {
        return Err(AppError::Validation(
            "Those targets add up to more than 100%. Trim them back".to_string(),
        ));
    }

    // Validate GUIDs in chunks so a large portfolio never builds one massive
    // `IN (…)` list. Duplicates are already rejected, so a matching count
    // means every GUID exists.
    for chunk in targets.chunks(sql::MAX_IN_PARAMS) {
        let placeholders = (1..=chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let params: Vec<Box<dyn rusqlite::ToSql>> = chunk
            .iter()
            .map(|t| Box::new(t.commodity_guid.clone()) as Box<dyn rusqlite::ToSql>)
            .collect();
        let count: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM commodities WHERE guid IN ({placeholders})"),
                sql::param_refs(&params).as_slice(),
                |row| row.get(0),
            )
            .map_err(AppError::from)?;
        if count as usize != chunk.len() {
            return Err(AppError::Validation(
                "One of those targets points somewhere unknown. Refresh and try again".to_string(),
            ));
        }
    }
    Ok(())
}

/// Replace the book's targets wholesale (the payload is tiny and the client
/// always has the full picture). Wrapped in a transaction so a failed insert
/// can't leave a half-saved allocation behind.
fn save_allocation_targets_inner(
    conn: &Connection,
    targets: &[AllocationTargetInput],
) -> Result<Vec<AllocationTarget>, AppError> {
    validate_allocation_targets(conn, targets)?;
    with_tx_err(conn, || {
        conn.execute("DELETE FROM allocation_targets", [])?;
        let mut stmt = conn.prepare(
            "INSERT INTO allocation_targets (commodity_guid, target_pct) VALUES (?1, ?2)",
        )?;
        for t in targets {
            stmt.execute(params![t.commodity_guid, t.target_pct])?;
        }
        Ok::<(), AppError>(())
    })?;
    fetch_allocation_targets_inner(conn)
}

/// One page of a holding's buy/sell activity with pagination metadata.
struct HoldingTxPage {
    transactions: Vec<HoldingTransaction>,
    total: i64,
    safe_page: i64,
    page_size: i64,
    total_pages: i64,
}

/// Grouped per-transaction activity row before pagination.
struct HoldingTxRow {
    guid: String,
    post_date: String,
    description: Option<String>,
    num: Option<String>,
    notes: Option<String>,
    account_name: String,
    account_description: Option<String>,
    account_code: Option<String>,
    shares_delta: f64,
    value_delta: f64,
}

fn fetch_holding_transactions(
    conn: &Connection,
    commodity_guid: &str,
    page: i64,
    page_size: i64,
    search: Option<&str>,
) -> Result<HoldingTxPage, AppError> {
    // Trimmed, empty searches match everything (the frontend sends None, but
    // direct callers shouldn't have to).
    let search = search.map(str::trim).filter(|s| !s.is_empty());
    let mut sql = format!(
        "SELECT t.guid, t.post_date, t.description, t.num, t.notes,
					MIN(a.name) AS account_name,
					-- Description and code of the MIN(name) account: ordering by the
					-- combined key picks the same row, so name, description and code
					-- stay paired.
					MIN(a.name || CHAR(31) || IFNULL(a.description, '') || CHAR(31) || IFNULL(a.code, '')) AS account_key,
					SUM({}) AS shares_delta,
					SUM({}) AS value_delta
			 FROM splits s
			 JOIN accounts a ON a.guid = s.account_guid
			 JOIN transactions t ON t.guid = s.tx_guid
			 WHERE a.commodity_guid = ?1
			   AND a.account_type IN ({})
			   AND a.placeholder = 0
			   AND {}",
        utils::QUANTITY_AMOUNT,
        utils::RAW_AMOUNT,
        utils::investment_types_sql(),
        utils::VISIBLE_TX_FILTER,
    );
    // ?1 is the commodity GUID; the search reuses ?2 three times.
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(commodity_guid.to_string())];
    if let Some(q) = search {
        sql.push_str(
            " AND (t.description LIKE '%' || ?2 || '%' ESCAPE '\\' \
               OR t.num LIKE '%' || ?2 || '%' ESCAPE '\\' \
               OR t.notes LIKE '%' || ?2 || '%' ESCAPE '\\')",
        );
        params.push(Box::new(utils::escape_like(q)));
    }
    sql.push_str(" GROUP BY t.guid ORDER BY t.post_date ASC, t.guid ASC");

    let mut stmt = conn.prepare(&sql)?;

    let mut rows: Vec<HoldingTxRow> = stmt
        .query_map(sql::param_refs(&params).as_slice(), |row| {
            let account_name: String = row.get(5)?;
            let account_key: String = row.get(6)?;
            let mut key_parts = account_key.split('\u{1f}');
            let _name = key_parts.next();
            let account_description = key_parts
                .next()
                .filter(|d| !d.is_empty())
                .map(|d| d.to_string());
            let account_code = key_parts
                .next()
                .filter(|c| !c.is_empty())
                .map(|c| c.to_string());
            Ok(HoldingTxRow {
                guid: row.get(0)?,
                post_date: row.get(1)?,
                description: row.get(2)?,
                num: row.get(3)?,
                notes: row.get(4)?,
                account_name,
                account_description,
                account_code,
                shares_delta: row.get(7)?,
                value_delta: row.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let total = rows.len() as i64;
    let (page_size, total_pages, safe_page, offset) = utils::paginate(total, page, page_size);

    // Running share balance accumulates in ascending date order so every page
    // carries a globally correct balance (mirrors account_detail's
    // running_by_guid, without FX since shares are unit-less).
    let mut running = 0.0;
    let mut running_by_guid: HashMap<String, f64> = HashMap::with_capacity(rows.len());
    for r in &rows {
        running += r.shares_delta;
        running_by_guid.insert(r.guid.clone(), running);
    }

    // Newest-first display order; running balances were fixed above.
    rows.sort_by(|a, b| {
        b.post_date
            .cmp(&a.post_date)
            .then_with(|| b.guid.cmp(&a.guid))
    });

    let transactions = rows
        .into_iter()
        .skip(offset as usize)
        .take(page_size as usize)
        .map(|r| {
            let running_shares = running_by_guid.remove(&r.guid).unwrap_or(0.0);
            HoldingTransaction {
                guid: r.guid,
                post_date: r.post_date,
                description: r.description,
                num: r.num,
                notes: r.notes,
                account_name: r.account_name,
                account_description: r.account_description,
                account_code: r.account_code,
                shares_delta: r.shares_delta,
                value_delta: r.value_delta,
                running_shares,
            }
        })
        .collect();

    Ok(HoldingTxPage {
        transactions,
        total,
        safe_page,
        page_size,
        total_pages,
    })
}

pub(crate) fn fetch_holding_detail_inner(
    conn: &Connection,
    commodity_guid: &str,
    page: i64,
    page_size: i64,
    search: Option<&str>,
) -> Result<HoldingDetail, AppError> {
    // Allocation is relative to the whole portfolio, so it is derived from the
    // unfiltered holdings rather than the single-commodity aggregation.
    let all_holdings = build_holdings(conn, None)?;
    let total_market_value: f64 = all_holdings.iter().map(|h| h.market_value).sum();

    let mut holding = all_holdings
        .into_iter()
        .find(|h| h.commodity_guid == commodity_guid)
        .ok_or_else(|| AppError::NotFound(format!("Holding not found: {commodity_guid}")))?;
    holding.allocation_pct = if total_market_value != 0.0 {
        (holding.market_value / total_market_value) * 100.0
    } else {
        0.0
    };
    // Same returns as the overview table (dated events plus terminal market
    // value, not the simple gain/loss ratio).
    let inputs = load_return_inputs(conn, Some(commodity_guid))?;
    let method = settings::cost_basis_method(conn)?;
    let lots = attach_returns(&mut holding, &inputs, method, Utc::now().date_naive());
    let open_lots = open_lot_rows(&holding, lots);
    let mut dividend_history: Vec<HoldingDividend> =
        holding_dividends(&inputs, commodity_guid).collect();
    dividend_history.reverse();
    let dividend_accounts = dividends::linked_accounts(conn, commodity_guid)?;

    let price_history = get_price_history(conn, commodity_guid)?;
    let manual_prices_only = manual_prices::is_manual_only(conn, commodity_guid)?;
    let value_trend = build_value_trend(conn, Some(commodity_guid))?;
    let tx_page = fetch_holding_transactions(conn, commodity_guid, page, page_size, search)?;

    Ok(HoldingDetail {
        holding,
        dividend_history,
        dividend_accounts,
        open_lots,
        price_history,
        manual_prices_only,
        value_trend,
        transactions: tx_page.transactions,
        total: tx_page.total,
        page: tx_page.safe_page,
        page_size: tx_page.page_size,
        total_pages: tx_page.total_pages,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_portfolio_data(state: State<'_, AppState>) -> Result<PortfolioData, AppError> {
    run_blocking(state.db.clone(), fetch_portfolio_data_inner).await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_holding_detail(
    state: State<'_, AppState>,
    commodity_guid: String,
    page: i64,
    page_size: i64,
    search: Option<String>,
) -> Result<HoldingDetail, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        fetch_holding_detail_inner(conn, &commodity_guid, page, page_size, search.as_deref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_allocation_targets(
    state: State<'_, AppState>,
) -> Result<Vec<AllocationTarget>, AppError> {
    run_blocking(state.db.clone(), |conn| {
        fetch_allocation_targets_inner(conn)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn save_allocation_targets(
    state: State<'_, AppState>,
    targets: Vec<AllocationTargetInput>,
) -> Result<Vec<AllocationTarget>, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        save_allocation_targets_inner(conn, &targets)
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
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('sec-aapl', 'AAPL', 'NASDAQ', 'Apple Inc'),
             ('c-eur', 'EUR', 'CURRENCY', NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, description, placeholder, commodity_guid) VALUES
             ('broker', 'Brokerage', 'STOCK', NULL, 'Brokerage acct', 0, 'sec-aapl')",
            [],
        )
        .unwrap();
        add_activity(
            &conn,
            "t1",
            "2024-01-10",
            "Buy AAPL",
            Some("B1"),
            Some("first buy"),
            10,
            1000,
        );
        add_activity(&conn, "t2", "2024-02-05", "Buy AAPL", None, None, 5, 550);
        add_activity(
            &conn,
            "t3",
            "2024-03-01",
            "Sell AAPL",
            Some("S1"),
            Some("trim"),
            -8,
            -960,
        );
        conn
    }

    #[allow(clippy::too_many_arguments)]
    fn add_activity(
        conn: &Connection,
        tag: &str,
        date: &str,
        description: &str,
        num: Option<&str>,
        notes: Option<&str>,
        shares: i64,
        value: i64,
    ) {
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description, num, notes)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tag, date, description, num, notes],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES (?1, ?2, 'broker', ?3 * 100, ?4 * 100000000)",
            params![format!("s-{tag}"), tag, value * 100, shares],
        )
        .unwrap();
    }

    #[test]
    fn holding_activity_paginates_newest_first_with_running_balances() {
        let conn = setup();

        let p1 = fetch_holding_transactions(&conn, "sec-aapl", 1, 2, None).unwrap();
        assert_eq!((p1.total, p1.safe_page, p1.total_pages), (3, 1, 2));
        assert_eq!(p1.transactions.len(), 2);
        // Newest first, with globally correct running balances (10 + 5 - 8).
        assert_eq!(p1.transactions[0].guid, "t3");
        assert_eq!(p1.transactions[0].running_shares, 7.0);
        assert_eq!(p1.transactions[0].num.as_deref(), Some("S1"));
        assert_eq!(p1.transactions[0].notes.as_deref(), Some("trim"));
        assert_eq!(p1.transactions[1].guid, "t2");
        assert_eq!(p1.transactions[1].running_shares, 15.0);
        assert_eq!(p1.transactions[1].num, None);

        let p2 = fetch_holding_transactions(&conn, "sec-aapl", 2, 2, None).unwrap();
        assert_eq!(p2.transactions.len(), 1);
        assert_eq!(p2.transactions[0].guid, "t1");
        assert_eq!(p2.transactions[0].running_shares, 10.0);
        assert_eq!(p2.transactions[0].account_name, "Brokerage");
        assert_eq!(
            p2.transactions[0].account_description.as_deref(),
            Some("Brokerage acct")
        );

        // Out-of-range pages clamp to the last valid page.
        let clamped = fetch_holding_transactions(&conn, "sec-aapl", 99, 2, None).unwrap();
        assert_eq!(clamped.safe_page, 2);
        assert_eq!(clamped.transactions.len(), 1);
    }

    #[test]
    fn holding_activity_search_matches_description_num_and_notes() {
        let conn = setup();

        // Notes match.
        let page = fetch_holding_transactions(&conn, "sec-aapl", 1, 25, Some("trim")).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.transactions[0].guid, "t3");

        // Number match.
        let page = fetch_holding_transactions(&conn, "sec-aapl", 1, 25, Some("B1")).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.transactions[0].guid, "t1");

        // Description match (LIKE is ASCII case-insensitive).
        let page = fetch_holding_transactions(&conn, "sec-aapl", 1, 25, Some("buy")).unwrap();
        assert_eq!(page.total, 2);

        // LIKE metacharacters match literally, not as wildcards.
        let page = fetch_holding_transactions(&conn, "sec-aapl", 1, 25, Some("%")).unwrap();
        assert_eq!(page.total, 0);

        // No match yields an empty page.
        let page = fetch_holding_transactions(&conn, "sec-aapl", 1, 25, Some("zzz")).unwrap();
        assert_eq!(page.total, 0);
        assert!(page.transactions.is_empty());
    }

    #[test]
    fn holding_without_activity_returns_empty_page() {
        let conn = setup();
        let page = fetch_holding_transactions(&conn, "c-eur", 1, 25, None).unwrap();
        assert_eq!(page.total, 0);
        assert!(page.transactions.is_empty());
    }

    fn setup_valued_portfolio() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-eur', 'EUR', 'CURRENCY', NULL),
             ('c-aapl', 'AAPL', 'NASDAQ', 'Apple Inc'),
             ('c-xyz', 'XYZ', 'NASDAQ', 'XYZ Corp')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
             ('broker', 'Broker', 'STOCK', 'root', 0, 'c-aapl'),
             ('vault', 'Vault', 'STOCK', 'root', 0, 'c-xyz')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES
             ('t-aapl', '2024-02-01'), ('t-xyz', '2024-02-15')",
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
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('p-aapl-prev', 'c-aapl', 'c-eur', 14000, 100, '2024-02-01'),
                    ('p-aapl-latest', 'c-aapl', 'c-eur', 15000, 100, '2024-03-01')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn portfolio_values_priced_holdings_and_zero_values_unpriced_ones() {
        let conn = setup_valued_portfolio();
        let data = fetch_portfolio_data_inner(&conn).unwrap();

        // Value desc: priced AAPL first, unpriced XYZ trails.
        assert_eq!(data.holdings.len(), 2);
        let aapl = &data.holdings[0];
        assert_eq!(aapl.commodity_guid, "c-aapl");
        assert_eq!(aapl.shares, 10.0);
        assert_eq!(aapl.cost_basis, 1000.0);
        assert_eq!(aapl.market_value, 1500.0);
        assert_eq!(aapl.gain_loss, 500.0);
        // Single buy plus terminal value: a defined money-weighted return.
        assert!(aapl.xirr.is_some());
        assert_eq!(aapl.price, Some(150.0));
        assert_eq!(aapl.prev_price, Some(140.0));
        assert_eq!(aapl.price_date.as_deref(), Some("2024-03-01"));
        assert_eq!(aapl.allocation_pct, 100.0);

        let xyz = &data.holdings[1];
        assert_eq!(xyz.commodity_guid, "c-xyz");
        assert_eq!(xyz.shares, 5.0);
        assert_eq!(xyz.cost_basis, 700.0);
        assert_eq!(xyz.market_value, 0.0);
        assert_eq!(xyz.gain_loss, -700.0);
        assert_eq!(xyz.price, None);
        // Unpriced open positions hide XIRR instead of showing realized-only.
        assert_eq!(xyz.xirr, None);
        assert_eq!(xyz.allocation_pct, 0.0);

        assert_eq!(data.total_market_value, 1500.0);
        assert_eq!(data.total_cost_basis, 1700.0);
        assert_eq!(data.total_gain_loss, -200.0);
        assert!(data.total_xirr.is_some());
    }

    #[test]
    fn value_trend_keeps_same_mnemonic_commodities_separate() {
        let conn = setup_valued_portfolio();
        // A second commodity with the same ticker on another exchange: its
        // price must never be substituted for the first one's.
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-aapl-2', 'AAPL', 'XETRA', 'Apple XETRA')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('broker2', 'Broker 2', 'STOCK', 'root', 0, 'c-aapl-2')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-aapl-2', '2024-02-10')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
             ('s-aapl-2', 't-aapl-2', 'broker2', 400000, 200000000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('p-aapl-2', 'c-aapl-2', 'c-eur', 2000, 100, '2024-03-01')",
            [],
        )
        .unwrap();

        let trend = build_value_trend(&conn, None).unwrap();
        let last = trend.last().unwrap();
        // 10 × c-aapl @ 150 + 2 × c-aapl-2 @ 20; XYZ stays unpriced.
        assert!(
            (last.market_value - 1540.0).abs() < 1e-6,
            "got {}",
            last.market_value
        );
    }

    /// AAPL book with a brokerage, a second broker, a cash account and a
    /// commissions expense, for the lot-engine integration tests.
    fn setup_trading_book() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-eur', 'EUR', 'CURRENCY', NULL),
             ('c-aapl', 'AAPL', 'NASDAQ', 'Apple Inc');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
             ('broker', 'Broker', 'STOCK', 'root', 0, 'c-aapl'),
             ('broker2', 'Broker 2', 'STOCK', 'root', 0, 'c-aapl'),
             ('cash', 'Cash', 'BANK', 'root', 0, 'c-eur'),
             ('fees', 'Commissions', 'EXPENSE', 'root', 0, 'c-eur');
             INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('p-aapl', 'c-aapl', 'c-eur', 15000, 100, '2024-06-01');",
        )
        .unwrap();
        conn
    }

    /// One transaction from `(account, shares, value)` legs, in whole units.
    fn add_tx(conn: &Connection, tx: &str, date: &str, legs: &[(&str, i64, i64)]) {
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
            params![tx, date],
        )
        .unwrap();
        for (i, (account, shares, value)) in legs.iter().enumerate() {
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, ?3, ?4 * 10000, ?5 * 100000000)",
                params![format!("{tx}-{i}"), tx, account, value, shares],
            )
            .unwrap();
        }
    }

    #[test]
    fn returns_split_realized_and_unrealized_with_fees() {
        let conn = setup_trading_book();
        // Buy 10 for 1000 + 10 fee; buy 10 for 1200; sell 15 for 2100 - 6 fee.
        add_tx(
            &conn,
            "b1",
            "2024-01-10",
            &[
                ("broker", 10, 1000),
                ("fees", 0, 10),
                ("cash", -1010, -1010),
            ],
        );
        add_tx(
            &conn,
            "b2",
            "2024-02-10",
            &[("broker", 10, 1200), ("cash", -1200, -1200)],
        );
        add_tx(
            &conn,
            "s1",
            "2024-03-10",
            &[("broker", -15, -2100), ("fees", 0, 6), ("cash", 2094, 2094)],
        );

        let data = fetch_portfolio_data_inner(&conn).unwrap();
        let h = &data.holdings[0];
        assert_eq!(h.shares, 5.0);
        // Net invested keeps its old meaning: 1000 + 1200 - 2100.
        assert_eq!(h.cost_basis, 100.0);
        // FIFO: 10 @ 101 then 5 @ 120 sold; 5 @ 120 left.
        assert!((h.open_cost_basis - 600.0).abs() < 1e-9);
        assert!((h.avg_cost_per_share - 120.0).abs() < 1e-9);
        assert!((h.realized_gain - (2094.0 - 1010.0 - 600.0)).abs() < 1e-9);
        assert!((h.unrealized_gain.unwrap() - (750.0 - 600.0)).abs() < 1e-9);
        assert_eq!(h.basis_warning, None);
        assert!((data.total_open_cost_basis - 600.0).abs() < 1e-9);
        assert!((data.total_realized_gain - 484.0).abs() < 1e-9);
        assert!((data.total_unrealized_gain - 150.0).abs() < 1e-9);

        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('cost_basis_method', 'average')",
            [],
        )
        .unwrap();
        let h = fetch_portfolio_data_inner(&conn)
            .unwrap()
            .holdings
            .remove(0);
        // Average cost 2210 / 20 = 110.5 per share.
        assert!((h.open_cost_basis - 552.5).abs() < 1e-9);
        assert!((h.realized_gain - (2094.0 - 1657.5)).abs() < 1e-9);
    }

    #[test]
    fn dividends_count_toward_total_return_and_xirr_but_not_basis() {
        let conn = setup_trading_book();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('div', 'Dividends', 'INCOME', 'root', 0, 'c-eur');",
        )
        .unwrap();
        add_tx(
            &conn,
            "b1",
            "2024-01-10",
            &[("broker", 10, 1000), ("cash", -1000, -1000)],
        );
        let before = fetch_portfolio_data_inner(&conn)
            .unwrap()
            .holdings
            .remove(0);

        // Cash dividend of 40 with 6 withheld, flagged by a zero split.
        add_tx(
            &conn,
            "d1",
            "2024-03-01",
            &[
                ("broker", 0, 0),
                ("div", -40, -40),
                ("fees", 0, 6),
                ("cash", 34, 34),
            ],
        );
        // Reinvested dividend of 150 buying one share.
        add_tx(
            &conn,
            "d2",
            "2024-04-01",
            &[("broker", 1, 150), ("div", -150, -150)],
        );

        let data = fetch_portfolio_data_inner(&conn).unwrap();
        let h = &data.holdings[0];
        assert!((h.dividends - 184.0).abs() < 1e-9);
        // The withholding isn't a share cost: basis is 1000 + 150.
        assert!((h.open_cost_basis - 1150.0).abs() < 1e-9);
        assert!((h.unrealized_gain.unwrap() - (11.0 * 150.0 - 1150.0)).abs() < 1e-9);
        assert!((h.total_return.unwrap() - (500.0 + 184.0)).abs() < 1e-9);
        assert!((data.total_dividends - 184.0).abs() < 1e-9);
        assert!((data.total_return - 684.0).abs() < 1e-9);
        assert!(h.xirr.unwrap() > before.xirr.unwrap());

        let detail = fetch_holding_detail_inner(&conn, "c-aapl", 1, 25, None).unwrap();
        let dates: Vec<&str> = detail
            .dividend_history
            .iter()
            .map(|d| d.post_date.as_str())
            .collect();
        assert_eq!(dates, ["2024-04-01", "2024-03-01"]);
        assert!(detail.dividend_accounts.is_empty());
    }

    #[test]
    fn realized_gains_report_filters_by_year_and_splits_gains_from_losses() {
        let conn = setup_trading_book();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('div', 'Dividends', 'INCOME', 'root', 0, 'c-eur');",
        )
        .unwrap();
        add_tx(
            &conn,
            "b1",
            "2023-01-10",
            &[("broker", 10, 1000), ("cash", -1000, -1000)],
        );
        add_tx(
            &conn,
            "b2",
            "2023-06-10",
            &[("broker", 10, 2000), ("cash", -2000, -2000)],
        );
        // 2024: sell 15 for 2250 → lot 1 (10 @ 100) gains, lot 2 (5 @ 200) loses.
        add_tx(
            &conn,
            "s1",
            "2024-03-10",
            &[("broker", -15, -2250), ("cash", 2250, 2250)],
        );
        add_tx(
            &conn,
            "d1",
            "2025-02-01",
            &[("broker", 0, 0), ("div", -20, -20), ("cash", 20, 20)],
        );

        let r = realized_gains_inner(&conn, 2024).unwrap();
        assert_eq!(r.years, [2024, 2025]);
        assert_eq!(r.rows.len(), 2);
        assert_eq!(r.rows[0].acquired.as_deref(), Some("2023-01-10"));
        assert_eq!(r.rows[0].mnemonic, "AAPL");
        assert!((r.rows[0].gain - 500.0).abs() < 1e-9);
        assert!((r.rows[1].gain - (750.0 - 1000.0)).abs() < 1e-9);
        assert!((r.total_gains - 500.0).abs() < 1e-9);
        assert!((r.total_losses + 250.0).abs() < 1e-9);
        assert!((r.net_gain - 250.0).abs() < 1e-9);
        assert!((r.total_proceeds - 2250.0).abs() < 1e-9);
        assert_eq!(r.dividends, 0.0);

        let r = realized_gains_inner(&conn, 2025).unwrap();
        assert!(r.rows.is_empty());
        assert!((r.dividends - 20.0).abs() < 1e-9);
        assert!(matches!(
            realized_gains_inner(&conn, 1),
            Err(AppError::Validation(_))
        ));

        // The 5 shares left come from the second lot, priced at 150.
        let lots = fetch_holding_detail_inner(&conn, "c-aapl", 1, 25, None)
            .unwrap()
            .open_lots;
        assert_eq!(lots.len(), 1);
        assert_eq!(lots[0].acquired, "2023-06-10");
        assert!((lots[0].basis - 1000.0).abs() < 1e-9);
        assert!((lots[0].unrealized_gain.unwrap() + 250.0).abs() < 1e-9);
    }

    #[test]
    fn moving_shares_between_brokers_is_not_a_sale() {
        let conn = setup_trading_book();
        add_tx(
            &conn,
            "b1",
            "2024-01-10",
            &[("broker", 10, 1000), ("cash", -1000, -1000)],
        );
        add_tx(
            &conn,
            "mv",
            "2024-02-10",
            &[
                ("broker", -4, -400),
                ("broker2", 4, 400),
                ("fees", 0, 5),
                ("cash", -5, -5),
            ],
        );

        let detail = fetch_holding_detail_inner(&conn, "c-aapl", 1, 25, None).unwrap();
        let h = detail.holding;
        assert_eq!(h.shares, 10.0);
        assert_eq!(h.realized_gain, 0.0);
        // The transfer fee isn't a trade cost, so the basis stays at 1000.
        assert!((h.open_cost_basis - 1000.0).abs() < 1e-9);
        assert!((h.unrealized_gain.unwrap() - 500.0).abs() < 1e-9);
    }

    #[test]
    fn fees_are_shared_across_a_transactions_trades_by_value() {
        let event = |guid: &str, shares: f64, cost: f64| SplitEvent {
            commodity_guid: guid.to_string(),
            post_date: "2024-01-10".to_string(),
            shares_delta: shares,
            cost_delta: cost,
        };
        let rows = vec![
            ("t1".to_string(), event("a", 1.0, 300.0)),
            ("t1".to_string(), event("b", -2.0, -100.0)),
            ("t1".to_string(), event("c", 0.0, 0.0)),
            ("t2".to_string(), event("a", 1.0, 50.0)),
        ];
        let fees = HashMap::from([("t1".to_string(), 8.0)]);
        let out = allocate_fees(rows, &fees);
        assert_eq!(out[0].cost_delta, 306.0);
        assert_eq!(out[1].cost_delta, -98.0);
        assert_eq!(out[2].cost_delta, 0.0);
        assert_eq!(out[3].cost_delta, 50.0);
    }

    #[test]
    fn unpriced_open_position_has_no_unrealized_gain() {
        let conn = setup_valued_portfolio();
        let data = fetch_portfolio_data_inner(&conn).unwrap();
        let xyz = data
            .holdings
            .iter()
            .find(|h| h.commodity_guid == "c-xyz")
            .unwrap();
        assert_eq!(xyz.unrealized_gain, None);
        assert_eq!(xyz.open_cost_basis, 700.0);
        // Only priced holdings count toward the total.
        assert_eq!(data.total_unrealized_gain, 500.0);
    }

    fn date(ymd: &str) -> NaiveDate {
        NaiveDate::parse_from_str(ymd, "%Y-%m-%d").unwrap()
    }

    fn flow(ymd: &str, amount: f64) -> (NaiveDate, f64) {
        (date(ymd), amount)
    }

    #[test]
    fn xirr_matches_exact_whole_year_returns() {
        // -1000 then +1100 exactly one (non-leap) year later is exactly 10%.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-01-01", 1100.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!((r - 10.0).abs() < 1e-6, "got {r}");

        // Doubling in one year is exactly 100%.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-01-01", 2000.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!((r - 100.0).abs() < 1e-6, "got {r}");

        // A 10% loss over one year is exactly -10%.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-01-01", 900.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!((r + 10.0).abs() < 1e-6, "got {r}");

        // Flat flows solve to 0% regardless of dates.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-06-15", 1000.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!(r.abs() < 1e-6, "got {r}");
    }

    #[test]
    fn xirr_returns_none_when_undefined() {
        assert_eq!(xirr_percent(&[]), None);
        assert_eq!(xirr_percent(&[flow("2019-01-01", -1000.0)]), None);
        // No sign change.
        assert_eq!(
            xirr_percent(&[flow("2019-01-01", -1000.0), flow("2020-01-01", -500.0)]),
            None
        );
        // All flows on one date: annualization is undefined.
        assert_eq!(
            xirr_percent(&[flow("2019-01-01", -1000.0), flow("2019-01-01", 1100.0)]),
            None
        );
    }

    fn target(commodity_guid: &str, target_pct: f64) -> AllocationTargetInput {
        AllocationTargetInput {
            commodity_guid: commodity_guid.to_string(),
            target_pct,
        }
    }

    #[test]
    fn allocation_targets_round_trip_and_replace() {
        let conn = setup_valued_portfolio();
        assert!(fetch_allocation_targets_inner(&conn).unwrap().is_empty());

        let saved =
            save_allocation_targets_inner(&conn, &[target("c-aapl", 60.0), target("c-xyz", 40.0)])
                .unwrap();
        // Mnemonic order (AAPL before XYZ), values preserved.
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].commodity_guid, "c-aapl");
        assert_eq!(saved[0].target_pct, 60.0);
        assert_eq!(saved[1].commodity_guid, "c-xyz");
        assert_eq!(saved[1].target_pct, 40.0);

        // A bulk replace drops targets that are no longer sent.
        let replaced = save_allocation_targets_inner(&conn, &[target("c-xyz", 100.0)]).unwrap();
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].commodity_guid, "c-xyz");
        assert_eq!(replaced[0].target_pct, 100.0);

        // The full snapshot survives a fresh read.
        assert_eq!(fetch_allocation_targets_inner(&conn).unwrap(), replaced);

        // An empty list clears the book's targets.
        assert!(save_allocation_targets_inner(&conn, &[])
            .unwrap()
            .is_empty());
        assert!(fetch_allocation_targets_inner(&conn).unwrap().is_empty());
    }

    #[test]
    fn allocation_targets_reject_invalid_values() {
        let conn = setup_valued_portfolio();

        // Out-of-range and non-finite percentages.
        for (pct, label) in [
            (-0.1, "negative"),
            (100.1, "over 100"),
            (f64::NAN, "nan"),
            (f64::INFINITY, "infinite"),
        ] {
            assert!(
                save_allocation_targets_inner(&conn, &[target("c-aapl", pct)]).is_err(),
                "accepted {label} target {pct}"
            );
        }

        // Sum above 100, duplicates and unknown commodities.
        assert!(save_allocation_targets_inner(
            &conn,
            &[target("c-aapl", 60.0), target("c-xyz", 50.0)]
        )
        .is_err());
        assert!(save_allocation_targets_inner(
            &conn,
            &[target("c-aapl", 10.0), target("c-aapl", 20.0)]
        )
        .is_err());
        assert!(save_allocation_targets_inner(&conn, &[target("missing", 10.0)]).is_err());

        // Failed writes leave the stored state untouched, and boundary values
        // (0 and 100, sum exactly 100) are accepted.
        assert!(fetch_allocation_targets_inner(&conn).unwrap().is_empty());
        let saved =
            save_allocation_targets_inner(&conn, &[target("c-aapl", 100.0), target("c-xyz", 0.0)])
                .unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].target_pct, 0.0);
    }

    #[test]
    fn allocation_targets_cascade_with_commodity_delete() {
        let conn = setup_valued_portfolio();
        save_allocation_targets_inner(&conn, &[target("c-aapl", 50.0), target("c-xyz", 50.0)])
            .unwrap();

        // Removing the commodity drops its target but leaves the rest
        // untouched. Its account goes first: accounts keep their commodity.
        conn.execute_batch(
            "DELETE FROM splits WHERE account_guid = 'broker';
             DELETE FROM accounts WHERE guid = 'broker';
             DELETE FROM commodities WHERE guid = 'c-aapl';",
        )
        .unwrap();
        let remaining = fetch_allocation_targets_inner(&conn).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].commodity_guid, "c-xyz");
    }
}
