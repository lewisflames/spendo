use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use tauri::State;

use crate::db::{run_io, run_read_blocking, AppError, AppState};
use crate::fx;
use crate::portfolio::{realized_gains_inner, RealizedGainRow};
use crate::settings::{CsvDelimiter, ExportDateFormat};
use crate::tax::{fetch_tax_summary_inner, TaxSection, TaxSummary};
use crate::tree;
use crate::units::{Quantity, Units, QUANTITY_UNITS, VALUE_UNITS};
use crate::utils;

/// One CSV row per split (multi-split layout). Transaction-level fields
/// repeat on every split row so the CSV stays self-describing without
/// blank-continuation parsing.
///
/// This is a complete dump: unlike the ledger queries it deliberately does NOT
/// apply the visibility window, so future-dated transactions survive the
/// export. A round trip back into Spendo flags those rows as errors (the CSV
/// importer keeps its future-date block).
#[derive(Debug, Clone)]
pub struct ExportSplitRow {
    pub tx_guid: String,
    pub split_guid: String,
    /// `YYYY-MM-DD` (date part of `post_date`).
    pub post_date: String,
    pub description: Option<String>,
    pub num: Option<String>,
    pub notes: Option<String>,
    /// Mnemonic of the split account's commodity.
    pub commodity: Option<String>,
    pub memo: Option<String>,
    /// Colon-joined path excluding the internal ROOT, e.g. `Assets:Bank:Checking`.
    pub full_account_name: String,
    /// Leaf account name.
    pub account_name: String,
    /// Exact native amount (`value_units`): no FX, no sign flips, no `f64` rounding.
    pub amount: Units,
    /// Reconcile state ('n'/'c'/'y') or blank.
    pub reconcile_state: Option<String>,
    /// `amount/quantity` for investments, else `1`.
    pub price: f64,
    pub payee: Option<String>,
}

/// One CSV row per account in parent-before-child (pre-order DFS) order so an
/// account import can recreate parents first. Balances are
/// deliberately omitted: they are report-currency converted snapshots and
/// would corrupt a re-import — balances rebuild from the transactions file.
#[derive(Debug, Clone)]
pub struct ExportAccountRow {
    pub guid: String,
    /// `None` for top-level accounts (parent is the internal ROOT or missing).
    pub parent_guid: Option<String>,
    pub account_type: String,
    /// Colon-joined path excluding the internal ROOT.
    pub full_name: String,
    pub name: String,
    pub code: Option<String>,
    pub description: Option<String>,
    pub commodity: Option<String>,
    pub commodity_namespace: Option<String>,
    pub placeholder: bool,
}

fn price_for(amount: Units, quantity: Quantity) -> f64 {
    let scale_ratio = i128::from(Quantity::SCALE / Units::SCALE);
    if i128::from(amount.raw()) * scale_ratio == i128::from(quantity.raw()) {
        return 1.0;
    }
    let qty = quantity.raw() as f64 / Quantity::SCALE as f64;
    if qty.abs() > 1e-12 {
        let amt = amount.to_f64();
        if amt.is_finite() && qty.is_finite() {
            return amt / qty;
        }
    }
    1.0
}

pub(crate) fn fetch_export_transactions_inner(
    conn: &Connection,
) -> Result<Vec<ExportSplitRow>, AppError> {
    let metas = tree::load_account_metas(conn)?;
    let mut path_cache: HashMap<String, String> = HashMap::new();
    for guid in metas.keys() {
        path_cache.insert(guid.clone(), tree::full_account_path(guid, &metas, ":"));
    }

    let sql = format!(
        "SELECT t.guid, substr(t.post_date, 1, 10), t.description, t.num, t.notes,
                s.guid, s.account_guid, s.memo, s.reconcile_state,
                {VALUE_UNITS} as amount,
                {QUANTITY_UNITS} as quantity,
                a.name as account_name,
                c.mnemonic as commodity,
                p.name as payee
         FROM splits s
         JOIN transactions t ON t.guid = s.tx_guid
         JOIN accounts a ON a.guid = s.account_guid
         LEFT JOIN commodities c ON c.guid = a.commodity_guid
         LEFT JOIN payees p ON p.guid = t.payee_guid
         ORDER BY t.post_date DESC, t.guid DESC,
                  ABS(s.value_units) DESC,
                  s.guid ASC",
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Units>(9)?,
                row.get::<_, Quantity>(10)?,
                row.get::<_, String>(11)?,
                row.get::<_, Option<String>>(12)?,
                row.get::<_, Option<String>>(13)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows
        .into_iter()
        .map(
            |(
                tx_guid,
                post_date,
                description,
                num,
                notes,
                split_guid,
                account_guid,
                memo,
                reconcile_state,
                amount,
                quantity,
                account_name,
                commodity,
                payee,
            )| {
                let full_account_name = path_cache
                    .get(&account_guid)
                    .cloned()
                    .unwrap_or_else(|| account_name.clone());
                ExportSplitRow {
                    tx_guid,
                    split_guid,
                    post_date,
                    description,
                    num,
                    notes,
                    commodity,
                    memo,
                    full_account_name,
                    account_name,
                    amount,
                    reconcile_state,
                    price: price_for(amount, quantity),
                    payee,
                }
            },
        )
        .collect())
}

fn fetch_export_accounts_inner(conn: &Connection) -> Result<Vec<ExportAccountRow>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT a.guid, a.parent_guid, a.name, a.account_type, a.code, a.description,
                    a.placeholder, c.mnemonic, c.namespace
             FROM accounts a
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             WHERE a.account_type != 'ROOT'",
    )?;
    struct Raw {
        guid: String,
        parent_guid: Option<String>,
        name: String,
        account_type: String,
        code: Option<String>,
        description: Option<String>,
        placeholder: bool,
        commodity: Option<String>,
        commodity_namespace: Option<String>,
    }
    let raws = stmt
        .query_map([], |row| {
            Ok(Raw {
                guid: row.get(0)?,
                parent_guid: row.get(1)?,
                name: row.get(2)?,
                account_type: row.get(3)?,
                code: row.get(4)?,
                description: row.get(5)?,
                placeholder: row.get::<_, i64>(6)? != 0,
                commodity: row.get(7)?,
                commodity_namespace: row.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    // Full paths need the complete map (including the excluded ROOT row).
    let metas = tree::load_account_metas(conn)?;
    // Null the parent link when it points at the internal ROOT or a missing
    // row so top-level accounts import as roots instead of dangling.
    let exportable_parent = |guid: &str, parent: &Option<String>| -> Option<String> {
        let p = parent.clone()?;
        match metas.get(&p) {
            Some(meta) if meta.account_type != "ROOT" && p != guid => Some(p),
            _ => None,
        }
    };

    let mut by_guid: HashMap<String, Raw> = HashMap::new();
    for r in raws {
        by_guid.insert(r.guid.clone(), r);
    }
    // Parent→children adjacency over the exported rows only; orphans whose
    // parent isn't exported (ROOT/missing) become roots.
    let index = tree::build_index(by_guid.values().map(|r| {
        let parent = match &r.parent_guid {
            Some(p) if by_guid.contains_key(p) => Some(p.clone()),
            _ => None,
        };
        (r.guid.clone(), parent, r.name.clone())
    }));

    fn visit(
        guid: &str,
        by_guid: &HashMap<String, Raw>,
        index: &tree::TreeIndex,
        metas: &HashMap<String, tree::AccountMeta>,
        exportable_parent: &impl Fn(&str, &Option<String>) -> Option<String>,
        out: &mut Vec<ExportAccountRow>,
        visited: &mut HashSet<String>,
    ) {
        if !visited.insert(guid.to_string()) {
            return;
        }
        if let Some(r) = by_guid.get(guid) {
            out.push(ExportAccountRow {
                parent_guid: exportable_parent(guid, &r.parent_guid),
                full_name: tree::full_account_path(guid, metas, ":"),
                guid: r.guid.clone(),
                account_type: r.account_type.clone(),
                name: r.name.clone(),
                code: r.code.clone(),
                description: r.description.clone(),
                commodity: r.commodity.clone(),
                commodity_namespace: r.commodity_namespace.clone(),
                placeholder: r.placeholder,
            });
        }
        if let Some(kids) = index.children.get(guid) {
            for kid in kids {
                visit(kid, by_guid, index, metas, exportable_parent, out, visited);
            }
        }
    }

    let mut out = Vec::with_capacity(by_guid.len());
    let mut visited = HashSet::new();
    for root in &index.roots {
        visit(
            root,
            &by_guid,
            &index,
            &metas,
            &exportable_parent,
            &mut out,
            &mut visited,
        );
    }
    // Cycle orphans never reachable from a root: emit them by name so no
    // account silently disappears from the export.
    let mut leftover: Vec<&String> = by_guid.keys().filter(|g| !visited.contains(*g)).collect();
    leftover.sort();
    for guid in leftover {
        visit(
            guid,
            &by_guid,
            &index,
            &metas,
            &exportable_parent,
            &mut out,
            &mut visited,
        );
    }
    Ok(out)
}

// ── CSV assembly + wire inputs ───────────────────────────────────────────────

/// Column order of the transactions export (multi-split shape, with the payee
/// appended so the earlier columns keep their positions).
const TRANSACTIONS_EXPORT_HEADERS: [&str; 14] = [
    "Date",
    "Transaction ID",
    "Number",
    "Description",
    "Notes",
    "Commodity/Currency",
    "Memo",
    "Full Account Name",
    "Account Name",
    "Amount",
    "Reconciled",
    "Price",
    "Split ID",
    "Payee",
];

/// Column order of the account-tree export, parents before children.
const ACCOUNTS_EXPORT_HEADERS: [&str; 10] = [
    "Type",
    "Full Name",
    "Name",
    "Code",
    "Description",
    "Commodity",
    "Commodity Namespace",
    "Placeholder",
    "GUID",
    "Parent GUID",
];

/// Field order of a locale date (`date_parts`), for the generated bindings;
/// the field stays a `String` checked when formatting.
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum DateParts {
    Dmy,
    Mdy,
    Ymd,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransactionsExportInput {
    pub path: String,
    #[specta(type = CsvDelimiter)]
    pub delimiter: String,
    /// `"iso"` keeps `YYYY-MM-DD`; `"locale"` renders via `date_parts` /
    /// `date_separator` (derived from `Intl.DateTimeFormat` in the webview so
    /// the file matches the locale the user sees).
    #[specta(type = ExportDateFormat)]
    pub date_format: String,
    #[specta(type = Option<DateParts>)]
    #[serde(default)]
    pub date_parts: Option<String>,
    #[serde(default)]
    pub date_separator: Option<String>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountsExportInput {
    pub path: String,
    #[specta(type = CsvDelimiter)]
    pub delimiter: String,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RealizedGainsExportInput {
    pub path: String,
    pub year: i32,
    #[specta(type = CsvDelimiter)]
    pub delimiter: String,
    /// Same date options as [`TransactionsExportInput`].
    #[specta(type = ExportDateFormat)]
    pub date_format: String,
    #[specta(type = Option<DateParts>)]
    #[serde(default)]
    pub date_parts: Option<String>,
    #[serde(default)]
    pub date_separator: Option<String>,
}

const REALIZED_GAINS_EXPORT_HEADERS: [&str; 9] = [
    "Date Sold",
    "Symbol",
    "Name",
    "Date Acquired",
    "Shares",
    "Proceeds",
    "Cost Basis",
    "Gain",
    "Currency",
];

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TaxSummaryExportInput {
    pub path: String,
    pub year: i32,
    #[specta(type = CsvDelimiter)]
    pub delimiter: String,
}

const TAX_SUMMARY_EXPORT_HEADERS: [&str; 5] = ["Section", "Account", "Code", "Amount", "Currency"];

fn validate_delimiter(raw: &str) -> Result<u8, AppError> {
    match raw {
        "," => Ok(b','),
        ";" => Ok(b';'),
        other => Err(AppError::Validation(format!(
            "That delimiter doesn't look right: {other:?}. Use , or ;"
        ))),
    }
}

fn validate_export_path(path: &str) -> Result<PathBuf, AppError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Pick where to save that export".to_string(),
        ));
    }
    Ok(PathBuf::from(trimmed))
}

fn check_not_active_book(active: Option<&Path>, target: &Path) -> Result<(), AppError> {
    if let Some(active) = active {
        if utils::same_path(active, target) {
            return Err(AppError::Validation(
                "Choose a file other than the open book".to_string(),
            ));
        }
    }
    Ok(())
}

/// Run the active-book path check (`utils::same_path`, which calls
/// `canonicalize`) inside `run_io` so a Tokio worker never blocks on disk I/O.
async fn ensure_not_active_book_async(
    state: &State<'_, AppState>,
    target: &Path,
) -> Result<(), AppError> {
    let active = crate::db::lock(&state.db_path).clone();
    let target = target.to_path_buf();
    run_io(move || check_not_active_book(active.as_deref(), &target)).await
}

/// `None` = ISO passthrough. Locale parts must be one of the three numeric
/// orders with a short separator.
fn validate_date_options(
    date_format: &str,
    parts: Option<&str>,
    separator: Option<&str>,
) -> Result<Option<(String, String)>, AppError> {
    match date_format {
        "iso" => Ok(None),
        "locale" => {
            let parts = parts.unwrap_or("dmy").to_string();
            if !matches!(parts.as_str(), "dmy" | "mdy" | "ymd") {
                return Err(AppError::Validation(format!(
                    "Unsupported date part order: {parts}"
                )));
            }
            let separator = separator.unwrap_or("/").to_string();
            if separator.is_empty() || separator.chars().count() > 2 {
                return Err(AppError::Validation(
                    "Unsupported date separator".to_string(),
                ));
            }
            Ok(Some((parts, separator)))
        }
        other => Err(AppError::Validation(format!(
            "That date format doesn't look right: {other}"
        ))),
    }
}

/// Render an already-validated `YYYY-MM-DD` date; malformed input passes
/// through untouched rather than dropping data.
fn format_export_date<'a>(iso: &'a str, locale: Option<&(String, String)>) -> Cow<'a, str> {
    let Some((parts, separator)) = locale else {
        return Cow::Borrowed(iso);
    };
    let mut it = iso.splitn(3, '-');
    let (Some(year), Some(month), Some(day)) = (it.next(), it.next(), it.next()) else {
        return Cow::Borrowed(iso);
    };
    Cow::Owned(match parts.as_str() {
        "mdy" => format!("{month}{separator}{day}{separator}{year}"),
        "ymd" => format!("{year}{separator}{month}{separator}{day}"),
        _ => format!("{day}{separator}{month}{separator}{year}"),
    })
}

fn csv_write_err(e: csv::Error) -> AppError {
    if e.is_io_error() {
        AppError::Io(format!("Failed to write file: {e}"))
    } else {
        AppError::Validation(format!("We couldn't put that CSV together: {e}"))
    }
}

/// Removes a temporary export file on drop unless disarmed after an atomic
/// rename into place.
struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn defuse(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            std::fs::remove_file(&path).ok();
        }
    }
}

/// Stream UTF-8 BOM + CSV headers + rows straight into `out` without building
/// intermediate cell matrices or whole-file byte buffers.
fn write_csv_to_writer<W, F>(
    mut out: W,
    delimiter: u8,
    headers: &[&str],
    write_rows: F,
) -> Result<W, AppError>
where
    W: Write,
    F: FnOnce(&mut csv::Writer<W>) -> Result<(), AppError>,
{
    out.write_all(b"\xEF\xBB\xBF")
        .map_err(|e| AppError::Io(format!("Failed to write file: {e}")))?;
    let mut writer = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .from_writer(out);
    writer.write_record(headers).map_err(csv_write_err)?;
    write_rows(&mut writer)?;
    writer
        .flush()
        .map_err(|e| AppError::Io(format!("Failed to write file: {e}")))?;
    writer
        .into_inner()
        .map_err(|e| AppError::Io(format!("Failed to write file: {}", e.error())))
}

/// Stream a CSV export into a hidden temporary file in the destination folder
/// via `BufWriter`, flush it, and atomically rename it onto `path`. On any
/// failure the temp file is removed and any existing file at `path` stays
/// untouched.
fn write_csv_atomic<F>(
    path: &Path,
    delimiter: u8,
    headers: &[&str],
    write_rows: F,
) -> Result<(), AppError>
where
    F: FnOnce(&mut csv::Writer<BufWriter<File>>) -> Result<(), AppError>,
{
    let file_name = path
        .file_name()
        .ok_or_else(|| AppError::Validation("Pick where to save that export".to_string()))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(file_name);
    tmp_name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let tmp_path = parent.join(tmp_name);

    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| AppError::Io(format!("Failed to write file: {e}")))?;
    let mut guard = TempFileGuard(Some(tmp_path.clone()));

    let buf = write_csv_to_writer(BufWriter::new(file), delimiter, headers, write_rows)?;
    let file = buf
        .into_inner()
        .map_err(|e| AppError::Io(format!("Failed to write file: {}", e.error())))?;
    drop(file);

    std::fs::rename(&tmp_path, path)
        .map_err(|e| AppError::Io(format!("Failed to write file: {e}")))?;
    guard.defuse();
    Ok(())
}

fn write_split_rows<W: Write>(
    writer: &mut csv::Writer<W>,
    rows: &[ExportSplitRow],
    locale: Option<&(String, String)>,
) -> Result<(), AppError> {
    for row in rows {
        let date = format_export_date(&row.post_date, locale);
        let amount = row.amount.to_string();
        let price = format!("{}", row.price);
        writer
            .write_record([
                date.as_ref(),
                row.tx_guid.as_str(),
                row.num.as_deref().unwrap_or(""),
                row.description.as_deref().unwrap_or(""),
                row.notes.as_deref().unwrap_or(""),
                row.commodity.as_deref().unwrap_or(""),
                row.memo.as_deref().unwrap_or(""),
                row.full_account_name.as_str(),
                row.account_name.as_str(),
                amount.as_str(),
                row.reconcile_state.as_deref().unwrap_or(""),
                price.as_str(),
                row.split_guid.as_str(),
                row.payee.as_deref().unwrap_or(""),
            ])
            .map_err(csv_write_err)?;
    }
    Ok(())
}

fn write_account_rows<W: Write>(
    writer: &mut csv::Writer<W>,
    rows: &[ExportAccountRow],
) -> Result<(), AppError> {
    for row in rows {
        writer
            .write_record([
                row.account_type.as_str(),
                row.full_name.as_str(),
                row.name.as_str(),
                row.code.as_deref().unwrap_or(""),
                row.description.as_deref().unwrap_or(""),
                row.commodity.as_deref().unwrap_or(""),
                row.commodity_namespace.as_deref().unwrap_or(""),
                if row.placeholder { "TRUE" } else { "FALSE" },
                row.guid.as_str(),
                row.parent_guid.as_deref().unwrap_or(""),
            ])
            .map_err(csv_write_err)?;
    }
    Ok(())
}

/// Money rounded to cents; shares keep full precision.
fn write_realized_gain_rows<W: Write>(
    writer: &mut csv::Writer<W>,
    rows: &[RealizedGainRow],
    currency: &str,
    locale: Option<&(String, String)>,
) -> Result<(), AppError> {
    for row in rows {
        let date = format_export_date(&row.date, locale);
        let acquired = row
            .acquired
            .as_deref()
            .map(|d| format_export_date(d, locale));
        let shares = format!("{}", row.shares);
        let proceeds = format!("{:.2}", row.proceeds);
        let basis = format!("{:.2}", row.basis);
        let gain = format!("{:.2}", row.gain);
        writer
            .write_record([
                date.as_ref(),
                row.mnemonic.as_str(),
                row.full_name.as_deref().unwrap_or(""),
                acquired.as_deref().unwrap_or(""),
                shares.as_str(),
                proceeds.as_str(),
                basis.as_str(),
                gain.as_str(),
                currency,
            ])
            .map_err(csv_write_err)?;
    }
    Ok(())
}

/// One row per account line plus a total per section, then the realized
/// gains, the deductible tag and the year's totals: the same numbers the Tax
/// summary page shows.
fn write_tax_summary_rows<W: Write>(
    writer: &mut csv::Writer<W>,
    s: &TaxSummary,
) -> Result<(), AppError> {
    let currency = s.report_currency.as_str();
    // Whole cents, rounded in integers: `Units` prints exactly two decimals
    // once it has no sub-cent digits.
    let mut write_row =
        |section: &str, account: &str, code: &str, amount: Units| -> Result<(), AppError> {
            let formatted = Units::from_cents(amount.round_to_cents()).to_string();
            writer
                .write_record([section, account, code, formatted.as_str(), currency])
                .map_err(csv_write_err)
        };
    let mut write_section = |label: &str, section: &TaxSection| -> Result<(), AppError> {
        for l in &section.lines {
            write_row(
                label,
                &l.account_name,
                l.account_code.as_deref().unwrap_or(""),
                l.amount,
            )?;
        }
        write_row(label, "Total", "", section.total)
    };
    write_section("Employment income", &s.employment_income)?;
    write_section("Employment withholding", &s.employment_withholding)?;
    write_section("Social contributions", &s.social_contributions)?;
    write_section("Savings income", &s.savings_income)?;
    write_section("Savings withholding", &s.savings_withholding)?;
    let settlement_label = format!("Return settled in {}", s.settlement_year);
    write_section(&settlement_label, &s.settlement)?;
    write_section("Exempt income", &s.exempt)?;
    write_row("Realized gains", "Gains", "", s.realized.gains)?;
    write_row("Realized gains", "Losses", "", s.realized.losses)?;
    write_row("Realized gains", "Net", "", s.realized.net)?;
    if let Some(d) = &s.deductible {
        write_row("Deductible expenses", &d.tag_name, "", d.total)?;
    }
    write_row("Summary", "Gross income", "", s.gross_income)?;
    write_row("Summary", "Income tax", "", s.income_tax)?;
    Ok(())
}

/// Shared streaming CSV export pipeline for all four export commands:
/// validates delimiter and trimmed path, checks `ensure_not_active_book` off
/// the async thread, reads rows under `db.conn`, then streams directly into a
/// temp file and renames atomically inside `run_io`.
async fn run_csv_export<T, Fetch, WriteRows>(
    state: &State<'_, AppState>,
    raw_path: &str,
    raw_delimiter: &str,
    headers: &'static [&'static str],
    fetch: Fetch,
    write_rows: WriteRows,
) -> Result<(), AppError>
where
    T: Send + 'static,
    Fetch: FnOnce(&Connection) -> Result<T, AppError> + Send + 'static,
    WriteRows:
        FnOnce(&mut csv::Writer<BufWriter<File>>, T) -> Result<(), AppError> + Send + 'static,
{
    let delimiter = validate_delimiter(raw_delimiter)?;
    let path = validate_export_path(raw_path)?;
    ensure_not_active_book_async(state, &path).await?;
    let data = run_read_blocking(state.db.clone(), fetch).await?;
    let active = crate::db::lock(&state.db_path).clone();
    run_io(move || {
        check_not_active_book(active.as_deref(), &path)?;
        write_csv_atomic(&path, delimiter, headers, |writer| write_rows(writer, data))
    })
    .await
}

// ── Commands ─────────────────────────────────────────────────────────────────

/// Full-book transactions CSV written straight to the user's chosen path: rows
/// are read under the DB lock, the file write happens on `run_io` without it.
#[tauri::command]
#[specta::specta]
pub async fn export_transactions_csv(
    state: State<'_, AppState>,
    input: TransactionsExportInput,
) -> Result<(), AppError> {
    // CSV formatting and atomic file write stream inside `run_io`.
    let locale = validate_date_options(
        &input.date_format,
        input.date_parts.as_deref(),
        input.date_separator.as_deref(),
    )?;
    run_csv_export(
        &state,
        &input.path,
        &input.delimiter,
        &TRANSACTIONS_EXPORT_HEADERS,
        fetch_export_transactions_inner,
        move |writer, rows| write_split_rows(writer, &rows, locale.as_ref()),
    )
    .await
}

/// Full account-tree CSV written straight to the user's chosen path.
#[tauri::command]
#[specta::specta]
pub async fn export_accounts_csv(
    state: State<'_, AppState>,
    input: AccountsExportInput,
) -> Result<(), AppError> {
    run_csv_export(
        &state,
        &input.path,
        &input.delimiter,
        &ACCOUNTS_EXPORT_HEADERS,
        fetch_export_accounts_inner,
        |writer, rows| write_account_rows(writer, &rows),
    )
    .await
}

/// One year's realized gains (one row per lot a sale consumed), written
/// straight to the user's chosen path.
#[tauri::command]
#[specta::specta]
pub async fn export_realized_gains_csv(
    state: State<'_, AppState>,
    input: RealizedGainsExportInput,
) -> Result<(), AppError> {
    let locale = validate_date_options(
        &input.date_format,
        input.date_parts.as_deref(),
        input.date_separator.as_deref(),
    )?;
    let year = input.year;
    run_csv_export(
        &state,
        &input.path,
        &input.delimiter,
        &REALIZED_GAINS_EXPORT_HEADERS,
        move |conn| {
            Ok((
                realized_gains_inner(conn, year)?,
                fx::report_currency_or_empty(conn)?,
            ))
        },
        move |writer, (report, currency)| {
            write_realized_gain_rows(writer, &report.rows, &currency, locale.as_ref())
        },
    )
    .await
}

/// Writes the tax summary for one year as CSV.
#[tauri::command]
#[specta::specta]
pub async fn export_tax_summary_csv(
    state: State<'_, AppState>,
    input: TaxSummaryExportInput,
) -> Result<(), AppError> {
    let year = input.year;
    run_csv_export(
        &state,
        &input.path,
        &input.delimiter,
        &TAX_SUMMARY_EXPORT_HEADERS,
        move |conn| fetch_tax_summary_inner(conn, year),
        |writer, summary| write_tax_summary_rows(writer, &summary),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    /// The binding enums list exactly the values the validators accept.
    #[test]
    fn option_enums_match_validation() {
        let wire = |v: serde_json::Value| v.as_str().unwrap().to_string();
        for d in [CsvDelimiter::Comma, CsvDelimiter::Semicolon] {
            assert!(validate_delimiter(&wire(serde_json::to_value(d).unwrap())).is_ok());
        }
        for p in [DateParts::Dmy, DateParts::Mdy, DateParts::Ymd] {
            let p = wire(serde_json::to_value(p).unwrap());
            assert!(
                validate_date_options("locale", Some(&p), None).is_ok(),
                "{p}"
            );
        }
        for f in [ExportDateFormat::Iso, ExportDateFormat::Locale] {
            let f = wire(serde_json::to_value(f).unwrap());
            assert!(validate_date_options(&f, None, None).is_ok(), "{f}");
        }
    }

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
             ('c-eur', 'EUR', 'CURRENCY'), ('c-aapl', 'AAPL', 'NASDAQ')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid, code, description) VALUES
             ('root', 'Root Account', 'ROOT', NULL, 0, 'c-eur', NULL, NULL),
             ('assets', 'Assets', 'ASSET', 'root', 1, 'c-eur', NULL, NULL),
             ('checking', 'Checking', 'BANK', 'assets', 0, 'c-eur', '1001', 'Everyday'),
             ('broker', 'Broker', 'STOCK', 'assets', 0, 'c-aapl', NULL, NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description, num, notes) VALUES
             ('t1', '2024-03-01 10:00:00', 'Groceries', '12', 'weekly'),
             ('t-future', '2099-01-01 00:00:00', 'Future', NULL, NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state, memo) VALUES
             ('s1', 't1', 'checking', -500000, -5000000000, 'c', 'card'),
             ('s2', 't1', 'broker', 10000000, 1000000000, 'n', NULL),
             ('s-future', 't-future', 'checking', 10000, 100000000, 'n', NULL)",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn split_rows_include_future_dates_and_full_paths() {
        let conn = setup();
        let rows = fetch_export_transactions_inner(&conn).unwrap();
        // Complete dump: the future-dated transaction is included.
        assert_eq!(rows.len(), 3);
        let future = rows.iter().find(|r| r.tx_guid == "t-future").unwrap();
        assert_eq!(future.post_date, "2099-01-01");

        let t1: Vec<&ExportSplitRow> = rows.iter().filter(|r| r.tx_guid == "t1").collect();
        assert_eq!(t1.len(), 2);
        // Largest-magnitude split first.
        assert_eq!(t1[0].account_name, "Broker");
        assert_eq!(t1[0].full_account_name, "Assets:Broker");
        assert_eq!(t1[0].post_date, "2024-03-01");
        assert_eq!(t1[0].amount, Units::new(10_000_000));
        assert_eq!(t1[0].price, 100.0);
        assert_eq!(t1[0].commodity.as_deref(), Some("AAPL"));
        assert_eq!(t1[1].full_account_name, "Assets:Checking");
        assert_eq!(t1[1].amount, Units::new(-500_000));
        assert_eq!(t1[1].price, 1.0);
        assert_eq!(t1[1].memo.as_deref(), Some("card"));
        assert_eq!(t1[1].reconcile_state.as_deref(), Some("c"));
        // Transaction-level fields repeat on every split row.
        assert!(t1
            .iter()
            .all(|r| r.description.as_deref() == Some("Groceries")));
        assert!(t1.iter().all(|r| r.num.as_deref() == Some("12")));
    }

    #[test]
    fn export_csv_bytes_have_bom_headers_and_escaping() {
        let bytes = write_csv_to_writer(Vec::new(), b',', &["H1", "H2", "H3"], |writer| {
            writer
                .write_record(["a,b", "line\nbreak", "plain"])
                .map_err(csv_write_err)
        })
        .unwrap();
        assert!(bytes.starts_with(b"\xEF\xBB\xBF"));
        let text = String::from_utf8(bytes[3..].to_vec())
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(text, "H1,H2,H3\n\"a,b\",\"line\nbreak\",plain\n");
    }

    #[test]
    fn realized_gain_rows_round_money_and_format_dates() {
        let row = RealizedGainRow {
            date: "2024-03-10".to_string(),
            commodity_guid: "c".to_string(),
            mnemonic: "AAPL".to_string(),
            full_name: Some("Apple Inc".to_string()),
            acquired: None,
            shares: 2.5,
            proceeds: 100.004,
            basis: 80.0,
            gain: 20.004,
        };
        let locale = ("dmy".to_string(), "/".to_string());
        let bytes = write_csv_to_writer(Vec::new(), b',', &REALIZED_GAINS_EXPORT_HEADERS, |w| {
            write_realized_gain_rows(w, &[row], "EUR", Some(&locale))
        })
        .unwrap();
        let mut rdr = csv::Reader::from_reader(&bytes[3..]);
        let record = rdr.records().next().unwrap().unwrap();
        let cells: Vec<&str> = record.iter().collect();
        assert_eq!(
            cells,
            [
                "10/03/2024",
                "AAPL",
                "Apple Inc",
                "",
                "2.5",
                "100.00",
                "80.00",
                "20.00",
                "EUR"
            ]
        );
    }

    #[test]
    fn export_csv_supports_semicolon() {
        let bytes = write_csv_to_writer(Vec::new(), b';', &["A", "B"], |writer| {
            writer.write_record(["1", "2"]).map_err(csv_write_err)
        })
        .unwrap();
        let text = String::from_utf8(bytes[3..].to_vec())
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(text, "A;B\n1;2\n");
    }

    #[test]
    fn split_export_formats_exact_units_without_f64_precision_loss() {
        let conn = setup();
        // 90_071_992_547_409_931 units = 9007199254740.9931 — exceeds 53-bit f64
        // precision (2^53 = 9_007_199_254_740_992), plus a 4-decimal sub-cent
        // split (0.0001).
        let huge_units: i64 = 90_071_992_547_409_931;
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES
             ('t-exact', '2025-06-15 09:00:00', 'Exact precision')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state) VALUES
             ('s-huge', 't-exact', 'checking', ?1, 100000000, 'n'),
             ('s-tiny', 't-exact', 'checking', 1, 10000, 'n')",
            [huge_units],
        )
        .unwrap();

        let rows = fetch_export_transactions_inner(&conn).unwrap();
        let exact_rows: Vec<ExportSplitRow> = rows
            .into_iter()
            .filter(|r| r.tx_guid == "t-exact")
            .collect();
        let bytes = write_csv_to_writer(Vec::new(), b',', &TRANSACTIONS_EXPORT_HEADERS, |writer| {
            write_split_rows(writer, &exact_rows, None)
        })
        .unwrap();
        assert!(bytes.starts_with(b"\xEF\xBB\xBF"));
        let mut rdr = csv::Reader::from_reader(&bytes[3..]);
        let amounts: Vec<String> = rdr
            .records()
            .map(|r| r.unwrap().get(9).unwrap().to_string())
            .collect();
        assert_eq!(amounts, ["9007199254740.9931", "0.0001"]);
    }

    #[test]
    fn trimmed_path_checked_and_written_atomically() {
        let dir =
            std::env::temp_dir().join(format!("spendo-export-atomic-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let active_book = dir.join("live.spendo");
        std::fs::write(&active_book, b"book").unwrap();

        // Untrimmed input matching the active book is trimmed once and refused.
        let padded_book = format!("  {}  ", active_book.display());
        let trimmed_book = validate_export_path(&padded_book).unwrap();
        assert_eq!(trimmed_book, active_book);
        assert_eq!(
            check_not_active_book(Some(&active_book), &trimmed_book)
                .unwrap_err()
                .kind(),
            "validation"
        );
        assert_eq!(
            validate_export_path("   ").unwrap_err().kind(),
            "validation"
        );

        // Atomic streaming write produces BOM + CSV and leaves no temp files.
        let out_file = dir.join("out.csv");
        let trimmed_out = validate_export_path(&format!("  {} \n", out_file.display())).unwrap();
        assert_eq!(trimmed_out, out_file);
        check_not_active_book(Some(&active_book), &trimmed_out).unwrap();
        write_csv_atomic(&trimmed_out, b',', &["A", "B"], |w| {
            w.write_record(["x", "y"]).map_err(csv_write_err)
        })
        .unwrap();
        let raw = std::fs::read(&out_file).unwrap();
        assert!(raw.starts_with(b"\xEF\xBB\xBF"));
        assert_eq!(
            String::from_utf8(raw[3..].to_vec())
                .unwrap()
                .replace("\r\n", "\n"),
            "A,B\nx,y\n"
        );

        // If rename fails (target is an existing directory), temp file is cleaned up.
        let target_dir = dir.join("dir.csv");
        std::fs::create_dir_all(&target_dir).unwrap();
        assert_eq!(
            write_csv_atomic(&target_dir, b',', &["A"], |_| Ok(()))
                .unwrap_err()
                .kind(),
            "io"
        );
        let temps: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(temps.is_empty(), "{temps:?}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_date_options_validate_and_format() {
        assert!(validate_date_options("iso", None, None).unwrap().is_none());
        let locale = validate_date_options("locale", Some("dmy"), Some("/")).unwrap();
        assert_eq!(
            format_export_date("2024-03-01", locale.as_ref()),
            "01/03/2024"
        );
        let locale = validate_date_options("locale", Some("mdy"), Some(".")).unwrap();
        assert_eq!(
            format_export_date("2024-03-01", locale.as_ref()),
            "03.01.2024"
        );
        let locale = validate_date_options("locale", Some("ymd"), Some("-")).unwrap();
        assert_eq!(
            format_export_date("2024-03-01", locale.as_ref()),
            "2024-03-01"
        );
        // Malformed input passes through rather than dropping the date.
        assert_eq!(format_export_date("not-a-date", None), "not-a-date");
        assert!(validate_date_options("us", None, None).is_err());
        assert!(validate_date_options("locale", Some("ydm"), None).is_err());
        assert!(validate_date_options("locale", None, Some("")).is_err());
        assert!(validate_delimiter("|").is_err());
    }

    #[test]
    fn account_rows_emit_parents_before_children_with_full_names() {
        let conn = setup();
        let rows = fetch_export_accounts_inner(&conn).unwrap();
        assert_eq!(rows.len(), 3);
        // Pre-order DFS: parent first, children name-sorted.
        assert_eq!(
            rows.iter().map(|r| r.guid.as_str()).collect::<Vec<_>>(),
            vec!["assets", "broker", "checking"]
        );
        let assets = &rows[0];
        assert_eq!(assets.full_name, "Assets");
        assert_eq!(assets.parent_guid, None);
        assert!(assets.placeholder);
        let broker = &rows[1];
        assert_eq!(broker.full_name, "Assets:Broker");
        assert_eq!(broker.parent_guid.as_deref(), Some("assets"));
        assert_eq!(broker.commodity.as_deref(), Some("AAPL"));
        assert_eq!(broker.commodity_namespace.as_deref(), Some("NASDAQ"));
        let checking = &rows[2];
        assert_eq!(checking.full_name, "Assets:Checking");
        assert_eq!(checking.code.as_deref(), Some("1001"));
        assert_eq!(checking.description.as_deref(), Some("Everyday"));
    }
}
