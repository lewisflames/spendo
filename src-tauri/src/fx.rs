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

/// CURRENCY mnemonic -> GUID for all currency commodities in the book.
pub fn currency_guid_map(conn: &Connection) -> Result<HashMap<String, String>, AppError> {
    Ok(list_book_currencies(conn)?
        .into_iter()
        .map(|(guid, mnemonic)| (mnemonic, guid))
        .collect())
}

/// Latest FX rate per currency (1 unit of currency = N units of report currency),
/// optionally as of a date. Rates live in the `prices` table as CURRENCY commodities
/// quoted in the report currency.
///
/// Missing-rate contract: not an error — callers degrade to 1.0 parity via
/// `convert()`/`unwrap_or(1.0)`. That keeps books with partial FX history usable,
/// but a missing row silently skews totals. Price refresh surfaces FX failures
/// as `PriceError`s; money queries intentionally do not fail the whole report.
pub fn get_fx_map(
    conn: &Connection,
    as_of: Option<&str>,
) -> Result<HashMap<String, f64>, AppError> {
    let Some(report_guid) = get_report_currency_guid(conn)? else {
        return Ok(HashMap::new());
    };

    let sql = format!(
        "SELECT mnemonic, price FROM (
            SELECT c.mnemonic,
                {} as price,
                ROW_NUMBER() OVER (PARTITION BY c.guid ORDER BY p.date DESC, p.guid DESC) as rn
            FROM prices p
            JOIN commodities c ON c.guid = p.commodity_guid
            WHERE c.namespace = 'CURRENCY'
                AND p.currency_guid = ?1
                AND (?2 IS NULL OR p.date < date(?2, '+1 day'))
         ) WHERE rn = 1",
        utils::PRICE_AMOUNT
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params![report_guid, as_of], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
    });
    let mut map = HashMap::new();
    for row in rows? {
        let (mnemonic, price) = row?;
        map.insert(mnemonic, price);
    }
    Ok(map)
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
/// `get_fx_map` calls (one window-function scan per distinct date).
pub struct FxHistory {
    /// (mnemonic, ascending [(date, rate)]) with one entry per date.
    events: Vec<(String, Vec<(String, f64)>)>,
}

impl FxHistory {
    pub fn load(conn: &Connection) -> Result<FxHistory, AppError> {
        let Some(report_guid) = get_report_currency_guid(conn)? else {
            return Ok(FxHistory { events: vec![] });
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT c.mnemonic, p.date, p.guid,
					{} as rate
				 FROM prices p
				 JOIN commodities c ON c.guid = p.commodity_guid
				 WHERE c.namespace = 'CURRENCY' AND p.currency_guid = ?1
				 ORDER BY c.mnemonic ASC, p.date ASC, p.guid ASC",
            utils::PRICE_AMOUNT
        ))?;
        let rows: Vec<(String, String, String, f64)> = stmt
            .query_map([report_guid], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut by_mnemonic: HashMap<String, Vec<(String, f64)>> = HashMap::new();
        for (mnemonic, date, _guid, rate) in rows {
            let day = date.get(..10).unwrap_or(&date);
            let evs = by_mnemonic.entry(mnemonic).or_default();
            // Same-day duplicates (mixed sources or timed timestamps): the
            // later time, then later guid wins (matching ORDER BY p.date, p.guid).
            match evs.last_mut() {
                Some((d, r)) if d.as_str() == day => *r = rate,
                _ => evs.push((day.to_string(), rate)),
            }
        }
        let mut events: Vec<(String, Vec<(String, f64)>)> = by_mnemonic.into_iter().collect();
        events.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(FxHistory { events })
    }

    /// Latest rate for `mnemonic` on or before `date`, without allocating.
    /// Returns `None` when the currency has no qualifying rate (call sites
    /// fall back to 1.0, matching `get_fx_map` semantics).
    pub fn rate_for_date(&self, mnemonic: &str, date: &str) -> Option<f64> {
        let day = date.get(..10).unwrap_or(date);
        let idx = self
            .events
            .binary_search_by(|(m, _)| m.as_str().cmp(mnemonic))
            .ok()?;
        let evs = &self.events[idx].1;
        let pos = evs.partition_point(|(d, _)| d.as_str() <= day);
        if pos > 0 {
            Some(evs[pos - 1].1)
        } else {
            None
        }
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
}
