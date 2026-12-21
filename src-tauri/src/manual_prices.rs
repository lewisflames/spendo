//! Prices entered by hand, for what no source lists (pension and private
//! funds, property, delisted securities). They live in `prices` like fetched
//! ones, with source [`PriceOrigin::Manual`], so every valuation picks them
//! up; for a day with both, the manual price wins (`prices::DAY_PRICES`), and
//! a refresh never replaces one (`PriceOrigin::FETCHED`). A security marked
//! manual-only (`manual_price_commodities`) is skipped by refreshes instead
//! of reporting a failed lookup every time.

use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use std::collections::HashSet;
use tauri::State;

use crate::db::{self, AppError, AppState};
use crate::fx;
use crate::price_source::PriceOrigin;
use crate::prices::PriceHistoryEntry;
use crate::utils;

/// Most decimals a manual price keeps (fund NAVs often quote six).
const MAX_PRICE_DECIMALS: usize = 8;

/// A manual price to add, or to change when `guid` names one.
#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManualPriceInput {
    pub commodity_guid: String,
    /// The manual price being edited; `None` adds one.
    #[serde(default)]
    pub guid: Option<String>,
    /// `YYYY-MM-DD`, today at the latest.
    pub date: String,
    /// Decimal text in the price's quote currency, like `12.3456`.
    pub price: String,
}

/// The guid of a commodity's manual price for `date`: one per day, never the
/// fetched row's (`<commodity>-<date>`), and sorting after it.
fn manual_guid(commodity_guid: &str, date: &str) -> String {
    format!("{commodity_guid}-{date}-manual")
}

/// Exact `(value_num, value_denom)` of a positive decimal price. Accepts a
/// comma as the decimal mark when there is no point; no thousands separators.
fn parse_price(text: &str) -> Result<(i64, i64), AppError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("Enter a price".to_string()));
    }
    let normalized = if trimmed.contains('.') {
        trimmed.to_string()
    } else {
        trimmed.replacen(',', ".", 1)
    };
    let (whole, frac) = normalized
        .split_once('.')
        .unwrap_or((normalized.as_str(), ""));
    let digits_only = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && frac.is_empty()) || !digits_only(whole) || !digits_only(frac) {
        return Err(AppError::Validation(
            "Enter the price as a number, like 12.34".to_string(),
        ));
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > MAX_PRICE_DECIMALS {
        return Err(AppError::Validation(format!(
            "Use at most {MAX_PRICE_DECIMALS} decimals"
        )));
    }
    let too_large = || AppError::Validation("That price is too large".to_string());
    let digits = format!("{whole}{frac}");
    let digits = digits.trim_start_matches('0');
    let num: i64 = if digits.is_empty() {
        0
    } else {
        digits.parse().map_err(|_| too_large())?
    };
    if num == 0 {
        return Err(AppError::Validation(
            "A price must be more than zero".to_string(),
        ));
    }
    let denom = 10i64.pow(frac.len() as u32);
    Ok((num, denom))
}

/// The commodity must exist and be a security: exchange rates come from the
/// ECB and Yahoo, never by hand.
fn ensure_security(conn: &Connection, commodity_guid: &str) -> Result<(), AppError> {
    let namespace: Option<String> = conn
        .query_row(
            "SELECT namespace FROM commodities WHERE guid = ?1",
            [commodity_guid],
            |row| row.get(0),
        )
        .optional()?;
    match namespace.as_deref() {
        None => Err(AppError::NotFound(format!(
            "Unknown commodity: {commodity_guid}"
        ))),
        Some("CURRENCY") | Some("template") => Err(AppError::Validation(
            "Manual prices are for securities only".to_string(),
        )),
        Some(_) => Ok(()),
    }
}

/// Quote currency for a new manual price: the one the commodity's latest
/// price uses, else the report currency.
fn quote_currency_guid(conn: &Connection, commodity_guid: &str) -> Result<String, AppError> {
    let latest: Option<String> = conn
        .prepare_cached(
            "SELECT currency_guid FROM prices
             WHERE commodity_guid = ?1
             ORDER BY substr(date, 1, 10) DESC, (source IS 'manual') DESC, date DESC, guid DESC
             LIMIT 1",
        )?
        .query_row([commodity_guid], |row| row.get(0))
        .optional()?;
    match latest {
        Some(guid) => Ok(guid),
        None => fx::get_report_currency_guid(conn)?.ok_or_else(|| {
            AppError::Validation("Set the book's currency before adding prices".to_string())
        }),
    }
}

fn today() -> String {
    chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string()
}

pub(crate) fn save_manual_price_inner(
    conn: &Connection,
    input: ManualPriceInput,
) -> Result<PriceHistoryEntry, AppError> {
    let date = utils::validate_iso_date(&input.date)?;
    // The latest price is the current valuation whatever its date, so a
    // future one would value holdings now at a price not reached yet.
    if date > today() {
        return Err(AppError::Validation(
            "A price can't be dated after today".to_string(),
        ));
    }
    let (value_num, value_denom) = parse_price(&input.price)?;
    ensure_security(conn, &input.commodity_guid)?;
    let commodity_guid = input.commodity_guid.as_str();
    let guid = manual_guid(commodity_guid, &date);
    let manual = PriceOrigin::Manual.as_str();

    db::with_tx_err(conn, || {
        let currency_guid = match input.guid.as_deref() {
            Some(old) => {
                let currency: Option<String> = conn
                    .query_row(
                        "SELECT currency_guid FROM prices
                         WHERE guid = ?1 AND commodity_guid = ?2 AND source = ?3",
                        [old, commodity_guid, manual],
                        |row| row.get(0),
                    )
                    .optional()?;
                let currency = currency.ok_or_else(|| {
                    AppError::NotFound("That price was deleted. Add it again".to_string())
                })?;
                // A new date is a new guid: drop the old row first.
                conn.execute("DELETE FROM prices WHERE guid = ?1", [old])?;
                currency
            }
            None => quote_currency_guid(conn, commodity_guid)?,
        };
        let taken = conn
            .query_row("SELECT 1 FROM prices WHERE guid = ?1", [&guid], |_| Ok(()))
            .optional()?
            .is_some();
        if taken {
            return Err(AppError::Validation(format!(
                "There's already a manual price on {date}. Edit that one instead"
            )));
        }
        conn.execute(
            "INSERT INTO prices
                 (guid, commodity_guid, currency_guid, value_num, value_denom, date, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                guid,
                commodity_guid,
                currency_guid,
                value_num,
                value_denom,
                date,
                manual
            ],
        )?;
        Ok(())
    })?;

    let currency: String = conn.query_row(
        "SELECT cur.mnemonic FROM prices p JOIN commodities cur ON cur.guid = p.currency_guid
         WHERE p.guid = ?1",
        [&guid],
        |row| row.get(0),
    )?;
    Ok(PriceHistoryEntry {
        guid,
        date,
        price: value_num as f64 / value_denom as f64,
        currency,
        source: Some(PriceOrigin::Manual),
    })
}

/// Delete one manual price; fetched ones aren't the user's to delete (the
/// next refresh would bring them back).
pub(crate) fn delete_manual_price_inner(conn: &Connection, guid: &str) -> Result<(), AppError> {
    let deleted = conn.execute(
        "DELETE FROM prices WHERE guid = ?1 AND source = ?2",
        [guid, PriceOrigin::Manual.as_str()],
    )?;
    if deleted == 0 {
        return Err(AppError::NotFound("That price is already gone".to_string()));
    }
    Ok(())
}

pub(crate) fn set_manual_prices_only_inner(
    conn: &Connection,
    commodity_guid: &str,
    manual_only: bool,
) -> Result<(), AppError> {
    ensure_security(conn, commodity_guid)?;
    if manual_only {
        conn.execute(
            "INSERT OR IGNORE INTO manual_price_commodities (commodity_guid) VALUES (?1)",
            [commodity_guid],
        )?;
    } else {
        conn.execute(
            "DELETE FROM manual_price_commodities WHERE commodity_guid = ?1",
            [commodity_guid],
        )?;
    }
    Ok(())
}

/// GUIDs of the securities a refresh skips.
pub(crate) fn manual_only_commodities(conn: &Connection) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn.prepare("SELECT commodity_guid FROM manual_price_commodities")?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(rows)
}

pub(crate) fn is_manual_only(conn: &Connection, commodity_guid: &str) -> Result<bool, AppError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM manual_price_commodities WHERE commodity_guid = ?1",
            [commodity_guid],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

#[tauri::command]
#[specta::specta]
pub async fn save_manual_price(
    state: State<'_, AppState>,
    input: ManualPriceInput,
) -> Result<PriceHistoryEntry, AppError> {
    db::run_blocking(state.db.clone(), move |conn| {
        save_manual_price_inner(conn, input)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_manual_price(state: State<'_, AppState>, guid: String) -> Result<(), AppError> {
    db::run_blocking(state.db.clone(), move |conn| {
        delete_manual_price_inner(conn, &guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_manual_prices_only(
    state: State<'_, AppState>,
    commodity_guid: String,
    manual_only: bool,
) -> Result<(), AppError> {
    db::run_blocking(state.db.clone(), move |conn| {
        set_manual_prices_only_inner(conn, &commodity_guid, manual_only)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;
    use crate::prices::{get_cached_price_maps, get_cached_prices_map, PriceHistory, DAY_PRICES};

    /// A EUR book with a listed security (AAPL) and an unlisted one (a
    /// pension fund).
    fn book() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
                 ('c-eur', 'EUR', 'CURRENCY', NULL),
                 ('c-usd', 'USD', 'CURRENCY', NULL),
                 ('c-aapl', 'AAPL', 'NASDAQ', 'Apple'),
                 ('c-fund', 'PENSION', 'FUND', 'Pension plan');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder,
                                   commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur');",
        )
        .unwrap();
        conn
    }

    fn input(commodity: &str, guid: Option<&str>, date: &str, price: &str) -> ManualPriceInput {
        ManualPriceInput {
            commodity_guid: commodity.to_string(),
            guid: guid.map(str::to_string),
            date: date.to_string(),
            price: price.to_string(),
        }
    }

    fn insert_price(conn: &Connection, guid: &str, date: &str, num: i64, source: Option<&str>) {
        conn.execute(
            "INSERT INTO prices
                 (guid, commodity_guid, currency_guid, value_num, value_denom, date, source)
             VALUES (?1, 'c-aapl', 'c-eur', ?2, 100, ?3, ?4)",
            rusqlite::params![guid, num, date, source],
        )
        .unwrap();
    }

    #[test]
    fn day_prices_names_the_manual_source() {
        assert_eq!(PriceOrigin::Manual.as_str(), "manual");
        assert!(DAY_PRICES.contains("source IS 'manual'"));
    }

    /// The precedence rule: for a day with a fetched and a manual price, the
    /// manual one counts everywhere, whatever their guids; other days keep
    /// their own price.
    #[test]
    fn a_manual_price_wins_over_a_fetched_one_for_its_day() {
        let conn = book();
        insert_price(&conn, "z-fetched-09", "2026-12-09", 10000, Some("yahoo"));
        // Guids sorting either side of the manual one: the guid never decides.
        insert_price(&conn, "z-fetched-10", "2026-12-10", 11000, Some("yahoo"));
        insert_price(&conn, "a-manual-10", "2026-12-10", 12000, Some("manual"));
        // An imported price with a time is still the same day.
        insert_price(&conn, "0-imported-10", "2026-12-10 10:59:00", 13000, None);

        // Latest price (accounts, net worth) and the day before it (day change).
        assert_eq!(get_cached_prices_map(&conn).unwrap()["c-aapl"], 120.0);
        let (latest, prev) = get_cached_price_maps(&conn).unwrap();
        assert_eq!(latest["c-aapl"], (120.0, "2026-12-10".to_string()));
        assert_eq!(prev["c-aapl"], (100.0, "2026-12-09".to_string()));

        // As-of valuations (balance sheet, net worth trend).
        let history = PriceHistory::load(&conn).unwrap();
        let fx_history = fx::FxHistory::load(&conn).unwrap();
        let as_of = |date: &str| history.price_as_of("c-aapl", date, "EUR", &fx_history);
        assert_eq!(as_of("2026-12-09"), Some(100.0));
        assert_eq!(as_of("2026-12-10"), Some(120.0));
        assert_eq!(as_of("2026-12-31"), Some(120.0));

        // The Prices tab lists one price per day, the manual one for its day.
        let listed = crate::prices::get_price_history(&conn, "c-aapl").unwrap();
        let days: Vec<(&str, f64, Option<PriceOrigin>)> = listed
            .iter()
            .map(|e| (e.date.as_str(), e.price, e.source))
            .collect();
        assert_eq!(
            days,
            [
                ("2026-12-09", 100.0, Some(PriceOrigin::Yahoo)),
                ("2026-12-10", 120.0, Some(PriceOrigin::Manual)),
            ]
        );
        assert_eq!(listed[1].guid, "a-manual-10");

        // Without the manual price, the later time wins, then the later guid.
        delete_manual_price_inner(&conn, "a-manual-10").unwrap();
        assert_eq!(get_cached_prices_map(&conn).unwrap()["c-aapl"], 130.0);
        conn.execute("DELETE FROM prices WHERE guid = '0-imported-10'", [])
            .unwrap();
        assert_eq!(get_cached_prices_map(&conn).unwrap()["c-aapl"], 110.0);
    }

    #[test]
    fn manual_prices_are_saved_in_the_latest_quote_currency_else_the_report_one() {
        let conn = book();
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES ('p-1', 'c-aapl', 'c-usd', 18000, 100, '2024-03-06')",
            [],
        )
        .unwrap();
        let aapl =
            save_manual_price_inner(&conn, input("c-aapl", None, "2024-03-07", "181.5")).unwrap();
        assert_eq!(aapl.guid, "c-aapl-2024-03-07-manual");
        assert_eq!(aapl.currency, "USD");
        assert_eq!(aapl.price, 181.5);
        assert_eq!(aapl.source, Some(PriceOrigin::Manual));

        let fund =
            save_manual_price_inner(&conn, input("c-fund", None, "2024-03-07", " 12,345678 "))
                .unwrap();
        assert_eq!(fund.currency, "EUR");
        let (num, denom): (i64, i64) = conn
            .query_row(
                "SELECT value_num, value_denom FROM prices WHERE guid = ?1",
                [&fund.guid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        // Stored exactly, not rounded to the fetched prices' four decimals.
        assert_eq!((num, denom), (12_345_678, 1_000_000));
    }

    #[test]
    fn editing_moves_a_manual_price_and_keeps_one_per_day() {
        let conn = book();
        let first =
            save_manual_price_inner(&conn, input("c-fund", None, "2024-01-31", "10")).unwrap();
        let second =
            save_manual_price_inner(&conn, input("c-fund", None, "2024-02-29", "11")).unwrap();

        let err =
            save_manual_price_inner(&conn, input("c-fund", None, "2024-01-31", "9")).unwrap_err();
        assert_eq!(err.kind(), "validation");
        let err =
            save_manual_price_inner(&conn, input("c-fund", Some(&first.guid), "2024-02-29", "9"))
                .unwrap_err();
        assert_eq!(err.kind(), "validation");
        // The refused edit left both prices as they were.
        let listed = crate::prices::get_price_history(&conn, "c-fund").unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].price, 10.0);

        let moved = save_manual_price_inner(
            &conn,
            input("c-fund", Some(&first.guid), "2024-01-15", "9.5"),
        )
        .unwrap();
        assert_eq!(moved.guid, "c-fund-2024-01-15-manual");
        let listed = crate::prices::get_price_history(&conn, "c-fund").unwrap();
        let days: Vec<(&str, f64)> = listed.iter().map(|e| (e.date.as_str(), e.price)).collect();
        assert_eq!(days, [("2024-01-15", 9.5), ("2024-02-29", 11.0)]);

        // Same day, new price.
        save_manual_price_inner(
            &conn,
            input("c-fund", Some(&second.guid), "2024-02-29", "11.25"),
        )
        .unwrap();
        let listed = crate::prices::get_price_history(&conn, "c-fund").unwrap();
        assert_eq!(listed[1].price, 11.25);

        // Editing a price that's gone, or a fetched one, is refused.
        delete_manual_price_inner(&conn, &moved.guid).unwrap();
        let err =
            save_manual_price_inner(&conn, input("c-fund", Some(&moved.guid), "2024-01-15", "1"))
                .unwrap_err();
        assert_eq!(err.kind(), "notFound");
    }

    #[test]
    fn only_manual_prices_can_be_deleted() {
        let conn = book();
        insert_price(
            &conn,
            "c-aapl-2024-01-02",
            "2024-01-02",
            10000,
            Some("yahoo"),
        );
        let err = delete_manual_price_inner(&conn, "c-aapl-2024-01-02").unwrap_err();
        assert_eq!(err.kind(), "notFound");
        assert_eq!(
            crate::prices::get_price_history(&conn, "c-aapl")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn manual_prices_are_validated() {
        let conn = book();
        let refused = |i: ManualPriceInput| save_manual_price_inner(&conn, i).unwrap_err().kind();
        let tomorrow = (chrono::Local::now().date_naive() + chrono::Duration::days(1))
            .format("%Y-%m-%d")
            .to_string();
        assert_eq!(refused(input("c-fund", None, &tomorrow, "1")), "validation");
        assert_eq!(
            refused(input("c-fund", None, "2024-02-30", "1")),
            "validation"
        );
        assert_eq!(
            refused(input("c-eur", None, "2024-01-02", "1")),
            "validation"
        );
        assert_eq!(
            refused(input("c-gone", None, "2024-01-02", "1")),
            "notFound"
        );
        // Today is fine.
        save_manual_price_inner(&conn, input("c-fund", None, &today(), "1")).unwrap();
    }

    #[test]
    fn prices_parse_exactly() {
        assert_eq!(parse_price("12.34").unwrap(), (1234, 100));
        assert_eq!(parse_price("12,5").unwrap(), (125, 10));
        assert_eq!(parse_price("0.00012").unwrap(), (12, 100_000));
        assert_eq!(parse_price("7").unwrap(), (7, 1));
        assert_eq!(parse_price("7.500").unwrap(), (75, 10));
        assert_eq!(parse_price(".5").unwrap(), (5, 10));
        assert_eq!(
            parse_price("1.12345678").unwrap(),
            (112_345_678, 100_000_000)
        );
        for bad in [
            "",
            " ",
            ".",
            "0",
            "0.000",
            "-1",
            "1e3",
            "1.2.3",
            "1,234.5",
            "1.123456789",
            "99999999999999999999",
            "abc",
        ] {
            assert!(parse_price(bad).is_err(), "{bad:?} parsed");
        }
    }

    #[test]
    fn manual_only_is_a_per_security_flag() {
        let conn = book();
        assert!(!is_manual_only(&conn, "c-fund").unwrap());
        set_manual_prices_only_inner(&conn, "c-fund", true).unwrap();
        set_manual_prices_only_inner(&conn, "c-fund", true).unwrap();
        assert!(is_manual_only(&conn, "c-fund").unwrap());
        assert_eq!(
            manual_only_commodities(&conn).unwrap(),
            HashSet::from(["c-fund".to_string()])
        );
        set_manual_prices_only_inner(&conn, "c-fund", false).unwrap();
        assert!(!is_manual_only(&conn, "c-fund").unwrap());
        assert_eq!(
            set_manual_prices_only_inner(&conn, "c-usd", true)
                .unwrap_err()
                .kind(),
            "validation"
        );

        // The flag goes with its commodity.
        set_manual_prices_only_inner(&conn, "c-fund", true).unwrap();
        conn.execute("DELETE FROM commodities WHERE guid = 'c-fund'", [])
            .unwrap();
        assert!(manual_only_commodities(&conn).unwrap().is_empty());
    }
}
