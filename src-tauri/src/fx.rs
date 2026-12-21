use crate::db::AppError;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

use crate::units::Units;
use crate::utils;

/// Detect the book's report (display) currency GUID.
///
/// Priority:
/// 1. The ROOT account's commodity (the book's default currency)
/// 2. The currency with the most split value
/// 3. The first CURRENCY commodity
///
/// `Ok(None)` means the book genuinely has no currency commodity; a database
/// failure propagates instead of masquerading as "no currency".
pub fn get_report_currency_guid(conn: &Connection) -> Result<Option<String>, AppError> {
    let root: Option<String> = conn
        .query_row(
            "SELECT c.guid
             FROM accounts a
             JOIN commodities c ON c.guid = a.commodity_guid
             WHERE a.account_type = 'ROOT' AND c.namespace = 'CURRENCY'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if root.is_some() {
        return Ok(root);
    }

    let weighted: Option<String> = conn
        .query_row(
            &format!(
                "SELECT c.guid
                 FROM splits s
                 JOIN accounts a ON a.guid = s.account_guid
                 JOIN commodities c ON c.guid = a.commodity_guid
                 JOIN transactions t ON t.guid = s.tx_guid
                 WHERE c.namespace = 'CURRENCY' AND {}
                 GROUP BY c.guid
                 ORDER BY SUM(ABS({})) DESC
                 LIMIT 1",
                utils::VISIBLE_TX_FILTER,
                utils::RAW_AMOUNT
            ),
            [],
            |row| row.get(0),
        )
        .optional()?;
    if weighted.is_some() {
        return Ok(weighted);
    }

    conn.query_row(
        "SELECT guid FROM commodities WHERE namespace = 'CURRENCY' ORDER BY mnemonic LIMIT 1",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(AppError::from)
}

pub fn get_report_currency_mnemonic(conn: &Connection) -> Result<Option<String>, AppError> {
    let Some(guid) = get_report_currency_guid(conn)? else {
        return Ok(None);
    };
    conn.query_row(
        "SELECT mnemonic FROM commodities WHERE guid = ?1",
        [guid],
        |row| row.get(0),
    )
    .optional()
    .map_err(AppError::from)
}

/// Report currency mnemonic, or `""` when the book has none yet.
pub fn report_currency_or_empty(conn: &Connection) -> Result<String, AppError> {
    Ok(get_report_currency_mnemonic(conn)?.unwrap_or_default())
}

/// All CURRENCY-namespace commodities as (guid, mnemonic).
pub fn list_book_currencies(conn: &Connection) -> Result<Vec<(String, String)>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT guid, mnemonic FROM commodities WHERE namespace = 'CURRENCY' ORDER BY mnemonic",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
}

/// Compact `YYYYMMDD` integer date key parsed from the leading 10 ASCII bytes
/// of an ISO date/timestamp string without allocating.
pub(crate) fn parse_day_key(date: &str) -> Option<i32> {
    let b = date.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let digit = |i: usize| -> Option<i32> {
        let c = b[i];
        c.is_ascii_digit().then(|| i32::from(c - b'0'))
    };
    let year = digit(0)? * 1000 + digit(1)? * 100 + digit(2)? * 10 + digit(3)?;
    let month = digit(5)? * 10 + digit(6)?;
    let day = digit(8)? * 10 + digit(9)?;
    Some(year * 10_000 + month * 100 + day)
}

/// Indexed `LIMIT 1` FX rate seek for one `(commodity_guid, report_guid)` pair,
/// optionally bounded to `substr(date, 1, 10) <= as_of`. Uses
/// `idx_prices_day_rank_desc` directly with zero temp B-tree sort.
fn rate_for_commodity_on_date(
    conn: &Connection,
    commodity_guid: &str,
    report_guid: &str,
    as_of: Option<&str>,
) -> Result<Option<f64>, AppError> {
    match as_of {
        None => {
            let sql = format!(
                "SELECT {} FROM prices p
                 WHERE p.commodity_guid = ?1 AND p.currency_guid = ?2
                 ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC
                 LIMIT 1",
                utils::PRICE_AMOUNT
            );
            let mut stmt = conn.prepare_cached(&sql)?;
            stmt.query_row(rusqlite::params![commodity_guid, report_guid], |row| {
                row.get::<_, f64>(0)
            })
            .optional()
            .map_err(AppError::from)
        }
        Some(date) => {
            let day = date.get(..10).unwrap_or(date);
            let sql = format!(
                "SELECT {} FROM prices p
                 WHERE p.commodity_guid = ?1 AND p.currency_guid = ?2
                   AND substr(p.date, 1, 10) <= ?3
                 ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC
                 LIMIT 1",
                utils::PRICE_AMOUNT
            );
            let mut stmt = conn.prepare_cached(&sql)?;
            stmt.query_row(rusqlite::params![commodity_guid, report_guid, day], |row| {
                row.get::<_, f64>(0)
            })
            .optional()
            .map_err(AppError::from)
        }
    }
}

/// Latest FX rate per currency (1 unit of currency = N units of report currency),
/// optionally as of a date and optionally restricted to `needed_mnemonics`.
/// Rates live in the `prices` table as CURRENCY commodities quoted in the report
/// currency.
///
/// Missing-rate contract: not an error — callers degrade to 1.0 parity via
/// `convert()`/`unwrap_or(1.0)`. That keeps books with partial FX history usable,
/// but a missing row silently skews totals. Price refresh surfaces FX failures
/// as `PriceError`s; money queries intentionally do not fail the whole report.
pub fn get_fx_map_for(
    conn: &Connection,
    as_of: Option<&str>,
    needed_mnemonics: Option<&[&str]>,
) -> Result<HashMap<String, f64>, AppError> {
    if matches!(needed_mnemonics, Some([])) {
        return Ok(HashMap::new());
    }
    let Some(report_guid) = get_report_currency_guid(conn)? else {
        return Ok(HashMap::new());
    };
    let currencies = list_book_currencies(conn)?;
    let mut map = HashMap::new();
    for (guid, mnemonic) in currencies {
        if let Some(needed) = needed_mnemonics {
            if !needed.contains(&mnemonic.as_str()) {
                continue;
            }
        }
        if let Some(rate) = rate_for_commodity_on_date(conn, &guid, &report_guid, as_of)? {
            map.insert(mnemonic, rate);
        }
    }
    Ok(map)
}

/// Latest FX rate per book currency, optionally as of a date.
pub fn get_fx_map(
    conn: &Connection,
    as_of: Option<&str>,
) -> Result<HashMap<String, f64>, AppError> {
    get_fx_map_for(conn, as_of, None)
}

/// Convert an amount from its own currency to the report currency using a
/// caller-supplied rate lookup, degrading to 1.0 parity for currencies without
/// a rate. Pass `missing` to record gaps (report warnings) or `None` for silent
/// legs — e.g. investment cost, which is either priced (market dominates) or
/// flagged via `missing_prices`.
pub fn convert_with(
    amount: f64,
    from_currency: &str,
    report_currency: &str,
    rate: impl FnOnce(&str) -> Option<f64>,
    missing: Option<&mut HashSet<String>>,
) -> f64 {
    // A zero balance converts to zero at any rate, so it can never skew a
    // total — don't flag its currency.
    if amount == 0.0 || report_currency.is_empty() || from_currency == report_currency {
        return amount;
    }
    match rate(from_currency) {
        Some(r) => amount * r,
        None => {
            if let Some(set) = missing {
                set.insert(from_currency.to_string());
            }
            amount
        }
    }
}

/// Convert an amount from its own currency to the report currency.
/// Missing rates degrade to 1.0 parity (see `convert_with`).
pub fn convert(
    amount: f64,
    from_currency: &str,
    report_currency: &str,
    fx: &HashMap<String, f64>,
) -> f64 {
    convert_with(
        amount,
        from_currency,
        report_currency,
        |m| fx.get(m).copied(),
        None,
    )
}

/// [`convert_with`] for exact amounts: a same-currency (or rate-less) amount
/// comes back unchanged, a converted one is rounded to the nearest unit, so
/// totals built from the results are still integer sums.
pub fn convert_units_with(
    amount: Units,
    from_currency: &str,
    report_currency: &str,
    rate: impl FnOnce(&str) -> Option<f64>,
    missing: Option<&mut HashSet<String>>,
) -> Units {
    if amount.is_zero() || report_currency.is_empty() || from_currency == report_currency {
        return amount;
    }
    match rate(from_currency) {
        Some(r) => Units::from_f64(amount.to_f64() * r),
        None => {
            if let Some(set) = missing {
                set.insert(from_currency.to_string());
            }
            amount
        }
    }
}

pub fn convert_units(
    amount: Units,
    from_currency: &str,
    report_currency: &str,
    fx: &HashMap<String, f64>,
) -> Units {
    convert_units_with(
        amount,
        from_currency,
        report_currency,
        |m| fx.get(m).copied(),
        None,
    )
}

/// [`convert_units`] for an amount whose currency may be absent: `None`
/// passes through unconverted.
pub fn convert_units_optional(
    amount: Units,
    commodity: Option<&str>,
    report_currency: &str,
    fx: &HashMap<String, f64>,
) -> Units {
    match commodity {
        Some(mn) => convert_units(amount, mn, report_currency, fx),
        None => amount,
    }
}

/// A security held in the book with no cached price. Distinct from a missing
/// FX rate: refreshing only helps if the symbol resolves, otherwise the user
/// must set an explicit symbol override on the holding.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MissingPrice {
    pub mnemonic: String,
    pub commodity_guid: Option<String>,
}

/// Date-ordered FX rate history loaded once per request, replacing repeated
/// `get_fx_map` calls. Stores compact `YYYYMMDD` `i32` keys to avoid per-row
/// heap allocations and supports currency-scoped or lazy on-demand loading.
pub struct FxHistory {
    /// Sorted by mnemonic: `(mnemonic, ascending [(YYYYMMDD, rate)])` with one
    /// entry per day. An empty inner `Vec` marks a currency that was queried
    /// and has no stored rates so lazy callers never re-query it.
    events: Vec<(String, Vec<(i32, f64)>)>,
}

/// Stream one currency's FX series from `idx_prices_day_rank_desc` (zero temp
/// B-tree, zero `String` allocations), keeping the highest-ranked row per day
/// (later time, then later guid) and reversing into ascending day order.
fn load_currency_series(
    conn: &Connection,
    commodity_guid: &str,
    report_guid: &str,
) -> Result<Vec<(i32, f64)>, AppError> {
    let sql = format!(
        "SELECT substr(p.date, 1, 10), {}
         FROM prices p
         WHERE p.commodity_guid = ?1 AND p.currency_guid = ?2
         ORDER BY substr(p.date, 1, 10) DESC, (p.source IS 'manual') DESC, p.date DESC, p.guid DESC",
        utils::PRICE_AMOUNT
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query(rusqlite::params![commodity_guid, report_guid])?;
    let mut evs: Vec<(i32, f64)> = Vec::new();
    while let Some(row) = rows.next()? {
        let day_str = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
        let Some(day_key) = parse_day_key(day_str) else {
            continue;
        };
        if evs.last().is_some_and(|(d, _)| *d == day_key) {
            continue;
        }
        let rate: f64 = row.get(1)?;
        evs.push((day_key, rate));
    }
    evs.reverse();
    Ok(evs)
}

impl FxHistory {
    /// Empty FX history (zero DB queries).
    pub fn empty() -> FxHistory {
        FxHistory { events: Vec::new() }
    }

    /// Load FX history for all book currencies.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "kept alongside currency-scoped load_for_currencies and used by tests"
        )
    )]
    pub fn load(conn: &Connection) -> Result<FxHistory, AppError> {
        let Some(report_guid) = get_report_currency_guid(conn)? else {
            return Ok(Self::empty());
        };
        let currencies = list_book_currencies(conn)?;
        let mut events: Vec<(String, Vec<(i32, f64)>)> = Vec::with_capacity(currencies.len());
        for (guid, mnemonic) in currencies {
            let evs = load_currency_series(conn, &guid, &report_guid)?;
            if !evs.is_empty() {
                events.push((mnemonic, evs));
            }
        }
        events.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(FxHistory { events })
    }

    /// Load FX history strictly for `mnemonics` (zero DB queries when empty).
    pub fn load_for_currencies(
        conn: &Connection,
        mnemonics: &[&str],
    ) -> Result<FxHistory, AppError> {
        if mnemonics.is_empty() {
            return Ok(Self::empty());
        }
        let Some(report_guid) = get_report_currency_guid(conn)? else {
            return Ok(Self::empty());
        };
        let mut wanted: Vec<&str> = mnemonics.to_vec();
        wanted.sort_unstable();
        wanted.dedup();

        let currencies = list_book_currencies(conn)?;
        let mut by_mnemonic: HashMap<String, Vec<String>> = HashMap::new();
        for (guid, mnemonic) in currencies {
            if wanted.binary_search(&mnemonic.as_str()).is_ok() {
                by_mnemonic.entry(mnemonic).or_default().push(guid);
            }
        }

        let mut events: Vec<(String, Vec<(i32, f64)>)> = Vec::with_capacity(wanted.len());
        for mnemonic in wanted {
            let mut evs = Vec::new();
            if let Some(guids) = by_mnemonic.get(mnemonic) {
                for guid in guids {
                    let series = load_currency_series(conn, guid, &report_guid)?;
                    if evs.is_empty() {
                        evs = series;
                    } else if !series.is_empty() {
                        evs.extend(series);
                        evs.sort_by_key(|(d, _)| *d);
                        evs.dedup_by_key(|(d, _)| *d);
                    }
                }
            }
            events.push((mnemonic.to_string(), evs));
        }
        Ok(FxHistory { events })
    }

    /// Lazily load `mnemonic` into this history if not already queried.
    pub fn ensure_currency(
        &mut self,
        conn: &Connection,
        report_guid: &str,
        mnemonic: &str,
    ) -> Result<(), AppError> {
        let Err(pos) = self
            .events
            .binary_search_by(|(m, _)| m.as_str().cmp(mnemonic))
        else {
            return Ok(());
        };
        let mut stmt = conn.prepare_cached(
            "SELECT guid FROM commodities WHERE namespace = 'CURRENCY' AND mnemonic = ?1",
        )?;
        let guids: Vec<String> = stmt
            .query_map([mnemonic], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut evs = Vec::new();
        for guid in guids {
            let series = load_currency_series(conn, &guid, report_guid)?;
            if evs.is_empty() {
                evs = series;
            } else if !series.is_empty() {
                evs.extend(series);
                evs.sort_by_key(|(d, _)| *d);
                evs.dedup_by_key(|(d, _)| *d);
            }
        }
        self.events.insert(pos, (mnemonic.to_string(), evs));
        Ok(())
    }

    /// Lazily ensure every currency in `mnemonics` is loaded (zero DB work if
    /// all requested currencies are already present).
    pub fn ensure_currencies(
        &mut self,
        conn: &Connection,
        mnemonics: &[&str],
    ) -> Result<(), AppError> {
        let missing: Vec<&str> = mnemonics
            .iter()
            .copied()
            .filter(|m| {
                self.events
                    .binary_search_by(|(existing, _)| existing.as_str().cmp(*m))
                    .is_err()
            })
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let Some(report_guid) = get_report_currency_guid(conn)? else {
            return Ok(());
        };
        for m in missing {
            self.ensure_currency(conn, &report_guid, m)?;
        }
        Ok(())
    }

    /// Direct indexed `LIMIT 1` lookup for a single `(mnemonic, date)` pair,
    /// avoiding loading full FX history for 1- or 2-date callers.
    pub fn rate_on_date_direct(
        conn: &Connection,
        report_guid: &str,
        mnemonic: &str,
        date: Option<&str>,
    ) -> Result<Option<f64>, AppError> {
        let commodity_guid: Option<String> = conn
            .prepare_cached(
                "SELECT guid FROM commodities WHERE namespace = 'CURRENCY' AND mnemonic = ?1 LIMIT 1",
            )?
            .query_row([mnemonic], |row| row.get(0))
            .optional()?;
        let Some(guid) = commodity_guid else {
            return Ok(None);
        };
        rate_for_commodity_on_date(conn, &guid, report_guid, date)
    }

    /// Latest rate for `mnemonic` on or before compact `YYYYMMDD` `day_key`.
    pub fn rate_for_day_key(&self, mnemonic: &str, day_key: i32) -> Option<f64> {
        let idx = self
            .events
            .binary_search_by(|(m, _)| m.as_str().cmp(mnemonic))
            .ok()?;
        let evs = &self.events[idx].1;
        let pos = evs.partition_point(|(d, _)| *d <= day_key);
        if pos > 0 {
            Some(evs[pos - 1].1)
        } else {
            None
        }
    }

    /// Latest rate for `mnemonic` on or before `date`, without allocating.
    /// Returns `None` when the currency has no qualifying rate (call sites
    /// fall back to 1.0, matching `get_fx_map` semantics).
    pub fn rate_for_date(&self, mnemonic: &str, date: &str) -> Option<f64> {
        let day_key = match parse_day_key(date) {
            Some(k) => k,
            None if date > "9999-99-99" => i32::MAX,
            None => return None,
        };
        self.rate_for_day_key(mnemonic, day_key)
    }

    /// Latest known rate for `mnemonic` across all dates, without allocating
    /// (matches `get_fx_map(conn, None)`).
    pub fn latest_rate(&self, mnemonic: &str) -> Option<f64> {
        let idx = self
            .events
            .binary_search_by(|(m, _)| m.as_str().cmp(mnemonic))
            .ok()?;
        self.events[idx].1.last().map(|(_, rate)| *rate)
    }

    /// Convert a float amount at `date` without allocating a per-date map.
    pub fn convert_on_date(
        &self,
        amount: f64,
        from_currency: &str,
        report_currency: &str,
        date: &str,
    ) -> f64 {
        convert_with(
            amount,
            from_currency,
            report_currency,
            |m| self.rate_for_date(m, date),
            None,
        )
    }

    /// Convert an exact `Units` amount at `date` without allocating a per-date
    /// map, optionally recording missing currencies in `missing`.
    pub fn convert_units_on_date_tracked(
        &self,
        amount: Units,
        from_currency: &str,
        report_currency: &str,
        date: &str,
        missing: Option<&mut HashSet<String>>,
    ) -> Units {
        convert_units_with(
            amount,
            from_currency,
            report_currency,
            |m| self.rate_for_date(m, date),
            missing,
        )
    }

    /// Convert an exact `Units` amount at `date` without allocating a per-date map.
    pub fn convert_units_on_date(
        &self,
        amount: Units,
        from_currency: &str,
        report_currency: &str,
        date: &str,
    ) -> Units {
        self.convert_units_on_date_tracked(amount, from_currency, report_currency, date, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    fn setup_currencies() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
             ('c-eur', 'EUR', 'CURRENCY'),
             ('c-usd', 'USD', 'CURRENCY'),
             ('c-gbp', 'GBP', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('root', 'Root', 'ROOT', NULL, 0, 'c-eur');",
        )
        .unwrap();
        conn
    }

    /// Regression: imported books store timestamps like `"2024-03-31 16:00:00"`
    /// in `prices.date`. Lexicographic `<= "2024-03-31"` used to drop them on
    /// their own day in both `get_fx_map` and `FxHistory`.
    #[test]
    fn timed_fx_dates_apply_on_the_same_day() {
        let conn = setup_currencies();
        conn.execute_batch(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date) VALUES
             ('p-usd-early', 'c-usd', 'c-eur', 90, 100, '2024-03-31 09:00:00'),
             ('p-usd-late', 'c-usd', 'c-eur', 92, 100, '2024-03-31 16:00:00'),
             ('p-usd-next', 'c-usd', 'c-eur', 95, 100, '2024-04-01 00:00:00'),
             ('p-gbp-timed', 'c-gbp', 'c-eur', 117, 100, '2024-03-31 16:00:00');",
        )
        .unwrap();

        let map = get_fx_map(&conn, Some("2024-03-31")).unwrap();
        assert!((map["USD"] - 0.92).abs() < 1e-12);
        assert!((map["GBP"] - 1.17).abs() < 1e-12);

        let before = get_fx_map(&conn, Some("2024-03-30")).unwrap();
        assert!(before.is_empty());

        let next = get_fx_map(&conn, Some("2024-04-01")).unwrap();
        assert!((next["USD"] - 0.95).abs() < 1e-12);

        let hist = FxHistory::load(&conn).unwrap();
        assert_eq!(hist.rate_for_date("USD", "2024-03-30"), None);
        assert!((hist.rate_for_date("USD", "2024-03-31").unwrap() - 0.92).abs() < 1e-12);
        assert!((hist.rate_for_date("USD", "2024-03-31 12:00:00").unwrap() - 0.92).abs() < 1e-12);
        assert!((hist.rate_for_date("USD", "2024-04-01").unwrap() - 0.95).abs() < 1e-12);
        assert!((hist.rate_for_date("GBP", "2024-03-31").unwrap() - 1.17).abs() < 1e-12);
        assert!((hist.rate_for_date("GBP", "2024-05-01").unwrap() - 1.17).abs() < 1e-12);
        assert_eq!(hist.rate_for_date("JPY", "2024-03-31"), None);

        assert!((hist.latest_rate("USD").unwrap() - 0.95).abs() < 1e-12);
        assert!((hist.latest_rate("GBP").unwrap() - 1.17).abs() < 1e-12);
        assert_eq!(hist.latest_rate("JPY"), None);

        assert!((hist.convert_on_date(100.0, "USD", "EUR", "2024-03-31") - 92.0).abs() < 1e-12);
        assert_eq!(
            hist.convert_units_on_date(
                Units::parse_decimal("100").unwrap(),
                "GBP",
                "EUR",
                "2024-03-31",
            ),
            Units::parse_decimal("117").unwrap()
        );
    }

    #[test]
    fn scoped_and_direct_fx_lookups_match_full_history() {
        let conn = setup_currencies();
        conn.execute_batch(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date) VALUES
             ('p-usd-1', 'c-usd', 'c-eur', 90, 100, '2024-03-01'),
             ('p-usd-2', 'c-usd', 'c-eur', 94, 100, '2024-03-15'),
             ('p-gbp-1', 'c-gbp', 'c-eur', 115, 100, '2024-03-10');",
        )
        .unwrap();

        let only_usd = get_fx_map_for(&conn, Some("2024-03-10"), Some(&["USD"])).unwrap();
        assert_eq!(only_usd.len(), 1);
        assert!((only_usd["USD"] - 0.90).abs() < 1e-12);
        assert!(get_fx_map_for(&conn, None, Some(&[])).unwrap().is_empty());

        let scoped = FxHistory::load_for_currencies(&conn, &["USD"]).unwrap();
        assert!((scoped.rate_for_date("USD", "2024-03-10").unwrap() - 0.90).abs() < 1e-12);
        assert!((scoped.rate_for_date("USD", "2024-03-20").unwrap() - 0.94).abs() < 1e-12);
        assert_eq!(scoped.rate_for_date("GBP", "2024-03-20"), None);

        let mut lazy = FxHistory::empty();
        lazy.ensure_currencies(&conn, &["GBP", "JPY"]).unwrap();
        assert!((lazy.rate_for_date("GBP", "2024-03-10").unwrap() - 1.15).abs() < 1e-12);
        assert_eq!(lazy.rate_for_date("JPY", "2024-03-10"), None);

        assert!(
            (FxHistory::rate_on_date_direct(&conn, "c-eur", "USD", Some("2024-03-10"))
                .unwrap()
                .unwrap()
                - 0.90)
                .abs()
                < 1e-12
        );
        assert!(
            (FxHistory::rate_on_date_direct(&conn, "c-eur", "USD", None)
                .unwrap()
                .unwrap()
                - 0.94)
                .abs()
                < 1e-12
        );
        assert_eq!(
            FxHistory::rate_on_date_direct(&conn, "c-eur", "JPY", None).unwrap(),
            None
        );
    }

    #[test]
    fn parse_day_key_parses_iso_prefixes() {
        assert_eq!(parse_day_key("2024-03-31"), Some(20240331));
        assert_eq!(parse_day_key("2024-03-31 16:00:00"), Some(20240331));
        assert_eq!(parse_day_key("2024-3-1"), None);
        assert_eq!(parse_day_key("invalid"), None);
    }
}
