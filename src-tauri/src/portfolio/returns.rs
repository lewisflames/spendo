use chrono::NaiveDate;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

use crate::db::AppError;
use crate::dividends;
use crate::fx;
use crate::lots;
use crate::prices;
use crate::settings;
use crate::sql;
use crate::utils;

use super::xirr::{xirr_percent, XIRR_DUST};
use super::{load_netted_tx_events, PortfolioContext, PortfolioHolding, SplitEvent};

/// Net share moves below this don't count as a trade when sharing out fees
/// or computing average cost.
const SHARE_DUST: f64 = 1e-9;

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

/// Dated inputs for XIRR and the lot engine, pre-grouped by `commodity_guid`
/// so per-holding lookups run in O(1) instead of O(H * (E + D)).
pub(super) struct ReturnInputs<'a> {
    pub(super) events_by_commodity: HashMap<String, Vec<SplitEvent>>,
    pub(super) dividends_by_commodity: HashMap<String, Vec<dividends::DividendEvent>>,
    fx_history: &'a fx::FxHistory,
    report_currency: &'a str,
    guid_to_quote: &'a HashMap<String, String>,
}

impl<'a> ReturnInputs<'a> {
    fn events_for(&self, commodity_guid: &str) -> &[SplitEvent] {
        self.events_by_commodity
            .get(commodity_guid)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn dividends_for(&self, commodity_guid: &str) -> &[dividends::DividendEvent] {
        self.dividends_by_commodity
            .get(commodity_guid)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

/// EXPENSE totals (trading fees) for the given investment transactions,
/// chunked by `sql::MAX_IN_PARAMS` so large portfolios never scan unrelated
/// EXPENSE splits across the book.
fn load_tx_fees(conn: &Connection, tx_guids: &[&str]) -> Result<HashMap<String, f64>, AppError> {
    let mut fees = HashMap::new();
    for chunk in tx_guids.chunks(sql::MAX_IN_PARAMS) {
        let placeholders = sql::in_clause(chunk.len());
        let query = format!(
            "SELECT s.tx_guid, SUM({})
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             WHERE s.tx_guid IN ({placeholders})
               AND a.account_type = 'EXPENSE'
             GROUP BY s.tx_guid",
            utils::RAW_AMOUNT
        );
        let mut stmt = conn.prepare(&query)?;
        let params: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|g| g as &dyn rusqlite::ToSql).collect();
        for row in stmt.query_map(params.as_slice(), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
        })? {
            let (tx_guid, amount) = row?;
            fees.insert(tx_guid, amount);
        }
    }
    Ok(fees)
}

type ReturnMaps = (
    HashMap<String, Vec<SplitEvent>>,
    HashMap<String, Vec<dividends::DividendEvent>>,
);

/// Allocate fees and detect dividends from netted investment events, grouping
/// both by `commodity_guid`.
fn build_return_maps(
    conn: &Connection,
    rows: &[(String, SplitEvent)],
    filter: Option<&str>,
) -> Result<ReturnMaps, AppError> {
    // `rows` is ordered by `(post_date ASC, tx_guid ASC)` so equal `tx_guid`s
    // are contiguous; deduplicate without hashing.
    let mut tx_guids: Vec<&str> = Vec::with_capacity(rows.len());
    for (tx, _) in rows {
        if tx_guids.last().copied() != Some(tx.as_str()) {
            tx_guids.push(tx.as_str());
        }
    }
    let mut fees = load_tx_fees(conn, &tx_guids)?;

    let legs: Vec<dividends::TradeLeg> = rows
        .iter()
        .map(|(tx, e)| dividends::TradeLeg {
            tx_guid: tx.clone(),
            commodity_guid: e.commodity_guid.clone(),
            shares: e.shares_delta,
            value: e.cost_delta,
        })
        .collect();
    let all_dividends = dividends::detect(conn, &legs)?;

    // A dividend's expenses are withholding, already netted from the
    // dividend, not a cost of the shares it reinvests.
    let dividend_txs: HashSet<&str> = all_dividends.iter().map(|d| d.tx_guid.as_str()).collect();
    fees.retain(|tx, _| !dividend_txs.contains(tx.as_str()));

    let mut dividends_by_commodity: HashMap<String, Vec<dividends::DividendEvent>> = HashMap::new();
    for d in all_dividends {
        if filter.is_some_and(|g| d.commodity_guid != g) {
            continue;
        }
        dividends_by_commodity
            .entry(d.commodity_guid.clone())
            .or_default()
            .push(d);
    }

    let mut events_by_commodity: HashMap<String, Vec<SplitEvent>> = HashMap::new();
    for e in allocate_fees(rows, &fees) {
        if filter.is_some_and(|g| e.commodity_guid != g) {
            continue;
        }
        events_by_commodity
            .entry(e.commodity_guid.clone())
            .or_default()
            .push(e);
    }

    Ok((events_by_commodity, dividends_by_commodity))
}

/// Build fee-allocated return events and dividend events reusing the shared
/// `PortfolioContext`'s already-loaded netted splits, FX history, and quote
/// currencies. Fees need every commodity in a transaction, so fee allocation
/// runs over all netted splits before optional commodity filtering.
pub(super) fn load_return_inputs<'a>(
    conn: &Connection,
    ctx: &'a PortfolioContext,
    filter: Option<&str>,
) -> Result<ReturnInputs<'a>, AppError> {
    let (events_by_commodity, dividends_by_commodity) =
        build_return_maps(conn, &ctx.netted_tx_events, filter)?;

    Ok(ReturnInputs {
        events_by_commodity,
        dividends_by_commodity,
        fx_history: &ctx.fx_history,
        report_currency: &ctx.report_currency,
        guid_to_quote: &ctx.guid_to_quote,
    })
}

/// Fold each transaction's fee into the cost of its trades (events that move
/// shares), weighted by traded value. `rows` arrive grouped by transaction.
fn allocate_fees(rows: &[(String, SplitEvent)], fees: &HashMap<String, f64>) -> Vec<SplitEvent> {
    let mut events = Vec::with_capacity(rows.len());
    let mut start = 0;
    while start < rows.len() {
        let tx = rows[start].0.as_str();
        let end = start + rows[start..].iter().take_while(|(t, _)| t == tx).count();
        let fee = fees.get(tx).copied().unwrap_or(0.0);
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
/// `date` (1.0 when they match or no rate is known). Zero-allocation lookup.
fn quote_rate(inputs: &ReturnInputs<'_>, commodity_guid: &str, date: &str) -> f64 {
    let quote = inputs
        .guid_to_quote
        .get(commodity_guid)
        .map(String::as_str)
        .unwrap_or(inputs.report_currency);
    if inputs.report_currency.is_empty() || quote == inputs.report_currency {
        return 1.0;
    }
    inputs.fx_history.rate_for_date(quote, date).unwrap_or(1.0)
}

fn append_cash_flows<'a>(
    inputs: &ReturnInputs<'_>,
    events: impl Iterator<Item = &'a SplitEvent>,
    dividends: impl Iterator<Item = &'a dividends::DividendEvent>,
    flows: &mut Vec<(NaiveDate, f64)>,
) {
    for e in events {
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
    for d in dividends {
        let Ok(date) = NaiveDate::parse_from_str(&d.post_date, "%Y-%m-%d") else {
            continue;
        };
        flows.push((
            date,
            d.amount * quote_rate(inputs, &d.commodity_guid, &d.post_date),
        ));
    }
}

/// Investor-signed cash flows in the report currency: buys (positive cost)
/// are outflows, sells and dividends are inflows. Converted at each flow's
/// own date.
fn cash_flows_from_events(
    inputs: &ReturnInputs<'_>,
    filter_guid: Option<&str>,
) -> Vec<(NaiveDate, f64)> {
    let mut flows = Vec::new();
    match filter_guid {
        Some(g) => append_cash_flows(
            inputs,
            inputs.events_for(g).iter(),
            inputs.dividends_for(g).iter(),
            &mut flows,
        ),
        None => append_cash_flows(
            inputs,
            inputs.events_by_commodity.values().flatten(),
            inputs.dividends_by_commodity.values().flatten(),
            &mut flows,
        ),
    }
    flows
}

/// Per-holding XIRR: flows plus terminal market value today. Unpriced open
/// positions would show a realized-only return, so they report `None`;
/// closed positions solve from realized flows alone.
fn holding_xirr(
    inputs: &ReturnInputs<'_>,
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
pub(super) fn total_xirr(
    inputs: &ReturnInputs<'_>,
    total_market_value: f64,
    end_date: NaiveDate,
) -> Option<f64> {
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
    inputs: &ReturnInputs<'_>,
    commodity_guid: &str,
    method: lots::CostMethod,
) -> lots::LotSummary {
    let events: Vec<lots::LotEvent> = inputs
        .events_for(commodity_guid)
        .iter()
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
pub(super) fn holding_dividends<'a>(
    inputs: &'a ReturnInputs<'a>,
    commodity_guid: &'a str,
) -> impl Iterator<Item = HoldingDividend> + 'a {
    inputs
        .dividends_for(commodity_guid)
        .iter()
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
pub(super) fn attach_returns(
    holding: &mut PortfolioHolding,
    inputs: &ReturnInputs<'_>,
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

/// Every sale matched against its lots, plus dividends, for one calendar
/// year, in the report currency.
pub(crate) fn realized_gains_inner(
    conn: &Connection,
    year: i32,
) -> Result<RealizedGainsReport, AppError> {
    realized_gains_with_fx(conn, year, None)
}

/// [`realized_gains_inner`] skipping unused latest/previous security prices and
/// `holding_splits`, and reusing a caller's `FxHistory` when provided (e.g.
/// `tax.rs`) while lazily loading only foreign quote currencies of traded or
/// dividend-paying holdings.
pub(crate) fn realized_gains_with_fx(
    conn: &Connection,
    year: i32,
    shared_fx: Option<&mut fx::FxHistory>,
) -> Result<RealizedGainsReport, AppError> {
    if !(1900..=2200).contains(&year) {
        return Err(AppError::Validation(format!(
            "That year doesn't look right: {year}"
        )));
    }
    let report_currency = fx::report_currency_or_empty(conn)?;
    let netted_tx_events = load_netted_tx_events(conn)?;
    let (events_by_commodity, dividends_by_commodity) =
        build_return_maps(conn, &netted_tx_events, None)?;

    let mut relevant_guids: Vec<&str> = events_by_commodity
        .keys()
        .chain(dividends_by_commodity.keys())
        .map(String::as_str)
        .collect();
    relevant_guids.sort_unstable();
    relevant_guids.dedup();

    let guid_to_quote = prices::latest_quote_currencies(conn, &relevant_guids)?;
    let mut foreign: Vec<&str> = if report_currency.is_empty() {
        Vec::new()
    } else {
        guid_to_quote
            .values()
            .map(String::as_str)
            .filter(|q| *q != report_currency)
            .collect()
    };
    foreign.sort_unstable();
    foreign.dedup();

    let owned_fx;
    let fx_history: &fx::FxHistory = match shared_fx {
        Some(fx_h) => {
            if !foreign.is_empty() {
                fx_h.ensure_currencies(conn, &foreign)?;
            }
            fx_h
        }
        None => {
            owned_fx = fx::FxHistory::load_for_currencies(conn, &foreign)?;
            &owned_fx
        }
    };

    let inputs = ReturnInputs {
        events_by_commodity,
        dividends_by_commodity,
        fx_history,
        report_currency: &report_currency,
        guid_to_quote: &guid_to_quote,
    };
    let method = settings::cost_basis_method(conn)?;
    let year_of = |date: &str| date.get(..4).and_then(|y| y.parse::<i32>().ok());

    let mut meta: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut stmt = conn.prepare_cached("SELECT guid, mnemonic, fullname FROM commodities")?;
    for row in stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))? {
        let (guid, mnemonic, full_name): (String, String, Option<String>) = row?;
        meta.insert(guid, (mnemonic, full_name));
    }

    let mut years: HashSet<i32> = HashSet::new();
    let mut rows = Vec::new();
    for guid in inputs.events_by_commodity.keys() {
        let (mnemonic, full_name) = meta
            .get(guid)
            .cloned()
            .unwrap_or_else(|| (guid.clone(), None));
        for d in holding_lots(&inputs, guid, method).disposals {
            let Some(y) = year_of(&d.date) else { continue };
            years.insert(y);
            if y != year {
                continue;
            }
            rows.push(RealizedGainRow {
                gain: d.gain(),
                date: d.date,
                commodity_guid: guid.clone(),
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
    for d in inputs.dividends_by_commodity.values().flatten() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portfolio::tests::{add_tx, setup_trading_book};
    use crate::portfolio::{fetch_holding_detail_inner, fetch_portfolio_data_inner};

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
        let out = allocate_fees(&rows, &fees);
        assert_eq!(out[0].cost_delta, 306.0);
        assert_eq!(out[1].cost_delta, -98.0);
        assert_eq!(out[2].cost_delta, 0.0);
        assert_eq!(out[3].cost_delta, 50.0);
    }

    #[test]
    fn chunked_fee_lookup_handles_more_than_max_in_params() {
        let conn = setup_trading_book();
        let count = sql::MAX_IN_PARAMS + 5;
        crate::db::with_tx_err(&conn, || -> Result<(), AppError> {
            for i in 0..count {
                let tx = format!("b-{i:04}");
                add_tx(
                    &conn,
                    &tx,
                    "2024-01-10",
                    &[("broker", 1, 100), ("fees", 0, 2), ("cash", -102, -102)],
                );
            }
            Ok(())
        })
        .unwrap();

        let data = fetch_portfolio_data_inner(&conn).unwrap();
        let h = &data.holdings[0];
        assert_eq!(h.shares, count as f64);
        assert!((h.open_cost_basis - (count as f64 * 102.0)).abs() < 1e-6);
    }
}
