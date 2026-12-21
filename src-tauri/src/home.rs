use chrono::Local;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, State};

use crate::db::{run_read_blocking, run_read_blocking_ro, AppError, AppState};
use crate::fx;
use crate::launch::PendingOpen;
use crate::nav::{nav_badges_inner, NavBadges};
use crate::presence::BookHolder;
use crate::prices::{get_cached_prices_map, PriceHistory};
use crate::settings::{get_book_settings_inner, BookSettings};
use crate::title_bar::{title_bar_info, TitleBarInfo};
use crate::utils;

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DataSummary {
    pub currency: String,
    pub total_accounts: i64,
    pub total_transactions: i64,
    pub earliest_date: Option<String>,
    pub latest_date: Option<String>,
    pub net_worth: f64,
    /// Opened read-only (saved by a newer Spendo, or held by another
    /// device): every write is refused.
    pub read_only: bool,
    /// Saved by a newer Spendo that this one can't write: the book format
    /// (schema version) needed to edit it. `None` for any other book.
    pub min_writer_version: Option<i32>,
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HomeDataResult {
    pub has_data: bool,
    /// `AppState::book_generation` the summary was read in: the frontend
    /// drops `book-mutated` events from an earlier book.
    pub book_generation: u64,
    pub summary: Option<DataSummary>,
}

/// A book just opened, created, saved as, reloaded or restored (or its base
/// currency set): it always has a summary, book settings, and holder status.
#[derive(Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenedBook {
    pub has_data: bool,
    /// As in [`HomeDataResult`].
    pub book_generation: u64,
    pub summary: DataSummary,
    pub settings: BookSettings,
    pub book_holder: Option<BookHolder>,
}

/// Complete initial session payload returned by `bootstrap_session` in a single
/// IPC call (eliminating the startup waterfall across home summary, active book
/// path, book settings, nav badges, presence holder, title bar, and pending
/// launch open).
#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapSession {
    pub has_data: bool,
    pub book_generation: u64,
    pub summary: Option<DataSummary>,
    pub active_book_path: Option<String>,
    pub book_settings: Option<BookSettings>,
    pub nav_badges: Option<NavBadges>,
    pub book_holder: Option<BookHolder>,
    pub title_bar: TitleBarInfo,
    pub pending_book_open: Option<String>,
}

struct SummaryBucket {
    guid: Option<String>,
    mnemonic: Option<String>,
    cash_assets: f64,
    shares: f64,
    liabilities: f64,
}

struct TrendRow {
    ym: String,
    guid: Option<String>,
    mnemonic: Option<String>,
    cash: f64,
    shares: f64,
    liabilities: f64,
}

pub fn get_summary(conn: &Connection) -> Result<DataSummary, AppError> {
    let read_only = conn.is_readonly(rusqlite::MAIN_DB)?;
    get_summary_with_read_only(conn, read_only)
}

/// Like [`get_summary`], taking the book's writable/read-only status explicitly
/// so pooled `SQLITE_OPEN_READ_ONLY` reader connections report the writer's
/// status rather than always `true`.
pub(crate) fn get_summary_with_read_only(
    conn: &Connection,
    read_only: bool,
) -> Result<DataSummary, AppError> {
    let currency = fx::get_report_currency_mnemonic(conn)?.unwrap_or_else(|| "Unknown".to_string());

    let total_accounts: i64 = conn
        .prepare_cached("SELECT COUNT(*) FROM accounts")?
        .query_row([], |row| row.get(0))?;

    let has_future = utils::has_future_transactions(conn)?;

    // Same visibility window as every other page: future-dated transactions
    // must not inflate totals, the displayed date range or net worth. When no
    // future transactions exist, aggregate directly without filtering/joining
    // `transactions`.
    let (total_transactions, earliest_date, latest_date): (i64, Option<String>, Option<String>) =
        if has_future {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT COUNT(*), substr(MIN(t.post_date), 1, 10), substr(MAX(t.post_date), 1, 10)
                 FROM transactions t
                 WHERE {}",
                utils::VISIBLE_TX_FILTER
            ))?;
            stmt.query_row([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        } else {
            let mut stmt = conn.prepare_cached(
                "SELECT COUNT(*), substr(MIN(post_date), 1, 10), substr(MAX(post_date), 1, 10)
                 FROM transactions",
            )?;
            stmt.query_row([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        };

    // Net worth in report currency: cash per account currency converted at latest FX,
    // investments marked to market with report-currency-normalized prices.
    let cash_rows: Vec<SummaryBucket> = {
        let query = if has_future {
            format!(
                "SELECT c.guid, c.mnemonic,
                        COALESCE(SUM(CASE WHEN a.account_type IN ({cash})
                            THEN {raw} ELSE 0 END), 0) as cash_assets,
                        COALESCE(SUM(CASE WHEN a.account_type IN ({inv})
                            THEN {qty} ELSE 0 END), 0) as shares,
                        COALESCE(SUM(CASE WHEN a.account_type IN ({liab})
                            THEN {raw} ELSE 0 END), 0) as liabilities
                 FROM splits s
                 JOIN accounts a ON a.guid = s.account_guid
                 LEFT JOIN commodities c ON c.guid = a.commodity_guid
                 JOIN transactions t ON t.guid = s.tx_guid
                 WHERE {visible}
                   AND a.account_type IN ({cash}, {inv}, {liab})
                 GROUP BY c.guid, c.mnemonic",
                cash = utils::cash_like_types_sql(),
                inv = utils::investment_types_sql(),
                liab = utils::liability_types_sql(),
                raw = utils::RAW_AMOUNT,
                qty = utils::QUANTITY_AMOUNT,
                visible = utils::VISIBLE_TX_FILTER
            )
        } else {
            format!(
                "SELECT c.guid, c.mnemonic,
                        COALESCE(SUM(CASE WHEN a.account_type IN ({cash})
                            THEN {raw} ELSE 0 END), 0) as cash_assets,
                        COALESCE(SUM(CASE WHEN a.account_type IN ({inv})
                            THEN {qty} ELSE 0 END), 0) as shares,
                        COALESCE(SUM(CASE WHEN a.account_type IN ({liab})
                            THEN {raw} ELSE 0 END), 0) as liabilities
                 FROM splits s
                 JOIN accounts a ON a.guid = s.account_guid
                 LEFT JOIN commodities c ON c.guid = a.commodity_guid
                 WHERE a.account_type IN ({cash}, {inv}, {liab})
                 GROUP BY c.guid, c.mnemonic",
                cash = utils::cash_like_types_sql(),
                inv = utils::investment_types_sql(),
                liab = utils::liability_types_sql(),
                raw = utils::RAW_AMOUNT,
                qty = utils::QUANTITY_AMOUNT,
            )
        };
        let mut stmt = conn.prepare_cached(&query)?;
        let rows = stmt.query_map([], |row| {
            Ok(SummaryBucket {
                guid: row.get(0)?,
                mnemonic: row.get(1)?,
                cash_assets: row.get(2)?,
                shares: row.get(3)?,
                liabilities: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let mut needed_fx: Vec<&str> = cash_rows
        .iter()
        .filter(|b| b.cash_assets != 0.0 || b.liabilities != 0.0)
        .filter_map(|b| b.mnemonic.as_deref())
        .filter(|m| *m != currency)
        .collect();
    needed_fx.sort_unstable();
    needed_fx.dedup();
    let fx_map = if needed_fx.is_empty() {
        HashMap::new()
    } else {
        fx::get_fx_map_for(conn, None, Some(&needed_fx))?
    };

    let needs_prices = cash_rows.iter().any(|b| b.shares != 0.0);
    let unified_prices = if needs_prices {
        get_cached_prices_map(conn)?
    } else {
        HashMap::new()
    };

    let net_worth: f64 = cash_rows
        .iter()
        .map(|b| {
            // Liabilities keep their raw (credit-negative) sign, so debt is
            // added, not subtracted: 40 owed is a raw -40. Accounts without a
            // commodity default to the book's report currency.
            let row_currency = b.mnemonic.as_deref().unwrap_or(&currency);
            let cash_val = fx::convert(
                b.cash_assets + b.liabilities,
                row_currency,
                &currency,
                &fx_map,
            );
            let inv_val = if b.shares != 0.0 {
                b.guid
                    .as_deref()
                    .and_then(|g| unified_prices.get(g).copied())
                    .unwrap_or(0.0)
                    * b.shares
            } else {
                0.0
            };
            cash_val + inv_val
        })
        .sum();

    Ok(DataSummary {
        currency,
        total_accounts,
        total_transactions,
        earliest_date,
        latest_date,
        net_worth,
        read_only,
        min_writer_version: match crate::migrations::book_access(conn)? {
            crate::migrations::BookAccess::ReadOnly { min_writer } => Some(min_writer),
            _ => None,
        },
    })
}

/// One month-end point of the net worth trend, in report currency.
/// `liabilities` is the amount owed (positive when in debt).
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NetWorthPoint {
    /// YYYY-MM-DD: the month's last day, or today for the current month.
    pub date: String,
    pub assets: f64,
    pub liabilities: f64,
    pub net_worth: f64,
}

/// Running per-commodity position: cash-like raw value, share quantity and
/// liability raw value (credit-negative).
#[derive(Default)]
struct Position {
    mnemonic: String,
    cash: f64,
    shares: f64,
    liabilities: f64,
}

/// Month-end net worth from the first visible transaction through today,
/// using the same account buckets as `get_summary`. Unlike the account
/// balance trend, each point is valued as of its own date: cash at that
/// date's FX rates and holdings at that date's prices, so the last point
/// matches the summary's net worth.
pub(crate) fn fetch_net_worth_trend_inner(
    conn: &Connection,
) -> Result<Vec<NetWorthPoint>, AppError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT substr(t.post_date, 1, 7) as ym, c.guid, c.mnemonic,
                COALESCE(SUM(CASE WHEN a.account_type IN ({cash}) THEN {raw} ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN a.account_type IN ({inv}) THEN {qty} ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN a.account_type IN ({liab}) THEN {raw} ELSE 0 END), 0)
         FROM splits s
         JOIN accounts a ON a.guid = s.account_guid
         LEFT JOIN commodities c ON c.guid = a.commodity_guid
         JOIN transactions t ON t.guid = s.tx_guid
         WHERE {visible}
           AND a.account_type IN ({cash}, {inv}, {liab})
         GROUP BY ym, c.guid, c.mnemonic
         ORDER BY ym ASC",
        cash = utils::cash_like_types_sql(),
        inv = utils::investment_types_sql(),
        liab = utils::liability_types_sql(),
        raw = utils::RAW_AMOUNT,
        qty = utils::QUANTITY_AMOUNT,
        visible = utils::VISIBLE_TX_FILTER
    ))?;
    let rows: Vec<TrendRow> = stmt
        .query_map([], |row| {
            Ok(TrendRow {
                ym: row.get(0)?,
                guid: row.get(1)?,
                mnemonic: row.get(2)?,
                cash: row.get(3)?,
                shares: row.get(4)?,
                liabilities: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let Some(first) = rows.first() else {
        return Ok(vec![]);
    };

    let today = Local::now().format("%Y-%m-%d").to_string();
    let first_month = utils::month_number(&first.ym)?;
    let last_month = utils::month_number(&today)?;
    let report_currency = fx::report_currency_or_empty(conn)?;
    let mut held_sec_guids: Vec<&str> = rows
        .iter()
        .filter(|r| r.shares != 0.0)
        .filter_map(|r| r.guid.as_deref())
        .collect();
    held_sec_guids.sort_unstable();
    held_sec_guids.dedup();
    let price_history = if held_sec_guids.is_empty() {
        None
    } else {
        Some(PriceHistory::load_for(conn, Some(&held_sec_guids))?)
    };

    let mut needed_fx: Vec<&str> = Vec::new();
    if !report_currency.is_empty() {
        for r in &rows {
            if r.cash != 0.0 || r.liabilities != 0.0 {
                if let Some(m) = r.mnemonic.as_deref().filter(|m| *m != report_currency) {
                    needed_fx.push(m);
                }
            }
        }
        if let Some(ref ph) = price_history {
            for q in ph.quote_currencies() {
                if q != &report_currency {
                    needed_fx.push(q.as_str());
                }
            }
        }
        needed_fx.sort_unstable();
        needed_fx.dedup();
    }
    let fx_history = fx::FxHistory::load_for_currencies(conn, &needed_fx)?;

    let mut positions: HashMap<Option<String>, Position> = HashMap::new();
    let mut rows = rows.into_iter().peekable();
    let mut trend = Vec::with_capacity((last_month - first_month + 1).max(0) as usize);
    for n in first_month..=last_month {
        let ym = utils::format_month(n);
        while let Some(r) = rows.next_if(|r| r.ym == ym) {
            let pos = positions.entry(r.guid).or_insert_with(|| Position {
                mnemonic: r.mnemonic.unwrap_or_else(|| report_currency.clone()),
                ..Default::default()
            });
            pos.cash += r.cash;
            pos.shares += r.shares;
            pos.liabilities += r.liabilities;
        }

        let date = if n == last_month {
            today.clone()
        } else {
            utils::month_end(&ym)?
        };
        let (mut assets, mut liabilities) = (0.0, 0.0);
        for (guid, pos) in &positions {
            assets += fx_history.convert_on_date(pos.cash, &pos.mnemonic, &report_currency, &date);
            liabilities -=
                fx_history.convert_on_date(pos.liabilities, &pos.mnemonic, &report_currency, &date);
            if pos.shares != 0.0 {
                if let (Some(g), Some(ph)) = (guid.as_deref(), &price_history) {
                    let price = ph
                        .price_as_of(g, &date, &report_currency, &fx_history)
                        .unwrap_or(0.0);
                    assets += price * pos.shares;
                }
            }
        }
        trend.push(NetWorthPoint {
            date,
            assets,
            liabilities,
            net_worth: assets - liabilities,
        });
    }
    Ok(trend)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_net_worth_trend(
    state: State<'_, AppState>,
) -> Result<Vec<NetWorthPoint>, AppError> {
    run_read_blocking(state.db.clone(), fetch_net_worth_trend_inner).await
}

/// DB read half of `bootstrap_session`: summary, book settings, and nav badges
/// fetched under a single read lock.
pub(crate) fn bootstrap_db_inner(
    conn: &Connection,
    read_only: bool,
) -> Result<(DataSummary, BookSettings, NavBadges), AppError> {
    let summary = get_summary_with_read_only(conn, read_only)?;
    let book_settings = get_book_settings_inner(conn)?;
    let nav_badges = nav_badges_inner(conn)?;
    Ok((summary, book_settings, nav_badges))
}

#[tauri::command]
#[specta::specta]
pub async fn bootstrap_session(
    app: AppHandle,
    state: State<'_, AppState>,
    pending: State<'_, PendingOpen>,
) -> Result<BootstrapSession, AppError> {
    // Wait for background startup book open/migration so the frontend never
    // observes a false book-less state while the remembered book is opening.
    state.startup.wait().await;

    let title_bar = title_bar_info(&app).await?;
    let pending_book_open = pending
        .take()
        .map(|path| path.to_string_lossy().into_owned());
    let active_book_path = crate::db::lock(&state.db_path)
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());
    let book_holder = state.presence.holder();

    if active_book_path.is_none() {
        return Ok(BootstrapSession {
            has_data: false,
            book_generation: state.book_generation.load(Ordering::SeqCst),
            summary: None,
            active_book_path: None,
            book_settings: None,
            nav_badges: None,
            book_holder: None,
            title_bar,
            pending_book_open,
        });
    }

    let generation = state.book_generation.clone();
    let (book_generation, summary, book_settings, nav_badges) =
        run_read_blocking_ro(state.db.clone(), move |conn, read_only| {
            let book_generation = generation.load(Ordering::SeqCst);
            let (summary, book_settings, nav_badges) = bootstrap_db_inner(conn, read_only)?;
            Ok((book_generation, summary, book_settings, nav_badges))
        })
        .await?;

    Ok(BootstrapSession {
        has_data: summary.total_accounts > 0,
        book_generation,
        summary: Some(summary),
        active_book_path,
        book_settings: Some(book_settings),
        nav_badges: Some(nav_badges),
        book_holder,
        title_bar,
        pending_book_open,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_home_data(state: State<'_, AppState>) -> Result<HomeDataResult, AppError> {
    state.startup.wait().await;
    // A book being open is not the same as a book having data: a cleared or
    // freshly seeded book still needs its shell so pages can show their empty
    // states and the import paths stay reachable. `has_data` keeps tracking
    // whether accounts exist; only `summary` is tied to the book being open.
    let book_open = crate::db::lock(&state.db_path).is_some();
    let generation = state.book_generation.clone();
    run_read_blocking_ro(state.db.clone(), move |conn, read_only| {
        let book_generation = generation.load(Ordering::SeqCst);
        if !book_open {
            return Ok(HomeDataResult {
                has_data: false,
                book_generation,
                summary: None,
            });
        }

        let summary = get_summary_with_read_only(conn, read_only)?;
        Ok(HomeDataResult {
            has_data: summary.total_accounts > 0,
            book_generation,
            summary: Some(summary),
        })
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
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        for (tag, date, value) in [("t1", "2024-01-10", 5_000i64), ("t2", "2024-02-05", -1_500)] {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
                params![tag, date],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, 'checking', ?3 * 100, ?3 * 1000000)",
                params![format!("s-{tag}"), tag, value],
            )
            .unwrap();
        }
        conn
    }

    /// Guards every plain-`transactions` summary query: VISIBLE_TX_FILTER
    /// qualifies its column as `t`, so any unaliased table reference fails
    /// here instead of at user import time.
    #[test]
    fn summary_queries_run_with_visibility_filter() {
        let conn = setup();
        let summary = get_summary(&conn).expect("get_summary must not error");

        assert_eq!(summary.total_transactions, 2);
        assert_eq!(summary.earliest_date.as_deref(), Some("2024-01-10"));
        assert_eq!(summary.latest_date.as_deref(), Some("2024-02-05"));
        // 50 - 15 in EUR (the report currency).
        assert_eq!(summary.net_worth, 35.0);
    }

    /// Debt lowers net worth: a card purchase credits the liability account
    /// (negative raw value), so 40 owed takes 35 down to -5.
    #[test]
    fn liabilities_reduce_net_worth() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('card', 'Card', 'CREDIT', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-card', '2024-02-10')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-card', 't-card', 'card', -400000, -4000000000)",
            [],
        )
        .unwrap();

        assert_eq!(get_summary(&conn).unwrap().net_worth, -5.0);
    }

    #[test]
    fn future_transactions_are_excluded_from_current_state() {
        let conn = setup();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-future', '9999-01-01')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-future', 't-future', 'checking', 9900000, 99000000000)",
            [],
        )
        .unwrap();

        let summary = get_summary(&conn).unwrap();
        assert_eq!(summary.total_transactions, 2);
        assert_eq!(summary.latest_date.as_deref(), Some("2024-02-05"));
        assert_eq!(summary.net_worth, 35.0);
    }

    fn add_split(conn: &Connection, tag: &str, date: &str, account: &str, value: i64, qty: i64) {
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
            params![tag, date],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES (?1, ?2, ?3, ?4 * 100, ?5 * 1000000)",
            params![format!("s-{tag}"), tag, account, value, qty],
        )
        .unwrap();
    }

    fn add_price(
        conn: &Connection,
        guid: &str,
        commodity: &str,
        currency: &str,
        date: &str,
        cents: i64,
    ) {
        conn.execute(
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
             VALUES (?1, ?2, ?3, ?4, 100, ?5)",
            params![guid, commodity, currency, cents, date],
        )
        .unwrap();
    }

    /// Book on top of `setup()` (checking: 50 in Jan, 35 from Feb) with a
    /// card owing 40 from Feb, a USD account holding 100 USD from Mar, and
    /// 2 shares of ACME (quoted in USD) bought in Jan.
    fn setup_trend() -> Connection {
        let conn = setup();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
             ('c-usd', 'USD', 'CURRENCY'), ('c-acme', 'ACME', 'NASDAQ')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
             ('card', 'Card', 'CREDIT', 'root', 0, 'c-eur'),
             ('usd', 'USD cash', 'BANK', 'root', 0, 'c-usd'),
             ('acme', 'ACME', 'STOCK', 'root', 0, 'c-acme')",
            [],
        )
        .unwrap();
        add_split(&conn, "t-card", "2024-02-10", "card", -4_000, -4_000);
        add_split(&conn, "t-usd", "2024-03-03", "usd", 10_000, 10_000);
        add_split(&conn, "t-acme", "2024-01-15", "acme", 2_000, 200);
        // USD → EUR: 0.5 through February, 0.8 from March.
        add_price(&conn, "fx1", "c-usd", "c-eur", "2024-01-01", 50);
        add_price(&conn, "fx2", "c-usd", "c-eur", "2024-03-01", 80);
        // ACME in USD: 10 in January, 20 from March.
        add_price(&conn, "p1", "c-acme", "c-usd", "2024-01-20", 1_000);
        add_price(&conn, "p2", "c-acme", "c-usd", "2024-03-20", 2_000);
        conn
    }

    #[test]
    fn net_worth_trend_is_empty_without_transactions() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        assert!(fetch_net_worth_trend_inner(&conn).unwrap().is_empty());
    }

    /// Each month is valued as of its own end: past FX rates and prices,
    /// liabilities as the positive amount owed.
    #[test]
    fn net_worth_trend_values_each_month_as_of_its_end() {
        let conn = setup_trend();
        let trend = fetch_net_worth_trend_inner(&conn).unwrap();

        let dates: Vec<&str> = trend.iter().take(3).map(|p| p.date.as_str()).collect();
        assert_eq!(dates, ["2024-01-31", "2024-02-29", "2024-03-31"]);

        // Jan: 50 cash + 2 × 10 USD × 0.5.
        assert_eq!(
            (trend[0].assets, trend[0].liabilities, trend[0].net_worth),
            (60.0, 0.0, 60.0)
        );
        // Feb: 35 cash + 10 shares value, 40 owed.
        assert_eq!(
            (trend[1].assets, trend[1].liabilities, trend[1].net_worth),
            (45.0, 40.0, 5.0)
        );
        // Mar: 35 + 100 USD × 0.8 + 2 × 20 USD × 0.8, 40 owed.
        assert_eq!((trend[2].assets, trend[2].liabilities), (147.0, 40.0));
        assert_eq!(trend[2].net_worth, 107.0);
    }

    /// One point per month through today, the last one dated today and equal
    /// to the Overview's net worth KPI.
    #[test]
    fn net_worth_trend_ends_today_at_the_summary_value() {
        let conn = setup_trend();
        let trend = fetch_net_worth_trend_inner(&conn).unwrap();
        let today = Local::now().format("%Y-%m-%d").to_string();

        let months = utils::month_number(&today).unwrap() - utils::month_number("2024-01").unwrap();
        assert_eq!(trend.len() as i64, months + 1);
        let last = trend.last().unwrap();
        assert_eq!(last.date, today);
        assert_eq!(last.net_worth, get_summary(&conn).unwrap().net_worth);
    }

    /// Shares bought before their price history starts are valued at the
    /// earliest known price rather than zero.
    #[test]
    fn net_worth_trend_falls_back_to_the_earliest_price() {
        let conn = setup_trend();
        conn.execute("DELETE FROM prices WHERE guid = 'p1'", [])
            .unwrap();
        let trend = fetch_net_worth_trend_inner(&conn).unwrap();
        // Jan: 50 cash + 2 × 20 USD, converted at the price's own date (0.8).
        assert_eq!(trend[0].assets, 82.0);
    }

    #[test]
    fn net_worth_trend_skips_future_transactions() {
        let conn = setup_trend();
        add_split(&conn, "t-future", "9999-01-01", "checking", 99_000, 99_000);
        let trend = fetch_net_worth_trend_inner(&conn).unwrap();
        assert_eq!(
            trend.last().unwrap().net_worth,
            get_summary(&conn).unwrap().net_worth
        );
        assert!(trend.iter().all(|p| p.date.as_str() < "9999"));
    }

    #[test]
    fn accounts_without_commodity_count_in_report_currency() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('bare-cash', 'Bare Cash', 'CASH', 'root', 0, NULL),
                    ('expenses', 'Expenses', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        add_split(&conn, "t-bare", "2024-02-20", "bare-cash", 2_500, 2_500);
        // Expense splits must be ignored by the net worth scan.
        add_split(&conn, "t-exp", "2024-02-21", "expenses", 9_900, 9_900);

        let summary = get_summary(&conn).unwrap();
        // 35 (checking) + 25 (bare-cash).
        assert_eq!(summary.net_worth, 60.0);
        let trend = fetch_net_worth_trend_inner(&conn).unwrap();
        assert_eq!(trend.last().unwrap().net_worth, 60.0);
    }
}
