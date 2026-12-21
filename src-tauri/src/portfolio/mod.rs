mod returns;
mod targets;
mod trend;
mod xirr;

use chrono::Local;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use tauri::State;

use crate::db::{run_blocking, run_read_blocking, AppError, AppState};
use crate::dividends;
use crate::fx;
use crate::lots;
use crate::manual_prices;
use crate::prices::{
    get_cached_security_prices_and_fx, get_last_refresh_timestamp, get_price_history,
    list_commodities, CachedSecurityPrice, PriceHistoryEntry,
};
use crate::settings;
use crate::sql;
use crate::utils;

pub(crate) use returns::{realized_gains_inner, realized_gains_with_fx};
pub use returns::{HoldingDividend, RealizedGainRow, RealizedGainsReport};
pub(crate) use targets::fetch_allocation_targets_inner;
pub use targets::{AllocationTarget, AllocationTargetInput};
pub use trend::PortfolioValuePoint;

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
pub struct HoldingOverview {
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
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HoldingTransactionsResult {
    pub transactions: Vec<HoldingTransaction>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub total_pages: i64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HoldingMetaAccount {
    pub account_guid: String,
    pub account_name: String,
    pub account_description: Option<String>,
    pub account_code: Option<String>,
    pub shares: f64,
}

/// Lightweight holding metadata for `/transactions/new?dividend=...`: skips
/// prices, FX, lots, XIRR, and trend computation.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HoldingMeta {
    pub commodity_guid: String,
    pub mnemonic: String,
    pub full_name: Option<String>,
    pub namespace: String,
    /// Investment accounts holding this commodity, largest share balance first.
    pub accounts: Vec<HoldingMetaAccount>,
    /// Income accounts linked to this holding in `dividend_links`.
    pub dividend_accounts: Vec<dividends::DividendAccount>,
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

pub(super) struct HoldingSplit {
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

pub(super) struct SplitEvent {
    pub(super) commodity_guid: String,
    pub(super) post_date: String,
    pub(super) shares_delta: f64,
    pub(super) cost_delta: f64,
}

struct InvestmentAccountMeta {
    commodity_guid: String,
    mnemonic: String,
    full_name: Option<String>,
    namespace: String,
    account_name: String,
    account_description: Option<String>,
    account_code: Option<String>,
}

/// Shared per-request context loaded once for portfolio, holding-detail, and
/// realized-gains requests: eliminates repeated `DAY_PRICES`, FX, and split
/// scans across holdings, returns, and value trend.
pub(super) struct PortfolioContext {
    pub(super) report_currency: String,
    pub(super) fx_history: fx::FxHistory,
    pub(super) cached_prices: HashMap<String, CachedSecurityPrice>,
    /// Cost-basis currency per commodity (its latest price quote currency, or
    /// the report currency when unpriced).
    pub(super) guid_to_quote: HashMap<String, String>,
    pub(super) holding_splits: Vec<HoldingSplit>,
    /// Visible investment splits netted per `(tx_guid, commodity_guid)` in
    /// `(post_date ASC, tx_guid ASC)` order, before fee allocation.
    pub(super) netted_tx_events: Vec<(String, SplitEvent)>,
}

/// Load visible investment splits netted per `(tx_guid, commodity_guid)` in
/// `(post_date ASC, tx_guid ASC)` order, without loading latest prices or
/// per-account `holding_splits` metadata. Used by `realized_gains_with_fx`.
pub(super) fn load_netted_tx_events(
    conn: &Connection,
) -> Result<Vec<(String, SplitEvent)>, AppError> {
    let splits_sql = format!(
        "SELECT a.commodity_guid, t.guid, t.post_date,
                {} AS shares_delta,
                {} AS cost_delta
         FROM splits s
         JOIN accounts a ON a.guid = s.account_guid
         JOIN transactions t ON t.guid = s.tx_guid
         WHERE a.account_type IN ({})
           AND a.placeholder = 0
           AND {}
         ORDER BY t.post_date ASC, t.guid ASC",
        utils::QUANTITY_AMOUNT,
        utils::RAW_AMOUNT,
        utils::investment_types_sql(),
        utils::VISIBLE_TX_FILTER
    );
    let mut stmt = conn.prepare_cached(&splits_sql)?;
    let mut netted_tx_events: Vec<(String, SplitEvent)> = Vec::new();
    let mut current_tx: Option<(String, String)> = None;
    let mut tx_by_commodity: HashMap<String, (f64, f64)> = HashMap::new();

    let flush_tx = |tx_guid: String,
                    post_date: String,
                    by_commodity: &mut HashMap<String, (f64, f64)>,
                    out: &mut Vec<(String, SplitEvent)>| {
        let mut entries: Vec<(String, (f64, f64))> = by_commodity.drain().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (commodity_guid, (shares_delta, cost_delta)) in entries {
            out.push((
                tx_guid.clone(),
                SplitEvent {
                    commodity_guid,
                    post_date: post_date.clone(),
                    shares_delta,
                    cost_delta,
                },
            ));
        }
    };

    for row in stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, f64>(3)?,
            row.get::<_, f64>(4)?,
        ))
    })? {
        let (commodity_guid, tx_guid, post_date, shares_delta, cost_delta) = row?;
        if current_tx
            .as_ref()
            .is_some_and(|(cur_tx, _)| cur_tx != &tx_guid)
        {
            if let Some((prev_tx, prev_date)) = current_tx.take() {
                flush_tx(
                    prev_tx,
                    prev_date,
                    &mut tx_by_commodity,
                    &mut netted_tx_events,
                );
            }
        }
        if current_tx.is_none() {
            current_tx = Some((tx_guid, post_date));
        }
        let net = tx_by_commodity.entry(commodity_guid).or_insert((0.0, 0.0));
        net.0 += shares_delta;
        net.1 += cost_delta;
    }
    if let Some((prev_tx, prev_date)) = current_tx {
        flush_tx(
            prev_tx,
            prev_date,
            &mut tx_by_commodity,
            &mut netted_tx_events,
        );
    }
    Ok(netted_tx_events)
}

impl PortfolioContext {
    pub(super) fn load(conn: &Connection) -> Result<Self, AppError> {
        let report_currency = fx::report_currency_or_empty(conn)?;
        let (cached_prices, fx_history) =
            get_cached_security_prices_and_fx(conn, &report_currency)?;

        // Load investment account metadata once (typically a few dozen rows).
        let inv_accounts_sql = format!(
            "SELECT a.guid, a.commodity_guid, c.mnemonic, c.fullname, c.namespace,
                    a.name, a.description, a.code
             FROM accounts a
             JOIN commodities c ON c.guid = a.commodity_guid
             WHERE a.account_type IN ({})
               AND a.placeholder = 0",
            utils::investment_types_sql()
        );
        let mut account_meta: HashMap<String, InvestmentAccountMeta> = HashMap::new();
        let mut guid_to_quote: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = conn.prepare_cached(&inv_accounts_sql)?;
            for row in stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    InvestmentAccountMeta {
                        commodity_guid: row.get(1)?,
                        mnemonic: row.get(2)?,
                        full_name: row.get(3)?,
                        namespace: row.get(4)?,
                        account_name: row.get(5)?,
                        account_description: row.get(6)?,
                        account_code: row.get(7)?,
                    },
                ))
            })? {
                let (account_guid, meta) = row?;
                guid_to_quote
                    .entry(meta.commodity_guid.clone())
                    .or_insert_with(|| {
                        cached_prices
                            .get(&meta.commodity_guid)
                            .map(|p| p.quote_currency.clone())
                            .unwrap_or_else(|| report_currency.clone())
                    });
                account_meta.insert(account_guid, meta);
            }
        }
        // Also populate quote currencies for priced-only commodities.
        for (guid, p) in &cached_prices {
            guid_to_quote
                .entry(guid.clone())
                .or_insert_with(|| p.quote_currency.clone());
        }

        // Single pass over visible investment splits ordered by `(post_date, tx_guid)`:
        // feeds holdings aggregation, lot/XIRR/dividend netting, and trend events.
        let mut holding_splits = Vec::new();
        let mut netted_tx_events: Vec<(String, SplitEvent)> = Vec::new();
        if !account_meta.is_empty() {
            let splits_sql = format!(
                "SELECT a.commodity_guid, s.account_guid, t.guid, t.post_date,
                        {} AS shares_delta,
                        {} AS cost_delta
                 FROM splits s
                 JOIN accounts a ON a.guid = s.account_guid
                 JOIN transactions t ON t.guid = s.tx_guid
                 WHERE a.account_type IN ({})
                   AND a.placeholder = 0
                   AND {}
                 ORDER BY t.post_date ASC, t.guid ASC",
                utils::QUANTITY_AMOUNT,
                utils::RAW_AMOUNT,
                utils::investment_types_sql(),
                utils::VISIBLE_TX_FILTER
            );
            let mut stmt = conn.prepare_cached(&splits_sql)?;
            let mut per_account: HashMap<String, (f64, f64)> = HashMap::new();
            let mut current_tx: Option<(String, String)> = None;
            let mut tx_by_commodity: HashMap<String, (f64, f64)> = HashMap::new();

            let flush_tx = |tx_guid: String,
                            post_date: String,
                            by_commodity: &mut HashMap<String, (f64, f64)>,
                            out: &mut Vec<(String, SplitEvent)>| {
                let mut entries: Vec<(String, (f64, f64))> = by_commodity.drain().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                for (commodity_guid, (shares_delta, cost_delta)) in entries {
                    out.push((
                        tx_guid.clone(),
                        SplitEvent {
                            commodity_guid,
                            post_date: post_date.clone(),
                            shares_delta,
                            cost_delta,
                        },
                    ));
                }
            };

            for row in stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, f64>(4)?,
                    row.get::<_, f64>(5)?,
                ))
            })? {
                let (commodity_guid, account_guid, tx_guid, post_date, shares_delta, cost_delta) =
                    row?;
                let acct = per_account.entry(account_guid).or_insert((0.0, 0.0));
                acct.0 += shares_delta;
                acct.1 += cost_delta;

                if current_tx
                    .as_ref()
                    .is_some_and(|(cur_tx, _)| cur_tx != &tx_guid)
                {
                    if let Some((prev_tx, prev_date)) = current_tx.take() {
                        flush_tx(
                            prev_tx,
                            prev_date,
                            &mut tx_by_commodity,
                            &mut netted_tx_events,
                        );
                    }
                }
                if current_tx.is_none() {
                    current_tx = Some((tx_guid, post_date));
                }
                let net = tx_by_commodity.entry(commodity_guid).or_insert((0.0, 0.0));
                net.0 += shares_delta;
                net.1 += cost_delta;
            }
            if let Some((prev_tx, prev_date)) = current_tx {
                flush_tx(
                    prev_tx,
                    prev_date,
                    &mut tx_by_commodity,
                    &mut netted_tx_events,
                );
            }

            holding_splits.reserve(per_account.len());
            for (account_guid, (shares, cost)) in per_account {
                let Some(meta) = account_meta.get(&account_guid) else {
                    continue;
                };
                holding_splits.push(HoldingSplit {
                    commodity_guid: meta.commodity_guid.clone(),
                    mnemonic: meta.mnemonic.clone(),
                    full_name: meta.full_name.clone(),
                    namespace: meta.namespace.clone(),
                    account_guid,
                    account_name: meta.account_name.clone(),
                    account_description: meta.account_description.clone(),
                    account_code: meta.account_code.clone(),
                    shares,
                    cost,
                });
            }
            holding_splits.sort_by(|a, b| {
                a.mnemonic
                    .cmp(&b.mnemonic)
                    .then_with(|| a.account_guid.cmp(&b.account_guid))
            });
        }

        Ok(PortfolioContext {
            report_currency,
            fx_history,
            cached_prices,
            guid_to_quote,
            holding_splits,
            netted_tx_events,
        })
    }

    fn quote_currency(&self, commodity_guid: &str) -> &str {
        self.guid_to_quote
            .get(commodity_guid)
            .map(String::as_str)
            .unwrap_or(&self.report_currency)
    }

    fn convert_latest(&self, amount: f64, from_currency: &str) -> f64 {
        if amount == 0.0 || self.report_currency.is_empty() || from_currency == self.report_currency
        {
            return amount;
        }
        let rate = self.fx_history.latest_rate(from_currency).unwrap_or(1.0);
        amount * rate
    }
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

/// Build one entry per tracked commodity: every non-currency commodity that has
/// either splits in investment accounts or at least one stored price. Commodities
/// without positions surface as zero-share rows so sold-out / watch-only
/// securities remain visible (and their price history reachable).
fn build_holdings(
    conn: &Connection,
    ctx: &PortfolioContext,
) -> Result<Vec<PortfolioHolding>, AppError> {
    let mut meta_by_guid: HashMap<String, CommodityMeta> = HashMap::new();
    let mut with_splits: HashSet<String> = HashSet::new();
    for r in &ctx.holding_splits {
        with_splits.insert(r.commodity_guid.clone());
        meta_by_guid
            .entry(r.commodity_guid.clone())
            .or_insert_with(|| CommodityMeta {
                mnemonic: r.mnemonic.clone(),
                full_name: r.full_name.clone(),
                namespace: r.namespace.clone(),
            });
    }
    for c in list_commodities(conn)? {
        meta_by_guid
            .entry(c.guid.clone())
            .or_insert_with(|| CommodityMeta {
                mnemonic: c.mnemonic,
                full_name: c.full_name,
                namespace: c.namespace,
            });
    }

    let mut commodity_map: HashMap<String, CommodityGroup> = HashMap::new();
    // Seed groups: everything with splits, plus priced-only commodities.
    for (guid, meta) in &meta_by_guid {
        if !with_splits.contains(guid) && !ctx.cached_prices.contains_key(guid) {
            continue;
        }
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

    for r in &ctx.holding_splits {
        let quote_currency = ctx.quote_currency(&r.commodity_guid);
        let cost_converted = ctx.convert_latest(r.cost, quote_currency);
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

    let holdings = commodity_map
        .into_iter()
        .map(|(guid, group)| {
            let price_info = ctx.cached_prices.get(&guid);
            let price = price_info.map(|p| p.price);
            let price_date = price_info.map(|p| p.date.clone());
            let prev_price = price_info.and_then(|p| p.prev_price);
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
    let mut ctx = PortfolioContext::load(conn)?;
    let mut holdings = build_holdings(conn, &ctx)?;
    let inputs = returns::load_return_inputs(conn, &ctx, None)?;
    let method = settings::cost_basis_method(conn)?;
    let end_date = Local::now().date_naive();
    for h in holdings.iter_mut() {
        returns::attach_returns(h, &inputs, method, end_date);
    }
    let (total_market_value, total_cost_basis, total_gain_loss, holdings) =
        finalize_totals(holdings);
    let total_xirr = returns::total_xirr(&inputs, total_market_value, end_date);
    let total_open_cost_basis = holdings.iter().map(|h| h.open_cost_basis).sum();
    let total_unrealized_gain: f64 = holdings.iter().filter_map(|h| h.unrealized_gain).sum();
    let total_realized_gain: f64 = holdings.iter().map(|h| h.realized_gain).sum();
    let total_dividends: f64 = holdings.iter().map(|h| h.dividends).sum();
    drop(inputs);
    let value_trend = trend::build_value_trend(conn, &mut ctx, None, None)?;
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

pub(crate) fn fetch_holding_transactions_inner(
    conn: &Connection,
    commodity_guid: &str,
    page: i64,
    page_size: i64,
    search: Option<&str>,
) -> Result<HoldingTransactionsResult, AppError> {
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

    let mut running = 0.0;
    let mut rows: Vec<(HoldingTxRow, f64)> = stmt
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
            let shares_delta: f64 = row.get(7)?;
            Ok(HoldingTxRow {
                guid: row.get(0)?,
                post_date: row.get(1)?,
                description: row.get(2)?,
                num: row.get(3)?,
                notes: row.get(4)?,
                account_name,
                account_description,
                account_code,
                shares_delta,
                value_delta: row.get(8)?,
            })
        })?
        .map(|res| {
            let r = res?;
            // Running share balance accumulates in ascending date order so
            // every page carries a globally correct balance.
            running += r.shares_delta;
            Ok((r, running))
        })
        .collect::<Result<Vec<_>, rusqlite::Error>>()?;

    let total = rows.len() as i64;
    let (page_size, total_pages, safe_page, offset) = utils::paginate(total, page, page_size);

    // Rows are already sorted `(post_date ASC, guid ASC)`: reversing produces
    // newest-first display order in O(N) without an extra sort or HashMap.
    rows.reverse();

    let transactions = rows
        .into_iter()
        .skip(offset as usize)
        .take(page_size as usize)
        .map(|(r, running_shares)| HoldingTransaction {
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
        })
        .collect();

    Ok(HoldingTransactionsResult {
        transactions,
        total,
        page: safe_page,
        page_size,
        total_pages,
    })
}

pub(crate) fn fetch_holding_overview_inner(
    conn: &Connection,
    commodity_guid: &str,
) -> Result<HoldingOverview, AppError> {
    let mut ctx = PortfolioContext::load(conn)?;
    // Allocation is relative to the whole portfolio, so it is derived from the
    // unfiltered holdings rather than the single-commodity aggregation.
    let all_holdings = build_holdings(conn, &ctx)?;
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
    let (open_lots, dividend_history) = {
        let inputs = returns::load_return_inputs(conn, &ctx, Some(commodity_guid))?;
        let method = settings::cost_basis_method(conn)?;
        let lots =
            returns::attach_returns(&mut holding, &inputs, method, Local::now().date_naive());
        let open_lots = open_lot_rows(&holding, lots);
        let mut dividend_history: Vec<HoldingDividend> =
            returns::holding_dividends(&inputs, commodity_guid).collect();
        dividend_history.reverse();
        (open_lots, dividend_history)
    };
    let dividend_accounts = dividends::linked_accounts(conn, commodity_guid)?;

    let price_history = get_price_history(conn, commodity_guid)?;
    let manual_prices_only = manual_prices::is_manual_only(conn, commodity_guid)?;
    let value_trend =
        trend::build_value_trend(conn, &mut ctx, Some(commodity_guid), Some(&price_history))?;

    Ok(HoldingOverview {
        holding,
        dividend_history,
        dividend_accounts,
        open_lots,
        price_history,
        manual_prices_only,
        value_trend,
    })
}

pub(crate) fn fetch_holding_meta_inner(
    conn: &Connection,
    commodity_guid: &str,
) -> Result<HoldingMeta, AppError> {
    let (mnemonic, full_name, namespace): (String, Option<String>, String) = conn
        .prepare_cached("SELECT mnemonic, fullname, namespace FROM commodities WHERE guid = ?1")?
        .query_row([commodity_guid], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?
        .ok_or_else(|| AppError::NotFound(format!("Holding not found: {commodity_guid}")))?;

    let accounts_sql = if utils::has_future_transactions(conn)? {
        format!(
            "SELECT a.guid, a.name, a.description, a.code,
                    COALESCE(SUM({qty}), 0) AS shares
             FROM accounts a
             JOIN splits s ON s.account_guid = a.guid
             JOIN transactions t ON t.guid = s.tx_guid
             WHERE a.commodity_guid = ?1
               AND a.account_type IN ({inv})
               AND a.placeholder = 0
               AND {vis}
             GROUP BY a.guid, a.name, a.description, a.code
             ORDER BY shares DESC, a.guid ASC",
            qty = utils::QUANTITY_AMOUNT,
            inv = utils::investment_types_sql(),
            vis = utils::VISIBLE_TX_FILTER,
        )
    } else {
        format!(
            "SELECT a.guid, a.name, a.description, a.code,
                    COALESCE(SUM({qty}), 0) AS shares
             FROM accounts a
             JOIN splits s ON s.account_guid = a.guid
             WHERE a.commodity_guid = ?1
               AND a.account_type IN ({inv})
               AND a.placeholder = 0
             GROUP BY a.guid, a.name, a.description, a.code
             ORDER BY shares DESC, a.guid ASC",
            qty = utils::QUANTITY_AMOUNT,
            inv = utils::investment_types_sql(),
        )
    };
    let accounts: Vec<HoldingMetaAccount> = {
        let mut stmt = conn.prepare_cached(&accounts_sql)?;
        let rows = stmt
            .query_map([commodity_guid], |row| {
                Ok(HoldingMetaAccount {
                    account_guid: row.get(0)?,
                    account_name: row.get(1)?,
                    account_description: row.get(2)?,
                    account_code: row.get(3)?,
                    shares: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };

    let dividend_accounts = dividends::linked_accounts(conn, commodity_guid)?;

    Ok(HoldingMeta {
        commodity_guid: commodity_guid.to_string(),
        mnemonic,
        full_name,
        namespace,
        accounts,
        dividend_accounts,
    })
}

pub(crate) fn fetch_holding_detail_inner(
    conn: &Connection,
    commodity_guid: &str,
    page: i64,
    page_size: i64,
    search: Option<&str>,
) -> Result<HoldingDetail, AppError> {
    let overview = fetch_holding_overview_inner(conn, commodity_guid)?;
    let tx_page = fetch_holding_transactions_inner(conn, commodity_guid, page, page_size, search)?;

    Ok(HoldingDetail {
        holding: overview.holding,
        dividend_history: overview.dividend_history,
        dividend_accounts: overview.dividend_accounts,
        open_lots: overview.open_lots,
        price_history: overview.price_history,
        manual_prices_only: overview.manual_prices_only,
        value_trend: overview.value_trend,
        transactions: tx_page.transactions,
        total: tx_page.total,
        page: tx_page.page,
        page_size: tx_page.page_size,
        total_pages: tx_page.total_pages,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_portfolio_data(state: State<'_, AppState>) -> Result<PortfolioData, AppError> {
    run_read_blocking(state.db.clone(), fetch_portfolio_data_inner).await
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
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_holding_detail_inner(conn, &commodity_guid, page, page_size, search.as_deref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_holding_overview(
    state: State<'_, AppState>,
    commodity_guid: String,
) -> Result<HoldingOverview, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_holding_overview_inner(conn, &commodity_guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_holding_transactions(
    state: State<'_, AppState>,
    commodity_guid: String,
    page: i64,
    page_size: i64,
    search: Option<String>,
) -> Result<HoldingTransactionsResult, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_holding_transactions_inner(conn, &commodity_guid, page, page_size, search.as_deref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_holding_meta(
    state: State<'_, AppState>,
    commodity_guid: String,
) -> Result<HoldingMeta, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_holding_meta_inner(conn, &commodity_guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_allocation_targets(
    state: State<'_, AppState>,
) -> Result<Vec<AllocationTarget>, AppError> {
    run_read_blocking(state.db.clone(), fetch_allocation_targets_inner).await
}

#[tauri::command]
#[specta::specta]
pub async fn save_allocation_targets(
    state: State<'_, AppState>,
    targets: Vec<AllocationTargetInput>,
) -> Result<Vec<AllocationTarget>, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        targets::save_allocation_targets_inner(conn, &targets)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_realized_gains(
    state: State<'_, AppState>,
    year: i32,
) -> Result<RealizedGainsReport, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        returns::realized_gains_inner(conn, year)
    })
    .await
}

#[cfg(test)]
pub(super) mod tests {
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

    #[expect(
        clippy::too_many_arguments,
        reason = "test helper matching transaction and split columns"
    )]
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

        let p1 = fetch_holding_transactions_inner(&conn, "sec-aapl", 1, 2, None).unwrap();
        assert_eq!((p1.total, p1.page, p1.total_pages), (3, 1, 2));
        assert_eq!(p1.transactions.len(), 2);
        // Newest first, with globally correct running balances (10 + 5 - 8).
        assert_eq!(p1.transactions[0].guid, "t3");
        assert_eq!(p1.transactions[0].running_shares, 7.0);
        assert_eq!(p1.transactions[0].num.as_deref(), Some("S1"));
        assert_eq!(p1.transactions[0].notes.as_deref(), Some("trim"));
        assert_eq!(p1.transactions[1].guid, "t2");
        assert_eq!(p1.transactions[1].running_shares, 15.0);
        assert_eq!(p1.transactions[1].num, None);

        let p2 = fetch_holding_transactions_inner(&conn, "sec-aapl", 2, 2, None).unwrap();
        assert_eq!(p2.transactions.len(), 1);
        assert_eq!(p2.transactions[0].guid, "t1");
        assert_eq!(p2.transactions[0].running_shares, 10.0);
        assert_eq!(p2.transactions[0].account_name, "Brokerage");
        assert_eq!(
            p2.transactions[0].account_description.as_deref(),
            Some("Brokerage acct")
        );

        // Out-of-range pages clamp to the last valid page.
        let clamped = fetch_holding_transactions_inner(&conn, "sec-aapl", 99, 2, None).unwrap();
        assert_eq!(clamped.page, 2);
        assert_eq!(clamped.transactions.len(), 1);
    }

    #[test]
    fn holding_activity_search_matches_description_num_and_notes() {
        let conn = setup();

        // Notes match.
        let page =
            fetch_holding_transactions_inner(&conn, "sec-aapl", 1, 25, Some("trim")).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.transactions[0].guid, "t3");

        // Number match.
        let page = fetch_holding_transactions_inner(&conn, "sec-aapl", 1, 25, Some("B1")).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.transactions[0].guid, "t1");

        // Description match (LIKE is ASCII case-insensitive).
        let page = fetch_holding_transactions_inner(&conn, "sec-aapl", 1, 25, Some("buy")).unwrap();
        assert_eq!(page.total, 2);

        // LIKE metacharacters match literally, not as wildcards.
        let page = fetch_holding_transactions_inner(&conn, "sec-aapl", 1, 25, Some("%")).unwrap();
        assert_eq!(page.total, 0);

        // No match yields an empty page.
        let page = fetch_holding_transactions_inner(&conn, "sec-aapl", 1, 25, Some("zzz")).unwrap();
        assert_eq!(page.total, 0);
        assert!(page.transactions.is_empty());
    }

    #[test]
    fn holding_without_activity_returns_empty_page() {
        let conn = setup();
        let page = fetch_holding_transactions_inner(&conn, "c-eur", 1, 25, None).unwrap();
        assert_eq!(page.total, 0);
        assert!(page.transactions.is_empty());
    }

    pub(super) fn setup_valued_portfolio() -> Connection {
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

    /// AAPL book with a brokerage, a second broker, a cash account and a
    /// commissions expense, for the lot-engine integration tests.
    pub(super) fn setup_trading_book() -> Connection {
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
    pub(super) fn add_tx(conn: &Connection, tx: &str, date: &str, legs: &[(&str, i64, i64)]) {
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

    #[test]
    fn split_holding_overview_transactions_and_meta_match_detail() {
        let conn = setup_valued_portfolio();
        let detail = fetch_holding_detail_inner(&conn, "c-aapl", 1, 50, None).unwrap();
        let overview = fetch_holding_overview_inner(&conn, "c-aapl").unwrap();
        let txs = fetch_holding_transactions_inner(&conn, "c-aapl", 1, 50, None).unwrap();
        let meta = fetch_holding_meta_inner(&conn, "c-aapl").unwrap();

        assert_eq!(
            serde_json::to_value(&overview.holding).unwrap(),
            serde_json::to_value(&detail.holding).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&txs.transactions).unwrap(),
            serde_json::to_value(&detail.transactions).unwrap()
        );
        assert_eq!(txs.total, detail.total);
        assert_eq!(meta.commodity_guid, "c-aapl");
        assert_eq!(meta.mnemonic, "AAPL");
        assert_eq!(meta.accounts.len(), 1);
        assert_eq!(meta.accounts[0].account_guid, "broker");
        assert_eq!(meta.accounts[0].shares, 10.0);
        assert!(fetch_holding_meta_inner(&conn, "missing").is_err());
    }
}
