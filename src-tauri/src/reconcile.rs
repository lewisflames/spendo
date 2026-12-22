use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::attachments::PreparedAttachment;
use crate::db::{run_blocking, run_io, run_read_blocking, with_tx_err, AppError, AppState};
use crate::sql;
use crate::units::{Units, VALUE_UNITS};
use crate::utils;

/// Account types with bank-statement semantics. Investments (`STOCK`/`MUTUAL`/
/// `FUND`), income/expense/equity and `ROOT` are never reconcilable; same set
/// as `CASH_LIKE_TYPES + LIABILITY_TYPES` in `utils.rs` so the two can never
/// drift (kept as an explicit list for a clear validation message).
const RECONCILABLE_TYPES: [&str; 8] = [
    "ASSET",
    "BANK",
    "CASH",
    "CURRENCY",
    "RECEIVABLE",
    "LIABILITY",
    "CREDIT",
    "PAYABLE",
];

/// SQL condition on `accounts a`: its `'n'` splits count as uncleared work.
/// Asset accounts often have no statement to check against (a device being
/// depreciated, a car), so they count only once a reconciliation was finished
/// on them; every other reconcilable type always does. They stay reconcilable
/// either way.
pub(crate) const COUNTS_UNCLEARED: &str =
    "(a.account_type <> 'ASSET' OR a.guid IN (SELECT account_guid FROM reconcile_batches))";

/// Largest statement balance accepted, in whole currency units.
const MAX_ENDING_BALANCE: i64 = 1_000_000_000;

/// Cap on state changes accepted in one save/finish call.
const MAX_SPLIT_UPDATES: usize = 2000;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileCandidate {
    pub split_guid: String,
    pub tx_guid: String,
    pub post_date: String,
    pub description: Option<String>,
    pub num: Option<String>,
    pub memo: Option<String>,
    /// Signed display amount (credit-normal accounts negated) in the
    /// reconciled account's commodity.
    pub amount: Units,
    /// Normalized `'n'`/`'c'` (source `NULL` reads as `'n'`).
    pub reconcile_state: String,
    /// Distinct descriptions (falling back to names) of the transaction's
    /// other splits, largest magnitude first. Helps identify a statement line
    /// when the description is empty.
    pub counter_accounts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileInfo {
    pub account_guid: String,
    pub account_name: String,
    pub account_description: Option<String>,
    pub account_type: String,
    pub commodity: Option<String>,
    pub statement_date: String,
    /// Sum of `'y'` splits at or before the statement date.
    pub starting_balance: Units,
    /// Unreconciled (`'n'`/`'c'`) splits at or before the statement date,
    /// oldest first.
    pub candidates: Vec<ReconcileCandidate>,
    /// Post date of the most recent reconciled batch (`None` when the account
    /// has never been reconciled).
    pub last_reconciled_date: Option<String>,
    /// Splits in that batch — what `reopen_last_reconciliation` returns to
    /// cleared. Zero when the account has never been reconciled.
    pub last_reconciled_count: i64,
}

/// One reconcilable account's progress, merged into the `/reconcile` index so
/// accounts with work (or saved progress) stand out without opening each one.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileAccountSummary {
    pub account_guid: String,
    /// Splits still in `'n'` (never cleared) in the visibility window.
    pub unreconciled_count: i64,
    /// Splits saved as `'c'` (progress not yet finished).
    pub cleared_count: i64,
    /// Signed display total of the `'n'` splits, in the account's commodity.
    pub uncleared_total: Units,
    /// Whether the `'n'` splits count as work to do, here and in the sidebar's
    /// uncleared badge: false for an asset account never reconciled in Spendo.
    pub counts_uncleared: bool,
    pub last_reconciled_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReopenReconcileResult {
    pub reopened_count: i64,
    /// Post date of the batch before the reopened one (exclusive lower bound);
    /// `None` when the reopened batch was the first reconciliation.
    pub from_date: Option<String>,
    pub through_date: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SplitStateUpdate {
    pub split_guid: String,
    pub state: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MarkReconcileInput {
    pub account_guid: String,
    /// Statement date the candidates were loaded for; updates outside it are
    /// rejected so the write path matches what the UI offered.
    pub statement_date: String,
    pub updates: Vec<SplitStateUpdate>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MarkReconcileResult {
    pub updated: i64,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FinishReconcileInput {
    pub account_guid: String,
    pub statement_date: String,
    /// The statement's closing balance; must equal reconciled + cleared exactly.
    pub ending_balance: Units,
    /// Unsaved marks from the page, applied in the same transaction as the
    /// balance check and promotion so Finish is atomic.
    #[serde(default)]
    pub updates: Vec<SplitStateUpdate>,
    /// Statement files to keep with the finished batch
    /// (`statement_files.rs`), read before the DB lock is taken.
    #[serde(default)]
    pub statement_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FinishReconcileResult {
    pub reconciled_count: i64,
    pub starting_balance: Units,
    pub ending_balance: Units,
    /// Statement files the batch keeps: the new ones plus any a reopened
    /// statement left waiting on the account.
    pub statement_file_count: i64,
}

struct ReconcilableAccount {
    name: String,
    description: Option<String>,
    account_type: String,
    commodity: Option<String>,
}

/// Shared `YYYY-MM-DD` validation for statement dates: well-formed, past or
/// today (future statements would leak the visibility window).
fn validate_statement_date(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Add the statement date from your bank".to_string(),
        ));
    }
    let normalized = crate::utils::validate_iso_date(trimmed)?;
    // Local "today": the reconcile form offers the user's local today, so the
    // backend must accept it (UTC would reject it east of UTC).
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if normalized > today {
        return Err(AppError::Validation(
            "That statement date is in the future. Use today or earlier".to_string(),
        ));
    }
    Ok(normalized)
}

fn load_reconcilable_account(
    conn: &Connection,
    guid: &str,
) -> Result<ReconcilableAccount, AppError> {
    let row: Option<(ReconcilableAccount, i64)> = conn
        .query_row(
            "SELECT a.name, a.description, a.account_type, a.placeholder, c.mnemonic
             FROM accounts a LEFT JOIN commodities c ON c.guid = a.commodity_guid
             WHERE a.guid = ?1",
            params![guid],
            |row| {
                Ok((
                    ReconcilableAccount {
                        name: row.get(0)?,
                        description: row.get(1)?,
                        account_type: row.get(2)?,
                        commodity: row.get(4)?,
                    },
                    row.get(3)?,
                ))
            },
        )
        .optional()?;
    let Some((account, placeholder)) = row else {
        return Err(AppError::NotFound(
            "Account not found. It may have been removed".to_string(),
        ));
    };
    if account.account_type == "ROOT" {
        return Err(AppError::Validation(
            "The root account holds everything together. It can't be reconciled".to_string(),
        ));
    }
    if placeholder != 0 {
        return Err(AppError::Validation(
            "Placeholder accounts just group things. Pick one that holds money to reconcile"
                .to_string(),
        ));
    }
    if !RECONCILABLE_TYPES.contains(&account.account_type.as_str()) {
        return Err(AppError::Validation(format!(
            "Only cash-like accounts can be reconciled. This one is {}",
            account.account_type
        )));
    }
    Ok(account)
}

/// Sum of signed split amounts for one reconcile state up to `statement_date`
/// (half-open `< date(stmt,'+1 day')` so timed rows on the day count, plus the
/// shared visibility window so future rows never leak).
fn sum_by_state(
    conn: &Connection,
    account_guid: &str,
    state: &str,
    statement_date: &str,
) -> Result<Units, AppError> {
    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let query = format!(
        "SELECT COALESCE(SUM({signed}), 0)
         FROM splits s
         JOIN transactions t ON t.guid = s.tx_guid
         JOIN accounts a ON a.guid = s.account_guid
         WHERE s.account_guid = ?1 AND COALESCE(s.reconcile_state, 'n') = ?2
           AND t.post_date < date(?3, '+1 day')
           AND {}",
        utils::VISIBLE_TX_FILTER
    );
    let total: Units = conn
        .prepare_cached(&query)?
        .query_row(params![account_guid, state, statement_date], |row| {
            row.get(0)
        })
        .map_err(AppError::from)?;
    Ok(total)
}

/// Validate a batch of `'n'`/`'c'` state updates and return the ones that
/// actually change a split, in input order (last write wins for duplicates).
/// Rejects foreign splits, `'y'` splits and anything dated after the statement
/// so callers cannot write outside the window the form showed.
fn pending_split_updates(
    conn: &Connection,
    account_guid: &str,
    statement_date: &str,
    updates: &[SplitStateUpdate],
) -> Result<Vec<(String, String)>, AppError> {
    if updates.len() > MAX_SPLIT_UPDATES {
        return Err(AppError::Validation(format!(
            "That's a lot at once. Keep it to {MAX_SPLIT_UPDATES} changes"
        )));
    }
    for u in updates {
        if u.state != "n" && u.state != "c" {
            return Err(AppError::Validation(format!(
                "Invalid reconcile state '{}'. Expected 'n' or 'c'",
                u.state
            )));
        }
        if u.split_guid.trim().is_empty() {
            return Err(AppError::Validation(
                "We’re missing a split id. Please try again".to_string(),
            ));
        }
    }
    // De-dupe by split guid, preserving first-seen order; last write wins.
    let mut deduped: Vec<(String, String)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for u in updates {
        match index.get(&u.split_guid) {
            Some(&i) => deduped[i].1 = u.state.clone(),
            None => {
                index.insert(u.split_guid.clone(), deduped.len());
                deduped.push((u.split_guid.clone(), u.state.clone()));
            }
        }
    }
    if deduped.is_empty() {
        return Ok(Vec::new());
    }
    let guids: Vec<String> = deduped.iter().map(|(g, _)| g.clone()).collect();
    // `?1` is the statement date; guids follow from `?2` on, chunked to stay
    // under SQLite's bound-parameter cap.
    let mut rows: Vec<(String, String, Option<String>, i64)> = Vec::new();
    for chunk in guids.chunks(sql::MAX_IN_PARAMS) {
        let placeholders = (2..2 + chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = conn.prepare(&format!(
            "SELECT s.guid, s.account_guid, s.reconcile_state,
                    (t.post_date < date(?1, '+1 day')) AS in_window
             FROM splits s
             JOIN transactions t ON t.guid = s.tx_guid
             WHERE s.guid IN ({placeholders})"
        ))?;
        let mut bound: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::with_capacity(chunk.len() + 1);
        bound.push(Box::new(statement_date.to_string()));
        for guid in chunk {
            bound.push(Box::new(guid.clone()));
        }
        let refs = sql::param_refs(&bound);
        rows.extend(
            stmt.query_map(refs.as_slice(), |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?,
        );
    }
    if rows.len() != guids.len() {
        return Err(AppError::NotFound(
            "A split was not found. It may have been removed".to_string(),
        ));
    }
    let by_guid: HashMap<&str, &(String, String, Option<String>, i64)> =
        rows.iter().map(|row| (row.0.as_str(), row)).collect();
    let mut pending = Vec::with_capacity(deduped.len());
    for (guid, want) in &deduped {
        let row = by_guid[guid.as_str()];
        if row.1 != account_guid {
            return Err(AppError::Validation(format!(
                "Split {guid} does not belong to this account"
            )));
        }
        if row.2.as_deref() == Some("y") {
            return Err(AppError::Validation(
                "Reconciled splits are locked here. Head back to reconcile to change them"
                    .to_string(),
            ));
        }
        if row.3 == 0 {
            return Err(AppError::Validation(
                "That split is dated after the statement. Pick a later statement date first"
                    .to_string(),
            ));
        }
        let have = row.2.clone().unwrap_or_else(|| "n".to_string());
        if have != *want {
            pending.push((guid.clone(), want.clone()));
        }
    }
    Ok(pending)
}

/// Apply validated `(split_guid, state)` pairs. Caller owns the transaction:
/// `mark` wraps this in its own `with_tx_err`, `finish` reuses the one that
/// also checks the balance and promotes.
fn apply_split_updates(conn: &Connection, pending: &[(String, String)]) -> Result<(), AppError> {
    if pending.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached("UPDATE splits SET reconcile_state = ?1 WHERE guid = ?2")?;
    for (guid, want) in pending {
        stmt.execute(params![want, guid])?;
    }
    Ok(())
}

/// Last reconciled day for an account with no finished batch: its `'y'`
/// splits were reconciled outside Spendo (e.g. an imported book).
/// Display only; those statements can't be reopened. Truncated to the day
/// because imported books carry `HH:MM:SS`.
fn unbatched_last_reconciled_date(
    conn: &Connection,
    account_guid: &str,
) -> Result<Option<String>, AppError> {
    let query = format!(
        "SELECT substr(MAX(t.post_date), 1, 10) FROM splits s
         JOIN transactions t ON t.guid = s.tx_guid
         WHERE s.account_guid = ?1 AND COALESCE(s.reconcile_state, 'n') = 'y' AND {}",
        utils::VISIBLE_TX_FILTER
    );
    let date = conn
        .prepare_cached(&query)?
        .query_row(params![account_guid], |row| row.get(0))?;
    Ok(date)
}

/// Whether `account_type` is one the reconcile page accepts (placeholders
/// aside), for callers outside this module.
pub(crate) fn is_reconcilable_type(account_type: &str) -> bool {
    RECONCILABLE_TYPES.contains(&account_type)
}

/// Signed display total (credit-normal accounts negated) of the account's
/// cleared and reconciled splits in the visibility window, in its commodity.
pub(crate) fn cleared_balance(conn: &Connection, account_guid: &str) -> Result<Units, AppError> {
    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let query = if utils::has_future_transactions(conn)? {
        format!(
            "SELECT COALESCE(SUM({signed}), 0)
             FROM splits s
             JOIN transactions t ON t.guid = s.tx_guid
             JOIN accounts a ON a.guid = s.account_guid
             WHERE s.account_guid = ?1 AND s.reconcile_state IN ('c', 'y')
               AND {}",
            utils::VISIBLE_TX_FILTER
        )
    } else {
        format!(
            "SELECT COALESCE(SUM({signed}), 0)
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             WHERE s.account_guid = ?1 AND s.reconcile_state IN ('c', 'y')"
        )
    };
    let total = conn
        .prepare_cached(&query)?
        .query_row(params![account_guid], |row| row.get(0))?;
    Ok(total)
}

/// Through date of the account's latest finished batch, else the day of its
/// latest split reconciled outside Spendo; `None` when never reconciled.
/// The same date `fetch_reconcile_info` reports.
pub(crate) fn last_reconciled_date(
    conn: &Connection,
    account_guid: &str,
) -> Result<Option<String>, AppError> {
    match latest_batch_row(conn, account_guid)? {
        Some((_, through, _)) => Ok(Some(through)),
        None => unbatched_last_reconciled_date(conn, account_guid),
    }
}

/// Latest finished batch for an account:
/// `(batch_guid, through_date, previous_through_date)`. Ordered by finish time
/// with rowid as the tie-break so same-instant batches keep insertion order.
fn latest_batch_row(
    conn: &Connection,
    account_guid: &str,
) -> Result<Option<(String, String, Option<String>)>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT b.guid, b.through_date,
                (SELECT p.through_date FROM reconcile_batches p
                 WHERE p.account_guid = b.account_guid
                   AND (p.finished_at < b.finished_at
                        OR (p.finished_at = b.finished_at AND p.rowid < b.rowid))
                 ORDER BY p.finished_at DESC, p.rowid DESC LIMIT 1)
         FROM reconcile_batches b
         WHERE b.account_guid = ?1
         ORDER BY b.finished_at DESC, b.rowid DESC
         LIMIT 1",
    )?;
    let row = stmt
        .query_row(params![account_guid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    Ok(row)
}

/// `'y'` split guids belonging to a persisted batch; splits that were deleted
/// or already demoted are skipped.
fn batch_split_guids(conn: &Connection, batch_guid: &str) -> Result<Vec<String>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT k.split_guid FROM reconcile_batch_splits k
         JOIN splits s ON s.guid = k.split_guid
         WHERE k.batch_guid = ?1 AND COALESCE(s.reconcile_state, 'n') = 'y'
         ORDER BY k.split_guid",
    )?;
    let guids = stmt
        .query_map(params![batch_guid], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(guids)
}

/// Counter-account labels for each candidate's transaction: distinct
/// descriptions (falling back to names) of splits outside the reconciled
/// account, largest magnitude first (mirrors the ledger's counter column).
fn attach_counter_accounts(
    conn: &Connection,
    account_guid: &str,
    candidates: &mut [ReconcileCandidate],
) -> Result<(), AppError> {
    if candidates.is_empty() {
        return Ok(());
    }
    let mut tx_guids: Vec<String> = Vec::new();
    let mut seen_tx: HashSet<&str> = HashSet::new();
    for c in candidates.iter() {
        if seen_tx.insert(c.tx_guid.as_str()) {
            tx_guids.push(c.tx_guid.clone());
        }
    }
    let mut labels_by_tx: HashMap<String, Vec<String>> = HashMap::new();
    let mut seen_accounts: HashMap<String, HashSet<String>> = HashMap::new();
    for chunk in tx_guids.chunks(sql::MAX_IN_PARAMS) {
        let mut stmt = conn.prepare(&format!(
            "SELECT s.tx_guid, s.account_guid, COALESCE(a.description, a.name)
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             WHERE s.tx_guid IN ({})
             ORDER BY s.tx_guid, ABS(s.value_units) DESC, s.guid ASC",
            sql::in_clause(chunk.len())
        ))?;
        let rows = stmt
            .query_map(sql::string_param_refs(chunk).as_slice(), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (tx_guid, split_account_guid, label) in rows {
            if split_account_guid == account_guid {
                continue;
            }
            let accounts = seen_accounts.entry(tx_guid.clone()).or_default();
            if accounts.insert(split_account_guid) {
                labels_by_tx.entry(tx_guid).or_default().push(label);
            }
        }
    }
    for c in candidates.iter_mut() {
        if let Some(labels) = labels_by_tx.get(&c.tx_guid) {
            c.counter_accounts = labels.clone();
        }
    }
    Ok(())
}

pub(crate) fn batch_split_count(conn: &Connection, batch_guid: &str) -> Result<i64, AppError> {
    Ok(conn
        .prepare_cached("SELECT COUNT(*) FROM reconcile_batch_splits WHERE batch_guid = ?1")?
        .query_row([batch_guid], |row| row.get(0))?)
}

pub(crate) fn fetch_reconcile_info_inner(
    conn: &Connection,
    account_guid: &str,
    statement_date: &str,
) -> Result<ReconcileInfo, AppError> {
    let statement_date = validate_statement_date(statement_date)?;
    let account = load_reconcilable_account(conn, account_guid)?;
    let starting_balance = sum_by_state(conn, account_guid, "y", &statement_date)?;

    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT s.guid, s.tx_guid, t.post_date, t.description, t.num, s.memo,
                {signed} as amount, COALESCE(s.reconcile_state, 'n') as state
         FROM splits s
         JOIN transactions t ON t.guid = s.tx_guid
         JOIN accounts a ON a.guid = s.account_guid
         WHERE s.account_guid = ?1
           AND COALESCE(s.reconcile_state, 'n') IN ('n', 'c')
           AND t.post_date < date(?2, '+1 day')
           AND {}
         ORDER BY t.post_date ASC, s.guid ASC",
        utils::VISIBLE_TX_FILTER
    ))?;
    let mut candidates = stmt
        .query_map(params![account_guid, statement_date], |row| {
            Ok(ReconcileCandidate {
                split_guid: row.get(0)?,
                tx_guid: row.get(1)?,
                post_date: row.get(2)?,
                description: row.get(3)?,
                num: row.get(4)?,
                memo: row.get(5)?,
                amount: row.get(6)?,
                reconcile_state: row.get(7)?,
                counter_accounts: Vec::new(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    attach_counter_accounts(conn, account_guid, &mut candidates)?;

    let (last_reconciled_date, last_reconciled_count) = match latest_batch_row(conn, account_guid)?
    {
        Some((batch_guid, through, _)) => (Some(through), batch_split_count(conn, &batch_guid)?),
        // Nothing to reopen, so the count stays 0 and the UI hides Undo.
        None => (unbatched_last_reconciled_date(conn, account_guid)?, 0),
    };

    Ok(ReconcileInfo {
        account_guid: account_guid.to_string(),
        account_name: account.name,
        account_description: account.description,
        account_type: account.account_type,
        commodity: account.commodity,
        statement_date,
        starting_balance,
        candidates,
        last_reconciled_date,
        last_reconciled_count,
    })
}

fn mark_reconcile_splits_inner(
    conn: &Connection,
    input: MarkReconcileInput,
) -> Result<MarkReconcileResult, AppError> {
    let statement_date = validate_statement_date(&input.statement_date)?;
    // Validate the target is a real, reconcilable account before touching rows.
    load_reconcilable_account(conn, &input.account_guid)?;
    if input.updates.is_empty() {
        return Err(AppError::Validation(
            "Nothing changed yet. Tick something off first".to_string(),
        ));
    }
    let pending =
        pending_split_updates(conn, &input.account_guid, &statement_date, &input.updates)?;
    if pending.is_empty() {
        return Ok(MarkReconcileResult { updated: 0 });
    }
    let updated = pending.len() as i64;
    with_tx_err(conn, || -> Result<(), AppError> {
        apply_split_updates(conn, &pending)?;
        Ok(())
    })?;
    Ok(MarkReconcileResult { updated })
}

fn cleared_split_guids(
    conn: &Connection,
    account_guid: &str,
    statement_date: &str,
) -> Result<Vec<String>, AppError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT s.guid FROM splits s
         JOIN transactions t ON t.guid = s.tx_guid
         WHERE s.account_guid = ?1 AND COALESCE(s.reconcile_state, 'n') = 'c'
           AND t.post_date < date(?2, '+1 day')
           AND {}",
        utils::VISIBLE_TX_FILTER
    ))?;
    let guids = stmt
        .query_map(params![account_guid, statement_date], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(guids)
}

fn finish_reconciliation_inner(
    conn: &Connection,
    input: FinishReconcileInput,
    statement_files: Vec<PreparedAttachment>,
) -> Result<FinishReconcileResult, AppError> {
    if input.ending_balance.raw().unsigned_abs() > (MAX_ENDING_BALANCE * Units::SCALE) as u64 {
        return Err(AppError::Validation(
            "That ending balance is huge. Keep it under 1,000,000,000".to_string(),
        ));
    }
    let statement_date = validate_statement_date(&input.statement_date)?;
    // Validate the target is a real, reconcilable account before touching rows.
    load_reconcilable_account(conn, &input.account_guid)?;
    // Validated up front; applied inside the transaction below so an
    // out-of-balance statement leaves the saved marks untouched.
    let pending =
        pending_split_updates(conn, &input.account_guid, &statement_date, &input.updates)?;

    with_tx_err(conn, || -> Result<FinishReconcileResult, AppError> {
        apply_split_updates(conn, &pending)?;

        let starting_balance = sum_by_state(conn, &input.account_guid, "y", &statement_date)?;
        let cleared_total = sum_by_state(conn, &input.account_guid, "c", &statement_date)?;
        let diff = input.ending_balance - (starting_balance + cleared_total);
        if !diff.is_zero() {
            return Err(AppError::Validation(format!(
                "Out of balance by {diff}. Tick off what cleared the bank until it hits zero"
            )));
        }
        let guids = cleared_split_guids(conn, &input.account_guid, &statement_date)?;
        if guids.is_empty() {
            return Err(AppError::Validation(
                "Nothing ticked off yet. Mark what cleared first".to_string(),
            ));
        }
        let reconciled_count = guids.len() as i64;

        // Persist the batch membership before promoting: "Undo last statement"
        // reopens exactly these splits, even ones dated before the previous
        // batch's last transaction.
        let batch_guid = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                batch_guid,
                input.account_guid,
                utils::iso_now(),
                statement_date
            ],
        )?;
        let mut insert_batch_split = conn.prepare_cached(
            "INSERT INTO reconcile_batch_splits (batch_guid, split_guid) VALUES (?1, ?2)",
        )?;
        let mut promote_split =
            conn.prepare_cached("UPDATE splits SET reconcile_state = 'y' WHERE guid = ?1")?;
        for guid in &guids {
            insert_batch_split.execute(params![batch_guid, guid])?;
            promote_split.execute(params![guid])?;
        }
        let statement_file_count = crate::statement_files::attach_to_new_batch(
            conn,
            &input.account_guid,
            &batch_guid,
            statement_files,
        )?;

        Ok(FinishReconcileResult {
            reconciled_count,
            starting_balance,
            ending_balance: input.ending_balance,
            statement_file_count,
        })
    })
}

fn reopen_last_reconciliation_inner(
    conn: &Connection,
    account_guid: &str,
) -> Result<ReopenReconcileResult, AppError> {
    load_reconcilable_account(conn, account_guid)?;

    // Only batches finished here are reopened: they carry exactly the splits
    // the Finish promoted and the preceding batch's through date.
    let nothing = || {
        AppError::Validation(
            "Nothing to undo. Only statements finished in Spendo can be reopened".to_string(),
        )
    };
    let (batch_guid, through_date, from_date) =
        latest_batch_row(conn, account_guid)?.ok_or_else(nothing)?;
    let guids = batch_split_guids(conn, &batch_guid)?;
    if guids.is_empty() {
        // Membership lost (e.g. its transactions were swept): drop the empty batch.
        conn.execute(
            "DELETE FROM reconcile_batches WHERE guid = ?1",
            params![batch_guid],
        )?;
        return Err(nothing());
    }
    let reopened_count = guids.len() as i64;
    with_tx_err(conn, || -> Result<(), AppError> {
        let mut demote_split =
            conn.prepare_cached("UPDATE splits SET reconcile_state = 'c' WHERE guid = ?1")?;
        for guid in &guids {
            demote_split.execute(params![guid])?;
        }
        conn.execute(
            "DELETE FROM reconcile_batches WHERE guid = ?1",
            params![batch_guid],
        )?;
        Ok(())
    })?;
    Ok(ReopenReconcileResult {
        reopened_count,
        from_date,
        through_date,
    })
}

pub(crate) fn fetch_reconcile_summaries_inner(
    conn: &Connection,
) -> Result<Vec<ReconcileAccountSummary>, AppError> {
    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let mut summaries: HashMap<String, ReconcileAccountSummary> = HashMap::new();
    {
        // Fold unbatched `'y'` last-reconciled day into the single split scan;
        // persisted batches overwrite `last_reconciled_date` below.
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT s.account_guid,
                    SUM(CASE WHEN COALESCE(s.reconcile_state, 'n') = 'n' THEN 1 ELSE 0 END),
                    SUM(CASE WHEN COALESCE(s.reconcile_state, 'n') = 'c' THEN 1 ELSE 0 END),
                    COALESCE(SUM(CASE WHEN COALESCE(s.reconcile_state, 'n') = 'n' THEN {signed} END), 0),
                    MAX(CASE WHEN s.reconcile_state = 'y' THEN substr(t.post_date, 1, 10) END),
                    {COUNTS_UNCLEARED}
             FROM splits s
             JOIN transactions t ON t.guid = s.tx_guid
             JOIN accounts a ON a.guid = s.account_guid
             WHERE a.placeholder = 0
               AND a.account_type IN ({}, {})
               AND {}
             GROUP BY s.account_guid",
            utils::cash_like_types_sql(),
            utils::liability_types_sql(),
            utils::VISIBLE_TX_FILTER
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Units>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })?;
        for row in rows {
            let (
                account_guid,
                unreconciled_count,
                cleared_count,
                uncleared_total,
                last_reconciled_date,
                counts_uncleared,
            ) = row?;
            summaries.insert(
                account_guid.clone(),
                ReconcileAccountSummary {
                    account_guid,
                    unreconciled_count,
                    cleared_count,
                    uncleared_total,
                    counts_uncleared,
                    last_reconciled_date,
                },
            );
        }
    }
    {
        // Latest persisted batch per account (its through date is already a
        // plain day, unlike possibly-timed transaction dates).
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT b.account_guid, b.through_date
             FROM reconcile_batches b
             JOIN accounts a ON a.guid = b.account_guid
             WHERE a.placeholder = 0
               AND a.account_type IN ({}, {})
               AND b.rowid = (
                   SELECT b2.rowid FROM reconcile_batches b2
                   WHERE b2.account_guid = b.account_guid
                   ORDER BY b2.finished_at DESC, b2.rowid DESC
                   LIMIT 1
               )",
            utils::cash_like_types_sql(),
            utils::liability_types_sql()
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (account_guid, last) = row?;
            summaries
                .entry(account_guid.clone())
                .or_insert(ReconcileAccountSummary {
                    account_guid,
                    unreconciled_count: 0,
                    cleared_count: 0,
                    uncleared_total: Units::ZERO,
                    counts_uncleared: true,
                    last_reconciled_date: None,
                })
                .last_reconciled_date = Some(last);
        }
    }
    let mut out: Vec<ReconcileAccountSummary> = summaries.into_values().collect();
    out.sort_by(|a, b| a.account_guid.cmp(&b.account_guid));
    Ok(out)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_reconcile_info(
    state: State<'_, AppState>,
    account_guid: String,
    statement_date: String,
) -> Result<ReconcileInfo, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_reconcile_info_inner(conn, &account_guid, &statement_date)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn mark_reconcile_splits(
    state: State<'_, AppState>,
    input: MarkReconcileInput,
) -> Result<MarkReconcileResult, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        mark_reconcile_splits_inner(conn, input)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn finish_reconciliation(
    state: State<'_, AppState>,
    input: FinishReconcileInput,
) -> Result<FinishReconcileResult, AppError> {
    let paths = input.statement_paths.clone();
    let statement_files =
        run_io(move || crate::statement_files::prepare_statement_files(&paths)).await?;
    run_blocking(state.db.clone(), move |conn| {
        finish_reconciliation_inner(conn, input, statement_files)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn reopen_last_reconciliation(
    state: State<'_, AppState>,
    account_guid: String,
) -> Result<ReopenReconcileResult, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        reopen_last_reconciliation_inner(conn, &account_guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_reconcile_summaries(
    state: State<'_, AppState>,
) -> Result<Vec<ReconcileAccountSummary>, AppError> {
    run_read_blocking(state.db.clone(), |conn| {
        fetch_reconcile_summaries_inner(conn)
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
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur'),
                    ('broker', 'Broker', 'STOCK', 'root', 0, 'c-eur'),
                    ('ph', 'Parent', 'BANK', 'root', 1, 'c-eur')",
            [],
        )
        .unwrap();
        conn
    }

    fn add_split(conn: &Connection, tx: &str, date: &str, account: &str, cents: i64, state: &str) {
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
            params![tx, date],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state)
             VALUES (?1, ?2, ?3, ?4 * 100, ?4 * 1000000, ?5)",
            params![format!("s-{tx}"), tx, account, cents, state],
        )
        .unwrap();
    }

    fn seed(conn: &Connection) {
        // y: +100 (Jan), c: -30 (Feb), n: +50 (Mar).
        add_split(conn, "t1", "2024-01-10", "checking", 10_000, "y");
        add_split(conn, "t2", "2024-02-05", "checking", -3_000, "c");
        add_split(conn, "t3", "2024-03-01", "checking", 5_000, "n");
    }

    fn mark(
        conn: &Connection,
        split_guid: &str,
        state: &str,
        statement_date: &str,
    ) -> Result<MarkReconcileResult, AppError> {
        mark_reconcile_splits_inner(
            conn,
            MarkReconcileInput {
                account_guid: "checking".into(),
                statement_date: statement_date.into(),
                updates: vec![SplitStateUpdate {
                    split_guid: split_guid.into(),
                    state: state.into(),
                }],
            },
        )
    }

    fn finish(
        conn: &Connection,
        statement_date: &str,
        ending_balance: f64,
        updates: Vec<SplitStateUpdate>,
    ) -> Result<FinishReconcileResult, AppError> {
        finish_with_files(conn, statement_date, ending_balance, updates, Vec::new())
    }

    fn finish_with_files(
        conn: &Connection,
        statement_date: &str,
        ending_balance: f64,
        updates: Vec<SplitStateUpdate>,
        files: Vec<PreparedAttachment>,
    ) -> Result<FinishReconcileResult, AppError> {
        let ending_balance = Units::from_f64(ending_balance);
        finish_reconciliation_inner(
            conn,
            FinishReconcileInput {
                account_guid: "checking".into(),
                statement_date: statement_date.into(),
                ending_balance,
                updates,
                statement_paths: Vec::new(),
            },
            files,
        )
    }

    fn statement_pdf() -> PreparedAttachment {
        PreparedAttachment {
            filename: "statement.pdf".into(),
            mime_type: "application/pdf",
            data: vec![0x25, 0x50],
        }
    }

    fn statement_files_of(conn: &Connection) -> Vec<(Option<String>, String)> {
        let mut stmt = conn
            .prepare(
                "SELECT batch_guid, filename FROM reconcile_statement_files
                 WHERE account_guid = 'checking' ORDER BY filename",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn latest_batch(conn: &Connection) -> String {
        conn.query_row(
            "SELECT guid FROM reconcile_batches ORDER BY finished_at DESC, rowid DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn finish_keeps_statement_files_with_its_batch_only_when_it_commits() {
        let conn = setup();
        seed(&conn);
        let err =
            finish_with_files(&conn, "2024-02-15", 0.0, vec![], vec![statement_pdf()]).unwrap_err();
        assert!(err.to_string().contains("Out of balance"));
        assert!(statement_files_of(&conn).is_empty());

        let out =
            finish_with_files(&conn, "2024-02-15", 70.0, vec![], vec![statement_pdf()]).unwrap();
        assert_eq!(out.statement_file_count, 1);
        let batch = latest_batch(&conn);
        assert_eq!(
            statement_files_of(&conn),
            vec![(Some(batch), "statement.pdf".to_string())]
        );
    }

    #[test]
    fn undo_keeps_the_statement_file_for_the_next_finish() {
        let conn = setup();
        seed(&conn);
        finish_with_files(&conn, "2024-02-15", 70.0, vec![], vec![statement_pdf()]).unwrap();
        reopen_last_reconciliation_inner(&conn, "checking").unwrap();
        assert_eq!(
            statement_files_of(&conn),
            vec![(None, "statement.pdf".to_string())]
        );

        // Finishing the same statement again takes the file back.
        let out = finish(&conn, "2024-02-15", 70.0, vec![]).unwrap();
        assert_eq!(out.statement_file_count, 1);
        let batch = latest_batch(&conn);
        assert_eq!(
            statement_files_of(&conn),
            vec![(Some(batch), "statement.pdf".to_string())]
        );
    }

    #[test]
    fn info_returns_starting_and_candidates_capped_by_date() {
        let conn = setup();
        seed(&conn);
        let info = fetch_reconcile_info_inner(&conn, "checking", "2024-02-15").expect("info runs");
        assert_eq!(info.starting_balance, Units::new(1_000_000));
        assert_eq!(info.account_name, "Checking");
        // t3 (Mar) is past the statement date.
        assert_eq!(info.candidates.len(), 1);
        assert_eq!(info.candidates[0].split_guid, "s-t2");
        assert_eq!(info.candidates[0].amount, Units::new(-300_000));
        // t1 was reconciled without a batch: dated, but nothing to reopen.
        assert_eq!(info.last_reconciled_date.as_deref(), Some("2024-01-10"));
        assert_eq!(info.last_reconciled_count, 0);
    }

    #[test]
    fn info_rejects_placeholders_investments_and_future_dates() {
        let conn = setup();
        seed(&conn);
        assert!(fetch_reconcile_info_inner(&conn, "ph", "2024-02-15").is_err());
        let err = fetch_reconcile_info_inner(&conn, "broker", "2024-02-15").unwrap_err();
        assert!(err.to_string().contains("cash-like"));
        assert!(fetch_reconcile_info_inner(&conn, "checking", "2999-01-01").is_err());
        assert!(fetch_reconcile_info_inner(&conn, "nope", "2024-02-15").is_err());
    }

    #[test]
    fn info_attaches_counter_accounts() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('groceries', 'Groceries', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t9', '2024-03-02')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state)
             VALUES ('s-t9a', 't9', 'checking', -100000, -1000000000, 'n'),
                    ('s-t9b', 't9', 'groceries', 100000, 1000000000, 'n')",
            [],
        )
        .unwrap();
        let info = fetch_reconcile_info_inner(&conn, "checking", "2024-03-31").unwrap();
        let candidate = info.candidates.iter().find(|c| c.tx_guid == "t9").unwrap();
        assert_eq!(candidate.counter_accounts, vec!["Groceries".to_string()]);
    }

    #[test]
    fn mark_flips_n_to_c() {
        let conn = setup();
        seed(&conn);
        let out = mark(&conn, "s-t3", "c", "2024-03-31").expect("mark runs");
        assert_eq!(out.updated, 1);
        let state: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t3'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "c");
    }

    #[test]
    fn mark_rejects_y_foreign_and_after_statement_splits() {
        let conn = setup();
        seed(&conn);
        add_split(&conn, "tx", "2024-02-06", "broker", 1_000, "n");
        let err = mark(&conn, "s-t1", "n", "2024-03-31").unwrap_err();
        assert!(err.to_string().contains("Reconciled"));
        let err = mark(&conn, "s-tx", "c", "2024-03-31").unwrap_err();
        assert!(err.to_string().contains("does not belong"));
        // t3 is dated after a February statement.
        let err = mark(&conn, "s-t3", "c", "2024-02-15").unwrap_err();
        assert!(err.to_string().contains("after the statement"));
    }

    #[test]
    fn finish_promotes_cleared_only_when_balanced() {
        let conn = setup();
        seed(&conn);
        // Starting 100 + cleared -30 = 70.
        let err = finish(&conn, "2024-02-15", 0.0, vec![]).unwrap_err();
        assert!(err.to_string().contains("Out of balance"));

        let out = finish(&conn, "2024-02-15", 70.0, vec![]).expect("finish runs");
        assert_eq!(out.reconciled_count, 1);
        let state: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "y");
        // The untouched 'n' split stays new.
        let state: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t3'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "n");
    }

    #[test]
    fn finish_requires_an_exact_match() {
        let conn = setup();
        // 0.1 + 0.2 cleared on a 1/10000 denominator: exactly 0.3, no float drift.
        for (tx, num) in [("f1", 1_000), ("f2", 2_000)] {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, '2024-01-10')",
                params![tx],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state)
                 VALUES (?1, ?2, 'checking', ?3, ?3 * 10000, 'c')",
                params![format!("s-{tx}"), tx, num],
            )
            .unwrap();
        }
        // A sub-cent difference used to fall inside the old half-cent tolerance.
        let err = finish(&conn, "2024-01-31", 0.3001, vec![]).unwrap_err();
        assert!(
            err.to_string().contains("Out of balance by 0.0001"),
            "{err}"
        );
        let out = finish(&conn, "2024-01-31", 0.3, vec![]).expect("exact match finishes");
        assert_eq!(out.ending_balance, Units::new(3_000));
        assert_eq!(out.reconciled_count, 2);
    }

    #[test]
    fn finish_applies_pending_updates_atomically() {
        let conn = setup();
        seed(&conn);
        // 100 - 30 + 50 = 120 with s-t3 cleared in the same call.
        let out = finish(
            &conn,
            "2024-03-31",
            120.0,
            vec![SplitStateUpdate {
                split_guid: "s-t3".into(),
                state: "c".into(),
            }],
        )
        .expect("finish runs");
        assert_eq!(out.reconciled_count, 2);
        let state: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t3'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "y");
    }

    #[test]
    fn finish_rolls_back_pending_updates_when_out_of_balance() {
        let conn = setup();
        seed(&conn);
        let err = finish(
            &conn,
            "2024-03-31",
            0.0,
            vec![SplitStateUpdate {
                split_guid: "s-t3".into(),
                state: "c".into(),
            }],
        )
        .unwrap_err();
        assert!(err.to_string().contains("Out of balance"));
        // The update was applied inside the rolled-back transaction.
        let state: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t3'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "n");
    }

    #[test]
    fn reopen_reopens_a_retroactive_batch_not_the_date_latest() {
        let conn = setup();
        add_split(&conn, "t-jan", "2024-01-10", "checking", 10_000, "n");
        add_split(&conn, "t-feb", "2024-02-10", "checking", -3_000, "n");

        // February statement first: only the February split clears (-30).
        let out = finish(
            &conn,
            "2024-02-29",
            -30.0,
            vec![SplitStateUpdate {
                split_guid: "s-t-feb".into(),
                state: "c".into(),
            }],
        )
        .unwrap();
        assert_eq!(out.reconciled_count, 1);

        // Much later, the older January split is cleared on its own statement.
        let out = finish(
            &conn,
            "2024-01-31",
            100.0,
            vec![SplitStateUpdate {
                split_guid: "s-t-jan".into(),
                state: "c".into(),
            }],
        )
        .unwrap();
        assert_eq!(out.reconciled_count, 1);

        // Undo reopens the January batch (the last Finish), not the February
        // one merely because it has the latest transaction date.
        let out = reopen_last_reconciliation_inner(&conn, "checking").unwrap();
        assert_eq!(out.reopened_count, 1);
        assert_eq!(out.through_date, "2024-01-31");
        assert_eq!(out.from_date.as_deref(), Some("2024-02-29"));

        let jan: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t-jan'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let feb: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t-feb'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(jan, "c");
        assert_eq!(feb, "y");
    }

    #[test]
    fn summaries_use_the_finished_batch_through_date() {
        let conn = setup();
        add_split(
            &conn,
            "t-jan",
            "2024-01-10 09:30:00",
            "checking",
            10_000,
            "n",
        );
        finish(
            &conn,
            "2024-01-31",
            100.0,
            vec![SplitStateUpdate {
                split_guid: "s-t-jan".into(),
                state: "c".into(),
            }],
        )
        .unwrap();

        let summaries = fetch_reconcile_summaries_inner(&conn).unwrap();
        let checking = summaries
            .iter()
            .find(|s| s.account_guid == "checking")
            .unwrap();
        // Batch through date, not the timed transaction date.
        assert_eq!(checking.last_reconciled_date.as_deref(), Some("2024-01-31"));
    }

    #[test]
    fn reopen_ignores_splits_reconciled_outside_a_batch() {
        let conn = setup();
        seed(&conn);
        let err = reopen_last_reconciliation_inner(&conn, "checking").unwrap_err();
        assert!(err.to_string().contains("Nothing to undo"));
        let kept: String = conn
            .query_row(
                "SELECT reconcile_state FROM splits WHERE guid = 's-t1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, "y");
    }

    #[test]
    fn summaries_report_counts_and_last_reconciled() {
        let conn = setup();
        seed(&conn);
        add_split(&conn, "t4", "2024-03-15", "checking", 2_000, "y");
        let rows = fetch_reconcile_summaries_inner(&conn).expect("summaries run");
        let checking = rows.iter().find(|r| r.account_guid == "checking").unwrap();
        assert_eq!(checking.unreconciled_count, 1);
        assert_eq!(checking.cleared_count, 1);
        assert_eq!(checking.uncleared_total, Units::new(500_000));
        assert_eq!(checking.last_reconciled_date.as_deref(), Some("2024-03-15"));
        // Investment accounts are never reconciled.
        assert!(rows.iter().all(|r| r.account_guid != "broker"));
    }

    #[test]
    fn asset_accounts_count_as_uncleared_once_reconciled() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('laptop', 'Laptop', 'ASSET', 'root', 0, 'c-eur'),
                    ('savings', 'Savings', 'ASSET', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        add_split(&conn, "t-bank", "2024-01-10", "checking", 1_000, "n");
        // Reconciled outside Spendo: no batch, so still not counted.
        add_split(&conn, "t-buy", "2024-01-10", "laptop", 120_000, "y");
        add_split(&conn, "t-wear", "2024-02-10", "laptop", -1_250, "n");
        add_split(&conn, "t-save", "2024-02-10", "savings", 5_000, "n");
        conn.execute(
            "INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date)
             VALUES ('b1', 'savings', '2024-02-01T00:00:00Z', '2024-01-31')",
            [],
        )
        .unwrap();

        let rows = fetch_reconcile_summaries_inner(&conn).unwrap();
        let counts = |guid: &str| {
            let row = rows.iter().find(|r| r.account_guid == guid).unwrap();
            (row.unreconciled_count, row.counts_uncleared)
        };
        assert_eq!(counts("checking"), (1, true));
        assert_eq!(counts("laptop"), (1, false));
        assert_eq!(counts("savings"), (1, true));
    }

    #[test]
    fn credit_normal_amounts_negate_in_starting_balance() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('card', 'Card', 'CREDIT', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        // A 40 spend on a credit card stores +40 raw but reads as -40.
        add_split(&conn, "tc", "2024-01-10", "card", 4_000, "y");
        let info = fetch_reconcile_info_inner(&conn, "card", "2024-02-01").expect("info runs");
        assert_eq!(info.starting_balance, Units::new(-400_000));
    }

    #[test]
    fn reconcilable_types_match_utils_sets() {
        // `RECONCILABLE_TYPES` must stay the union of `CASH_LIKE_TYPES` and
        // `LIABILITY_TYPES` (see also `isReconcilable` in
        // `src/lib/features/reconcile/math.ts`).
        use crate::utils::{CASH_LIKE_TYPES, LIABILITY_TYPES};
        let mut actual = RECONCILABLE_TYPES.to_vec();
        actual.sort_unstable();
        let mut expected: Vec<&str> = CASH_LIKE_TYPES
            .iter()
            .chain(LIABILITY_TYPES.iter())
            .copied()
            .collect();
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }

    #[test]
    fn multi_split_same_account_candidates_all_receive_counter_accounts() {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('groceries', 'Groceries', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-multi', '2024-03-02')",
            [],
        )
        .unwrap();
        // Two splits in the reconciled account (`checking`) within the same tx.
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state)
             VALUES ('s-m1', 't-multi', 'checking', -40000, -400000000, 'n'),
                    ('s-m2', 't-multi', 'checking', -60000, -600000000, 'n'),
                    ('s-m3', 't-multi', 'groceries', 100000, 1000000000, 'n')",
            [],
        )
        .unwrap();

        let info = fetch_reconcile_info_inner(&conn, "checking", "2024-03-31").unwrap();
        let multi: Vec<&ReconcileCandidate> = info
            .candidates
            .iter()
            .filter(|c| c.tx_guid == "t-multi")
            .collect();
        assert_eq!(multi.len(), 2);
        for c in multi {
            assert_eq!(c.counter_accounts, vec!["Groceries".to_string()]);
        }
    }

    #[test]
    fn finish_rejects_i64_min_ending_balance_without_overflow() {
        let conn = setup();
        seed(&conn);
        let err = finish_reconciliation_inner(
            &conn,
            FinishReconcileInput {
                account_guid: "checking".into(),
                statement_date: "2024-02-15".into(),
                ending_balance: Units::new(i64::MIN),
                updates: vec![],
                statement_paths: vec![],
            },
            vec![],
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
        assert!(err.to_string().contains("ending balance is huge"), "{err}");
    }
}
