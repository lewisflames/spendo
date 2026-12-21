use crate::db::AppError;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use tauri::State;

use crate::backups::BackupReason;
use crate::db::{
    clear_db, run_blocking, run_io, run_read_blocking, run_read_blocking_ro, AppState,
};
use crate::lots::CostMethod;
use crate::tags;

#[tauri::command]
#[specta::specta]
pub async fn clear_app_db(state: State<'_, AppState>) -> Result<(), AppError> {
    // Prepare the safety snapshot folder off the DB lock when a writable
    // file-backed book is open.
    let generation = state.book_generation.clone();
    let (book_path, expected_gen) =
        run_read_blocking_ro(state.db.clone(), move |conn, read_only| {
            let gen = generation.load(Ordering::SeqCst);
            if read_only {
                return Ok((None, gen));
            }
            Ok((crate::backups::book_path_for_conn(conn), gen))
        })
        .await?;
    let safety = match book_path {
        Some(path) => {
            let app_data_dir = state.app_data_dir.clone();
            Some(
                run_io(move || {
                    crate::backups::prepare_safety_snapshot(
                        &app_data_dir,
                        &path,
                        BackupReason::BeforeClear,
                    )
                })
                .await?,
            )
        }
        None => None,
    };

    // Clearing the book invalidates any in-flight price refresh (which checks
    // only the generation before writing), so bump it under the DB lock.
    let generation = state.book_generation.clone();
    let safety_to_publish = run_blocking(state.db.clone(), move |conn| {
        crate::db::ensure_same_book(&generation, expected_gen)?;
        crate::db::ensure_writable(conn)?;
        if let Some(ref safety) = safety {
            crate::backups::write_safety_partial(conn, safety)?;
        }
        clear_db(conn)?;
        generation.fetch_add(1, Ordering::SeqCst);
        Ok(safety)
    })
    .await?;
    if let Some(safety) = safety_to_publish {
        let _ = run_io(move || {
            if let Err(e) = crate::backups::publish_safety_snapshot(safety, None) {
                log::warn!("couldn't publish before-clear safety backup: {e}");
            }
            Ok(())
        })
        .await;
    }
    Ok(())
}

// ── Book-scoped settings (travel with the `.spendo` file) ──

// Wire values of the enumerated settings, for the generated bindings only:
// the settings stay `String`s, and `validate_book_setting` accepts exactly
// these (see `setting_enums_match_validation`).

#[derive(Serialize, specta::Type)]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum PnlPeriodId {
    #[serde(rename = "this_month")]
    ThisMonth,
    #[serde(rename = "this_quarter")]
    ThisQuarter,
    #[serde(rename = "this_year")]
    ThisYear,
    #[serde(rename = "last_12_months")]
    Last12Months,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum PriceAutoRefresh {
    Off,
    OnStartup,
}

#[derive(Serialize, specta::Type)]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum CsvDelimiter {
    #[serde(rename = ",")]
    Comma,
    #[serde(rename = ";")]
    Semicolon,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum ExportDateFormat {
    Iso,
    Locale,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum AutoBackup {
    Daily,
    Off,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum DevicePresence {
    On,
    Off,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum CostBasisMethod {
    Fifo,
    Average,
}

/// Full book-settings snapshot served to the frontend (camelCase). Stored as
/// individual `TEXT` rows in `app_settings`; missing rows fall back to
/// defaults.
#[derive(Serialize, PartialEq, Debug, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BookSettings {
    pub fiscal_year_start_month: u8,
    #[specta(type = PnlPeriodId)]
    pub default_pnl_period: String,
    #[specta(type = PriceAutoRefresh)]
    pub price_auto_refresh: String,
    #[specta(type = CsvDelimiter)]
    pub export_csv_delimiter: String,
    #[specta(type = ExportDateFormat)]
    pub export_date_format: String,
    #[specta(type = AutoBackup)]
    pub auto_backup: String,
    /// Clearing account whose transfer legs the transit check pairs up
    /// (account GUID; empty = off).
    pub transit_account: String,
    /// How sales are matched to lots for realized gains: `fifo` or `average`.
    #[specta(type = CostBasisMethod)]
    pub cost_basis_method: String,
    /// Tag whose transactions the tax summary lists as deductible expenses
    /// (tag GUID; empty = none).
    pub tax_deductible_tag: String,
    /// Whether devices mark the book as open next to it, so a second device
    /// opens it read-only (`presence`): `on` or `off`.
    #[specta(type = DevicePresence)]
    pub device_presence: String,
}

fn default_book_settings() -> BookSettings {
    BookSettings {
        fiscal_year_start_month: 1,
        default_pnl_period: "last_12_months".to_string(),
        price_auto_refresh: "off".to_string(),
        export_csv_delimiter: ",".to_string(),
        export_date_format: "iso".to_string(),
        auto_backup: "daily".to_string(),
        transit_account: String::new(),
        cost_basis_method: "fifo".to_string(),
        tax_deductible_tag: String::new(),
        device_presence: "on".to_string(),
    }
}

fn read_setting(conn: &Connection, key: &str) -> Result<Option<String>, AppError> {
    let mut stmt = conn.prepare_cached("SELECT value FROM app_settings WHERE key = ?1")?;
    stmt.query_row([key], |row| row.get(0))
        .optional()
        .map_err(AppError::from)
}

fn read_all_settings(conn: &Connection) -> Result<HashMap<String, String>, AppError> {
    let mut stmt = conn.prepare_cached("SELECT key, value FROM app_settings")?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<HashMap<_, _>, _>>()?;
    Ok(rows)
}

fn read_valid_setting(conn: &Connection, key: &str, fallback: &str) -> Result<String, AppError> {
    match read_setting(conn, key)? {
        Some(v) if validate_book_setting(key, &v).is_ok() => Ok(v),
        _ => Ok(fallback.to_string()),
    }
}

fn validate_book_setting(key: &str, value: &str) -> Result<(), AppError> {
    match key {
        "fiscal_year_start_month" => {
            let month: u8 = value
                .parse()
                .map_err(|_| AppError::Validation(format!("Invalid value for {key}: {value}")))?;
            if (1..=12).contains(&month) {
                Ok(())
            } else {
                Err(AppError::Validation(format!(
                    "Invalid value for {key}: {value}"
                )))
            }
        }
        "default_pnl_period" => match value {
            "this_month" | "this_quarter" | "this_year" | "last_12_months" => Ok(()),
            _ => Err(AppError::Validation(format!(
                "Invalid value for {key}: {value}"
            ))),
        },
        "price_auto_refresh" => match value {
            "off" | "on_startup" => Ok(()),
            _ => Err(AppError::Validation(format!(
                "Invalid value for {key}: {value}"
            ))),
        },
        "export_csv_delimiter" => match value {
            "," | ";" => Ok(()),
            _ => Err(AppError::Validation(format!(
                "Invalid value for {key}: {value}"
            ))),
        },
        "export_date_format" => match value {
            "iso" | "locale" => Ok(()),
            _ => Err(AppError::Validation(format!(
                "Invalid value for {key}: {value}"
            ))),
        },
        "auto_backup" => match value {
            "daily" | "off" => Ok(()),
            _ => Err(AppError::Validation(format!(
                "Invalid value for {key}: {value}"
            ))),
        },
        "device_presence" => match value {
            "on" | "off" => Ok(()),
            _ => Err(AppError::Validation(format!(
                "Invalid value for {key}: {value}"
            ))),
        },
        "cost_basis_method" => match value {
            "fifo" | "average" => Ok(()),
            _ => Err(AppError::Validation(format!(
                "Invalid value for {key}: {value}"
            ))),
        },
        "transit_account" | "tax_deductible_tag" => {
            if value.is_empty()
                || (value.len() <= 64 && value.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
            {
                Ok(())
            } else {
                Err(AppError::Validation(format!(
                    "Invalid value for {key}: {value}"
                )))
            }
        }
        _ => Err(AppError::Validation(format!(
            "Unknown setting: {key}. We don't know that one"
        ))),
    }
}

pub(crate) fn get_book_settings_inner(conn: &Connection) -> Result<BookSettings, AppError> {
    let stored = read_all_settings(conn)?;
    let defaults = default_book_settings();
    let pick = |key: &str, fallback: String| -> String {
        match stored.get(key) {
            Some(v) if validate_book_setting(key, v).is_ok() => v.clone(),
            _ => fallback,
        }
    };
    let fiscal_year_start_month = pick(
        "fiscal_year_start_month",
        defaults.fiscal_year_start_month.to_string(),
    )
    .parse()
    .unwrap_or(1);
    Ok(BookSettings {
        fiscal_year_start_month,
        default_pnl_period: pick("default_pnl_period", defaults.default_pnl_period),
        price_auto_refresh: pick("price_auto_refresh", defaults.price_auto_refresh),
        export_csv_delimiter: pick("export_csv_delimiter", defaults.export_csv_delimiter),
        export_date_format: pick("export_date_format", defaults.export_date_format),
        auto_backup: pick("auto_backup", defaults.auto_backup),
        transit_account: pick("transit_account", defaults.transit_account),
        cost_basis_method: pick("cost_basis_method", defaults.cost_basis_method),
        tax_deductible_tag: pick("tax_deductible_tag", defaults.tax_deductible_tag),
        device_presence: pick("device_presence", defaults.device_presence),
    })
}

/// Whether this book uses device presence (`device_presence`). Reads a book
/// before it is migrated, so one without `app_settings` yet counts as on.
pub(crate) fn device_presence_enabled(conn: &Connection) -> Result<bool, AppError> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'app_settings')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(true);
    }
    Ok(read_valid_setting(conn, "device_presence", "on")? == "on")
}

/// Whether the daily snapshot runs for this book (`auto_backup`). Safety
/// snapshots before bulk changes ignore it.
pub(crate) fn auto_backup_enabled(conn: &Connection) -> Result<bool, AppError> {
    Ok(read_valid_setting(conn, "auto_backup", "daily")? == "daily")
}

/// Lot-matching method for realized gains (`cost_basis_method`).
pub(crate) fn cost_basis_method(conn: &Connection) -> Result<CostMethod, AppError> {
    Ok(CostMethod::from_setting(&read_valid_setting(
        conn,
        "cost_basis_method",
        "fifo",
    )?))
}

fn set_book_setting_inner(
    conn: &Connection,
    key: &str,
    value: &str,
) -> Result<BookSettings, AppError> {
    validate_book_setting(key, value)?;
    if key == "transit_account" && !value.is_empty() {
        crate::csv_import::ensure_postable_account(conn, value, "Transit")?;
    }
    if key == "tax_deductible_tag" && !value.is_empty() && tags::tag_name(conn, value)?.is_none() {
        return Err(AppError::NotFound("That tag no longer exists".to_string()));
    }
    conn.execute(
        "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, value],
    )?;
    get_book_settings_inner(conn)
}

#[tauri::command]
#[specta::specta]
pub async fn get_book_settings(state: State<'_, AppState>) -> Result<BookSettings, AppError> {
    run_read_blocking(state.db.clone(), get_book_settings_inner).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_book_setting(
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<BookSettings, AppError> {
    let presence_key = key == "device_presence";
    let settings = run_blocking(state.db.clone(), move |conn| {
        set_book_setting_inner(conn, &key, &value)
    })
    .await?;
    if presence_key {
        let enabled = settings.device_presence == "on";
        let presence = state.presence.clone();
        crate::db::run_io(move || {
            presence.set_enabled(enabled);
            Ok(())
        })
        .await?;
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn wire(v: impl Serialize) -> String {
        serde_json::to_value(v)
            .unwrap()
            .as_str()
            .unwrap()
            .to_string()
    }

    /// The binding enums list exactly the values the validator accepts.
    #[test]
    fn setting_enums_match_validation() {
        let sets: [(&str, Vec<String>); 7] = [
            (
                "default_pnl_period",
                vec![
                    wire(PnlPeriodId::ThisMonth),
                    wire(PnlPeriodId::ThisQuarter),
                    wire(PnlPeriodId::ThisYear),
                    wire(PnlPeriodId::Last12Months),
                ],
            ),
            (
                "price_auto_refresh",
                vec![
                    wire(PriceAutoRefresh::Off),
                    wire(PriceAutoRefresh::OnStartup),
                ],
            ),
            (
                "export_csv_delimiter",
                vec![wire(CsvDelimiter::Comma), wire(CsvDelimiter::Semicolon)],
            ),
            (
                "export_date_format",
                vec![wire(ExportDateFormat::Iso), wire(ExportDateFormat::Locale)],
            ),
            (
                "auto_backup",
                vec![wire(AutoBackup::Daily), wire(AutoBackup::Off)],
            ),
            (
                "cost_basis_method",
                vec![wire(CostBasisMethod::Fifo), wire(CostBasisMethod::Average)],
            ),
            (
                "device_presence",
                vec![wire(DevicePresence::On), wire(DevicePresence::Off)],
            ),
        ];
        for (key, values) in sets {
            for v in &values {
                assert!(validate_book_setting(key, v).is_ok(), "{key}={v}");
            }
            assert!(validate_book_setting(key, "nope").is_err(), "{key}");
        }
        let defaults = default_book_settings();
        for (key, v) in [
            ("default_pnl_period", &defaults.default_pnl_period),
            ("price_auto_refresh", &defaults.price_auto_refresh),
            ("export_csv_delimiter", &defaults.export_csv_delimiter),
            ("export_date_format", &defaults.export_date_format),
            ("auto_backup", &defaults.auto_backup),
            ("cost_basis_method", &defaults.cost_basis_method),
            ("device_presence", &defaults.device_presence),
        ] {
            assert!(validate_book_setting(key, v).is_ok(), "default {key}={v}");
        }
    }

    fn mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        db::init_db(&conn).unwrap();
        conn
    }

    #[test]
    fn defaults_on_fresh_book() {
        let conn = mem_db();
        assert_eq!(
            get_book_settings_inner(&conn).unwrap(),
            default_book_settings()
        );
    }

    #[test]
    fn set_round_trips_valid_values() {
        let conn = mem_db();
        let updated = set_book_setting_inner(&conn, "fiscal_year_start_month", "4").unwrap();
        assert_eq!(updated.fiscal_year_start_month, 4);
        let updated = set_book_setting_inner(&conn, "default_pnl_period", "this_year").unwrap();
        assert_eq!(updated.default_pnl_period, "this_year");
        let updated = set_book_setting_inner(&conn, "price_auto_refresh", "on_startup").unwrap();
        assert_eq!(updated.price_auto_refresh, "on_startup");
        let updated = set_book_setting_inner(&conn, "export_csv_delimiter", ";").unwrap();
        assert_eq!(updated.export_csv_delimiter, ";");
        let updated = set_book_setting_inner(&conn, "export_date_format", "locale").unwrap();
        assert_eq!(updated.export_date_format, "locale");
        let updated = set_book_setting_inner(&conn, "auto_backup", "off").unwrap();
        assert_eq!(updated.auto_backup, "off");
        assert!(!auto_backup_enabled(&conn).unwrap());
        assert_eq!(cost_basis_method(&conn).unwrap(), CostMethod::Fifo);
        let updated = set_book_setting_inner(&conn, "cost_basis_method", "average").unwrap();
        assert_eq!(updated.cost_basis_method, "average");
        assert_eq!(cost_basis_method(&conn).unwrap(), CostMethod::Average);
        assert!(device_presence_enabled(&conn).unwrap());
        let updated = set_book_setting_inner(&conn, "device_presence", "off").unwrap();
        assert_eq!(updated.device_presence, "off");
        assert!(!device_presence_enabled(&conn).unwrap());
        // Full snapshot persists.
        assert_eq!(get_book_settings_inner(&conn).unwrap(), updated);
    }

    #[test]
    fn rejects_unknown_keys_and_invalid_values() {
        let conn = mem_db();
        assert!(set_book_setting_inner(&conn, "nope", "1")
            .unwrap_err()
            .to_string()
            .contains("Unknown"));
        for (key, value) in [
            ("fiscal_year_start_month", "0"),
            ("fiscal_year_start_month", "13"),
            ("fiscal_year_start_month", "jan"),
            ("default_pnl_period", "forever"),
            ("price_auto_refresh", "hourly"),
            ("export_csv_delimiter", "|"),
            ("export_date_format", "us"),
            ("auto_backup", "hourly"),
            ("cost_basis_method", "lifo"),
        ] {
            assert!(
                set_book_setting_inner(&conn, key, value).is_err(),
                "accepted {key}={value}"
            );
        }
        // Failed writes leave defaults intact.
        assert_eq!(
            get_book_settings_inner(&conn).unwrap(),
            default_book_settings()
        );
    }

    #[test]
    fn transit_account_must_be_a_real_posting_account() {
        let conn = mem_db();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, placeholder)
               VALUES ('0000', 'Root', 'ROOT', 0),
                      ('aa11', 'Transit', 'ASSET', 0),
                      ('bb22', 'Banks', 'ASSET', 1);",
        )
        .unwrap();
        assert!(matches!(
            set_book_setting_inner(&conn, "transit_account", "cc33"),
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            set_book_setting_inner(&conn, "transit_account", "0000"),
            Err(AppError::Validation(_))
        ));
        assert!(matches!(
            set_book_setting_inner(&conn, "transit_account", "bb22"),
            Err(AppError::Validation(_))
        ));
        assert!(set_book_setting_inner(&conn, "transit_account", "not a guid").is_err());
        let updated = set_book_setting_inner(&conn, "transit_account", "aa11").unwrap();
        assert_eq!(updated.transit_account, "aa11");
        let cleared = set_book_setting_inner(&conn, "transit_account", "").unwrap();
        assert_eq!(cleared.transit_account, "");
    }

    #[test]
    fn corrupt_stored_values_fall_back_to_defaults() {
        let conn = mem_db();
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('fiscal_year_start_month', '99')",
            [],
        )
        .unwrap();
        assert_eq!(
            get_book_settings_inner(&conn)
                .unwrap()
                .fiscal_year_start_month,
            1
        );
    }

    #[test]
    fn clear_db_resets_book_settings() {
        let conn = mem_db();
        set_book_setting_inner(&conn, "export_csv_delimiter", ";").unwrap();
        db::clear_db(&conn).unwrap();
        assert_eq!(
            get_book_settings_inner(&conn).unwrap(),
            default_book_settings()
        );
    }
}
