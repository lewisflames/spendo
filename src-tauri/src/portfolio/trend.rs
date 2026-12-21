use chrono::{Datelike, Local, NaiveDate};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashMap;

use crate::db::AppError;
use crate::fx;
use crate::prices::{load_security_price_events, PriceHistoryEntry, SecurityPriceEvents};

use super::{PortfolioContext, SplitEvent};

/// Approximate number of points targeted when sampling the portfolio value trend.
const TREND_SAMPLE_TARGET: i64 = 180;

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioValuePoint {
    pub date: String,
    pub market_value: f64,
    pub cost_basis: f64,
}

fn preloaded_to_events(guid: &str, entries: &[PriceHistoryEntry]) -> SecurityPriceEvents {
    let mut quotes: Vec<String> = Vec::new();
    let mut quote_idx_map: HashMap<&str, u16> = HashMap::new();
    let mut events: Vec<(i32, u16, f64, u16)> = Vec::with_capacity(entries.len());
    for e in entries {
        let Some(day_key) = fx::parse_day_key(&e.date) else {
            continue;
        };
        let q_idx = match quote_idx_map.get(e.currency.as_str()) {
            Some(&idx) => idx,
            None => {
                let Ok(idx) = u16::try_from(quotes.len()) else {
                    continue;
                };
                quotes.push(e.currency.clone());
                quote_idx_map.insert(e.currency.as_str(), idx);
                idx
            }
        };
        events.push((day_key, 0, e.price, q_idx));
    }
    SecurityPriceEvents {
        commodities: vec![guid.to_string()],
        quotes,
        events,
    }
}

/// Build the portfolio (or single-holding) value trend reusing the request's
/// already-loaded splits, FX history, and quote currencies. When
/// `preloaded_prices` is provided (single-holding detail already loaded
/// `price_history`), no extra price query is run.
pub(super) fn build_value_trend(
    conn: &Connection,
    ctx: &mut PortfolioContext,
    filter: Option<&str>,
    preloaded_prices: Option<&[PriceHistoryEntry]>,
) -> Result<Vec<PortfolioValuePoint>, AppError> {
    let events: Vec<&SplitEvent> = ctx
        .netted_tx_events
        .iter()
        .map(|(_, e)| e)
        .filter(|e| filter.is_none_or(|g| e.commodity_guid == g))
        .collect();
    if events.is_empty() {
        return Ok(vec![]);
    }

    let first_date_str = events[0].post_date.get(..10).ok_or_else(|| {
        AppError::Validation(format!("Invalid first date: {}", events[0].post_date))
    })?;
    let first_date = NaiveDate::parse_from_str(first_date_str, "%Y-%m-%d")
        .map_err(|e| AppError::Validation(format!("Invalid first date: {e}")))?;
    let end_date = Local::now().date_naive();

    let price_events = match (filter, preloaded_prices) {
        (Some(guid), Some(entries)) => preloaded_to_events(guid, entries),
        (Some(guid), None) => load_security_price_events(conn, Some(&[guid]))?,
        (None, _) => {
            let mut held_guids: Vec<&str> =
                events.iter().map(|e| e.commodity_guid.as_str()).collect();
            held_guids.sort_unstable();
            held_guids.dedup();
            load_security_price_events(conn, Some(&held_guids))?
        }
    };

    // Ensure FX history covers any historical quote currency present in price_events.
    if !ctx.report_currency.is_empty() && !price_events.quotes.is_empty() {
        let extra: Vec<&str> = price_events
            .quotes
            .iter()
            .map(String::as_str)
            .filter(|q| !q.is_empty() && *q != ctx.report_currency)
            .collect();
        if !extra.is_empty() {
            ctx.fx_history.ensure_currencies(conn, &extra)?;
        }
    }

    accumulate_trend(
        &events,
        &price_events,
        &ctx.fx_history,
        &ctx.report_currency,
        &ctx.guid_to_quote,
        sample_trend_dates(first_date, end_date),
    )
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
/// position in the report currency per date. Native prices and their quote
/// currencies are tracked separately so non-price days still revalue at that
/// sample day's FX rate.
fn accumulate_trend(
    events: &[&SplitEvent],
    price_events: &SecurityPriceEvents,
    fx_history: &fx::FxHistory,
    report_currency: &str,
    guid_to_quote: &HashMap<String, String>,
    sample_dates: Vec<NaiveDate>,
) -> Result<Vec<PortfolioValuePoint>, AppError> {
    let mut running_shares: HashMap<&str, f64> = HashMap::new();
    let mut running_cost: HashMap<&str, f64> = HashMap::new();
    let mut running_prices: HashMap<&str, (f64, &str)> = HashMap::new();
    let mut event_idx: usize = 0;
    let mut price_idx: usize = 0;
    let mut trend: Vec<PortfolioValuePoint> = Vec::with_capacity(sample_dates.len());

    for day in sample_dates {
        let day_key = day.year() * 10_000 + (day.month() as i32) * 100 + (day.day() as i32);
        let date_str = day.format("%Y-%m-%d").to_string();

        // Advance splits on or before this date (cost accumulates in the
        // commodity's own quote currency).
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
            let e = events[event_idx];
            *running_shares
                .entry(e.commodity_guid.as_str())
                .or_insert(0.0) += e.shares_delta;
            *running_cost.entry(e.commodity_guid.as_str()).or_insert(0.0) += e.cost_delta;
            event_idx += 1;
        }

        // Advance native prices on or before this date.
        while price_idx < price_events.events.len() {
            let (p_day, c_idx, price, q_idx) = price_events.events[price_idx];
            if p_day > day_key {
                break;
            }
            let commodity_guid = price_events.commodities[c_idx as usize].as_str();
            let quote = price_events.quotes[q_idx as usize].as_str();
            running_prices.insert(commodity_guid, (price, quote));
            price_idx += 1;
        }

        let fx_rate = |quote: &str| -> f64 {
            if report_currency.is_empty() || quote.is_empty() || quote == report_currency {
                1.0
            } else {
                fx_history.rate_for_day_key(quote, day_key).unwrap_or(1.0)
            }
        };

        // Compute market value (report currency) at this sample day's FX rate.
        let mut market_value = 0.0;
        for (guid, shares) in &running_shares {
            if *shares == 0.0 {
                continue;
            }
            if let Some(&(native_price, quote)) = running_prices.get(guid) {
                market_value += shares * native_price * fx_rate(quote);
            }
        }

        // Cost basis converted to the report currency at this date's FX.
        let cost_basis: f64 = running_cost
            .iter()
            .map(|(guid, cost)| {
                let quote = guid_to_quote.get(*guid).map(String::as_str).unwrap_or("");
                cost * fx_rate(quote)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;
    use crate::portfolio::tests::setup_valued_portfolio;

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

        let mut ctx = PortfolioContext::load(&conn).unwrap();
        let trend = build_value_trend(&conn, &mut ctx, None, None).unwrap();
        let last = trend.last().unwrap();
        // 10 × c-aapl @ 150 + 2 × c-aapl-2 @ 20; XYZ stays unpriced.
        assert!(
            (last.market_value - 1540.0).abs() < 1e-6,
            "got {}",
            last.market_value
        );
    }

    /// Regression: storing already-converted prices in `running_prices` used to
    /// freeze stale FX rates on non-price days whenever FX moved without a new
    /// security price.
    #[test]
    fn value_trend_reapplies_daily_fx_on_non_price_days() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-eur', 'EUR', 'CURRENCY', NULL),
             ('c-usd', 'USD', 'CURRENCY', NULL),
             ('c-aapl', 'AAPL', 'NASDAQ', 'Apple Inc');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
             ('broker', 'Broker', 'STOCK', 'root', 0, 'c-aapl');
             INSERT INTO transactions (guid, post_date) VALUES ('t1', '2024-03-01');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units) VALUES
             ('s1', 't1', 'broker', 10000000, 1000000000);
             -- Security priced once on Mar 1 at $100 USD; FX moves on Mar 2 with no new AAPL price.
             INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date) VALUES
             ('p-aapl-1', 'c-aapl', 'c-usd', 100, 1, '2024-03-01'),
             ('p-fx-1',   'c-usd',  'c-eur',  90, 100, '2024-03-01'),
             ('p-fx-2',   'c-usd',  'c-eur', 110, 100, '2024-03-02');",
        )
        .unwrap();

        let ctx = PortfolioContext::load(&conn).unwrap();
        let events: Vec<&SplitEvent> = ctx.netted_tx_events.iter().map(|(_, e)| e).collect();
        let price_events = load_security_price_events(&conn, None).unwrap();
        let sample_dates = vec![
            NaiveDate::from_ymd_opt(2024, 3, 1).unwrap(),
            NaiveDate::from_ymd_opt(2024, 3, 2).unwrap(),
        ];
        let trend = accumulate_trend(
            &events,
            &price_events,
            &ctx.fx_history,
            &ctx.report_currency,
            &ctx.guid_to_quote,
            sample_dates,
        )
        .unwrap();

        assert_eq!(trend.len(), 2);
        // Mar 1: 10 shares * $100 * 0.90 = 900 EUR
        assert!((trend[0].market_value - 900.0).abs() < 1e-9);
        // Mar 2 (no new AAPL price, USD/EUR moved to 1.10): 10 * $100 * 1.10 = 1100 EUR
        assert!((trend[1].market_value - 1100.0).abs() < 1e-9);
    }
}
