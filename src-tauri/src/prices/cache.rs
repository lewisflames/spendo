use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

use crate::db::AppError;
use crate::fx;
use crate::price_source::PriceOrigin;
use crate::utils;

/// `prices` with one row per commodity and day, for every read that values
/// or lists security prices (alias it `p`). A day (the date's first ten
/// characters: imported prices can carry a time) can hold a fetched price
/// and a manual one: the manual price wins (`source IS 'manual'`,
/// NULL-safe), else the later time, then the later guid. Manual guids
/// (`<commodity>-<date>-manual`) also sort after the fetched one
/// (`<commodity>-<date>`), so an older Spendo reading the book by guid alone
/// picks the same price.
pub(crate) const DAY_PRICES: &str = "(SELECT * FROM (
        SELECT *, ROW_NUMBER() OVER (
            PARTITION BY commodity_guid, substr(date, 1, 10)
            ORDER BY (source IS 'manual') DESC, date DESC, guid DESC
        ) AS day_rank
        FROM prices
    ) WHERE day_rank = 1)";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommodityInfo {
    pub guid: String,
    pub mnemonic: String,
    pub namespace: String,
    pub full_name: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PriceEntry {
    pub mnemonic: String,
    pub price: f64,
    pub price_date: String,
    pub currency: String,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PriceHistoryEntry {
    /// The price row's guid: what editing or deleting a manual price names.
    pub guid: String,
    pub date: String,
    pub price: f64,
    pub currency: String,
    /// Where the price came from; `None` when unknown (stored before
    /// version 6, by an older Spendo, or from a source this one doesn't know).
    pub source: Option<PriceOrigin>,
}

pub fn list_commodities(conn: &Connection) -> Result<Vec<CommodityInfo>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT guid, mnemonic, namespace, fullname
             FROM commodities
             WHERE namespace != 'CURRENCY'
             AND namespace != 'template'
             ORDER BY namespace, mnemonic",
    )?;

    let rows = stmt
        .query_map([], |row| {
            Ok(CommodityInfo {
                guid: row.get(0)?,
                mnemonic: row.get(1)?,
                namespace: row.get(2)?,
                full_name: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

/// One stored price row: `price` is in the `quote` currency as of `date`.
struct RawPrice {
    commodity_guid: String,
    mnemonic: String,
    price: f64,
    date: String,
    /// Quote currency mnemonic.
    quote: String,
}

/// Latest (and optionally previous) cached security price, normalized to the
/// report currency alongside the latest price's raw quote currency.
#[derive(Debug, Clone)]
pub struct CachedSecurityPrice {
    pub price: f64,
    pub date: String,
    pub quote_currency: String,
    pub prev_price: Option<f64>,
}

/// Latest and (optionally) previous day's raw price per non-currency commodity,
/// using per-commodity indexed `LIMIT 1` lookups instead of a full-table double
/// window sort. Tie-breaking matches [`DAY_PRICES`]: latest day
/// (`substr(date, 1, 10) DESC`), manual price first, then later time and later
/// guid.
fn fetch_raw_security_prices(
    conn: &Connection,
    include_prev: bool,
) -> Result<Vec<(RawPrice, Option<RawPrice>)>, AppError> {
    let commodities: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT guid, mnemonic FROM commodities WHERE namespace != 'CURRENCY'",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if commodities.is_empty() {
        return Ok(vec![]);
    }

    let latest_sql = format!(
        "SELECT {} AS price, p.date, cur.mnemonic AS quote
         FROM prices p
         JOIN commodities cur ON cur.guid = p.currency_guid
         WHERE p.commodity_guid = ?1
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC
         LIMIT 1",
        utils::PRICE_AMOUNT
    );
    let prev_sql = format!(
        "SELECT {} AS price, p.date, cur.mnemonic AS quote
         FROM prices p
         JOIN commodities cur ON cur.guid = p.currency_guid
         WHERE p.commodity_guid = ?1
           AND substr(p.date, 1, 10) < substr(?2, 1, 10)
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC
         LIMIT 1",
        utils::PRICE_AMOUNT
    );

    let mut latest_stmt = conn.prepare_cached(&latest_sql)?;
    let mut prev_stmt = if include_prev {
        Some(conn.prepare_cached(&prev_sql)?)
    } else {
        None
    };

    let mut out = Vec::with_capacity(commodities.len());
    for (guid, mnemonic) in commodities {
        let latest: Option<(f64, String, String)> = latest_stmt
            .query_row([&guid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?;
        let Some((price, date, quote)) = latest else {
            continue;
        };
        let prev = match prev_stmt.as_mut() {
            Some(stmt) => stmt
                .query_row(rusqlite::params![&guid, &date], |row| {
                    Ok(RawPrice {
                        commodity_guid: guid.clone(),
                        mnemonic: mnemonic.clone(),
                        price: row.get(0)?,
                        date: row.get(1)?,
                        quote: row.get(2)?,
                    })
                })
                .optional()?,
            None => None,
        };
        out.push((
            RawPrice {
                commodity_guid: guid,
                mnemonic,
                price,
                date,
                quote,
            },
            prev,
        ));
    }

    Ok(out)
}

pub(super) fn get_latest_live_prices(conn: &Connection) -> Result<Vec<PriceEntry>, AppError> {
    Ok(fetch_raw_security_prices(conn, false)?
        .into_iter()
        .map(|(p, _)| PriceEntry {
            mnemonic: p.mnemonic,
            price: p.price,
            price_date: p.date,
            currency: p.quote,
        })
        .collect())
}

pub fn get_last_refresh_timestamp(conn: &Connection) -> Result<Option<String>, AppError> {
    let result: Option<String> =
        conn.query_row("SELECT MAX(refreshed_at) FROM refresh_log", [], |row| {
            row.get(0)
        })?;
    Ok(result)
}

/// Commodity GUIDs that have at least one stored price row, of any source.
pub(super) fn priced_commodity_guids(conn: &Connection) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn.prepare("SELECT DISTINCT commodity_guid FROM prices")?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(rows)
}

/// One commodity's prices, oldest first: the price that counts for each day
/// (a manual one over a fetched one, see [`DAY_PRICES`]).
pub fn get_price_history(
    conn: &Connection,
    commodity_guid: &str,
) -> Result<Vec<PriceHistoryEntry>, AppError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT p.guid,
                    p.date,
                    {} as price,
                    cur.mnemonic as currency,
                    p.source
             FROM {DAY_PRICES} p
             JOIN commodities cur ON cur.guid = p.currency_guid
             WHERE p.commodity_guid = ?1
             ORDER BY p.date ASC",
        utils::PRICE_AMOUNT
    ))?;

    let rows = stmt
        .query_map([commodity_guid], |row| {
            let source: Option<String> = row.get(4)?;
            Ok(PriceHistoryEntry {
                guid: row.get(0)?,
                date: row.get(1)?,
                price: row.get(2)?,
                currency: row.get(3)?,
                source: source.as_deref().and_then(PriceOrigin::from_stored),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

fn normalize_raw_price(
    p: &RawPrice,
    report_currency: &str,
    fx_history: Option<&fx::FxHistory>,
) -> f64 {
    if report_currency.is_empty() || p.quote == report_currency {
        return p.price;
    }
    let rate = fx_history
        .and_then(|fx| fx.rate_for_date(&p.quote, &p.date))
        .unwrap_or(1.0);
    p.price * rate
}

/// Latest and previous security prices normalized to `report_currency`, plus
/// each commodity's latest raw quote currency, in one pass reusing a
/// caller-loaded `FxHistory`.
pub fn get_cached_security_prices_with_fx(
    conn: &Connection,
    report_currency: &str,
    fx_history: &fx::FxHistory,
) -> Result<HashMap<String, CachedSecurityPrice>, AppError> {
    let rows = fetch_raw_security_prices(conn, true)?;
    Ok(rows
        .into_iter()
        .map(|(latest, prev)| {
            let price = normalize_raw_price(&latest, report_currency, Some(fx_history));
            let prev_price = prev
                .as_ref()
                .map(|p| normalize_raw_price(p, report_currency, Some(fx_history)));
            (
                latest.commodity_guid,
                CachedSecurityPrice {
                    price,
                    date: latest.date,
                    quote_currency: latest.quote,
                    prev_price,
                },
            )
        })
        .collect())
}

/// Latest price per commodity GUID, normalized to the report currency.
pub fn get_cached_prices_map(conn: &Connection) -> Result<HashMap<String, f64>, AppError> {
    let rows = fetch_raw_security_prices(conn, false)?;
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    let report_mnemonic = fx::report_currency_or_empty(conn)?;
    let needs_fx = !report_mnemonic.is_empty()
        && rows
            .iter()
            .any(|(latest, _)| latest.quote != report_mnemonic);
    let fx_history = if needs_fx {
        Some(fx::FxHistory::load(conn)?)
    } else {
        None
    };
    Ok(rows
        .into_iter()
        .map(|(latest, _)| {
            let price = normalize_raw_price(&latest, &report_mnemonic, fx_history.as_ref());
            (latest.commodity_guid, price)
        })
        .collect())
}

/// Price map keyed by commodity GUID: (price, price date).
#[cfg(test)]
type PriceDateMap = HashMap<String, (f64, String)>;

/// Latest and second-latest price maps in one pass, using indexed per-commodity
/// lookups and zero-allocation FX lookups.
#[cfg(test)]
pub fn get_cached_price_maps(conn: &Connection) -> Result<(PriceDateMap, PriceDateMap), AppError> {
    let rows = fetch_raw_security_prices(conn, true)?;
    if rows.is_empty() {
        return Ok((HashMap::new(), HashMap::new()));
    }
    let report_mnemonic = fx::report_currency_or_empty(conn)?;
    let needs_fx = !report_mnemonic.is_empty()
        && rows.iter().any(|(latest, prev)| {
            latest.quote != report_mnemonic
                || prev.as_ref().is_some_and(|p| p.quote != report_mnemonic)
        });
    let fx_history = if needs_fx {
        Some(fx::FxHistory::load(conn)?)
    } else {
        None
    };
    let mut latest_map = HashMap::with_capacity(rows.len());
    let mut prev_map = HashMap::with_capacity(rows.len());
    for (latest, prev) in rows {
        let price = normalize_raw_price(&latest, &report_mnemonic, fx_history.as_ref());
        latest_map.insert(latest.commodity_guid.clone(), (price, latest.date));
        if let Some(p) = prev {
            let prev_price = normalize_raw_price(&p, &report_mnemonic, fx_history.as_ref());
            prev_map.insert(p.commodity_guid, (prev_price, p.date));
        }
    }
    Ok((latest_map, prev_map))
}

/// Date-ordered price history per commodity GUID, loaded once per request for
/// as-of valuations (e.g. the net worth trend). Lookups normalize to the
/// report currency at the price's own date, like `get_cached_prices_map`.
pub struct PriceHistory {
    /// Commodity GUID → ascending [(day, price, quote mnemonic)], one entry
    /// per day (`YYYY-MM-DD`, truncated from any stored timestamp).
    by_commodity: HashMap<String, Vec<(String, f64, String)>>,
}

impl PriceHistory {
    pub fn load(conn: &Connection) -> Result<PriceHistory, AppError> {
        let mut stmt = conn.prepare(&format!(
            "SELECT c.guid, substr(p.date, 1, 10) AS day, {} as price, cur.mnemonic
             FROM {DAY_PRICES} p
             JOIN commodities c ON c.guid = p.commodity_guid
             JOIN commodities cur ON cur.guid = p.currency_guid
             WHERE c.namespace != 'CURRENCY'
             ORDER BY c.guid ASC, day ASC",
            utils::PRICE_AMOUNT
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut by_commodity: HashMap<String, Vec<(String, f64, String)>> = HashMap::new();
        for row in rows {
            let (guid, day, price, quote) = row?;
            // One row per day already (`DAY_PRICES`), normalized to YYYY-MM-DD.
            by_commodity
                .entry(guid)
                .or_default()
                .push((day, price, quote));
        }
        Ok(PriceHistory { by_commodity })
    }

    /// Report-currency price as of `date`: the latest price on or before it,
    /// else the earliest known one (holdings bought before their price history
    /// starts are better approximated than zeroed). `None` without any price.
    pub fn price_as_of(
        &self,
        commodity_guid: &str,
        date: &str,
        report_currency: &str,
        fx_history: &fx::FxHistory,
    ) -> Option<f64> {
        let evs = self.by_commodity.get(commodity_guid)?;
        let day = date.get(..10).unwrap_or(date);
        let idx = evs.partition_point(|(d, _, _)| d.as_str() <= day);
        let (price_date, price, quote) = &evs[idx.saturating_sub(1)];
        if report_currency.is_empty() || quote == report_currency {
            return Some(*price);
        }
        let rate = fx_history.rate_for_date(quote, price_date).unwrap_or(1.0);
        Some(price * rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    fn setup_commodities() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-aapl', 'AAPL', 'NASDAQ', 'Apple'),
             ('c-eur', 'EUR', 'CURRENCY', NULL)",
            [],
        )
        .unwrap();
        conn
    }

    /// Regression: cached prices were keyed by mnemonic, so two commodities
    /// sharing a ticker (same symbol on different exchanges) collapsed into one
    /// price; the window function also emitted only one row per mnemonic.
    #[test]
    fn cached_prices_keep_same_mnemonic_commodities_separate() {
        let conn = setup_commodities();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-bhp-us', 'BHP', 'NYSE', 'BHP NYSE'),
             ('c-bhp-au', 'BHP', 'ASX', 'BHP ASX')",
            [],
        )
        .unwrap();
        for (guid, value_num) in [("c-bhp-us", 5_000i64), ("c-bhp-au", 7_000)] {
            conn.execute(
                "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
                 VALUES (?1, ?2, 'c-eur', ?3, 100, '2024-01-05')",
                rusqlite::params![format!("p-{guid}"), guid, value_num],
            )
            .unwrap();
        }

        let map = get_cached_prices_map(&conn).unwrap();
        assert!((map.get("c-bhp-us").copied().unwrap() - 50.0).abs() < 1e-9);
        assert!((map.get("c-bhp-au").copied().unwrap() - 70.0).abs() < 1e-9);
    }

    /// Regression: indexed latest+prev lookup must preserve exact `DAY_PRICES`
    /// tie-breaking (manual beats fetched on the same day, timed rows on the
    /// latest day do not leak into `prev`).
    #[test]
    fn cached_price_maps_preserve_day_prices_tie_breaking_and_prev_day() {
        let conn = setup_commodities();
        conn.execute_batch(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date, source) VALUES
             ('p-d1-fetched', 'c-aapl', 'c-eur', 100, 1, '2024-03-01 16:00:00', 'yahoo'),
             ('p-d1-manual',  'c-aapl', 'c-eur', 105, 1, '2024-03-01', 'manual'),
             ('p-d2-early',   'c-aapl', 'c-eur', 110, 1, '2024-03-02 09:00:00', 'yahoo'),
             ('p-d2-late',    'c-aapl', 'c-eur', 112, 1, '2024-03-02 16:00:00', 'yahoo'),
             ('p-d2-manual',  'c-aapl', 'c-eur', 120, 1, '2024-03-02', 'manual');",
        )
        .unwrap();

        let (latest, prev) = get_cached_price_maps(&conn).unwrap();
        assert_eq!(latest["c-aapl"].0, 120.0);
        assert_eq!(prev["c-aapl"].0, 105.0);
    }

    /// Regression: `PriceHistory::load` / `price_as_of` must not drop timed
    /// `prices.date` rows (`"2024-03-31 16:00:00"`) when queried on `"2024-03-31"`.
    #[test]
    fn price_history_matches_timed_prices_on_same_day() {
        let conn = setup_commodities();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-usd', 'USD', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur');
             INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date) VALUES
             ('p-aapl-timed', 'c-aapl', 'c-usd', 200, 1, '2024-03-31 16:00:00'),
             ('p-usd-timed',  'c-usd',  'c-eur', 90, 100, '2024-03-31 16:00:00');",
        )
        .unwrap();

        let prices = PriceHistory::load(&conn).unwrap();
        let fx_history = fx::FxHistory::load(&conn).unwrap();
        let val = prices
            .price_as_of("c-aapl", "2024-03-31", "EUR", &fx_history)
            .unwrap();
        assert!((val - 180.0).abs() < 1e-9, "got {val}");
    }
}
