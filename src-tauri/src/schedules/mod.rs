use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tauri::State;

use crate::db::{run_blocking, run_read_blocking, with_tx_err, AppError, AppState};
use crate::sql;
use crate::transactions::{self, SplitInput, TxInput};
use crate::units::{json_decimal, Quantity, Units};
use crate::utils;
use crate::utils::opt_text;

mod recurrence;

pub(crate) use recurrence::next_occurrence;
use recurrence::{
    advance_occurrences, apply_caps, has_room_again, occurrence_amounts, parse_stored_date,
    preview_amount, spread_count,
};

/// Frequencies supported by recurring schedules (v1: simple presets only —
/// no RRULE/cron, no weekday rules).
pub const FREQUENCIES: [&str; 6] = [
    "daily",
    "weekly",
    "biweekly",
    "monthly",
    "quarterly",
    "yearly",
];

/// [`FREQUENCIES`] for the generated bindings; `frequency` stays a `String`.
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(test), expect(dead_code, reason = "binding-only enum for specta"))]
pub enum ScheduleFrequency {
    Daily,
    Weekly,
    Biweekly,
    Monthly,
    Quarterly,
    Yearly,
}

// ── Wire structs ─────────────────────────────────────────────────────────────

/// Create/update payload: recurrence rule + a transaction template. One flat
/// `Input` struct per backend conventions (template fields mirror `TxInput`,
/// minus `postDate` — the due date supplies it at posting time).
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleInput {
    pub name: String,
    #[specta(type = ScheduleFrequency)]
    pub frequency: String,
    #[serde(default)]
    pub interval_mult: Option<i64>,
    pub start_date: String,
    #[serde(default)]
    pub end_date: Option<String>,
    #[serde(default)]
    pub max_occurrences: Option<i64>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub num: Option<String>,
    /// `None` keeps an edited schedule's template notes (the form no longer
    /// shows them); a blank string clears them.
    #[serde(default)]
    pub notes: Option<String>,
    /// Payee name for every posted occurrence; created when missing.
    #[serde(default)]
    pub payee: Option<String>,
    pub splits: Vec<SplitInput>,
    /// Post due occurrences automatically when the book opens.
    #[serde(default)]
    pub auto_post: bool,
    /// Treat the split amounts as a total spread across `max_occurrences`.
    #[serde(default)]
    pub spread_total: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleSplit {
    pub account_guid: String,
    pub account_name: Option<String>,
    pub amount: Units,
    pub quantity: Option<Quantity>,
    pub memo: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub guid: String,
    pub name: String,
    #[specta(type = ScheduleFrequency)]
    pub frequency: String,
    pub interval_mult: i64,
    pub start_date: String,
    pub end_date: Option<String>,
    pub max_occurrences: Option<i64>,
    pub occurrences_posted: i64,
    /// Occurrences skipped (kept in a side table; part of the cap count).
    pub skipped_count: i64,
    pub next_due_date: Option<String>,
    pub active: bool,
    pub description: Option<String>,
    pub num: Option<String>,
    pub notes: Option<String>,
    pub payee: Option<String>,
    /// Template splits as entered (the totals, for a spread schedule).
    pub splits: Vec<ScheduleSplit>,
    /// Sum of the positive split amounts the next occurrence posts: the
    /// transfer size behind a balanced template, or one slice of a spread
    /// total. Rendered in list rows (a raw sum is always 0).
    pub preview_amount: Units,
    pub auto_post: bool,
    pub spread_total: bool,
    pub created_at: String,
}

/// Outcome of `post_due_schedules`: occurrences posted, plus the schedules
/// that stopped on a validation error (e.g. an account became a placeholder)
/// so the user can fix them.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AutoPostResult {
    pub posted: i64,
    pub failed: Vec<AutoPostFailure>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AutoPostFailure {
    pub guid: String,
    pub name: String,
    pub message: String,
}

// ── Stored template ──────────────────────────────────────────────────────────

/// `template_json` shape: a `TxInput` without `postDate` (camelCase). Amounts
/// stay decimal JSON numbers, as before they crossed IPC as [`Units`], so
/// older versions keep reading the templates; they convert exactly both ways.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredSplit {
    pub(crate) account_guid: String,
    #[serde(with = "json_decimal::units")]
    pub(crate) amount: Units,
    #[serde(default, with = "json_decimal::quantity_opt")]
    pub(crate) quantity: Option<Quantity>,
    pub(crate) memo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredTemplate {
    pub(crate) description: Option<String>,
    pub(crate) num: Option<String>,
    pub(crate) notes: Option<String>,
    /// Absent in templates saved before payees existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) payee: Option<String>,
    pub(crate) splits: Vec<StoredSplit>,
}

struct ScheduleRow {
    guid: String,
    name: String,
    frequency: String,
    interval_mult: i64,
    start_date: String,
    end_date: Option<String>,
    max_occurrences: Option<i64>,
    occurrences_posted: i64,
    skipped_count: i64,
    next_due_date: Option<String>,
    active: bool,
    template_json: String,
    created_at: String,
    auto_post: bool,
    spread_total: bool,
}

const SELECT_COLS: &str = "guid, name, frequency, interval_mult, start_date, end_date, \
    max_occurrences, occurrences_posted, skipped_count, \
    next_due_date, active, template_json, created_at, auto_post, spread_total";

fn read_row(row: &rusqlite::Row) -> rusqlite::Result<ScheduleRow> {
    Ok(ScheduleRow {
        guid: row.get(0)?,
        name: row.get(1)?,
        frequency: row.get(2)?,
        interval_mult: row.get(3)?,
        start_date: row.get(4)?,
        end_date: row.get(5)?,
        max_occurrences: row.get(6)?,
        occurrences_posted: row.get(7)?,
        skipped_count: row.get(8)?,
        next_due_date: row.get(9)?,
        active: row.get::<_, i64>(10)? != 0,
        template_json: row.get(11)?,
        created_at: row.get(12)?,
        auto_post: row.get::<_, i64>(13)? != 0,
        spread_total: row.get::<_, i64>(14)? != 0,
    })
}

// ── Validation ───────────────────────────────────────────────────────────────

fn validate_frequency(raw: &str) -> Result<String, AppError> {
    let v = raw.trim().to_lowercase();
    if FREQUENCIES.contains(&v.as_str()) {
        Ok(v)
    } else {
        Err(AppError::Validation(format!(
            "Invalid frequency: {raw}. Expected one of daily, weekly, biweekly, monthly, quarterly or yearly"
        )))
    }
}

fn parse_iso_date(raw: &str, field: &str) -> Result<String, AppError> {
    utils::validate_iso_date(raw).map_err(|_| {
        AppError::Validation(format!(
            "That {field} doesn't look right (use YYYY-MM-DD): {raw}"
        ))
    })
}

struct ValidatedSchedule {
    name: String,
    frequency: String,
    interval_mult: i64,
    start_date: String,
    end_date: Option<String>,
    max_occurrences: Option<i64>,
    template: StoredTemplate,
    auto_post: bool,
    spread_total: bool,
}

fn validate_schedule_input(
    conn: &Connection,
    input: &ScheduleInput,
) -> Result<ValidatedSchedule, AppError> {
    let lookup = |guid: &str| crate::transactions::account_info_lookup(conn, guid);
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::Validation(
            "Give this schedule a name".to_string(),
        ));
    }
    if name.len() > 200 {
        return Err(AppError::Validation(
            "Keep the schedule name under 200 characters".to_string(),
        ));
    }
    let frequency = validate_frequency(&input.frequency)?;
    let interval_mult = input.interval_mult.unwrap_or(1);
    if !(1..=100).contains(&interval_mult) {
        return Err(AppError::Validation(
            "Repeat every 1 to 100 times. Pick something in there".to_string(),
        ));
    }
    let start_date = parse_iso_date(&input.start_date, "start date")?;
    let end_date = match &input.end_date {
        Some(e) if !e.trim().is_empty() => Some(parse_iso_date(e, "end date")?),
        _ => None,
    };
    if let Some(ref e) = end_date {
        if e < &start_date {
            return Err(AppError::Validation(
                "The end date is before the start date".to_string(),
            ));
        }
    }
    if let Some(m) = input.max_occurrences {
        if !(1..=1200).contains(&m) {
            return Err(AppError::Validation(
                "Stop after 1 to 1200 times. Pick something in there".to_string(),
            ));
        }
    }
    // Template reuses the manual body validation (accounts, balance, limits)
    // without the post-date gate: a template is future intent, not a posting.
    // The full date-aware check runs again at posting time.
    let probe = TxInput {
        post_date: start_date.clone(),
        description: input.description.clone(),
        num: input.num.clone(),
        notes: input.notes.clone(),
        splits: input.splits.clone(),
        unreconcile: false,
        tags: None,
        payee: None,
    };
    crate::transactions::validate_tx_body_with(&probe, &lookup)?;
    let payee = input
        .payee
        .as_deref()
        .map(crate::payees::normalize_payee_name)
        .transpose()?
        .flatten();
    if input.spread_total {
        validate_spread(input)?;
    }
    Ok(ValidatedSchedule {
        name,
        frequency,
        interval_mult,
        start_date,
        end_date,
        max_occurrences: input.max_occurrences,
        template: StoredTemplate {
            description: opt_text(&input.description),
            num: opt_text(&input.num),
            notes: opt_text(&input.notes),
            payee,
            splits: input
                .splits
                .iter()
                .map(|s| StoredSplit {
                    account_guid: s.account_guid.trim().to_string(),
                    amount: s.amount,
                    quantity: s.quantity,
                    memo: opt_text(&s.memo),
                })
                .collect(),
        },
        auto_post: input.auto_post,
        spread_total: input.spread_total,
    })
}

/// A spread total needs a fixed occurrence count to divide by, plain currency
/// splits (share quantities can't be sliced meaningfully) and totals that
/// balance exactly in whole cents, so every slice balances too.
fn validate_spread(input: &ScheduleInput) -> Result<(), AppError> {
    if input.max_occurrences.is_none() {
        return Err(AppError::Validation(
            "Set how many times it repeats to spread the total".to_string(),
        ));
    }
    if input.splits.iter().any(|s| s.quantity.is_some()) {
        return Err(AppError::Validation(
            "A spread total can't carry share quantities. Remove them or stop spreading"
                .to_string(),
        ));
    }
    let totals = input
        .splits
        .iter()
        .map(|s| transactions::split_units(s.amount))
        .collect::<Result<Vec<_>, _>>()?;
    if totals.iter().any(|t| t.to_cents().is_none()) {
        return Err(AppError::Validation(
            "Spread totals can't go below a cent".to_string(),
        ));
    }
    let off: Units = totals.iter().sum();
    if !off.is_zero() {
        return Err(AppError::Validation(format!(
            "Spread totals are out of balance by {off}"
        )));
    }
    Ok(())
}

/// Store the posting options on the schedule row.
fn save_options(
    conn: &Connection,
    guid: &str,
    auto_post: bool,
    spread_total: bool,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE recurring_schedules SET auto_post = ?1, spread_total = ?2 WHERE guid = ?3",
        params![auto_post as i64, spread_total as i64, guid],
    )?;
    Ok(())
}

// ── Row → wire ───────────────────────────────────────────────────────────────

fn account_names(conn: &Connection, guids: &[String]) -> Result<HashMap<String, String>, AppError> {
    let mut uniq: Vec<String> = guids
        .iter()
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    uniq.sort();
    let mut map = HashMap::new();
    for chunk in uniq.chunks(sql::MAX_IN_PARAMS) {
        let sql = format!(
            "SELECT guid, name FROM accounts WHERE guid IN ({})",
            sql::in_clause(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let refs = sql::string_param_refs(chunk);
        let rows = stmt.query_map(refs.as_slice(), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (g, n) = r?;
            map.insert(g, n);
        }
    }
    Ok(map)
}

pub(crate) fn parse_template(template_json: &str) -> Result<StoredTemplate, AppError> {
    serde_json::from_str(template_json)
        .map_err(|e| AppError::Validation(format!("Corrupt schedule data: {e}")))
}

fn to_schedule_with_names(
    row: ScheduleRow,
    template: StoredTemplate,
    names: &HashMap<String, String>,
) -> Result<Schedule, AppError> {
    let next_amounts = occurrence_amounts(
        &template,
        spread_count(row.spread_total, row.max_occurrences),
        row.occurrences_posted + row.skipped_count,
    )?;
    Ok(Schedule {
        guid: row.guid,
        name: row.name,
        frequency: row.frequency,
        interval_mult: row.interval_mult,
        start_date: row.start_date,
        end_date: row.end_date,
        max_occurrences: row.max_occurrences,
        occurrences_posted: row.occurrences_posted,
        skipped_count: row.skipped_count,
        next_due_date: row.next_due_date,
        active: row.active,
        description: template.description,
        num: template.num,
        notes: template.notes,
        payee: template.payee,
        splits: template
            .splits
            .iter()
            .map(|s| ScheduleSplit {
                account_guid: s.account_guid.clone(),
                account_name: names.get(&s.account_guid).cloned(),
                amount: s.amount,
                quantity: s.quantity,
                memo: s.memo.clone(),
            })
            .collect(),
        preview_amount: preview_amount(&next_amounts),
        auto_post: row.auto_post,
        spread_total: row.spread_total,
        created_at: row.created_at,
    })
}

fn to_schedule(conn: &Connection, row: ScheduleRow) -> Result<Schedule, AppError> {
    let template = parse_template(&row.template_json)?;
    let guids: Vec<String> = template
        .splits
        .iter()
        .map(|s| s.account_guid.clone())
        .collect();
    let names = account_names(conn, &guids)?;
    to_schedule_with_names(row, template, &names)
}

fn fetch_row(conn: &Connection, guid: &str) -> Result<ScheduleRow, AppError> {
    let sql = format!("SELECT {SELECT_COLS} FROM recurring_schedules WHERE guid = ?1");
    conn.query_row(&sql, params![guid], read_row)
        .optional()?
        .ok_or_else(|| {
            AppError::NotFound("Schedule not found. It may have been deleted".to_string())
        })
}

pub(crate) fn fetch_schedule_inner(conn: &Connection, guid: &str) -> Result<Schedule, AppError> {
    to_schedule(conn, fetch_row(conn, guid)?)
}

// ── CRUD inners ──────────────────────────────────────────────────────────────

fn create_schedule_inner(conn: &Connection, input: ScheduleInput) -> Result<Schedule, AppError> {
    let v = validate_schedule_input(conn, &input)?;
    let guid = uuid::Uuid::new_v4().to_string();
    let created_at = utils::iso_now();
    let template_json = serde_json::to_string(&v.template)
        .map_err(|e| AppError::Validation(format!("We couldn't save that schedule: {e}")))?;
    // The pointer starts verbatim at the start date (no catch-up roll-forward):
    // a backdated start simply surfaces as overdue for the user to post/skip
    // (or, with auto-post on, catches up the next time the book opens).
    with_tx_err(conn, || -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO recurring_schedules
          (guid, name, frequency, interval_mult, start_date, end_date,
           max_occurrences, occurrences_posted, next_due_date, active,
           template_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, 1, ?9, ?10)",
            params![
                guid,
                v.name,
                v.frequency,
                v.interval_mult,
                v.start_date,
                v.end_date,
                v.max_occurrences,
                v.start_date,
                template_json,
                created_at,
            ],
        )?;
        save_options(conn, &guid, v.auto_post, v.spread_total)
    })?;
    fetch_schedule_inner(conn, &guid)
}

fn update_schedule_inner(
    conn: &Connection,
    guid: &str,
    input: ScheduleInput,
) -> Result<Schedule, AppError> {
    let existing = fetch_row(conn, guid)?;
    let mut v = validate_schedule_input(conn, &input)?;
    if input.notes.is_none() {
        v.template.notes = parse_template(&existing.template_json)?.notes;
    }
    // Pointer rules: never-touched schedules (nothing posted, nothing skipped)
    // follow a start-date edit; otherwise the pointer is untouched (a start
    // edit must not rewrite history-in-progress). Completed schedules restart
    // at the new start when the edit makes room again (extended cap/end).
    // Caps always re-apply.
    let passed = existing.occurrences_posted + existing.skipped_count;
    let mut next = existing.next_due_date.clone();
    if passed == 0 {
        next = Some(v.start_date.clone());
    }
    if next.is_none()
        && has_room_again(
            v.max_occurrences,
            passed,
            v.end_date.as_deref(),
            &v.start_date,
        )
    {
        // Resume at the first occurrence never passed (posted or skipped);
        // replaying from `start_date` would duplicate history.
        next = Some(
            advance_occurrences(
                parse_stored_date(&v.start_date)?,
                &v.frequency,
                v.interval_mult,
                passed,
            )?
            .format("%Y-%m-%d")
            .to_string(),
        );
    }
    next = apply_caps(next, v.max_occurrences, passed, v.end_date.as_deref());
    let template_json = serde_json::to_string(&v.template)
        .map_err(|e| AppError::Validation(format!("We couldn't save that schedule: {e}")))?;
    with_tx_err(conn, || -> Result<(), AppError> {
        conn.execute(
            "UPDATE recurring_schedules
         SET name = ?1, frequency = ?2, interval_mult = ?3, start_date = ?4,
             end_date = ?5, max_occurrences = ?6, next_due_date = ?7,
             template_json = ?8
         WHERE guid = ?9",
            params![
                v.name,
                v.frequency,
                v.interval_mult,
                v.start_date,
                v.end_date,
                v.max_occurrences,
                next,
                template_json,
                guid,
            ],
        )?;
        save_options(conn, guid, v.auto_post, v.spread_total)
    })?;
    fetch_schedule_inner(conn, guid)
}

fn delete_schedule_inner(conn: &Connection, guid: &str) -> Result<(), AppError> {
    fetch_row(conn, guid)?;
    conn.execute(
        "DELETE FROM recurring_schedules WHERE guid = ?1",
        params![guid],
    )?;
    Ok(())
}

fn set_schedule_active_inner(
    conn: &Connection,
    guid: &str,
    active: bool,
) -> Result<Schedule, AppError> {
    fetch_row(conn, guid)?;
    conn.execute(
        "UPDATE recurring_schedules SET active = ?1 WHERE guid = ?2",
        params![if active { 1 } else { 0 }, guid],
    )?;
    fetch_schedule_inner(conn, guid)
}

pub(crate) fn fetch_schedules_inner(conn: &Connection) -> Result<Vec<Schedule>, AppError> {
    let sql = format!(
        "SELECT {SELECT_COLS} FROM recurring_schedules
         ORDER BY active DESC, next_due_date IS NULL, next_due_date, name"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt
        .query_map([], read_row)?
        .collect::<Result<Vec<_>, _>>()?;
    // Parse each template once and resolve every account name in one batch.
    let mut parsed = Vec::with_capacity(rows.len());
    let mut guids: Vec<String> = Vec::new();
    for row in rows {
        let template = parse_template(&row.template_json)?;
        guids.extend(template.splits.iter().map(|s| s.account_guid.clone()));
        parsed.push((row, template));
    }
    let names = account_names(conn, &guids)?;
    parsed
        .into_iter()
        .map(|(row, template)| to_schedule_with_names(row, template, &names))
        .collect()
}

// ── Post / skip ──────────────────────────────────────────────────────────────

fn build_occurrence_splits(template: &StoredTemplate, amounts: Vec<Units>) -> Vec<SplitInput> {
    template
        .splits
        .iter()
        .zip(amounts)
        .map(|(s, amount)| SplitInput {
            guid: None,
            account_guid: s.account_guid.clone(),
            amount,
            quantity: s.quantity,
            memo: s.memo.clone(),
        })
        .collect()
}

/// Materialize the due occurrence as a real transaction and advance the
/// pointer atomically. Due dates are always ≤ today (manual Post and
/// auto-post alike), so the manual future-date block is never bypassed.
fn post_schedule_occurrence_inner(conn: &Connection, guid: &str) -> Result<String, AppError> {
    // Local "today": the frontend enables Post from its local date, so the
    // backend must use the same clock.
    post_occurrence_at(
        conn,
        guid,
        &chrono::Local::now().format("%Y-%m-%d").to_string(),
    )
}

fn post_occurrence_at(conn: &Connection, guid: &str, today: &str) -> Result<String, AppError> {
    let row = fetch_row(conn, guid)?;
    if !row.active {
        return Err(AppError::Validation(
            "Schedule is paused. Resume it before posting".to_string(),
        ));
    }
    let due = row.next_due_date.clone().ok_or_else(|| {
        AppError::Validation("This schedule is done. Nothing left to post".to_string())
    })?;
    if due.as_str() > today {
        return Err(AppError::Validation(format!(
            "Not due yet. The next occurrence is {due}"
        )));
    }
    let template = parse_template(&row.template_json)?;
    let amounts = occurrence_amounts(
        &template,
        spread_count(row.spread_total, row.max_occurrences),
        row.occurrences_posted + row.skipped_count,
    )?;
    let input = TxInput {
        post_date: due.clone(),
        description: template.description.clone(),
        num: template.num.clone(),
        notes: template.notes.clone(),
        unreconcile: false,
        tags: None,
        payee: None,
        splits: build_occurrence_splits(&template, amounts),
    };
    // Full manual validation at posting time: accounts may have been deleted
    // or turned into placeholders since the schedule was created.
    let post_date = crate::transactions::validate_tx_input(conn, &input)?;
    let tx_guid = uuid::Uuid::new_v4().to_string();

    with_tx_err(conn, || {
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description, num, notes)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                tx_guid,
                post_date,
                opt_text(&input.description),
                opt_text(&input.num),
                opt_text(&input.notes),
            ],
        )?;
        crate::transactions::insert_split_rows(conn, &tx_guid, &input.splits)?;
        crate::payees::set_transaction_payee(conn, &tx_guid, template.payee.as_deref())?;
        let posted = row.occurrences_posted + 1;
        let advanced =
            next_occurrence(parse_stored_date(&due)?, &row.frequency, row.interval_mult)?
                .format("%Y-%m-%d")
                .to_string();
        let next = apply_caps(
            Some(advanced),
            row.max_occurrences,
            posted + row.skipped_count,
            row.end_date.as_deref(),
        );
        conn.execute(
            "UPDATE recurring_schedules
             SET occurrences_posted = ?1, next_due_date = ?2 WHERE guid = ?3",
            params![posted, next, guid],
        )?;
        Ok(tx_guid.clone())
    })
}

/// Drop the due occurrence without posting (e.g. a skipped month) and advance
/// the pointer. Allowed for future occurrences too — skipping is pointer
/// movement, never money movement. Returns the new pointer (`None` when the
/// skip completed the schedule).
fn skip_schedule_occurrence_inner(
    conn: &Connection,
    guid: &str,
) -> Result<Option<String>, AppError> {
    let row = fetch_row(conn, guid)?;
    if !row.active {
        return Err(AppError::Validation(
            "Schedule is paused. Resume it before skipping".to_string(),
        ));
    }
    let due = row.next_due_date.clone().ok_or_else(|| {
        AppError::Validation("Schedule is completed. No occurrences remain".to_string())
    })?;
    let advanced = next_occurrence(parse_stored_date(&due)?, &row.frequency, row.interval_mult)?
        .format("%Y-%m-%d")
        .to_string();
    let skipped = row.skipped_count + 1;
    let next = apply_caps(
        Some(advanced),
        row.max_occurrences,
        row.occurrences_posted + skipped,
        row.end_date.as_deref(),
    );
    conn.execute(
        "UPDATE recurring_schedules
         SET skipped_count = skipped_count + 1, next_due_date = ?1
         WHERE guid = ?2",
        params![next, guid],
    )?;
    Ok(next)
}

/// Upper bound on occurrences one auto-post run creates, so a long-backdated
/// daily schedule can't stall the book open; the rest post on the next run.
const AUTO_POST_LIMIT: i64 = 500;

/// Plan and commit all due occurrences (up to `limit`) for one schedule inside
/// a single transaction, parsing `template_json` and loading its account facts
/// once instead of per occurrence.
fn post_due_batch_for_schedule(
    conn: &Connection,
    row: &ScheduleRow,
    today: &str,
    limit: i64,
) -> Result<i64, AppError> {
    if limit <= 0 {
        return Ok(0);
    }
    let template = parse_template(&row.template_json)?;
    let spread = spread_count(row.spread_total, row.max_occurrences);

    // Load each referenced account's postability facts once per schedule.
    let mut account_cache: HashMap<String, Option<transactions::SplitAccountInfo>> = HashMap::new();
    for s in &template.splits {
        let guid = s.account_guid.trim();
        if !guid.is_empty() && !account_cache.contains_key(guid) {
            account_cache.insert(
                guid.to_string(),
                transactions::account_info_lookup(conn, guid)?,
            );
        }
    }
    let lookup = |guid: &str| Ok(account_cache.get(guid).cloned().flatten());
    let local_today = chrono::Local::now().format("%Y-%m-%d").to_string();

    let fixed_splits = if spread.is_none() {
        let amounts = occurrence_amounts(&template, None, 0)?;
        Some(build_occurrence_splits(&template, amounts))
    } else {
        None
    };

    let mut posted = row.occurrences_posted;
    let mut next_due = row.next_due_date.clone();
    let mut planned: Vec<(String, Vec<SplitInput>)> = Vec::new();
    let mut validated_fixed_body = false;

    while (planned.len() as i64) < limit {
        let due = match &next_due {
            Some(d) if d.as_str() <= today => d.clone(),
            _ => break,
        };
        let splits = match &fixed_splits {
            Some(base) => base.clone(),
            None => {
                let amounts = occurrence_amounts(&template, spread, posted + row.skipped_count)?;
                build_occurrence_splits(&template, amounts)
            }
        };
        let needs_validate =
            spread.is_some() || !validated_fixed_body || due.as_str() > local_today.as_str();
        let post_date = if needs_validate {
            let input = TxInput {
                post_date: due.clone(),
                description: template.description.clone(),
                num: template.num.clone(),
                notes: template.notes.clone(),
                unreconcile: false,
                tags: None,
                payee: None,
                splits: splits.clone(),
            };
            let normalized = transactions::validate_tx_input_with(&input, &lookup)?;
            if spread.is_none() {
                validated_fixed_body = true;
            }
            normalized
        } else {
            due.clone()
        };
        let advanced =
            next_occurrence(parse_stored_date(&due)?, &row.frequency, row.interval_mult)?
                .format("%Y-%m-%d")
                .to_string();
        posted += 1;
        next_due = apply_caps(
            Some(advanced),
            row.max_occurrences,
            posted + row.skipped_count,
            row.end_date.as_deref(),
        );
        planned.push((post_date, splits));
    }

    if planned.is_empty() {
        return Ok(0);
    }

    let desc = opt_text(&template.description);
    let num = opt_text(&template.num);
    let notes = opt_text(&template.notes);
    let payee_name = template.payee.as_deref();

    with_tx_err(conn, || -> Result<(), AppError> {
        let payee_guid = payee_name
            .map(|name| crate::payees::ensure_payee(conn, name))
            .transpose()?;
        let mut insert_tx = conn.prepare_cached(
            "INSERT INTO transactions (guid, post_date, description, num, notes, payee_guid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for (post_date, splits) in &planned {
            let tx_guid = uuid::Uuid::new_v4().to_string();
            insert_tx.execute(params![tx_guid, post_date, desc, num, notes, payee_guid])?;
            transactions::insert_split_rows(conn, &tx_guid, splits)?;
        }
        conn.execute(
            "UPDATE recurring_schedules
             SET occurrences_posted = ?1, next_due_date = ?2 WHERE guid = ?3",
            params![posted, next_due, row.guid],
        )?;
        Ok(())
    })?;
    Ok(planned.len() as i64)
}

/// Post every due occurrence of active auto-post schedules, oldest first, up
/// to `today`. A schedule that fails validation or references a missing
/// account stops (its pointer stays put) and is reported; the others still
/// post. DB failures abort the run. A read-only book posts nothing: its
/// schedules stay due.
fn post_due_schedules_inner(conn: &Connection, today: &str) -> Result<AutoPostResult, AppError> {
    if conn.is_readonly(rusqlite::MAIN_DB)? {
        return Ok(AutoPostResult {
            posted: 0,
            failed: Vec::new(),
        });
    }
    let sql = format!(
        "SELECT {SELECT_COLS} FROM recurring_schedules
         WHERE auto_post = 1 AND active = 1
           AND next_due_date IS NOT NULL AND next_due_date <= ?1
         ORDER BY next_due_date, name"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let due: Vec<ScheduleRow> = stmt
        .query_map(params![today], read_row)?
        .collect::<Result<_, _>>()?;
    let mut result = AutoPostResult {
        posted: 0,
        failed: Vec::new(),
    };
    for row in due {
        let remaining = AUTO_POST_LIMIT - result.posted;
        if remaining <= 0 {
            break;
        }
        match post_due_batch_for_schedule(conn, &row, today, remaining) {
            Ok(count) => result.posted += count,
            Err(AppError::Validation(message) | AppError::NotFound(message)) => {
                result.failed.push(AutoPostFailure {
                    guid: row.guid,
                    name: row.name,
                    message,
                });
            }
            Err(e) => return Err(e),
        }
    }
    Ok(result)
}

// ── Commands ─────────────────────────────────────────────────────────────────

#[tauri::command]
#[specta::specta]
pub async fn create_schedule(
    state: State<'_, AppState>,
    input: ScheduleInput,
) -> Result<Schedule, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        create_schedule_inner(conn, input)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn update_schedule(
    state: State<'_, AppState>,
    guid: String,
    input: ScheduleInput,
) -> Result<Schedule, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        update_schedule_inner(conn, &guid, input)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_schedule(state: State<'_, AppState>, guid: String) -> Result<(), AppError> {
    run_blocking(state.db.clone(), move |conn| {
        delete_schedule_inner(conn, &guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_schedule_active(
    state: State<'_, AppState>,
    guid: String,
    active: bool,
) -> Result<Schedule, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        set_schedule_active_inner(conn, &guid, active)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_schedules(state: State<'_, AppState>) -> Result<Vec<Schedule>, AppError> {
    run_read_blocking(state.db.clone(), fetch_schedules_inner).await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_schedule(
    state: State<'_, AppState>,
    guid: String,
) -> Result<Schedule, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_schedule_inner(conn, &guid)
    })
    .await
}

/// Post the due occurrence now. Returns the new transaction GUID so the
/// frontend can navigate to its detail page.
#[tauri::command]
#[specta::specta]
pub async fn post_schedule_occurrence(
    state: State<'_, AppState>,
    guid: String,
) -> Result<String, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        post_schedule_occurrence_inner(conn, &guid)
    })
    .await
}

/// Post what auto-post schedules have due; the layout runs this when a book
/// opens.
#[tauri::command]
#[specta::specta]
pub async fn post_due_schedules(state: State<'_, AppState>) -> Result<AutoPostResult, AppError> {
    run_blocking(state.db.clone(), |conn| {
        post_due_schedules_inner(conn, &chrono::Local::now().format("%Y-%m-%d").to_string())
    })
    .await
}

/// Skip the due occurrence without posting. Returns the new pointer (`None`
/// when the skip completed the schedule).
#[tauri::command]
#[specta::specta]
pub async fn skip_schedule_occurrence(
    state: State<'_, AppState>,
    guid: String,
) -> Result<Option<String>, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        skip_schedule_occurrence_inner(conn, &guid)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;
    use recurrence::spread_occurrence_amounts;

    #[test]
    fn frequency_enum_matches_frequencies() {
        use ScheduleFrequency::*;
        let wire: Vec<String> = [Daily, Weekly, Biweekly, Monthly, Quarterly, Yearly]
            .into_iter()
            .map(|f| {
                serde_json::to_value(f)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(wire, FREQUENCIES);
    }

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
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur'),
                    ('rent-exp', 'Rent', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn
    }

    fn balanced_input() -> ScheduleInput {
        ScheduleInput {
            name: "Rent".to_string(),
            frequency: "monthly".to_string(),
            interval_mult: None,
            start_date: "2024-01-01".to_string(),
            end_date: None,
            max_occurrences: None,
            description: Some("Monthly rent".to_string()),
            num: None,
            notes: None,
            payee: None,
            splits: vec![
                SplitInput {
                    guid: None,
                    account_guid: "rent-exp".to_string(),
                    amount: Units::from_cents(100_000),
                    quantity: None,
                    memo: None,
                },
                SplitInput {
                    guid: None,
                    account_guid: "checking".to_string(),
                    amount: Units::from_cents(-100_000),
                    quantity: None,
                    memo: None,
                },
            ],
            auto_post: false,
            spread_total: false,
        }
    }

    /// A 1199.00 laptop depreciated over 96 months, like a device asset.
    fn spread_input() -> ScheduleInput {
        let mut input = balanced_input();
        input.name = "Laptop depreciation".to_string();
        input.max_occurrences = Some(96);
        input.spread_total = true;
        input.splits[0].amount = Units::from_cents(119_900);
        input.splits[1].amount = Units::from_cents(-119_900);
        input
    }

    fn posted_amounts(conn: &Connection, account: &str) -> Vec<i64> {
        let mut stmt = conn
            .prepare(
                "SELECT s.value_units / 100 FROM splits s
                 JOIN transactions t ON t.guid = s.tx_guid
                 WHERE s.account_guid = ?1 ORDER BY t.post_date",
            )
            .unwrap();
        stmt.query_map([account], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn cents(amounts: &[f64]) -> Vec<Units> {
        amounts.iter().map(|a| Units::from_f64(*a)).collect()
    }

    #[test]
    fn spread_requires_count_and_plain_amounts() {
        let conn = setup();
        let mut no_count = spread_input();
        no_count.max_occurrences = None;
        assert!(matches!(
            create_schedule_inner(&conn, no_count),
            Err(AppError::Validation(_))
        ));
        let mut with_qty = spread_input();
        with_qty.splits[0].quantity = Some(Quantity::new(Quantity::SCALE));
        assert!(matches!(
            create_schedule_inner(&conn, with_qty),
            Err(AppError::Validation(_))
        ));
        // Totals balance exactly, in whole cents.
        let mut sub_cent = spread_input();
        sub_cent.splits[0].amount = Units::new(11_990_050);
        sub_cent.splits[1].amount = Units::new(-11_990_050);
        let err = create_schedule_inner(&conn, sub_cent).unwrap_err();
        assert_eq!(err.to_string(), "Spread totals can't go below a cent");
        let mut off = spread_input();
        off.splits[1].amount = Units::from_cents(-119_899);
        let err = create_schedule_inner(&conn, off).unwrap_err();
        assert!(err.to_string().contains("out of balance by 0.01"), "{err}");
    }

    #[test]
    fn spread_schedule_posts_slices_and_previews_next() {
        let conn = setup();
        let s = create_schedule_inner(&conn, spread_input()).unwrap();
        assert!(s.spread_total);
        assert_eq!(s.splits[0].amount, Units::from_cents(119_900)); // the editor sees the total
        let totals = cents(&[1199.0, -1199.0]);
        assert_eq!(
            s.preview_amount,
            spread_occurrence_amounts(&totals, 96, 0)[0]
        );
        post_occurrence_at(&conn, &s.guid, "2024-01-01").unwrap();
        let after = fetch_schedule_inner(&conn, &s.guid).unwrap();
        assert_eq!(
            after.preview_amount,
            spread_occurrence_amounts(&totals, 96, 1)[0]
        );
        let posted = posted_amounts(&conn, "rent-exp");
        assert_eq!(
            posted,
            vec![spread_occurrence_amounts(&totals, 96, 0)[0]
                .to_cents()
                .unwrap()]
        );
    }

    #[test]
    fn auto_post_catches_up_to_today_and_completes() {
        let conn = setup();
        let mut input = spread_input();
        input.auto_post = true;
        input.max_occurrences = Some(3);
        input.start_date = "2024-01-15".to_string();
        let s = create_schedule_inner(&conn, input).unwrap();
        // A manual schedule that's also due is left for the user.
        create_schedule_inner(&conn, balanced_input()).unwrap();

        let r = post_due_schedules_inner(&conn, "2024-02-20").unwrap();
        assert_eq!(r.posted, 2);
        assert!(r.failed.is_empty());
        let mid = fetch_schedule_inner(&conn, &s.guid).unwrap();
        assert_eq!(mid.next_due_date.as_deref(), Some("2024-03-15"));

        let r = post_due_schedules_inner(&conn, "2025-01-01").unwrap();
        assert_eq!(r.posted, 1);
        let done = fetch_schedule_inner(&conn, &s.guid).unwrap();
        assert_eq!(done.next_due_date, None);
        assert_eq!(
            posted_amounts(&conn, "rent-exp").iter().sum::<i64>(),
            119_900
        );
        assert_eq!(
            post_due_schedules_inner(&conn, "2025-01-01")
                .unwrap()
                .posted,
            0
        );
    }

    #[test]
    fn auto_post_reports_invalid_schedules_and_continues() {
        let conn = setup();
        let mut broken = balanced_input();
        broken.name = "Broken".to_string();
        broken.auto_post = true;
        let b = create_schedule_inner(&conn, broken).unwrap();
        let mut ok = balanced_input();
        ok.auto_post = true;
        ok.start_date = "2024-01-02".to_string();
        create_schedule_inner(&conn, ok).unwrap();
        conn.execute(
            "UPDATE accounts SET placeholder = 1 WHERE guid = 'rent-exp'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('other-exp', 'Other', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE recurring_schedules SET template_json = replace(template_json, 'rent-exp', 'other-exp')
             WHERE guid <> ?1",
            [&b.guid],
        )
        .unwrap();

        let r = post_due_schedules_inner(&conn, "2024-01-02").unwrap();
        assert_eq!(r.posted, 1);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].name, "Broken");
        let still = fetch_schedule_inner(&conn, &b.guid).unwrap();
        assert_eq!(still.next_due_date.as_deref(), Some("2024-01-01"));
    }

    /// Regression: one schedule whose template references a missing account
    /// (`AppError::NotFound`) must land in `result.failed` instead of aborting
    /// the remaining due schedules.
    #[test]
    fn auto_post_reports_missing_account_and_continues() {
        let conn = setup();
        let mut missing = balanced_input();
        missing.name = "Missing account".to_string();
        missing.auto_post = true;
        let m = create_schedule_inner(&conn, missing).unwrap();
        let mut ok = balanced_input();
        ok.name = "Healthy".to_string();
        ok.auto_post = true;
        ok.start_date = "2024-01-02".to_string();
        ok.payee = Some("Landlord".to_string());
        let h = create_schedule_inner(&conn, ok).unwrap();

        conn.execute(
            "UPDATE recurring_schedules
             SET template_json = replace(template_json, 'rent-exp', 'deleted-acct')
             WHERE guid = ?1",
            [&m.guid],
        )
        .unwrap();

        let r = post_due_schedules_inner(&conn, "2024-03-02").unwrap();
        // Healthy posts Jan, Feb, Mar in one batch; Missing account is reported.
        assert_eq!(r.posted, 3);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].guid, m.guid);
        assert_eq!(r.failed[0].name, "Missing account");
        assert_eq!(
            fetch_schedule_inner(&conn, &m.guid)
                .unwrap()
                .next_due_date
                .as_deref(),
            Some("2024-01-01")
        );
        let healthy = fetch_schedule_inner(&conn, &h.guid).unwrap();
        assert_eq!(healthy.occurrences_posted, 3);
        assert_eq!(healthy.next_due_date.as_deref(), Some("2024-04-02"));
        let payees: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM transactions WHERE payee_guid IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(payees, 3);
    }

    #[test]
    fn account_names_chunks_large_guid_lists() {
        let conn = setup();
        let guids: Vec<String> = (0..(sql::MAX_IN_PARAMS + 25))
            .map(|i| {
                if i == 0 {
                    "checking".to_string()
                } else if i == sql::MAX_IN_PARAMS + 10 {
                    "rent-exp".to_string()
                } else {
                    format!("missing-{i}")
                }
            })
            .collect();
        let map = account_names(&conn, &guids).unwrap();
        assert_eq!(map.get("checking").map(String::as_str), Some("Checking"));
        assert_eq!(map.get("rent-exp").map(String::as_str), Some("Rent"));
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn options_round_trip_and_clear() {
        let conn = setup();
        let mut input = balanced_input();
        input.auto_post = true;
        let s = create_schedule_inner(&conn, input).unwrap();
        assert!(s.auto_post && !s.spread_total);
        let off = update_schedule_inner(&conn, &s.guid, balanced_input()).unwrap();
        assert!(!off.auto_post);
        let stored: (i64, i64) = conn
            .query_row(
                "SELECT auto_post, spread_total FROM recurring_schedules WHERE guid = ?1",
                [&s.guid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, (0, 0));
    }

    #[test]
    fn create_starts_pointer_at_start_date() {
        let conn = setup();
        let s = create_schedule_inner(&conn, balanced_input()).unwrap();
        assert_eq!(s.next_due_date.as_deref(), Some("2024-01-01"));
        assert_eq!(s.interval_mult, 1);
        assert_eq!(s.preview_amount, Units::from_f64(1000.0));
        assert!(s.active);
        assert_eq!(s.splits.len(), 2);
        assert_eq!(s.splits[0].account_name.as_deref(), Some("Rent"));
    }

    #[test]
    fn validation_rejects_bad_rules_and_templates() {
        let conn = setup();
        let mut bad = balanced_input();
        bad.frequency = "hourly".to_string();
        assert!(create_schedule_inner(&conn, bad.clone()).is_err());

        let mut bad = balanced_input();
        bad.end_date = Some("2023-12-31".to_string());
        assert!(create_schedule_inner(&conn, bad.clone()).is_err());

        let mut bad = balanced_input();
        bad.name = "   ".to_string();
        assert!(create_schedule_inner(&conn, bad.clone()).is_err());

        let mut bad = balanced_input();
        bad.interval_mult = Some(0);
        assert!(create_schedule_inner(&conn, bad.clone()).is_err());

        // Unbalanced template is rejected by the shared body validation.
        let mut bad = balanced_input();
        bad.splits[0].amount = Units::from_cents(99_900);
        assert!(create_schedule_inner(&conn, bad.clone()).is_err());

        // Unknown account is rejected too.
        let mut bad = balanced_input();
        bad.splits[0].account_guid = "nope".to_string();
        assert!(create_schedule_inner(&conn, bad.clone()).is_err());
    }

    #[test]
    fn post_creates_visible_transaction_and_advances() {
        let conn = setup();
        let s = create_schedule_inner(&conn, balanced_input()).unwrap();
        let tx_guid = post_schedule_occurrence_inner(&conn, &s.guid).unwrap();

        // Real, visible ledger row dated at the due date.
        let (post_date, desc): (String, Option<String>) = conn
            .query_row(
                "SELECT post_date, description FROM transactions WHERE guid = ?1",
                params![tx_guid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(post_date, "2024-01-01");
        assert_eq!(desc.as_deref(), Some("Monthly rent"));
        let splits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM splits WHERE tx_guid = ?1",
                params![tx_guid],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(splits, 2);

        // Pointer advanced one month, posted count bumped.
        let after = fetch_schedule_inner(&conn, &s.guid).unwrap();
        assert_eq!(after.next_due_date.as_deref(), Some("2024-02-01"));
        assert_eq!(after.occurrences_posted, 1);
    }

    #[test]
    fn skips_count_toward_caps_and_survive_edits() {
        let conn = setup();
        let mut input = balanced_input();
        input.max_occurrences = Some(2);
        let s = create_schedule_inner(&conn, input.clone()).unwrap();

        // First occurrence skipped: pointer advances, counter records it.
        let next = skip_schedule_occurrence_inner(&conn, &s.guid).unwrap();
        assert_eq!(next.as_deref(), Some("2024-02-01"));
        let after = fetch_schedule_inner(&conn, &s.guid).unwrap();
        assert_eq!(after.skipped_count, 1);
        assert_eq!(after.occurrences_posted, 0);

        // Second skip consumes the cap: the schedule completes.
        let next = skip_schedule_occurrence_inner(&conn, &s.guid).unwrap();
        assert_eq!(next, None);

        // Editing without extending the cap must not replay skipped occurrences.
        let updated = update_schedule_inner(&conn, &s.guid, input.clone()).unwrap();
        assert_eq!(updated.next_due_date, None);
        assert_eq!(updated.skipped_count, 2);

        // Raising the cap resumes at the first unpassed occurrence (March), not
        // at the original start date.
        input.max_occurrences = Some(3);
        let updated = update_schedule_inner(&conn, &s.guid, input).unwrap();
        assert_eq!(updated.next_due_date.as_deref(), Some("2024-03-01"));
        assert_eq!(updated.skipped_count, 2);
    }

    #[test]
    fn posted_and_skipped_occurrences_share_the_cap() {
        let conn = setup();
        let mut input = balanced_input();
        input.max_occurrences = Some(2);
        let s = create_schedule_inner(&conn, input).unwrap();

        post_schedule_occurrence_inner(&conn, &s.guid).unwrap();
        let next = skip_schedule_occurrence_inner(&conn, &s.guid).unwrap();
        assert_eq!(next, None);
        assert_eq!(
            fetch_schedule_inner(&conn, &s.guid).unwrap().skipped_count,
            1
        );
    }

    #[test]
    fn post_rejects_future_paused_and_completed() {
        let conn = setup();
        let mut future = balanced_input();
        future.start_date = "2099-01-01".to_string();
        let f = create_schedule_inner(&conn, future).unwrap();
        assert!(post_schedule_occurrence_inner(&conn, &f.guid).is_err());

        set_schedule_active_inner(&conn, &f.guid, false).unwrap();
        assert!(post_schedule_occurrence_inner(&conn, &f.guid).is_err());
        // Skipping a paused schedule is blocked too.
        assert!(skip_schedule_occurrence_inner(&conn, &f.guid).is_err());
    }

    #[test]
    fn skip_advances_without_posting() {
        let conn = setup();
        let s = create_schedule_inner(&conn, balanced_input()).unwrap();
        let next = skip_schedule_occurrence_inner(&conn, &s.guid).unwrap();
        assert_eq!(next.as_deref(), Some("2024-02-01"));
        let txs: i64 = conn
            .query_row("SELECT COUNT(*) FROM transactions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(txs, 0);
    }

    #[test]
    fn count_cap_completes_on_post() {
        let conn = setup();
        let mut one = balanced_input();
        one.max_occurrences = Some(1);
        let s = create_schedule_inner(&conn, one).unwrap();
        post_schedule_occurrence_inner(&conn, &s.guid).unwrap();
        let after = fetch_schedule_inner(&conn, &s.guid).unwrap();
        assert_eq!(after.next_due_date, None);
        assert_eq!(after.occurrences_posted, 1);
        // No occurrences remain.
        assert!(post_schedule_occurrence_inner(&conn, &s.guid).is_err());
    }

    #[test]
    fn end_date_cap_completes_on_skip() {
        let conn = setup();
        let mut input = balanced_input();
        input.start_date = "2024-01-01".to_string();
        input.end_date = Some("2024-01-01".to_string());
        let s = create_schedule_inner(&conn, input).unwrap();
        // Skipping the only in-range occurrence completes the schedule.
        assert_eq!(
            skip_schedule_occurrence_inner(&conn, &s.guid).unwrap(),
            None
        );
    }

    #[test]
    fn update_without_notes_keeps_them() {
        let conn = setup();
        let mut input = balanced_input();
        input.notes = Some("landlord".to_string());
        let s = create_schedule_inner(&conn, input).unwrap();

        // `None` keeps the template notes; a blank string clears them.
        let after = update_schedule_inner(&conn, &s.guid, balanced_input()).unwrap();
        assert_eq!(after.notes.as_deref(), Some("landlord"));
        let mut blank = balanced_input();
        blank.notes = Some(String::new());
        let after = update_schedule_inner(&conn, &s.guid, blank).unwrap();
        assert_eq!(after.notes, None);
    }

    #[test]
    fn update_moves_pointer_only_before_first_post() {
        let conn = setup();
        let s = create_schedule_inner(&conn, balanced_input()).unwrap();
        // Never posted: a start-date edit moves the pointer with it.
        let mut edited = balanced_input();
        edited.start_date = "2024-03-01".to_string();
        let after = update_schedule_inner(&conn, &s.guid, edited).unwrap();
        assert_eq!(after.next_due_date.as_deref(), Some("2024-03-01"));

        // After a post, editing the name keeps the pointer.
        post_schedule_occurrence_inner(&conn, &s.guid).unwrap();
        let mut renamed = balanced_input();
        renamed.name = "Rent v2".to_string();
        renamed.start_date = "2020-01-01".to_string();
        let after = update_schedule_inner(&conn, &s.guid, renamed).unwrap();
        assert_eq!(after.name, "Rent v2");
        assert_eq!(after.next_due_date.as_deref(), Some("2024-04-01"));
        assert_eq!(after.occurrences_posted, 1);
    }

    #[test]
    fn delete_removes_schedule() {
        let conn = setup();
        let s = create_schedule_inner(&conn, balanced_input()).unwrap();
        delete_schedule_inner(&conn, &s.guid).unwrap();
        assert!(fetch_schedule_inner(&conn, &s.guid).is_err());
        assert!(fetch_schedules_inner(&conn).unwrap().is_empty());
    }

    #[test]
    fn payee_rides_the_template_onto_posted_transactions() {
        let conn = setup();
        let s = create_schedule_inner(
            &conn,
            ScheduleInput {
                payee: Some("  O2 ".into()),
                ..balanced_input()
            },
        )
        .unwrap();
        assert_eq!(s.payee.as_deref(), Some("O2"));
        let tx = post_occurrence_at(&conn, &s.guid, "2024-01-01").unwrap();
        let payee = crate::payees::payees_for_txns(&conn, std::slice::from_ref(&tx))
            .unwrap()
            .remove(&tx)
            .map(|p| p.name);
        assert_eq!(payee.as_deref(), Some("O2"));

        // Templates saved before payees existed have no `payee` key.
        let legacy: StoredTemplate =
            serde_json::from_str(r#"{"description":"Rent","num":null,"notes":null,"splits":[]}"#)
                .unwrap();
        assert_eq!(legacy.payee, None);
    }

    /// Templates keep decimal JSON numbers, so older versions still read them,
    /// and both directions convert exactly, without `f64` in between.
    #[test]
    fn template_amounts_stay_decimal_json_and_convert_exactly() {
        // As written before amounts were units: `f64` JSON, quantity optional.
        let legacy: StoredTemplate = serde_json::from_str(
            r#"{"description":null,"num":null,"notes":null,"splits":[
                {"accountGuid":"a","amount":-0.30000000000000004,"quantity":null,"memo":null},
                {"accountGuid":"b","amount":0.1,"quantity":12.34567891,"memo":null},
                {"accountGuid":"c","amount":0.2,"memo":null}]}"#,
        )
        .unwrap();
        let amounts: Vec<Units> = legacy.splits.iter().map(|s| s.amount).collect();
        assert_eq!(
            amounts,
            [Units::new(-3_000), Units::new(1_000), Units::new(2_000)]
        );
        assert_eq!(
            legacy.splits[1].quantity,
            Some(Quantity::new(1_234_567_891))
        );
        assert_eq!(legacy.splits[2].quantity, None);

        let mut template = legacy;
        template.splits[1].quantity = Some(Quantity::new(8_999_999_999_999_999));
        let json = serde_json::to_string(&template).unwrap();
        assert!(json.contains(r#""amount":-0.3,"#), "{json}");
        assert!(json.contains(r#""quantity":89999999.99999999,"#), "{json}");
        let back: StoredTemplate = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.splits[1].quantity,
            Some(Quantity::new(8_999_999_999_999_999))
        );
        assert_eq!(back.splits[0].amount, Units::new(-3_000));
    }
}
