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
#[cfg(test)]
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

/// Subset of `commodity_guids` that have at least one stored price row of any
/// source, via per-commodity indexed `LIMIT 1` probes instead of scanning all
/// rows of `prices`.
pub(super) fn priced_commodity_guids_for(
    conn: &Connection,
    commodity_guids: &[&str],
) -> Result<HashSet<String>, AppError> {
    if commodity_guids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut stmt = conn.prepare_cached("SELECT 1 FROM prices WHERE commodity_guid = ?1 LIMIT 1")?;
    let mut priced = HashSet::new();
    for guid in commodity_guids {
        if stmt.exists([guid])? {
            priced.insert((*guid).to_string());
        }
    }
    Ok(priced)
}

/// One commodity's prices, oldest first: the price that counts for each day
/// (a manual one over a fetched one, else later time, then later guid).
/// Streams directly from `idx_prices_day_rank_desc` with zero temp B-tree sort.
pub fn get_price_history(
    conn: &Connection,
    commodity_guid: &str,
) -> Result<Vec<PriceHistoryEntry>, AppError> {
    let sql = format!(
        "SELECT p.guid,
                p.date,
                {} as price,
                cur.mnemonic as currency,
                p.source
         FROM prices p
         JOIN commodities cur ON cur.guid = p.currency_guid
         WHERE p.commodity_guid = ?1
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC",
        utils::PRICE_AMOUNT
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query([commodity_guid])?;
    let mut out: Vec<PriceHistoryEntry> = Vec::new();
    while let Some(row) = rows.next()? {
        let date: String = row.get(1)?;
        let day = date.get(..10).unwrap_or(&date);
        if out
            .last()
            .is_some_and(|prev| prev.date.get(..10).unwrap_or(&prev.date) == day)
        {
            continue;
        }
        let source: Option<String> = row.get(4)?;
        out.push(PriceHistoryEntry {
            guid: row.get(0)?,
            date,
            price: row.get(2)?,
            currency: row.get(3)?,
            source: source.as_deref().and_then(PriceOrigin::from_stored),
        });
    }
    out.reverse();
    Ok(out)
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

/// Normalize a single `(price, quote, date)` using a request-local cache of
/// targeted `LIMIT 1` FX lookups (`rate_on_date_direct`), avoiding loading full
/// FX history for 1- or 2-date callers.
fn normalize_price_direct(
    conn: &Connection,
    price: f64,
    quote: &str,
    date: &str,
    report_currency: &str,
    report_guid: Option<&str>,
    fx_cache: &mut HashMap<(String, String), Option<f64>>,
) -> Result<f64, AppError> {
    if report_currency.is_empty() || quote == report_currency {
        return Ok(price);
    }
    let Some(rg) = report_guid else {
        return Ok(price);
    };
    let day = date.get(..10).unwrap_or(date);
    let key = (quote.to_string(), day.to_string());
    let rate = match fx_cache.get(&key) {
        Some(cached) => *cached,
        None => {
            let fetched = fx::FxHistory::rate_on_date_direct(conn, rg, quote, Some(day))?;
            fx_cache.insert(key, fetched);
            fetched
        }
    };
    Ok(price * rate.unwrap_or(1.0))
}

/// Latest and previous security prices normalized to `report_currency`, plus
/// the currency-scoped `FxHistory` loaded strictly for the foreign quote
/// currencies actually encountered.
pub fn get_cached_security_prices_and_fx(
    conn: &Connection,
    report_currency: &str,
) -> Result<(HashMap<String, CachedSecurityPrice>, fx::FxHistory), AppError> {
    let rows = fetch_raw_security_prices(conn, true)?;
    let mut foreign: Vec<&str> = Vec::new();
    if !report_currency.is_empty() {
        for (latest, prev) in &rows {
            if latest.quote != report_currency {
                foreign.push(latest.quote.as_str());
            }
            if let Some(p) = prev {
                if p.quote != report_currency {
                    foreign.push(p.quote.as_str());
                }
            }
        }
        foreign.sort_unstable();
        foreign.dedup();
    }
    let fx_history = fx::FxHistory::load_for_currencies(conn, &foreign)?;
    let prices = rows
        .into_iter()
        .map(|(latest, prev)| {
            let price = normalize_raw_price(&latest, report_currency, Some(&fx_history));
            let prev_price = prev
                .as_ref()
                .map(|p| normalize_raw_price(p, report_currency, Some(&fx_history)));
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
        .collect();
    Ok((prices, fx_history))
}

/// Latest quote currency mnemonic per requested security commodity GUID, via
/// indexed `LIMIT 1` seeks (no prev price or FX conversion).
pub fn latest_quote_currencies(
    conn: &Connection,
    commodity_guids: &[&str],
) -> Result<HashMap<String, String>, AppError> {
    if commodity_guids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT cur.mnemonic
         FROM prices p
         JOIN commodities cur ON cur.guid = p.currency_guid
         WHERE p.commodity_guid = ?1
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC
         LIMIT 1",
    )?;
    let mut out = HashMap::with_capacity(commodity_guids.len());
    for guid in commodity_guids {
        if out.contains_key(*guid) {
            continue;
        }
        if let Some(mnemonic) = stmt
            .query_row([guid], |row| row.get::<_, String>(0))
            .optional()?
        {
            out.insert((*guid).to_string(), mnemonic);
        }
    }
    Ok(out)
}

/// Report-currency prices for the given security `commodity_guids` as of
/// `as_of` (`None` = latest), matching [`PriceHistory::price_as_of`] semantics:
/// latest price on or before `as_of`, else earliest known price when no price
/// exists on or before `as_of`. Uses indexed `LIMIT 1` seeks and targeted
/// `LIMIT 1` FX lookups instead of loading full price/FX histories.
pub fn get_security_prices_as_of(
    conn: &Connection,
    commodity_guids: &[&str],
    as_of: Option<&str>,
    report_currency: &str,
) -> Result<HashMap<String, f64>, AppError> {
    if commodity_guids.is_empty() {
        return Ok(HashMap::new());
    }
    let latest_sql = format!(
        "SELECT {} AS price, substr(p.date, 1, 10), cur.mnemonic
         FROM prices p
         JOIN commodities cur ON cur.guid = p.currency_guid
         WHERE p.commodity_guid = ?1
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC
         LIMIT 1",
        utils::PRICE_AMOUNT
    );
    let as_of_sql = format!(
        "SELECT {} AS price, substr(p.date, 1, 10), cur.mnemonic
         FROM prices p
         JOIN commodities cur ON cur.guid = p.currency_guid
         WHERE p.commodity_guid = ?1
           AND substr(p.date, 1, 10) <= ?2
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC
         LIMIT 1",
        utils::PRICE_AMOUNT
    );
    let earliest_day_sql = "SELECT substr(date, 1, 10)
         FROM prices
         WHERE commodity_guid = ?1
         ORDER BY substr(date, 1, 10) ASC
         LIMIT 1";

    let mut latest_stmt = conn.prepare_cached(&latest_sql)?;
    let mut as_of_stmt = conn.prepare_cached(&as_of_sql)?;
    let mut earliest_stmt = conn.prepare_cached(earliest_day_sql)?;

    let mut report_guid: Option<Option<String>> = None;
    let mut fx_cache: HashMap<(String, String), Option<f64>> = HashMap::new();
    let mut out = HashMap::with_capacity(commodity_guids.len());
    let as_of_day = as_of.map(|d| d.get(..10).unwrap_or(d));

    for guid in commodity_guids {
        if out.contains_key(*guid) {
            continue;
        }
        let raw: Option<(f64, String, String)> = match as_of_day {
            None => latest_stmt
                .query_row([guid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .optional()?,
            Some(day) => match as_of_stmt
                .query_row(rusqlite::params![guid, day], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()?
            {
                Some(hit) => Some(hit),
                None => match earliest_stmt
                    .query_row([guid], |row| row.get::<_, String>(0))
                    .optional()?
                {
                    Some(earliest_day) => as_of_stmt
                        .query_row(rusqlite::params![guid, earliest_day], |row| {
                            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                        })
                        .optional()?,
                    None => None,
                },
            },
        };
        let Some((price, price_day, quote)) = raw else {
            continue;
        };
        let rg = if !report_currency.is_empty() && quote != report_currency {
            match report_guid {
                Some(ref cached) => cached.as_deref(),
                None => report_guid
                    .insert(fx::get_report_currency_guid(conn)?)
                    .as_deref(),
            }
        } else {
            None
        };
        let normalized = normalize_price_direct(
            conn,
            price,
            &quote,
            &price_day,
            report_currency,
            rg,
            &mut fx_cache,
        )?;
        out.insert((*guid).to_string(), normalized);
    }

    Ok(out)
}

/// Latest price per commodity GUID, normalized to the report currency using
/// targeted `LIMIT 1` FX lookups at each latest price's date.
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
    let report_guid = if needs_fx {
        fx::get_report_currency_guid(conn)?
    } else {
        None
    };
    let mut fx_cache: HashMap<(String, String), Option<f64>> = HashMap::new();
    let mut out = HashMap::with_capacity(rows.len());
    for (latest, _) in rows {
        let price = normalize_price_direct(
            conn,
            latest.price,
            &latest.quote,
            &latest.date,
            &report_mnemonic,
            report_guid.as_deref(),
            &mut fx_cache,
        )?;
        out.insert(latest.commodity_guid, price);
    }
    Ok(out)
}

/// Price map keyed by commodity GUID: (price, price date).
#[cfg(test)]
type PriceDateMap = HashMap<String, (f64, String)>;

/// Latest and second-latest price maps in one pass, using indexed per-commodity
/// lookups and targeted `LIMIT 1` FX lookups.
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
    let report_guid = if needs_fx {
        fx::get_report_currency_guid(conn)?
    } else {
        None
    };
    let mut fx_cache: HashMap<(String, String), Option<f64>> = HashMap::new();
    let mut latest_map = HashMap::with_capacity(rows.len());
    let mut prev_map = HashMap::with_capacity(rows.len());
    for (latest, prev) in rows {
        let price = normalize_price_direct(
            conn,
            latest.price,
            &latest.quote,
            &latest.date,
            &report_mnemonic,
            report_guid.as_deref(),
            &mut fx_cache,
        )?;
        latest_map.insert(latest.commodity_guid.clone(), (price, latest.date));
        if let Some(p) = prev {
            let prev_price = normalize_price_direct(
                conn,
                p.price,
                &p.quote,
                &p.date,
                &report_mnemonic,
                report_guid.as_deref(),
                &mut fx_cache,
            )?;
            prev_map.insert(p.commodity_guid, (prev_price, p.date));
        }
    }
    Ok((latest_map, prev_map))
}

/// Load `commodity_guid -> mnemonic` for all commodities once so per-security
/// price scans can resolve `currency_guid` in memory without joining
/// `commodities` on every price row.
fn load_commodity_mnemonics(conn: &Connection) -> Result<HashMap<String, String>, AppError> {
    let mut stmt = conn.prepare_cached("SELECT guid, mnemonic FROM commodities")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect::<Result<HashMap<_, _>, _>>()
        .map_err(AppError::from)
}

/// Security commodity GUIDs (`namespace != 'CURRENCY'`), optionally filtered to
/// `filter_guids`.
fn security_commodity_guids(
    conn: &Connection,
    filter_guids: Option<&[&str]>,
) -> Result<Vec<String>, AppError> {
    if matches!(filter_guids, Some([])) {
        return Ok(vec![]);
    }
    let mut stmt =
        conn.prepare_cached("SELECT guid FROM commodities WHERE namespace != 'CURRENCY'")?;
    let all: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    match filter_guids {
        None => Ok(all),
        Some(wanted) => {
            let set: HashSet<&str> = wanted.iter().copied().collect();
            Ok(all
                .into_iter()
                .filter(|g| set.contains(g.as_str()))
                .collect())
        }
    }
}

/// Intern `currency_guid`'s mnemonic into `quotes`, caching `currency_guid -> idx`.
fn intern_quote(
    currency_guid: &str,
    guid_to_mnemonic: &HashMap<String, String>,
    quote_cache: &mut HashMap<String, u16>,
    quotes: &mut Vec<String>,
) -> Option<u16> {
    if let Some(&idx) = quote_cache.get(currency_guid) {
        return Some(idx);
    }
    let mnemonic = guid_to_mnemonic.get(currency_guid)?;
    let idx = u16::try_from(quotes.len()).ok()?;
    quotes.push(mnemonic.clone());
    quote_cache.insert(currency_guid.to_string(), idx);
    Some(idx)
}

/// Compact daily security price events for the portfolio value trend:
/// interned commodity GUIDs and quote mnemonics plus ascending `(day_key,
/// commodity_idx, price, quote_idx)` tuples.
pub struct SecurityPriceEvents {
    pub commodities: Vec<String>,
    pub quotes: Vec<String>,
    /// Sorted ascending by `day_key`: `(YYYYMMDD, commodity_idx, price, quote_idx)`.
    pub events: Vec<(i32, u16, f64, u16)>,
}

/// Load daily security price events (one per commodity and day, preserving
/// manual-over-fetched `DAY_PRICES` tie-breaking) by streaming each requested
/// security commodity via `idx_prices_day_rank_desc` with zero temp B-tree sort.
pub fn load_security_price_events(
    conn: &Connection,
    filter_guids: Option<&[&str]>,
) -> Result<SecurityPriceEvents, AppError> {
    let target_guids = security_commodity_guids(conn, filter_guids)?;
    if target_guids.is_empty() {
        return Ok(SecurityPriceEvents {
            commodities: Vec::new(),
            quotes: Vec::new(),
            events: Vec::new(),
        });
    }
    let guid_to_mnemonic = load_commodity_mnemonics(conn)?;
    let sql = format!(
        "SELECT substr(p.date, 1, 10), {}, p.currency_guid
         FROM prices p
         WHERE p.commodity_guid = ?1
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC",
        utils::PRICE_AMOUNT
    );
    let mut stmt = conn.prepare_cached(&sql)?;

    let mut commodities: Vec<String> = Vec::with_capacity(target_guids.len());
    let mut quotes: Vec<String> = Vec::new();
    let mut quote_cache: HashMap<String, u16> = HashMap::new();
    let mut events: Vec<(i32, u16, f64, u16)> = Vec::new();

    for guid in target_guids {
        let Ok(c_idx) = u16::try_from(commodities.len()) else {
            break;
        };
        let start = events.len();
        let mut rows = stmt.query([&guid])?;
        let mut last_day: Option<i32> = None;
        while let Some(row) = rows.next()? {
            let day_str = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
            let Some(day_key) = fx::parse_day_key(day_str) else {
                continue;
            };
            if last_day == Some(day_key) {
                continue;
            }
            let cur_guid = row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?;
            let Some(q_idx) =
                intern_quote(cur_guid, &guid_to_mnemonic, &mut quote_cache, &mut quotes)
            else {
                continue;
            };
            let price: f64 = row.get(1)?;
            last_day = Some(day_key);
            events.push((day_key, c_idx, price, q_idx));
        }
        if events.len() > start {
            events[start..].reverse();
            commodities.push(guid);
        }
    }

    if commodities.len() > 1 {
        events.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    }

    Ok(SecurityPriceEvents {
        commodities,
        quotes,
        events,
    })
}

/// Date-ordered price history per commodity GUID, loaded once per request for
/// as-of valuations (e.g. the net worth trend). Stores compact `i32`
/// (`YYYYMMDD`) dates and interned quote currency indices.
pub struct PriceHistory {
    quotes: Vec<String>,
    /// Commodity GUID → ascending `[(YYYYMMDD, price, quote_idx)]`, one entry
    /// per day.
    by_commodity: HashMap<String, Vec<(i32, f64, u16)>>,
}

impl PriceHistory {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "kept alongside commodity-scoped load_for and used by tests"
        )
    )]
    pub fn load(conn: &Connection) -> Result<PriceHistory, AppError> {
        Self::load_for(conn, None)
    }

    /// Load price history for all security commodities (`None`) or a specific
    /// subset (`Some(guids)`), streaming per commodity via
    /// `idx_prices_day_rank_desc` with zero temp B-tree sort.
    pub fn load_for(
        conn: &Connection,
        filter_guids: Option<&[&str]>,
    ) -> Result<PriceHistory, AppError> {
        let target_guids = security_commodity_guids(conn, filter_guids)?;
        if target_guids.is_empty() {
            return Ok(PriceHistory {
                quotes: Vec::new(),
                by_commodity: HashMap::new(),
            });
        }
        let guid_to_mnemonic = load_commodity_mnemonics(conn)?;
        let sql = format!(
            "SELECT substr(p.date, 1, 10), {}, p.currency_guid
             FROM prices p
             WHERE p.commodity_guid = ?1
             ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC",
            utils::PRICE_AMOUNT
        );
        let mut stmt = conn.prepare_cached(&sql)?;

        let mut quotes: Vec<String> = Vec::new();
        let mut quote_cache: HashMap<String, u16> = HashMap::new();
        let mut by_commodity: HashMap<String, Vec<(i32, f64, u16)>> =
            HashMap::with_capacity(target_guids.len());

        for guid in target_guids {
            let mut evs: Vec<(i32, f64, u16)> = Vec::new();
            let mut rows = stmt.query([&guid])?;
            while let Some(row) = rows.next()? {
                let day_str = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                let Some(day_key) = fx::parse_day_key(day_str) else {
                    continue;
                };
                if evs.last().is_some_and(|(d, _, _)| *d == day_key) {
                    continue;
                }
                let cur_guid = row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?;
                let Some(q_idx) =
                    intern_quote(cur_guid, &guid_to_mnemonic, &mut quote_cache, &mut quotes)
                else {
                    continue;
                };
                let price: f64 = row.get(1)?;
                evs.push((day_key, price, q_idx));
            }
            if !evs.is_empty() {
                evs.reverse();
                by_commodity.insert(guid, evs);
            }
        }
        Ok(PriceHistory {
            quotes,
            by_commodity,
        })
    }

    /// Distinct quote currency mnemonics referenced by the loaded security
    /// prices (used by callers to scope `FxHistory::load_for_currencies`).
    pub fn quote_currencies(&self) -> &[String] {
        &self.quotes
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
        let day_key = match fx::parse_day_key(date) {
            Some(k) => k,
            None if date > "9999-99-99" => i32::MAX,
            None => return None,
        };
        let idx = evs.partition_point(|(d, _, _)| *d <= day_key);
        let &(price_day, price, quote_idx) = &evs[idx.saturating_sub(1)];
        let quote = self.quotes[quote_idx as usize].as_str();
        if report_currency.is_empty() || quote == report_currency {
            return Some(price);
        }
        let rate = fx_history.rate_for_day_key(quote, price_day).unwrap_or(1.0);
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
