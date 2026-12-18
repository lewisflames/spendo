use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use tauri::State;

use crate::db::{self, AppError, AppState};
use crate::ecb::Ecb;
use crate::fx;
use crate::manual_prices;
use crate::price_source::{FetchedHistory, PriceOrigin, PriceSource};
use crate::utils;
use crate::yahoo::{
    derive_yahoo_symbols, fx_pair_symbol, quote_currency_for_symbol, Yahoo, SUPPORTED_CRYPTO_FIAT,
};

/// Base denominator used when storing fetched prices >= 1.0 (four decimal
/// places). Sub-unit prices scale up adaptively via [`price_to_fraction`] so
/// penny stocks and low-unit FX pairs (e.g. VND/EUR) retain ~8 significant
/// digits without quantizing to zero.
const PRICE_SCALE: i64 = 10_000;

/// Convert a positive finite price to an integer fraction `(value_num, value_denom)`.
/// Prices >= 1.0 use `PRICE_SCALE` (stepping down to 1 for huge values to avoid
/// `i64` overflow); sub-unit prices choose a power-of-10 denominator (up to
/// `10^18`) keeping ~8 significant digits. Returns `None` if non-finite,
/// non-positive, overflowing, or rounding to `<= 0`.
fn price_to_fraction(price: f64) -> Option<(i64, i64)> {
    if !price.is_finite() || price <= 0.0 {
        return None;
    }
    let denom: i64 = if price >= 1.0 {
        if price * (PRICE_SCALE as f64) <= 1e15 {
            PRICE_SCALE
        } else if price <= 1e18 {
            1
        } else {
            return None;
        }
    } else {
        let exp = (-price.log10().floor()) as i32;
        let decimals = (exp + 7).clamp(4, 18) as u32;
        10i64.pow(decimals)
    };
    let scaled = (price * denom as f64).round();
    if !scaled.is_finite() || scaled < 1.0 || scaled >= i64::MAX as f64 {
        return None;
    }
    let value_num = scaled as i64;
    (value_num > 0).then_some((value_num, denom))
}

/// Upper bound on simultaneous history requests to one source.
const MAX_CONCURRENT_FETCHES: usize = 5;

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
pub struct PricesResult {
    pub prices: Vec<PriceEntry>,
    pub fetched_at: String,
    pub errors: Vec<PriceError>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PriceError {
    pub mnemonic: String,
    pub error: String,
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

fn get_latest_live_prices(conn: &Connection) -> Result<Vec<PriceEntry>, AppError> {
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

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SymbolOverride {
    pub commodity_guid: String,
    pub mnemonic: String,
    pub namespace: String,
    pub full_name: Option<String>,
    pub symbol: Option<String>,
}

/// Normalize free-text Yahoo symbols: trim + ASCII-uppercase (`aapl` →
/// `AAPL`, `btc-eur` → `BTC-EUR`). Rejects empty, overlong (>32) or values
/// containing whitespace, `/`, `?` or `#` (URL path breakers).
fn normalize_symbol(input: &str) -> Result<String, AppError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Enter a Yahoo symbol, like AAPL".to_string(),
        ));
    }
    if trimmed.len() > 32 {
        return Err(AppError::Validation(
            "Keep the symbol under 32 characters".to_string(),
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return Err(AppError::Validation(
            "Symbols can't have spaces, '/', '?' or '#'".to_string(),
        ));
    }
    Ok(trimmed.to_ascii_uppercase())
}

/// commodity_guid -> override symbol. Errors propagate: the table is created
/// by `init_db`, so a failure here means a real DB problem, not a legacy book.
fn symbol_override_map(conn: &Connection) -> Result<HashMap<String, String>, AppError> {
    let mut stmt = conn.prepare("SELECT commodity_guid, symbol FROM symbol_overrides")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<Result<HashMap<_, _>, _>>()?)
}

pub(crate) fn fetch_symbol_overrides_inner(
    conn: &Connection,
) -> Result<Vec<SymbolOverride>, AppError> {
    let commodities = list_commodities(conn)?;
    let overrides = symbol_override_map(conn)?;
    Ok(commodities
        .into_iter()
        .map(|c| SymbolOverride {
            commodity_guid: c.guid.clone(),
            mnemonic: c.mnemonic,
            namespace: c.namespace,
            full_name: c.full_name,
            symbol: overrides.get(&c.guid).cloned(),
        })
        .collect())
}

pub(crate) struct PriceFetchPlan {
    pub(crate) commodities: Vec<CommodityInfo>,
    already_fetched: HashSet<String>,
    latest_dates: HashMap<String, String>,
    report_currency_guid: Option<String>,
    report_currency: Option<String>,
    currencies: Vec<(String, String)>,
    currency_guid_map: HashMap<String, String>,
    existing_live_prices: Vec<PriceEntry>,
    overrides: HashMap<String, String>,
}

/// One commodity's winning history, ready to write. Quote currency is already
/// resolved to a book currency GUID; an exchange rate is a CURRENCY commodity
/// quoted in the report currency.
struct PendingPriceWrite {
    commodity_guid: String,
    currency_guid: String,
    prices: Vec<(i64, f64)>,
    source: PriceOrigin,
}

pub(crate) struct PendingPriceWrites {
    /// Exactly one entry per commodity (securities and currencies) that
    /// fetched successfully, keyed by GUID so same-ticker commodities can
    /// never overwrite each other.
    writes: Vec<PendingPriceWrite>,
}

/// Commodity GUIDs that have at least one stored price row, of any source.
pub(crate) fn priced_commodity_guids(conn: &Connection) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn.prepare("SELECT DISTINCT commodity_guid FROM prices")?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(rows)
}

pub(crate) fn read_price_data(conn: &Connection) -> Result<PriceFetchPlan, AppError> {
    // Manual-only securities are never looked up, so they never report a
    // failed lookup either.
    let manual_only = manual_prices::manual_only_commodities(conn)?;
    let commodities: Vec<CommodityInfo> = list_commodities(conn)?
        .into_iter()
        .filter(|c| !manual_only.contains(&c.guid))
        .collect();

    let already_fetched = priced_commodity_guids(conn)?;

    // Latest fetched date per commodity drives incremental fetching (period1).
    // Only what a refresh fetches counts: a manual price dated today must not
    // move the start past days that were never fetched. Failures here must
    // propagate: silently degrading to empty dates turns an incremental
    // refresh into a full 10-year refetch for every symbol.
    let latest_dates: HashMap<String, String> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT commodity_guid, MAX(date) FROM prices WHERE {} GROUP BY commodity_guid",
            fetched_sources_sql()
        ))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;
        rows
    };

    let report_currency_guid = fx::get_report_currency_guid(conn)?;
    let report_currency = fx::get_report_currency_mnemonic(conn)?;
    let currencies = fx::list_book_currencies(conn)?;
    let currency_guid_map = fx::currency_guid_map(conn)?;

    let existing_live_prices = get_latest_live_prices(conn)?;
    let overrides = symbol_override_map(conn)?;

    Ok(PriceFetchPlan {
        commodities,
        already_fetched,
        latest_dates,
        report_currency_guid,
        report_currency,
        currencies,
        currency_guid_map,
        existing_live_prices,
        overrides,
    })
}

/// Parse a stored date (either "YYYY-MM-DD" or "YYYY-MM-DD HH:MM:SS") into a
/// Unix timestamp for the Yahoo `period1` parameter.
fn date_to_period1(d: &str) -> Option<i64> {
    // Byte-safe prefix: `d` is a stored date string, but slicing must never
    // panic if a hand-edited book holds multibyte junk.
    let day = d.get(..10).unwrap_or(d);
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .ok()
        .and_then(|nd| nd.and_hms_opt(0, 0, 0))
        .map(|ndt| ndt.and_utc().timestamp())
}

/// `source IN (…)` over every origin a refresh fetches: refreshing replaces
/// those rows (and unknown NULL ones), never another source, whether this
/// version knows it or a newer Spendo added it.
fn fetched_sources_sql() -> String {
    let list: Vec<String> = PriceOrigin::FETCHED
        .iter()
        .map(|o| format!("'{}'", o.as_str()))
        .collect();
    format!("(source IS NULL OR source IN ({}))", list.join(", "))
}

/// Insert one price per day for a commodity, replacing any existing same-day
/// fetched rows. Single range DELETE (instead of N per-day deletes); the
/// per-day guid (`commodity-date`) keeps the subsequent INSERTs idempotent.
/// Returns whether at least one valid row was written.
fn write_history_prices(
    conn: &Connection,
    commodity_guid: &str,
    currency_guid: &str,
    history: &[(i64, f64)],
    source: PriceOrigin,
) -> Result<bool, AppError> {
    if history.is_empty() {
        return Ok(false);
    }
    // Filter out non-finite, non-positive, unrepresentable, or unconvertible
    // points BEFORE computing `[min_date, max_date]` and running DELETE so a
    // bad quote never wipes valid cached history.
    let dated: Vec<(String, i64, i64)> = history
        .iter()
        .filter_map(|(ts, price)| {
            let (value_num, value_denom) = price_to_fraction(*price)?;
            let dt = chrono::DateTime::from_timestamp(*ts, 0)?;
            Some((dt.format("%Y-%m-%d").to_string(), value_num, value_denom))
        })
        .collect();
    if dated.is_empty() {
        return Ok(false);
    }
    let (min_date, max_date) = dated.iter().fold(
        (dated[0].0.as_str(), dated[0].0.as_str()),
        |(mn, mx), (d, _, _)| (mn.min(d.as_str()), mx.max(d.as_str())),
    );
    conn.execute(
        &format!(
            "DELETE FROM prices
             WHERE commodity_guid = ?1
               AND date >= ?2
               AND date < date(?3, '+1 day')
               AND {}",
            fetched_sources_sql()
        ),
        rusqlite::params![commodity_guid, min_date, max_date],
    )?;

    let mut insert = conn.prepare_cached(
        "INSERT OR REPLACE INTO prices
             (guid, commodity_guid, currency_guid, value_num, value_denom, date, source)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;

    for (date_str, value_num, value_denom) in &dated {
        let price_guid = format!("{}-{}", commodity_guid, date_str);
        insert.execute(rusqlite::params![
            price_guid,
            commodity_guid,
            currency_guid,
            value_num,
            value_denom,
            date_str,
            source.as_str()
        ])?;
    }
    Ok(true)
}

pub(crate) fn write_price_data(
    conn: &Connection,
    data: &PendingPriceWrites,
) -> Result<bool, AppError> {
    let mut wrote = false;
    for w in &data.writes {
        wrote |= write_history_prices(
            conn,
            &w.commodity_guid,
            &w.currency_guid,
            &w.prices,
            w.source,
        )?;
    }
    Ok(wrote)
}

/// Register one candidate Yahoo symbol for a commodity, keeping the earliest
/// `period1` across every commodity that shares the symbol (`None` means full
/// 10-year history and dominates any incremental timestamp). Candidate order is
/// preserved per commodity so `assemble_result` can pick a deterministic winner.
fn register_symbol(
    candidates_by_commodity: &mut HashMap<String, Vec<String>>,
    symbol_period1: &mut HashMap<String, Option<i64>>,
    commodity_guid: &str,
    sym: String,
    period1: Option<i64>,
) {
    match symbol_period1.get_mut(&sym) {
        Some(entry) => match (*entry, period1) {
            (None, _) => {}
            (Some(_), None) => *entry = None,
            (Some(e), Some(p)) if p < e => *entry = Some(p),
            (Some(_), Some(_)) => {}
        },
        None => {
            symbol_period1.insert(sym.clone(), period1);
        }
    }
    candidates_by_commodity
        .entry(commodity_guid.to_string())
        .or_default()
        .push(sym);
}

pub(crate) async fn fetch_prices_remote(
    pre: PriceFetchPlan,
) -> Result<(PricesResult, PendingPriceWrites), AppError> {
    let now = utils::iso_now();
    let symbols = plan_symbols(&pre)?;
    let report = pre.report_currency.clone().unwrap_or_default();
    let commodity_groups: Vec<Vec<(String, Option<i64>)>> = pre
        .commodities
        .iter()
        .filter_map(|c| {
            let candidates = symbols.candidates_by_commodity.get(&c.guid)?;
            if candidates.is_empty() {
                return None;
            }
            Some(
                candidates
                    .iter()
                    .map(|sym| {
                        (
                            sym.clone(),
                            symbols.symbol_period1.get(sym).copied().flatten(),
                        )
                    })
                    .collect(),
            )
        })
        .collect();

    // Securities from Yahoo while the ECB answers for the exchange rates;
    // then Yahoo again, only for the rates the ECB couldn't give.
    let ecb = Ecb::new();
    let ((mut yahoo_history, mut yahoo_errors), ecb_fx) = tokio::join!(
        fetch_candidate_groups(Yahoo, commodity_groups, symbols.period2),
        fetch_ecb_rates(&ecb, &symbols.fx_pairs, &report, symbols.period2),
    );
    let fallback = yahoo_fx_requests(&symbols.fx_pairs, &ecb_fx, &report);
    if !symbols.fx_pairs.is_empty() {
        log::info!(
            "exchange rates: {} of {} from {}, the rest from {}",
            symbols.fx_pairs.len() - fallback.len() / 2,
            symbols.fx_pairs.len(),
            ecb.name(),
            Yahoo.name()
        );
    }
    if !fallback.is_empty() {
        let fx_groups: Vec<Vec<(String, Option<i64>)>> =
            fallback.chunks(2).map(|pair| pair.to_vec()).collect();
        let (history, errors) = fetch_candidate_groups(Yahoo, fx_groups, symbols.period2).await;
        yahoo_history.extend(history);
        yahoo_errors.extend(errors);
    }

    let outcome = FetchOutcome {
        yahoo_history,
        yahoo_errors,
        ecb_fx,
    };
    Ok(assemble_result(pre, symbols, outcome, now))
}

/// A book currency to fetch an exchange rate for: one unit of it in the
/// report currency, written to its own commodity GUID.
struct FxPair {
    currency_guid: String,
    mnemonic: String,
    period1: Option<i64>,
}

/// Everything the fetch phase needs: Yahoo symbol candidates per commodity
/// (in preference order), plus the exchange rates.
struct SymbolPlan {
    /// Commodity GUID -> candidate Yahoo symbols in preference order. Keeping
    /// this per commodity (instead of a symbol -> mnemonic map) is what makes
    /// same-ticker commodities independent and the winning candidate
    /// deterministic.
    candidates_by_commodity: HashMap<String, Vec<String>>,
    /// Earliest period1 per Yahoo symbol (across commodities sharing it).
    symbol_period1: HashMap<String, Option<i64>>,
    /// Each book currency other than the report currency.
    fx_pairs: Vec<FxPair>,
    period2: i64,
}

fn plan_symbols(pre: &PriceFetchPlan) -> Result<SymbolPlan, AppError> {
    // Crypto pairs quote in the report currency when supported, else EUR (converted via FX at read time).
    let crypto_suffix = match &pre.report_currency {
        Some(r) if SUPPORTED_CRYPTO_FIAT.contains(&r.as_str()) => format!("-{}", r),
        _ => "-EUR".to_string(),
    };

    // period2 = tomorrow at 00:00 UTC (ensures today's data is included)
    let today = chrono::Local::now().date_naive();
    let tomorrow = today.succ_opt().unwrap_or(today);
    let period2 = tomorrow
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| AppError::Io("Failed to construct period2 timestamp".to_string()))?
        .and_utc()
        .timestamp();

    let mut candidates_by_commodity: HashMap<String, Vec<String>> = HashMap::new();
    // Earliest period1 per Yahoo symbol (across all commodities sharing that symbol)
    let mut symbol_period1: HashMap<String, Option<i64>> = HashMap::new();

    for c in &pre.commodities {
        let period1_for_c: Option<i64> = pre
            .latest_dates
            .get(&c.guid)
            .and_then(|d| date_to_period1(d));

        // Per-commodity free-text override wins verbatim (single Yahoo fetch,
        // no heuristic suffix expansion).
        let candidates = match pre.overrides.get(&c.guid) {
            Some(ov) => vec![ov.clone()],
            None => derive_yahoo_symbols(&c.mnemonic, &c.namespace, &crypto_suffix),
        };
        for sym in candidates {
            register_symbol(
                &mut candidates_by_commodity,
                &mut symbol_period1,
                &c.guid,
                sym,
                period1_for_c,
            );
        }
    }

    // Exchange rates: each book currency quoted in the report currency,
    // fetched from where its latest stored rate left off.
    let fx_pairs: Vec<FxPair> = match &pre.report_currency {
        Some(report) => pre
            .currencies
            .iter()
            .filter(|(_, mnemonic)| mnemonic != report)
            .map(|(guid, mnemonic)| FxPair {
                currency_guid: guid.clone(),
                mnemonic: mnemonic.clone(),
                period1: pre.latest_dates.get(guid).and_then(|d| date_to_period1(d)),
            })
            .collect(),
        None => vec![],
    };

    Ok(SymbolPlan {
        candidates_by_commodity,
        symbol_period1,
        fx_pairs,
        period2,
    })
}

/// Fetched histories and per-symbol failures.
struct FetchOutcome {
    /// Yahoo history per symbol: securities, and the exchange-rate pairs
    /// fetched as a fallback.
    yahoo_history: HashMap<String, FetchedHistory>,
    yahoo_errors: HashMap<String, String>,
    /// The ECB's answer per currency GUID of `SymbolPlan::fx_pairs`.
    ecb_fx: HashMap<String, Result<FetchedHistory, String>>,
}

/// Probe each group's candidate `(symbol, period1)` list sequentially,
/// stopping at the first symbol that returns a history, while running groups
/// concurrently with at most `MAX_CONCURRENT_FETCHES` in-flight requests.
/// Shared candidate symbols across groups are deduplicated so `source` is
/// asked at most once per symbol.
async fn fetch_candidate_groups<S>(
    source: S,
    groups: Vec<Vec<(String, Option<i64>)>>,
    period2: i64,
) -> (HashMap<String, FetchedHistory>, HashMap<String, String>)
where
    S: PriceSource + Clone + Send + Sync + 'static,
{
    type SymbolCell = std::sync::Arc<tokio::sync::OnceCell<Result<FetchedHistory, String>>>;
    let cache: std::sync::Arc<std::sync::Mutex<HashMap<String, SymbolCell>>> =
        std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_FETCHES));

    let mut handles = Vec::with_capacity(groups.len());
    for candidates in groups {
        let cache = std::sync::Arc::clone(&cache);
        let semaphore = std::sync::Arc::clone(&semaphore);
        let source = source.clone();
        handles.push(tokio::spawn(async move {
            for (sym, p1) in candidates {
                let cell = {
                    let mut map = db::lock(&cache);
                    std::sync::Arc::clone(
                        map.entry(sym.clone())
                            .or_insert_with(|| std::sync::Arc::new(tokio::sync::OnceCell::new())),
                    )
                };
                let result = cell
                    .get_or_init(|| {
                        let semaphore = std::sync::Arc::clone(&semaphore);
                        let source = source.clone();
                        let sym = sym.clone();
                        async move {
                            // A closed semaphore would mean the runtime is shutting down;
                            // map it into an error instead of panicking the task.
                            match semaphore.acquire().await {
                                Ok(_guard) => source.fetch_history(&sym, p1, period2).await,
                                Err(e) => Err(format!("Fetch scheduler unavailable: {e}")),
                            }
                        }
                    })
                    .await;
                if result.is_ok() {
                    break;
                }
            }
        }));
    }

    let mut histories: HashMap<String, FetchedHistory> = HashMap::new();
    let mut errors: HashMap<String, String> = HashMap::new();
    for handle in handles {
        if let Err(e) = handle.await {
            errors.insert("unknown".to_string(), format!("Task failed: {e}"));
        }
    }

    let map = db::lock(&cache);
    for (sym, cell) in map.iter() {
        match cell.get() {
            Some(Ok(history)) => {
                histories.insert(sym.clone(), history.clone());
            }
            Some(Err(e)) => {
                errors.insert(sym.clone(), e.clone());
            }
            None => {}
        }
    }

    (histories, errors)
}

/// The ECB's history for each pair into `report`, by currency GUID. One feed
/// serves them all, so they're asked for in turn.
async fn fetch_ecb_rates(
    ecb: &Ecb,
    pairs: &[FxPair],
    report: &str,
    period2: i64,
) -> HashMap<String, Result<FetchedHistory, String>> {
    let mut out = HashMap::with_capacity(pairs.len());
    for pair in pairs {
        let symbol = Ecb::pair(&pair.mnemonic, report);
        let result = ecb.fetch_history(&symbol, pair.period1, period2).await;
        out.insert(pair.currency_guid.clone(), result);
    }
    out
}

/// Yahoo `(symbol, period1)` requests, both directions, for the pairs the ECB
/// didn't answer (a currency it doesn't publish, or its feed failed).
fn yahoo_fx_requests(
    pairs: &[FxPair],
    ecb_fx: &HashMap<String, Result<FetchedHistory, String>>,
    report: &str,
) -> Vec<(String, Option<i64>)> {
    pairs
        .iter()
        .filter(|pair| !matches!(ecb_fx.get(&pair.currency_guid), Some(Ok(_))))
        .flat_map(|pair| {
            [
                (fx_pair_symbol(&pair.mnemonic, report), pair.period1),
                (fx_pair_symbol(report, &pair.mnemonic), pair.period1),
            ]
        })
        .collect()
}

/// One exchange rate's history and where it came from: the ECB's when it
/// answered, else Yahoo's direct quote (`USDEUR=X`), else Yahoo's inverted
/// one (`EURUSD=X`). `Err` holds the message to show.
fn choose_fx_history(
    pair: &FxPair,
    report: &str,
    outcome: &FetchOutcome,
) -> Result<(Vec<(i64, f64)>, PriceOrigin), String> {
    let ecb = outcome.ecb_fx.get(&pair.currency_guid);
    if let Some(Ok(history)) = ecb {
        return Ok((history.prices.clone(), PriceOrigin::Ecb));
    }
    let primary = fx_pair_symbol(&pair.mnemonic, report);
    let inverse = fx_pair_symbol(report, &pair.mnemonic);
    if let Some(history) = outcome.yahoo_history.get(&primary) {
        return Ok((history.prices.clone(), PriceOrigin::Yahoo));
    }
    if let Some(history) = outcome.yahoo_history.get(&inverse) {
        // Guard the division even though the fetch path filters: a zero
        // rate would become `inf` and poison every conversion.
        let inverted = history
            .prices
            .iter()
            .filter(|(_, p)| p.is_finite() && *p > 0.0)
            .map(|(ts, p)| (*ts, 1.0 / *p))
            .collect();
        return Ok((inverted, PriceOrigin::Yahoo));
    }
    Err(outcome
        .yahoo_errors
        .get(&primary)
        .or_else(|| outcome.yahoo_errors.get(&inverse))
        .or_else(|| ecb.and_then(|r| r.as_ref().err()))
        .cloned()
        .unwrap_or_else(|| format!("No FX rate found (tried: ECB, {primary}, {inverse})")))
}

/// Fold fetched histories into the user-facing result and the DB write set:
/// exchange rates come from the ECB, Yahoo only filling in for it;
/// commodities with neither fresh nor previously-fetched prices surface
/// errors (`already_fetched` only suppresses the error — the stale price is
/// kept).
fn assemble_result(
    pre: PriceFetchPlan,
    symbols: SymbolPlan,
    outcome: FetchOutcome,
    now: String,
) -> (PricesResult, PendingPriceWrites) {
    let PriceFetchPlan {
        commodities,
        already_fetched,
        report_currency_guid,
        report_currency,
        currency_guid_map,
        existing_live_prices,
        ..
    } = pre;
    let SymbolPlan {
        candidates_by_commodity,
        fx_pairs,
        ..
    } = symbols;
    let yahoo_history = &outcome.yahoo_history;
    let yahoo_errors = &outcome.yahoo_errors;

    let mut latest_prices: Vec<PriceEntry> = vec![];
    let mut writes: Vec<PendingPriceWrite> = vec![];
    let mut errors: Vec<PriceError> = vec![];

    for c in &commodities {
        let candidates = candidates_by_commodity
            .get(&c.guid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        // Exactly one candidate wins: the first (in declaration order) that
        // returned a history. Writing every successful candidate would
        // interleave two exchanges' series into one commodity.
        let winner = candidates
            .iter()
            .find_map(|sym| yahoo_history.get(sym).map(|h| (sym.as_str(), h)));
        let Some((sym, history)) = winner else {
            if !already_fetched.contains(&c.guid) {
                let first_error = candidates
                    .iter()
                    .find_map(|sym| yahoo_errors.get(sym))
                    .cloned()
                    .unwrap_or_else(|| {
                        format!("No price found (tried: {})", candidates.join(", "))
                    });
                errors.push(PriceError {
                    mnemonic: c.mnemonic.clone(),
                    error: first_error,
                });
            }
            continue;
        };

        if let Some((_, latest_price)) = history.prices.last() {
            // Yahoo's meta currency beats the symbol-shape heuristic.
            let quote = history.currency.clone().unwrap_or_else(|| {
                quote_currency_for_symbol(
                    sym,
                    &c.namespace,
                    report_currency.as_deref().unwrap_or(""),
                )
            });
            latest_prices.push(PriceEntry {
                mnemonic: c.mnemonic.clone(),
                price: *latest_price,
                price_date: now.clone(),
                currency: quote,
            });
        }

        if history.prices.is_empty() {
            continue;
        }
        // Store prices in their actual quote currency so normalization at read
        // time can convert to the report currency. Yahoo's `meta.currency` is
        // authoritative; the symbol-shape heuristic is only a fallback. Fall
        // back to the report currency GUID when the quote isn't in the book.
        let quote = history
            .currency
            .clone()
            .filter(|q| currency_guid_map.contains_key(q))
            .unwrap_or_else(|| {
                quote_currency_for_symbol(
                    sym,
                    &c.namespace,
                    report_currency.as_deref().unwrap_or(""),
                )
            });
        let currency_guid = currency_guid_map
            .get(&quote)
            .cloned()
            .or_else(|| report_currency_guid.clone());
        if let Some(cg) = currency_guid {
            writes.push(PendingPriceWrite {
                commodity_guid: c.guid.clone(),
                currency_guid: cg,
                prices: history.prices.clone(),
                source: PriceOrigin::Yahoo,
            });
        }
    }

    // Include existing DB prices for commodities that were already fetched
    let new_mnemonics: HashSet<String> = latest_prices.iter().map(|p| p.mnemonic.clone()).collect();
    for ep in existing_live_prices {
        if !new_mnemonics.contains(&ep.mnemonic) {
            latest_prices.push(ep);
        }
    }

    // Exchange rates, written to each currency's own GUID; failures are
    // surfaced so missing conversions are visible.
    if let (Some(report), Some(report_guid)) = (&report_currency, &report_currency_guid) {
        for pair in &fx_pairs {
            match choose_fx_history(pair, report, &outcome) {
                Ok((prices, source)) => writes.push(PendingPriceWrite {
                    commodity_guid: pair.currency_guid.clone(),
                    currency_guid: report_guid.clone(),
                    prices,
                    source,
                }),
                Err(error) => errors.push(PriceError {
                    mnemonic: format!("{} (FX)", pair.mnemonic),
                    error,
                }),
            }
        }
    }

    (
        PricesResult {
            prices: latest_prices,
            fetched_at: now,
            errors,
        },
        PendingPriceWrites { writes },
    )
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

#[tauri::command]
#[specta::specta]
pub async fn fetch_symbol_overrides(
    state: State<'_, AppState>,
) -> Result<Vec<SymbolOverride>, AppError> {
    db::run_blocking(state.db.clone(), fetch_symbol_overrides_inner).await
}

/// Guard against typos: the commodity must exist and be priceable
/// (non-CURRENCY, non-template).
fn set_symbol_override_inner(
    conn: &Connection,
    commodity_guid: String,
    normalized: String,
) -> Result<SymbolOverride, AppError> {
    let (mnemonic, namespace, full_name): (String, String, Option<String>) = conn
        .query_row(
            "SELECT mnemonic, namespace, fullname FROM commodities WHERE guid = ?1",
            [&commodity_guid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::NotFound(format!("Unknown commodity: {commodity_guid}")))?;
    if namespace == "CURRENCY" || namespace == "template" {
        return Err(AppError::Validation(
            "Symbol overrides apply to securities only".to_string(),
        ));
    }
    conn.execute(
        "INSERT INTO symbol_overrides (commodity_guid, symbol) VALUES (?1, ?2)
         ON CONFLICT(commodity_guid) DO UPDATE SET symbol = excluded.symbol",
        rusqlite::params![commodity_guid, normalized],
    )?;
    Ok(SymbolOverride {
        commodity_guid,
        mnemonic,
        namespace,
        full_name,
        symbol: Some(normalized),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn set_symbol_override(
    state: State<'_, AppState>,
    commodity_guid: String,
    symbol: String,
) -> Result<SymbolOverride, AppError> {
    let normalized = normalize_symbol(&symbol)?;
    db::run_blocking(state.db.clone(), move |conn| {
        set_symbol_override_inner(conn, commodity_guid, normalized)
    })
    .await
}

fn delete_symbol_override_inner(conn: &Connection, commodity_guid: &str) -> Result<(), AppError> {
    conn.execute(
        "DELETE FROM symbol_overrides WHERE commodity_guid = ?1",
        [commodity_guid],
    )?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_symbol_override(
    state: State<'_, AppState>,
    commodity_guid: String,
) -> Result<(), AppError> {
    db::run_blocking(state.db.clone(), move |conn| {
        delete_symbol_override_inner(conn, &commodity_guid)
    })
    .await
}

/// Single transaction so prices + refresh_log commit atomically; a mid-write
/// failure must not leave partial prices behind. The log row is only stamped
/// when at least one price actually landed — a refresh that fetched nothing
/// (Yahoo down, no matches) must not look fresh to the 24h auto-refresh gate.
pub(crate) fn write_prices_and_log(
    conn: &Connection,
    write_data: &PendingPriceWrites,
) -> Result<(), AppError> {
    let wrote = db::with_tx_err(conn, || {
        let wrote = write_price_data(conn, write_data)?;
        if wrote {
            conn.execute(
                "INSERT INTO refresh_log (refreshed_at) VALUES (?1)",
                rusqlite::params![utils::iso_now()],
            )?;
        }
        Ok::<bool, AppError>(wrote)
    })?;
    if wrote {
        conn.execute_batch("PRAGMA optimize;")?;
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn refresh_prices(state: State<'_, AppState>) -> Result<PricesResult, AppError> {
    let generation = state.book_generation.load(Ordering::SeqCst);
    let pre = db::run_blocking(state.db.clone(), read_price_data).await?;

    let (result, write_data) = fetch_prices_remote(pre).await?;

    // Discard the write if the active book changed while the fetch was in
    // flight; the check runs while the DB lock is held, so it cannot race the
    // swap (which bumps the generation under the same lock).
    let gen_check = state.book_generation.clone();
    db::run_blocking(state.db.clone(), move |conn| {
        if gen_check.load(Ordering::SeqCst) != generation {
            return Err(AppError::Validation(
                "Book changed while prices were refreshing. Those results were discarded"
                    .to_string(),
            ));
        }
        write_prices_and_log(conn, &write_data)
    })
    .await?;

    Ok(result)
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

    #[test]
    fn normalize_symbol_uppercases_and_trims() {
        assert_eq!(normalize_symbol("  aapl ").unwrap(), "AAPL");
        assert_eq!(normalize_symbol("btc-eur").unwrap(), "BTC-EUR");
        assert_eq!(normalize_symbol("^GSPC").unwrap(), "^GSPC");
        assert!(normalize_symbol("").is_err());
        assert!(normalize_symbol("   ").is_err());
        assert!(normalize_symbol("AA PL").is_err());
        assert!(normalize_symbol("A/B").is_err());
        assert!(normalize_symbol(&"A".repeat(33)).is_err());
    }

    /// Regression: zero/non-finite closes must never reach the integer price
    /// columns (`inf` saturates to `i64::MAX`, `NaN` becomes 0).
    #[test]
    fn write_history_prices_skips_non_positive_and_non_finite() {
        let conn = setup_commodities();
        let ts = 1_700_000_000i64;
        let history = vec![
            (ts, 0.0),
            (ts + 86_400, f64::NAN),
            (ts + 172_800, f64::INFINITY),
            (ts + 259_200, 12.5),
        ];
        write_history_prices(&conn, "c-aapl", "c-eur", &history, PriceOrigin::Yahoo).unwrap();

        let rows: Vec<(String, i64)> = {
            let mut stmt = conn
                .prepare("SELECT date, value_num FROM prices ORDER BY date")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, (12.5 * PRICE_SCALE as f64).round() as i64);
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

    #[test]
    fn override_map_empty_without_rows() {
        let conn = setup_commodities();
        assert!(symbol_override_map(&conn).unwrap().is_empty());
        let list = fetch_symbol_overrides_inner(&conn).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].commodity_guid, "c-aapl");
        assert_eq!(list[0].symbol, None);
    }

    #[test]
    fn override_set_overwrites_and_delete_removes() {
        let conn = setup_commodities();
        set_symbol_override_inner(&conn, "c-aapl".to_string(), "AAPL".to_string()).unwrap();
        assert_eq!(
            symbol_override_map(&conn).unwrap().get("c-aapl").cloned(),
            Some("AAPL".to_string())
        );

        set_symbol_override_inner(&conn, "c-aapl".to_string(), "AAPL.DE".to_string()).unwrap();
        assert_eq!(
            symbol_override_map(&conn).unwrap().get("c-aapl").cloned(),
            Some("AAPL.DE".to_string())
        );

        delete_symbol_override_inner(&conn, "c-aapl").unwrap();
        assert!(symbol_override_map(&conn).unwrap().is_empty());
    }

    #[test]
    fn override_rejects_currencies_and_unknown_commodities() {
        let conn = setup_commodities();
        assert!(
            set_symbol_override_inner(&conn, "c-eur".to_string(), "EUR=X".to_string()).is_err()
        );
        assert!(
            set_symbol_override_inner(&conn, "missing".to_string(), "AAPL".to_string()).is_err()
        );
    }

    /// Regression: the write path used to resolve the commodity by mnemonic and
    /// write every successful candidate, so same-ticker commodities overwrote
    /// one another and multi-candidate fetches interleaved series.
    #[test]
    fn write_price_data_keeps_same_mnemonic_commodities_separate() {
        let conn = setup_commodities();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-bhp-us', 'BHP', 'NYSE', 'BHP NYSE'),
             ('c-bhp-au', 'BHP', 'ASX', 'BHP ASX')",
            [],
        )
        .unwrap();
        let data = PendingPriceWrites {
            writes: vec![
                PendingPriceWrite {
                    commodity_guid: "c-bhp-us".to_string(),
                    currency_guid: "c-eur".to_string(),
                    prices: vec![(1_700_000_000, 5.0)],
                    source: PriceOrigin::Yahoo,
                },
                PendingPriceWrite {
                    commodity_guid: "c-bhp-au".to_string(),
                    currency_guid: "c-eur".to_string(),
                    prices: vec![(1_700_000_000, 7.0)],
                    source: PriceOrigin::Yahoo,
                },
            ],
        };
        assert!(write_price_data(&conn, &data).unwrap());

        let map = get_cached_prices_map(&conn).unwrap();
        assert!((map.get("c-bhp-us").copied().unwrap() - 5.0).abs() < 1e-9);
        assert!((map.get("c-bhp-au").copied().unwrap() - 7.0).abs() < 1e-9);
    }

    /// Regression: every successful candidate symbol used to be written to the
    /// commodity; exactly one (the first in declaration order) must win.
    #[test]
    fn assemble_result_writes_only_the_first_successful_candidate() {
        let pre = PriceFetchPlan {
            commodities: vec![CommodityInfo {
                guid: "c-foo".to_string(),
                mnemonic: "FOO".to_string(),
                namespace: "EURONEXT".to_string(),
                full_name: None,
            }],
            already_fetched: HashSet::new(),
            latest_dates: HashMap::new(),
            report_currency_guid: Some("c-eur".to_string()),
            report_currency: Some("EUR".to_string()),
            currencies: vec![],
            currency_guid_map: HashMap::from([("EUR".to_string(), "c-eur".to_string())]),
            existing_live_prices: vec![],
            overrides: HashMap::new(),
        };
        let symbols = SymbolPlan {
            candidates_by_commodity: HashMap::from([(
                "c-foo".to_string(),
                vec!["FOO.AS".to_string(), "FOO.PA".to_string()],
            )]),
            symbol_period1: HashMap::new(),
            fx_pairs: vec![],
            period2: 0,
        };
        let outcome = FetchOutcome {
            yahoo_history: HashMap::from([
                (
                    "FOO.AS".to_string(),
                    FetchedHistory {
                        prices: vec![(1_700_000_000, 10.0)],
                        currency: Some("EUR".to_string()),
                    },
                ),
                (
                    "FOO.PA".to_string(),
                    FetchedHistory {
                        prices: vec![(1_700_000_000, 20.0)],
                        currency: Some("EUR".to_string()),
                    },
                ),
            ]),
            yahoo_errors: HashMap::new(),
            ecb_fx: HashMap::new(),
        };

        let (result, writes) = assemble_result(pre, symbols, outcome, "now".to_string());
        assert!(result.errors.is_empty());
        // One write, from the first candidate only.
        assert_eq!(writes.writes.len(), 1);
        assert_eq!(writes.writes[0].commodity_guid, "c-foo");
        assert_eq!(writes.writes[0].prices, vec![(1_700_000_000, 10.0)]);
        assert_eq!(writes.writes[0].source, PriceOrigin::Yahoo);
        assert_eq!(result.prices.len(), 1);
        assert!((result.prices[0].price - 10.0).abs() < 1e-9);
    }

    #[test]
    fn write_prices_and_log_only_logs_a_nonempty_write() {
        let conn = setup_commodities();
        let empty = PendingPriceWrites { writes: vec![] };
        write_prices_and_log(&conn, &empty).unwrap();
        assert_eq!(get_last_refresh_timestamp(&conn).unwrap(), None);

        let with_write = PendingPriceWrites {
            writes: vec![PendingPriceWrite {
                commodity_guid: "c-aapl".to_string(),
                currency_guid: "c-eur".to_string(),
                prices: vec![(1_700_000_000, 12.5)],
                source: PriceOrigin::Yahoo,
            }],
        };
        write_prices_and_log(&conn, &with_write).unwrap();
        assert!(get_last_refresh_timestamp(&conn).unwrap().is_some());
    }

    /// Midnight UTC of `day`, as fetched histories stamp their points.
    fn ts(day: &str) -> i64 {
        chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp()
    }

    fn history(prices: Vec<(i64, f64)>, currency: &str) -> FetchedHistory {
        FetchedHistory {
            prices,
            currency: Some(currency.to_string()),
        }
    }

    /// A EUR book holding USD, GBP and ARS, with no securities.
    fn fx_plan() -> (PriceFetchPlan, SymbolPlan) {
        let currencies = vec![
            ("c-ars".to_string(), "ARS".to_string()),
            ("c-eur".to_string(), "EUR".to_string()),
            ("c-gbp".to_string(), "GBP".to_string()),
            ("c-usd".to_string(), "USD".to_string()),
        ];
        let pre = PriceFetchPlan {
            commodities: vec![],
            already_fetched: HashSet::new(),
            latest_dates: HashMap::new(),
            report_currency_guid: Some("c-eur".to_string()),
            report_currency: Some("EUR".to_string()),
            currency_guid_map: currencies
                .iter()
                .map(|(g, m)| (m.clone(), g.clone()))
                .collect(),
            currencies,
            existing_live_prices: vec![],
            overrides: HashMap::new(),
        };
        let symbols = plan_symbols(&pre).unwrap();
        (pre, symbols)
    }

    #[test]
    fn plans_a_rate_for_every_currency_but_the_report_one() {
        let (_, symbols) = fx_plan();
        let pairs: Vec<&str> = symbols
            .fx_pairs
            .iter()
            .map(|p| p.mnemonic.as_str())
            .collect();
        assert_eq!(pairs, ["ARS", "GBP", "USD"]);
        // Exchange rates aren't fetched from Yahoo up front as securities.
        assert!(symbols.candidates_by_commodity.is_empty());
    }

    #[test]
    fn yahoo_is_asked_only_for_rates_the_ecb_did_not_give() {
        let (_, symbols) = fx_plan();
        let ecb_fx = HashMap::from([
            (
                "c-ars".to_string(),
                Err("The ECB doesn't publish ARS".to_string()),
            ),
            (
                "c-gbp".to_string(),
                Err("Couldn't reach the ECB".to_string()),
            ),
            (
                "c-usd".to_string(),
                Ok(history(vec![(ts("2026-12-10"), 0.92)], "EUR")),
            ),
        ]);
        let requests: Vec<String> = yahoo_fx_requests(&symbols.fx_pairs, &ecb_fx, "EUR")
            .into_iter()
            .map(|(sym, _)| sym)
            .collect();
        assert_eq!(requests, ["ARSEUR=X", "EURARS=X", "GBPEUR=X", "EURGBP=X"]);
    }

    #[test]
    fn exchange_rates_come_from_the_ecb_with_yahoo_filling_in() {
        let (pre, symbols) = fx_plan();
        let day = ts("2026-12-10");
        let outcome = FetchOutcome {
            yahoo_history: HashMap::from([
                // Never asked for, but even so it can't beat the ECB.
                ("USDEUR=X".to_string(), history(vec![(day, 0.5)], "EUR")),
                // Only the inverted pair answered.
                ("EURGBP=X".to_string(), history(vec![(day, 0.8)], "GBP")),
            ]),
            yahoo_errors: HashMap::from([
                (
                    "ARSEUR=X".to_string(),
                    "Yahoo sent back no prices".to_string(),
                ),
                ("EURARS=X".to_string(), "Yahoo hiccupped".to_string()),
            ]),
            ecb_fx: HashMap::from([
                (
                    "c-ars".to_string(),
                    Err("The ECB doesn't publish ARS".to_string()),
                ),
                (
                    "c-gbp".to_string(),
                    Err("Couldn't reach the ECB".to_string()),
                ),
                ("c-usd".to_string(), Ok(history(vec![(day, 0.92)], "EUR"))),
            ]),
        };
        let (result, pending) = assemble_result(pre, symbols, outcome, "now".to_string());

        // (commodity, quote currency, prices, source) per write.
        type WriteRow<'a> = (&'a str, &'a str, Vec<(i64, f64)>, PriceOrigin);
        let writes: Vec<WriteRow> = pending
            .writes
            .iter()
            .map(|w| {
                (
                    w.commodity_guid.as_str(),
                    w.currency_guid.as_str(),
                    w.prices.clone(),
                    w.source,
                )
            })
            .collect();
        assert_eq!(
            writes,
            [
                ("c-gbp", "c-eur", vec![(day, 1.25)], PriceOrigin::Yahoo),
                ("c-usd", "c-eur", vec![(day, 0.92)], PriceOrigin::Ecb),
            ]
        );
        // Neither had ARS: Yahoo's own error is the one to show.
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].mnemonic, "ARS (FX)");
        assert_eq!(result.errors[0].error, "Yahoo sent back no prices");
    }

    #[test]
    fn an_ecb_rate_with_nothing_new_is_no_failure() {
        let (pre, symbols) = fx_plan();
        let outcome = FetchOutcome {
            yahoo_history: HashMap::new(),
            yahoo_errors: HashMap::new(),
            ecb_fx: HashMap::from([
                ("c-ars".to_string(), Ok(history(vec![], "EUR"))),
                ("c-gbp".to_string(), Ok(history(vec![], "EUR"))),
                ("c-usd".to_string(), Ok(history(vec![], "EUR"))),
            ]),
        };
        let (result, pending) = assemble_result(pre, symbols, outcome, "now".to_string());
        assert!(result.errors.is_empty());
        assert!(pending.writes.iter().all(|w| w.prices.is_empty()));
    }

    #[test]
    fn stored_prices_record_their_source() {
        let conn = setup_commodities();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname)
             VALUES ('c-usd', 'USD', 'CURRENCY', NULL)",
            [],
        )
        .unwrap();
        let data = PendingPriceWrites {
            writes: vec![
                PendingPriceWrite {
                    commodity_guid: "c-aapl".to_string(),
                    currency_guid: "c-usd".to_string(),
                    prices: vec![(ts("2026-12-09"), 190.0), (ts("2026-12-10"), 191.5)],
                    source: PriceOrigin::Yahoo,
                },
                PendingPriceWrite {
                    commodity_guid: "c-usd".to_string(),
                    currency_guid: "c-eur".to_string(),
                    prices: vec![(ts("2026-12-10"), 0.9212)],
                    source: PriceOrigin::Ecb,
                },
            ],
        };
        write_prices_and_log(&conn, &data).unwrap();

        let aapl = get_price_history(&conn, "c-aapl").unwrap();
        assert_eq!(aapl.len(), 2);
        assert!(aapl.iter().all(|p| p.source == Some(PriceOrigin::Yahoo)));
        let usd = get_price_history(&conn, "c-usd").unwrap();
        assert_eq!(usd.len(), 1);
        assert_eq!(usd[0].source, Some(PriceOrigin::Ecb));
        assert!((usd[0].price - 0.9212).abs() < 1e-9);
        // The rate is the currency's, in the report currency.
        let fx = fx::get_fx_map(&conn, None).unwrap();
        assert!((fx["USD"] - 0.9212).abs() < 1e-9);
    }

    #[test]
    fn refresh_replaces_fetched_prices_but_keeps_sources_it_does_not_know() {
        let conn = setup_commodities();
        // An older Spendo's price (no source) and one from a source a newer
        // Spendo added, on days the refresh covers.
        conn.execute_batch(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('p-old', 'c-aapl', 'c-eur', 100, 1, '2026-12-09');
             INSERT INTO prices
                 (guid, commodity_guid, currency_guid, value_num, value_denom, date, source)
             VALUES ('p-newer', 'c-aapl', 'c-eur', 150, 1, '2026-12-10', 'broker');",
        )
        .unwrap();
        let history = [(ts("2026-12-09"), 101.0), (ts("2026-12-10"), 102.0)];
        write_history_prices(&conn, "c-aapl", "c-eur", &history, PriceOrigin::Yahoo).unwrap();

        let mut stmt = conn
            .prepare("SELECT guid, date, source FROM prices ORDER BY date, guid")
            .unwrap();
        let rows: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let yahoo = Some("yahoo".to_string());
        assert_eq!(
            rows,
            [
                (
                    "c-aapl-2026-12-09".to_string(),
                    "2026-12-09".to_string(),
                    yahoo.clone()
                ),
                (
                    "c-aapl-2026-12-10".to_string(),
                    "2026-12-10".to_string(),
                    yahoo
                ),
                (
                    "p-newer".to_string(),
                    "2026-12-10".to_string(),
                    Some("broker".to_string())
                ),
            ]
        );
        // An unknown source reads as unknown, not as an error (and, not
        // being manual, its day goes to the later guid).
        let entries = get_price_history(&conn, "c-aapl").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].guid, "p-newer");
        assert_eq!(entries[1].source, None);
    }

    #[test]
    fn refresh_keeps_manual_prices_and_they_keep_winning() {
        let conn = setup_commodities();
        let history = [(ts("2026-12-08"), 101.0), (ts("2026-12-09"), 102.0)];
        write_history_prices(&conn, "c-aapl", "c-eur", &history, PriceOrigin::Yahoo).unwrap();
        let manual = crate::manual_prices::save_manual_price_inner(
            &conn,
            crate::manual_prices::ManualPriceInput {
                commodity_guid: "c-aapl".to_string(),
                guid: None,
                date: "2026-12-09".to_string(),
                price: "150".to_string(),
            },
        )
        .unwrap();
        assert_eq!(manual.currency, "EUR");
        // The next refresh fetches the same days again.
        write_history_prices(&conn, "c-aapl", "c-eur", &history, PriceOrigin::Yahoo).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM prices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 3);
        let entries = get_price_history(&conn, "c-aapl").unwrap();
        let days: Vec<(&str, f64)> = entries.iter().map(|e| (e.date.as_str(), e.price)).collect();
        assert_eq!(days, [("2026-12-08", 101.0), ("2026-12-09", 150.0)]);
        assert_eq!(entries[1].guid, manual.guid);
        assert_eq!(get_cached_prices_map(&conn).unwrap()["c-aapl"], 150.0);
    }

    #[test]
    fn manual_prices_do_not_move_where_a_refresh_starts() {
        let conn = setup_commodities();
        conn.execute(
            "INSERT INTO prices
                 (guid, commodity_guid, currency_guid, value_num, value_denom, date, source)
             VALUES ('c-aapl-2026-12-01', 'c-aapl', 'c-eur', 100, 1, '2026-12-01', 'yahoo'),
                    ('c-aapl-2026-12-09-manual', 'c-aapl', 'c-eur', 150, 1, '2026-12-09',
                     'manual')",
            [],
        )
        .unwrap();
        let pre = read_price_data(&conn).unwrap();
        assert_eq!(pre.latest_dates["c-aapl"], "2026-12-01");
        assert!(pre.already_fetched.contains("c-aapl"));
    }

    #[test]
    fn manual_only_securities_are_neither_fetched_nor_reported() {
        let conn = setup_commodities();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname)
             VALUES ('c-fund', 'PENSION', 'FUND', 'Pension plan')",
            [],
        )
        .unwrap();
        crate::manual_prices::set_manual_prices_only_inner(&conn, "c-fund", true).unwrap();
        let pre = read_price_data(&conn).unwrap();
        let guids: Vec<&str> = pre.commodities.iter().map(|c| c.guid.as_str()).collect();
        assert_eq!(guids, ["c-aapl"]);
        let symbols = plan_symbols(&pre).unwrap();
        assert!(!symbols.candidates_by_commodity.contains_key("c-fund"));

        // Nothing came back for anything: only AAPL is reported.
        let outcome = FetchOutcome {
            yahoo_history: HashMap::new(),
            yahoo_errors: HashMap::new(),
            ecb_fx: HashMap::new(),
        };
        let (result, pending) = assemble_result(pre, symbols, outcome, utils::iso_now());
        let failed: Vec<&str> = result.errors.iter().map(|e| e.mnemonic.as_str()).collect();
        assert_eq!(failed, ["AAPL"]);
        assert!(pending.writes.is_empty());
        // Symbol overrides still list it.
        let listed = fetch_symbol_overrides_inner(&conn).unwrap();
        assert!(listed.iter().any(|o| o.commodity_guid == "c-fund"));
    }

    /// Regression: `assemble_result` used to push every failed commodity's
    /// error twice (once in the main loop and once in a duplicate trailing loop).
    #[test]
    fn assemble_result_reports_each_failed_commodity_once() {
        let pre = PriceFetchPlan {
            commodities: vec![CommodityInfo {
                guid: "c-bad".to_string(),
                mnemonic: "BAD".to_string(),
                namespace: "NASDAQ".to_string(),
                full_name: None,
            }],
            already_fetched: HashSet::new(),
            latest_dates: HashMap::new(),
            report_currency_guid: Some("c-eur".to_string()),
            report_currency: Some("EUR".to_string()),
            currencies: vec![],
            currency_guid_map: HashMap::from([("EUR".to_string(), "c-eur".to_string())]),
            existing_live_prices: vec![],
            overrides: HashMap::new(),
        };
        let symbols = plan_symbols(&pre).unwrap();
        let outcome = FetchOutcome {
            yahoo_history: HashMap::new(),
            yahoo_errors: HashMap::from([("BAD".to_string(), "Yahoo hiccupped".to_string())]),
            ecb_fx: HashMap::new(),
        };
        let (result, pending) = assemble_result(pre, symbols, outcome, "now".to_string());
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].mnemonic, "BAD");
        assert_eq!(result.errors[0].error, "Yahoo hiccupped");
        assert!(pending.writes.is_empty());
    }

    /// Regression: `None` in `register_symbol` means full 10-year history and
    /// must dominate any incremental `Some(period1)` regardless of registration order.
    #[test]
    fn register_symbol_period1_merge_prefers_full_history_and_earliest_start() {
        let mut candidates = HashMap::new();
        let mut period1 = HashMap::new();

        // Incremental first, then full history -> None wins.
        register_symbol(
            &mut candidates,
            &mut period1,
            "c1",
            "SYM".to_string(),
            Some(200),
        );
        register_symbol(&mut candidates, &mut period1, "c2", "SYM".to_string(), None);
        assert_eq!(period1["SYM"], None);

        // Full history first, then incremental -> None stays.
        register_symbol(
            &mut candidates,
            &mut period1,
            "c3",
            "FULL".to_string(),
            None,
        );
        register_symbol(
            &mut candidates,
            &mut period1,
            "c4",
            "FULL".to_string(),
            Some(100),
        );
        assert_eq!(period1["FULL"], None);

        // Two incrementals -> earliest timestamp wins regardless of order.
        register_symbol(
            &mut candidates,
            &mut period1,
            "c5",
            "INC".to_string(),
            Some(200),
        );
        register_symbol(
            &mut candidates,
            &mut period1,
            "c6",
            "INC".to_string(),
            Some(100),
        );
        register_symbol(
            &mut candidates,
            &mut period1,
            "c7",
            "INC".to_string(),
            Some(300),
        );
        assert_eq!(period1["INC"], Some(100));
    }

    /// Regression: a bad/zero/NaN response must never delete existing cached
    /// prices in its date range.
    #[test]
    fn write_history_prices_does_not_delete_cached_rows_for_invalid_quotes() {
        let conn = setup_commodities();
        let initial = [(ts("2024-03-01"), 100.0), (ts("2024-03-02"), 105.0)];
        assert!(
            write_history_prices(&conn, "c-aapl", "c-eur", &initial, PriceOrigin::Yahoo).unwrap()
        );

        // All invalid quotes: returns false and leaves both cached days intact.
        let all_bad = [(ts("2024-03-01"), 0.0), (ts("2024-03-02"), f64::NAN)];
        assert!(
            !write_history_prices(&conn, "c-aapl", "c-eur", &all_bad, PriceOrigin::Yahoo).unwrap()
        );
        let hist = get_price_history(&conn, "c-aapl").unwrap();
        assert_eq!(hist.len(), 2);
        assert!((hist[0].price - 100.0).abs() < 1e-9);
        assert!((hist[1].price - 105.0).abs() < 1e-9);

        // One bad day + one valid day: only the valid day is replaced; the bad
        // day's cached row is untouched.
        let mixed = [(ts("2024-03-01"), 0.0), (ts("2024-03-02"), 110.0)];
        assert!(
            write_history_prices(&conn, "c-aapl", "c-eur", &mixed, PriceOrigin::Yahoo).unwrap()
        );
        let hist = get_price_history(&conn, "c-aapl").unwrap();
        assert_eq!(hist.len(), 2);
        assert!((hist[0].price - 100.0).abs() < 1e-9);
        assert!((hist[1].price - 110.0).abs() < 1e-9);
    }

    /// Regression: low-unit FX pairs (like VND/EUR ~ 0.000036) and sub-penny
    /// quotes used to quantize to 0 under fixed `PRICE_SCALE = 10_000`.
    #[test]
    fn write_history_prices_preserves_low_unit_fx_precision() {
        let conn = setup_commodities();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-vnd', 'VND', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur');",
        )
        .unwrap();
        let vnd_rate = 0.0000361234;
        let history = [(ts("2024-03-10"), vnd_rate), (ts("2024-03-11"), 1e-25)];
        assert!(
            write_history_prices(&conn, "c-vnd", "c-eur", &history, PriceOrigin::Yahoo).unwrap()
        );

        let entries = get_price_history(&conn, "c-vnd").unwrap();
        // 1e-25 rounds to 0 even at 10^18 and is skipped; VND/EUR survives with >= 7 sig digits.
        assert_eq!(entries.len(), 1);
        let rel_err = (entries[0].price - vnd_rate).abs() / vnd_rate;
        assert!(
            rel_err < 1e-7,
            "got {}, rel_err {rel_err}",
            entries[0].price
        );

        let fx = fx::get_fx_map(&conn, None).unwrap();
        assert!((fx["VND"] - vnd_rate).abs() / vnd_rate < 1e-7);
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

    #[tokio::test]
    async fn candidate_probing_stops_on_first_hit_and_deduplicates_shared_symbols() {
        #[derive(Clone)]
        struct MockSource {
            calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        }

        impl PriceSource for MockSource {
            fn name(&self) -> &'static str {
                "Mock"
            }

            async fn fetch_history(
                &self,
                symbol: &str,
                _period1: Option<i64>,
                _period2: i64,
            ) -> Result<FetchedHistory, String> {
                db::lock(&self.calls).push(symbol.to_string());
                match symbol {
                    "HIT.L" | "SHARED" => Ok(FetchedHistory {
                        prices: vec![(1_700_000_000, 42.0)],
                        currency: Some("EUR".to_string()),
                    }),
                    _ => Err(format!("not found: {symbol}")),
                }
            }
        }

        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let source = MockSource {
            calls: std::sync::Arc::clone(&calls),
        };
        let groups = vec![
            vec![
                ("MISS.AS".to_string(), None),
                ("HIT.L".to_string(), None),
                ("SKIP.DE".to_string(), None),
                ("SKIP.PA".to_string(), None),
            ],
            vec![("SHARED".to_string(), None), ("NEVER".to_string(), None)],
            vec![("SHARED".to_string(), None)],
        ];

        let (histories, errors) = fetch_candidate_groups(source, groups, 0).await;
        assert!(histories.contains_key("HIT.L"));
        assert!(histories.contains_key("SHARED"));
        assert!(errors.contains_key("MISS.AS"));
        assert!(!histories.contains_key("SKIP.DE") && !errors.contains_key("SKIP.DE"));
        assert!(!histories.contains_key("SKIP.PA") && !errors.contains_key("SKIP.PA"));
        assert!(!histories.contains_key("NEVER") && !errors.contains_key("NEVER"));

        let recorded = db::lock(&calls);
        assert!(!recorded
            .iter()
            .any(|s| s == "SKIP.DE" || s == "SKIP.PA" || s == "NEVER"));
        assert_eq!(
            recorded.iter().filter(|s| s.as_str() == "SHARED").count(),
            1
        );
    }
}
