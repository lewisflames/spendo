use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::{with_tx_err, AppError};
use crate::payees;
use crate::tags;
use crate::units::{Quantity, Units};
use crate::utils::{self, opt_text};

use super::{SplitInput, TxInput};

/// Validate `YYYY-MM-DD`, reject empty/malformed and dates after `today`
/// (hard-block preserves the `VISIBLE_TX_FILTER` invariant: manually created
/// rows are always visible in balances immediately). Bulk callers hoist
/// `today` once instead of calling `Local::now()` per row.
pub(crate) fn validate_post_date_with_today(
    post_date: &str,
    today: &str,
) -> Result<String, AppError> {
    let trimmed = post_date.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Pick a date for this transaction".to_string(),
        ));
    }
    let normalized = utils::validate_iso_date(trimmed)?;
    if normalized.as_str() > today {
        return Err(AppError::Validation(
            "Future dates stay out of balances. Use today or earlier".to_string(),
        ));
    }
    Ok(normalized)
}

fn validate_post_date(post_date: &str) -> Result<String, AppError> {
    // Local "today" so users east of UTC can post their current day (matches
    // the frontend's `todayStr` and the visibility window).
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    validate_post_date_with_today(post_date, &today)
}

/// Largest whole amount a split may hold.
const MAX_SPLIT_AMOUNT: i64 = 1_000_000_000;

/// A split amount checked for size, the only thing left to validate now that
/// amounts arrive as exact [`Units`].
pub(crate) fn split_units(amount: Units) -> Result<Units, AppError> {
    if amount.raw().unsigned_abs() > (MAX_SPLIT_AMOUNT * Units::SCALE) as u64 {
        return Err(AppError::Validation(
            "That split amount is huge. Keep it under 1,000,000,000".to_string(),
        ));
    }
    Ok(amount)
}

/// The quantity a split stores: the one entered, or its amount. An entered
/// quantity stays within [`Quantity::MAX_ABS`], which the frontend carries
/// exactly; one derived from the amount is bounded by the amount's limit and
/// never crosses IPC (see [`super::SplitDetail::quantity`]).
fn split_input_quantity(s: &SplitInput) -> Result<Quantity, AppError> {
    match s.quantity {
        Some(qty) if !qty.in_range() => Err(AppError::Validation(
            "That quantity is huge. Keep it under 90,000,000".to_string(),
        )),
        Some(qty) => Ok(qty),
        None => Ok(Quantity::from_units(s.amount)),
    }
}

/// Shared validation for create/update: ≥2 splits, accounts exist and are not
/// placeholders, finite amounts, zero-sum balance. Returns the normalized
/// post-date string.
/// Full manual validation including the future-date block. `pub(crate)` for
/// `schedules.rs`: posting a due occurrence must pass the same gate as a
/// hand-entered transaction (due dates are always ≤ today by construction).
pub(crate) fn validate_tx_input(conn: &Connection, input: &TxInput) -> Result<String, AppError> {
    let post_date = validate_post_date(&input.post_date)?;
    validate_tx_body(conn, input)?;
    Ok(post_date)
}

/// [`validate_tx_input`] with the account lookup injected, so callers
/// validating several rows can cache account facts.
pub(crate) fn validate_tx_input_with(
    input: &TxInput,
    lookup: &dyn Fn(&str) -> Result<Option<SplitAccountInfo>, AppError>,
) -> Result<String, AppError> {
    let post_date = validate_post_date(&input.post_date)?;
    validate_tx_body_with(input, lookup)?;
    Ok(post_date)
}

/// [`validate_tx_input`] with both `today` and the account lookup injected, so
/// bulk callers (e.g. CSV parsing) never query the clock or DB per row.
pub(crate) fn validate_tx_input_with_today(
    input: &TxInput,
    today: &str,
    lookup: &dyn Fn(&str) -> Result<Option<SplitAccountInfo>, AppError>,
) -> Result<String, AppError> {
    let post_date = validate_post_date_with_today(&input.post_date, today)?;
    validate_tx_body_with(input, lookup)?;
    Ok(post_date)
}

/// The account facts split validation needs. Resolved through a lookup so
/// callers validating many rows (CSV preview) can cache it.
#[derive(Debug, Clone)]
pub(crate) struct SplitAccountInfo {
    pub placeholder: i64,
    pub account_type: String,
}

/// DB-backed account lookup for [`validate_tx_body_with`].
pub(crate) fn account_info_lookup(
    conn: &Connection,
    guid: &str,
) -> Result<Option<SplitAccountInfo>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT COALESCE(placeholder, 0), account_type FROM accounts WHERE guid = ?1",
    )?;
    stmt.query_row(params![guid], |row| {
        Ok(SplitAccountInfo {
            placeholder: row.get(0)?,
            account_type: row.get(1)?,
        })
    })
    .optional()
    .map_err(AppError::from)
}

/// Body-only half of [`validate_tx_input`] (no post-date check): schedule
/// templates reuse it because a template is future intent, not a posting.
/// `pub(crate)` for `schedules.rs`; the post path re-validates with the full
/// date-aware check at posting time.
pub(crate) fn validate_tx_body(conn: &Connection, input: &TxInput) -> Result<(), AppError> {
    validate_tx_body_with(input, &|guid| account_info_lookup(conn, guid))
}

/// [`validate_tx_body`] with the account lookup injected: identical rules,
/// callable without a live destination row (import preview).
pub(crate) fn validate_tx_body_with(
    input: &TxInput,
    lookup: &dyn Fn(&str) -> Result<Option<SplitAccountInfo>, AppError>,
) -> Result<(), AppError> {
    if input.splits.len() < 2 {
        return Err(AppError::Validation(
            "A transaction needs at least two splits so both sides balance".to_string(),
        ));
    }
    if input.splits.len() > 50 {
        return Err(AppError::Validation(
            "Keep it to 50 splits or fewer".to_string(),
        ));
    }
    let mut sum = Units::ZERO;
    for (i, s) in input.splits.iter().enumerate() {
        let n = i + 1;
        if s.account_guid.trim().is_empty() {
            return Err(AppError::Validation(format!(
                "Split {n}: choose an account"
            )));
        }
        let account = lookup(s.account_guid.trim())?;
        let Some(SplitAccountInfo {
            placeholder,
            account_type,
        }) = account
        else {
            return Err(AppError::NotFound(format!(
                "Split {n}: account not found. It may have been removed"
            )));
        };
        // The internal ROOT is not a real account: posting to it corrupts the
        // balance-sheet identity (the picker never offers it).
        if account_type == "ROOT" {
            return Err(AppError::Validation(format!(
                "Split {n}: the root account just holds everything together. Pick one below it"
            )));
        }
        if placeholder != 0 {
            return Err(AppError::Validation(format!(
                "Split {n}: placeholder accounts just group things. Pick a real one"
            )));
        }
        // Balance on the stored integers, so what passes here sums to exactly
        // zero on disk.
        sum += split_units(s.amount).map_err(|e| prefix_split(n, e))?;
        split_input_quantity(s).map_err(|e| prefix_split(n, e))?;
        if let Some(ref memo) = s.memo {
            if memo.len() > 500 {
                return Err(AppError::Validation(format!(
                    "Split {n}: keep the memo under 500 characters"
                )));
            }
        }
    }
    if !sum.is_zero() {
        return Err(AppError::Validation(format!(
            "Splits are out of balance by {sum}. Debits should equal credits"
        )));
    }
    if let Some(ref d) = input.description {
        if d.len() > 500 {
            return Err(AppError::Validation(
                "Keep the description under 500 characters".to_string(),
            ));
        }
    }
    if let Some(ref n) = input.num {
        if n.len() > 100 {
            return Err(AppError::Validation(
                "Keep the number under 100 characters".to_string(),
            ));
        }
    }
    if let Some(ref n) = input.notes {
        if n.len() > 2000 {
            return Err(AppError::Validation(
                "Keep notes under 2000 characters".to_string(),
            ));
        }
    }

    Ok(())
}

/// Name the split a validation error is about.
fn prefix_split(n: usize, e: AppError) -> AppError {
    match e {
        AppError::Validation(msg) => {
            let mut chars = msg.chars();
            let first = chars
                .next()
                .map(|c| c.to_lowercase().to_string())
                .unwrap_or_default();
            AppError::Validation(format!("Split {n}: {first}{}", chars.as_str()))
        }
        other => other,
    }
}

/// A split's amounts as stored: `(value_units, quantity_units)`.
type StoredAmounts = (Units, Quantity);

/// Check every leg's amounts and require the values to sum to zero.
/// `validate_tx_body_with` already checks the same integers; this guards
/// callers that skip it.
fn stored_amounts(splits: &[SplitInput]) -> Result<Vec<StoredAmounts>, AppError> {
    let converted: Vec<StoredAmounts> = splits
        .iter()
        .map(|s| {
            let value = split_units(s.amount)?;
            let qty = split_input_quantity(s)?;
            Ok((value, qty))
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    if converted.len() > 1 {
        let sum: Units = converted.iter().map(|(value, _)| *value).sum();
        if !sum.is_zero() {
            return Err(AppError::Validation(
                "Splits are out of balance. Debits should equal credits".to_string(),
            ));
        }
    }
    Ok(converted)
}

/// Insert already converted splits as new `'n'` rows; returns their GUIDs.
fn insert_converted_splits(
    conn: &Connection,
    tx_guid: &str,
    splits: &[(&SplitInput, StoredAmounts)],
) -> Result<Vec<String>, AppError> {
    // One prepared statement reused for every split (and across calls through
    // the connection-level cache), instead of re-preparing per leg.
    let mut insert = conn.prepare_cached(
        "INSERT INTO splits
              (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state, memo)
              VALUES (?1, ?2, ?3, ?4, ?5, 'n', ?6)",
    )?;
    let mut guids = Vec::with_capacity(splits.len());
    for (s, (value, quantity)) in splits {
        let split_guid = uuid::Uuid::new_v4().to_string();
        insert.execute(params![
            split_guid,
            tx_guid,
            s.account_guid,
            value,
            quantity,
            opt_text(&s.memo),
        ])?;
        guids.push(split_guid);
    }
    Ok(guids)
}

/// `pub(crate)` for `schedules.rs` (posting a due occurrence reuses the exact
/// manual-entry split encoding: exact units, `'n'` reconcile state).
pub(crate) fn insert_split_rows(
    conn: &Connection,
    tx_guid: &str,
    splits: &[SplitInput],
) -> Result<Vec<String>, AppError> {
    let converted = stored_amounts(splits)?;
    let rows: Vec<_> = splits.iter().zip(converted).collect();
    insert_converted_splits(conn, tx_guid, &rows)
}

/// Deleting a cleared/reconciled transaction needs the user's confirmation:
/// those transitions belong to the reconcile workflow.
fn reject_when_reconciled(conn: &Connection, tx_guid: &str, action: &str) -> Result<(), AppError> {
    let locked: i64 = conn
        .prepare_cached(
            "SELECT COUNT(*) FROM splits
             WHERE tx_guid = ?1 AND reconcile_state IN ('c', 'y')",
        )?
        .query_row(params![tx_guid], |row| row.get(0))?;
    if locked > 0 {
        return Err(AppError::Validation(format!(
            "Cannot {action}. This transaction has cleared or reconciled splits. Unreconcile it first"
        )));
    }
    Ok(())
}

/// A split of the transaction being edited, as stored.
pub(super) struct StoredSplit {
    pub(super) guid: String,
    pub(super) account_guid: String,
    amounts: StoredAmounts,
    memo: Option<String>,
    locked: bool,
}

pub(super) fn stored_splits(
    conn: &Connection,
    tx_guid: &str,
) -> Result<Vec<StoredSplit>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT guid, account_guid, value_units, quantity_units,
                memo, COALESCE(reconcile_state IN ('c', 'y'), 0)
         FROM splits WHERE tx_guid = ?1",
    )?;
    let rows = stmt
        .query_map(params![tx_guid], |row| {
            Ok(StoredSplit {
                guid: row.get(0)?,
                account_guid: row.get(1)?,
                amounts: (row.get(2)?, row.get(3)?),
                memo: row.get(4)?,
                locked: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// What an update does to each split, matched by GUID.
struct SplitPlan<'a> {
    /// Same account and amounts: only the memo may change. Reconcile state and
    /// statement batch stay.
    kept: Vec<(&'a StoredSplit, &'a SplitInput)>,
    /// Account or amounts changed: rewritten and reset to `'n'`.
    changed: Vec<(&'a StoredSplit, &'a SplitInput, StoredAmounts)>,
    added: Vec<(&'a SplitInput, StoredAmounts)>,
    removed: Vec<&'a StoredSplit>,
}

impl SplitPlan<'_> {
    /// Whether the edit removes or resets a cleared or reconciled split.
    fn unreconciles(&self) -> bool {
        self.changed.iter().any(|(old, _, _)| old.locked) || self.removed.iter().any(|s| s.locked)
    }
}

fn plan_split_changes<'a>(
    stored: &'a [StoredSplit],
    inputs: &'a [SplitInput],
    amounts: Vec<StoredAmounts>,
) -> SplitPlan<'a> {
    let mut unmatched: HashMap<&str, &StoredSplit> =
        stored.iter().map(|s| (s.guid.as_str(), s)).collect();
    let mut plan = SplitPlan {
        kept: Vec::new(),
        changed: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
    };
    for (input, new_amounts) in inputs.iter().zip(amounts) {
        // Taken out of the map, so a GUID sent twice edits its split once and
        // adds the other rows.
        let old = input.guid.as_deref().and_then(|g| unmatched.remove(g));
        match old {
            Some(old) if old.account_guid == input.account_guid && old.amounts == new_amounts => {
                plan.kept.push((old, input));
            }
            Some(old) => plan.changed.push((old, input, new_amounts)),
            None => plan.added.push((input, new_amounts)),
        }
    }
    plan.removed = stored
        .iter()
        .filter(|s| unmatched.contains_key(s.guid.as_str()))
        .collect();
    plan
}

/// Write `plan`. A header-only edit leaves every split as it is, so a
/// reconciled transaction keeps its state and its statement batch.
fn apply_split_plan(conn: &Connection, tx_guid: &str, plan: &SplitPlan) -> Result<(), AppError> {
    if !plan.removed.is_empty() {
        let mut delete_split = conn.prepare_cached("DELETE FROM splits WHERE guid = ?1")?;
        for old in &plan.removed {
            delete_split.execute(params![old.guid])?;
        }
    }
    if !plan.kept.is_empty() {
        let mut update_memo: Option<rusqlite::CachedStatement<'_>> = None;
        for (old, input) in &plan.kept {
            let memo = opt_text(&input.memo);
            if memo.as_deref() != old.memo.as_deref() {
                let stmt = match update_memo {
                    Some(ref mut s) => s,
                    None => update_memo.insert(
                        conn.prepare_cached("UPDATE splits SET memo = ?1 WHERE guid = ?2")?,
                    ),
                };
                stmt.execute(params![memo, old.guid])?;
            }
        }
    }
    if !plan.changed.is_empty() {
        let mut update_split = conn.prepare_cached(
            "UPDATE splits SET account_guid = ?1, value_units = ?2, quantity_units = ?3,
                    memo = ?4, reconcile_state = 'n'
             WHERE guid = ?5",
        )?;
        let mut delete_batch_link =
            conn.prepare_cached("DELETE FROM reconcile_batch_splits WHERE split_guid = ?1")?;
        for (old, input, (value, quantity)) in &plan.changed {
            update_split.execute(params![
                input.account_guid,
                value,
                quantity,
                opt_text(&input.memo),
                old.guid,
            ])?;
            // No longer what its statement reconciled, so Undo must not reopen it.
            delete_batch_link.execute(params![old.guid])?;
        }
    }
    if !plan.added.is_empty() {
        insert_converted_splits(conn, tx_guid, &plan.added)?;
    }
    Ok(())
}

/// `None` when the caller sent no payee, `Some(None)` to clear it.
fn normalize_payee_input(input: &TxInput) -> Result<Option<Option<String>>, AppError> {
    input
        .payee
        .as_deref()
        .map(payees::normalize_payee_name)
        .transpose()
}

pub(super) fn create_transaction_inner(
    conn: &Connection,
    input: TxInput,
) -> Result<String, AppError> {
    let post_date = validate_tx_input(conn, &input)?;
    let tag_names = tags::normalize_tag_names(input.tags.as_deref().unwrap_or_default())?;
    let payee = normalize_payee_input(&input)?.flatten();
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
        insert_split_rows(conn, &tx_guid, &input.splits)?;
        tags::set_transaction_tags(conn, &tx_guid, &tag_names)?;
        payees::set_transaction_payee(conn, &tx_guid, payee.as_deref())?;
        Ok(tx_guid.clone())
    })
}

pub(super) fn update_transaction_inner(
    conn: &Connection,
    guid: &str,
    input: TxInput,
) -> Result<(), AppError> {
    let post_date = validate_tx_input(conn, &input)?;
    let tag_names = input
        .tags
        .as_deref()
        .map(tags::normalize_tag_names)
        .transpose()?;
    let payee = normalize_payee_input(&input)?;
    let exists: bool = conn
        .query_row(
            "SELECT 1 FROM transactions WHERE guid = ?1",
            params![guid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Err(AppError::NotFound(
            "Transaction not found. It may have been deleted or replaced".to_string(),
        ));
    }
    let amounts = stored_amounts(&input.splits)?;
    let stored = stored_splits(conn, guid)?;
    let plan = plan_split_changes(&stored, &input.splits, amounts);
    // Removing a cleared or reconciled split, or changing its account or
    // amounts, resets it to `'n'`. The edit form confirms that and sets
    // `unreconcile`; callers that skip the confirmation stay blocked.
    if !input.unreconcile && plan.unreconciles() {
        return Err(AppError::Validation(
            "Cannot change the account or amount of a cleared or reconciled split. Unreconcile it first"
                .to_string(),
        ));
    }

    with_tx_err(conn, || {
        conn.execute(
            "UPDATE transactions SET post_date = ?1, description = ?2, num = ?3
             WHERE guid = ?4",
            params![
                post_date,
                opt_text(&input.description),
                opt_text(&input.num),
                guid,
            ],
        )?;
        if input.notes.is_some() {
            conn.execute(
                "UPDATE transactions SET notes = ?1 WHERE guid = ?2",
                params![opt_text(&input.notes), guid],
            )?;
        }
        apply_split_plan(conn, guid, &plan)?;
        if let Some(ref names) = tag_names {
            tags::set_transaction_tags(conn, guid, names)?;
        }
        if let Some(ref name) = payee {
            payees::set_transaction_payee(conn, guid, name.as_deref())?;
        }
        Ok(())
    })
}

pub(super) fn delete_transaction_inner(
    conn: &Connection,
    guid: &str,
    unreconcile: bool,
) -> Result<(), AppError> {
    let exists = conn
        .query_row(
            "SELECT 1 FROM transactions WHERE guid = ?1",
            params![guid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Err(AppError::NotFound(
            "Transaction not found. It may have been deleted or replaced".to_string(),
        ));
    }
    if !unreconcile {
        reject_when_reconciled(conn, guid, "delete")?;
    }

    with_tx_err(conn, || {
        conn.execute("DELETE FROM splits WHERE tx_guid = ?1", params![guid])?;
        conn.execute("DELETE FROM transactions WHERE guid = ?1", params![guid])?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::super::query::fetch_transaction_inner;
    use super::super::test_helpers::*;
    use super::*;

    #[test]
    fn create_balanced_transaction_persists() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).expect("create runs");
        let detail = fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(detail.transaction.splits.len(), 2);
        assert_eq!(detail.transaction.post_date, "2024-03-01");
        let mut amounts: Vec<Units> = detail.transaction.splits.iter().map(|s| s.amount).collect();
        amounts.sort();
        assert_eq!(
            amounts,
            [Units::from_cents(-4_210), Units::from_cents(4_210)]
        );
    }

    #[test]
    fn validate_post_date_accepts_local_today() {
        // Canary: backend "today" must match the frontend's local `todayStr`,
        // not UTC, or users east of UTC cannot enter today's transactions.
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert_eq!(validate_post_date(&today).unwrap(), today);
    }

    /// Regression: the total used an unstable magnitude-only tie-break, so a
    /// balanced purchase could total +42.10 (income-colored) depending on the
    /// order its splits were inserted.
    #[test]
    fn transaction_total_is_deterministic_for_balanced_splits() {
        let conn = setup_two_accounts();

        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        let detail = fetch_transaction_inner(&conn, &guid).unwrap().unwrap();
        assert_eq!(detail.transaction.total_amount, Units::from_cents(-4_210));

        // Same transaction, splits inserted in reverse order: same total sign.
        let mut reversed = balanced_input();
        reversed.splits.reverse();
        let guid2 = create_transaction_inner(&conn, reversed).unwrap();
        let detail2 = fetch_transaction_inner(&conn, &guid2).unwrap().unwrap();
        assert_eq!(detail2.transaction.total_amount, Units::from_cents(-4_210));
    }

    /// Amounts and quantities are stored and read back as the exact integers
    /// the form sent: `0.10 + 0.20` is `0.30`, and 8-decimal share counts
    /// survive up to the largest allowed quantity.
    #[test]
    fn split_amounts_and_quantities_round_trip_exactly() {
        let conn = setup_two_accounts();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('fund', 'Fund', 'MUTUAL', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        let max_quantity = Quantity::new(Quantity::MAX_ABS * Quantity::SCALE - 1);
        let mut input = balanced_input();
        input.splits = vec![
            split("groceries", Units::new(1_000), None),
            split("groceries", Units::new(2_000), None),
            split("fund", Units::new(1), Some(Quantity::new(12_345_678))),
            split("fund", Units::new(1), Some(max_quantity)),
            split("checking", Units::new(-3_002), None),
        ];
        let guid = create_transaction_inner(&conn, input).unwrap();
        let detail = fetch_transaction_inner(&conn, &guid).unwrap().unwrap();
        let mut got: Vec<(String, Units, Option<Quantity>)> = detail
            .transaction
            .splits
            .iter()
            .map(|s| (s.account_guid.clone(), s.amount, s.quantity))
            .collect();
        got.sort();
        let row = |a: &str, units: i64, q| (a.to_string(), Units::new(units), q);
        // Quantities equal to the amount stay off the wire.
        assert_eq!(
            got,
            [
                row("checking", -3_002, None),
                row("fund", 1, Some(Quantity::new(12_345_678))),
                row("fund", 1, Some(max_quantity)),
                row("groceries", 1_000, None),
                row("groceries", 2_000, None),
            ]
        );
        let stored: i64 = conn
            .query_row(
                "SELECT SUM(value_units) FROM splits WHERE tx_guid = ?1 AND account_guid = 'groceries'",
                params![guid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 3_000);
    }

    #[test]
    fn oversized_amounts_and_quantities_are_rejected() {
        let conn = setup_two_accounts();
        let limit = Units::new(1_000_000_000 * Units::SCALE);
        let mut input = balanced_input();
        input.splits = vec![
            split("groceries", limit, None),
            split("checking", -limit, None),
        ];
        assert!(validate_tx_input(&conn, &input).is_ok());

        let over = limit + Units::new(1);
        input.splits = vec![
            split("groceries", over, None),
            split("checking", -over, None),
        ];
        let err = validate_tx_input(&conn, &input).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Split 1: that split amount is huge. Keep it under 1,000,000,000"
        );

        let too_many = Quantity::new(Quantity::MAX_ABS * Quantity::SCALE + 1);
        input.splits = vec![
            split("groceries", Units::new(1), Some(too_many)),
            split("checking", Units::new(-1), None),
        ];
        let err = validate_tx_input(&conn, &input).unwrap_err();
        assert!(err.to_string().contains("quantity is huge"), "{err}");
        // A quantity derived from a large amount only has the amount's limit.
        input.splits = vec![
            split("groceries", limit, None),
            split("checking", -limit, None),
        ];
        assert!(validate_tx_input(&conn, &input).is_ok());
    }

    #[test]
    fn create_rejects_splits_on_the_root_account() {
        let conn = setup_two_accounts();
        let mut input = balanced_input();
        input.splits[0].account_guid = "root".to_string();
        let err = create_transaction_inner(&conn, input).unwrap_err();
        assert!(
            err.to_string().contains("root account"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn create_rejects_unbalanced_placeholder_future_and_single_split() {
        let conn = setup_two_accounts();
        // Unbalanced.
        let mut bad = balanced_input();
        bad.splits[1].amount = Units::from_cents(4_211);
        assert!(create_transaction_inner(&conn, bad).is_err());
        // Placeholder account.
        let mut bad = balanced_input();
        bad.splits[1].account_guid = "placeholder".to_string();
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("placeholder"));
        // Future date hard-block.
        let mut bad = balanced_input();
        bad.post_date = "2099-01-01".to_string();
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("Future"));
        // Single split.
        let mut bad = balanced_input();
        bad.splits.truncate(1);
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("two splits"));
        // Unknown account.
        let mut bad = balanced_input();
        bad.splits[0].account_guid = "nope".to_string();
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("not found"));
    }

    #[test]
    fn update_replaces_splits_and_delete_removes() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).expect("create runs");
        let mut edited = balanced_input();
        edited.description = Some("Edited".to_string());
        edited.splits[0].amount = Units::from_cents(-1_000);
        edited.splits[1].amount = Units::from_cents(1_000);
        update_transaction_inner(&conn, &guid, edited).expect("update runs");
        let detail = fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(detail.transaction.description.as_deref(), Some("Edited"));
        assert_eq!(detail.transaction.splits.len(), 2);

        delete_transaction_inner(&conn, &guid, false).expect("delete runs");
        assert!(fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .is_none());
    }

    #[test]
    fn reconciled_or_cleared_splits_block_edit_and_delete() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        let set_state = |state: &str| {
            conn.execute("UPDATE splits SET reconcile_state = ?1", params![state])
                .unwrap();
        };

        for state in ["c", "y"] {
            set_state(state);
            let err = update_transaction_inner(&conn, &guid, balanced_input()).unwrap_err();
            assert!(err.to_string().contains("reconcile"), "unexpected: {err}");
            let err = delete_transaction_inner(&conn, &guid, false).unwrap_err();
            assert!(err.to_string().contains("reconcile"), "unexpected: {err}");
        }

        set_state("n");
        update_transaction_inner(&conn, &guid, balanced_input()).expect("unlocked edit runs");
        delete_transaction_inner(&conn, &guid, false).expect("unlocked delete runs");
    }

    #[test]
    fn confirmed_unreconcile_save_resets_split_states() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();

        let mut edited = balanced_input();
        edited.description = Some("Fixed description".to_string());
        edited.unreconcile = true;
        update_transaction_inner(&conn, &guid, edited).expect("confirmed edit runs");

        let detail = fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(
            detail.transaction.description.as_deref(),
            Some("Fixed description")
        );
        for split in &detail.transaction.splits {
            assert_eq!(split.reconcile_state.as_deref(), Some("n"));
        }

        // Delete takes the same confirmation flag.
        conn.execute(
            "UPDATE splits SET reconcile_state = 'c' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();
        delete_transaction_inner(&conn, &guid, true).expect("confirmed delete runs");
    }

    #[test]
    fn failed_confirmed_save_keeps_reconciliation_state() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();

        let mut edited = balanced_input();
        edited.unreconcile = true;
        // Break the balance check so the save fails before writing anything.
        edited.splits[0].amount = Units::from_cents(-100);
        update_transaction_inner(&conn, &guid, edited).unwrap_err();

        let locks: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM splits WHERE tx_guid = ?1 AND reconcile_state = 'y'",
                params![guid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locks, 2);
    }

    /// `(guid, account, value_units, reconcile_state)` per split, ordered by
    /// account.
    fn split_rows(conn: &Connection, tx_guid: &str) -> Vec<(String, String, i64, String)> {
        let mut stmt = conn
            .prepare(
                "SELECT guid, account_guid, value_units, reconcile_state
                 FROM splits WHERE tx_guid = ?1 ORDER BY account_guid",
            )
            .unwrap();
        stmt.query_map(params![tx_guid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// A transaction whose splits a finished statement reconciled.
    fn reconciled_tx(conn: &Connection) -> String {
        let guid = create_transaction_inner(conn, balanced_input()).unwrap();
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date)
             VALUES ('batch', 'checking', '2024-03-31T00:00:00Z', '2024-03-31')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reconcile_batch_splits (batch_guid, split_guid)
             SELECT 'batch', guid FROM splits WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();
        guid
    }

    /// `balanced_input` editing the stored splits (`checking`, `groceries`).
    fn input_for(conn: &Connection, tx_guid: &str) -> TxInput {
        let rows = split_rows(conn, tx_guid);
        let mut input = balanced_input();
        for split in &mut input.splits {
            let row = rows.iter().find(|r| r.1 == split.account_guid).unwrap();
            split.guid = Some(row.0.clone());
        }
        input
    }

    fn batch_links(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM reconcile_batch_splits", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    #[test]
    fn header_only_edit_keeps_reconciled_splits() {
        let conn = setup_two_accounts();
        let guid = reconciled_tx(&conn);
        let before = split_rows(&conn, &guid);

        let mut edited = input_for(&conn, &guid);
        edited.description = Some("Renamed".to_string());
        edited.post_date = "2024-03-02".to_string();
        edited.num = Some("42".to_string());
        edited.payee = Some("Corner shop".to_string());
        edited.tags = Some(vec!["food".to_string()]);
        edited.splits[1].memo = Some("weekly shop".to_string());
        // No `unreconcile`: nothing reconciled changes.
        update_transaction_inner(&conn, &guid, edited).expect("header edit runs");

        assert_eq!(split_rows(&conn, &guid), before);
        assert_eq!(batch_links(&conn), 2);
        let detail = fetch_transaction_inner(&conn, &guid).unwrap().unwrap();
        assert_eq!(detail.transaction.description.as_deref(), Some("Renamed"));
        assert_eq!(detail.transaction.post_date, "2024-03-02");
        let groceries = detail
            .transaction
            .splits
            .iter()
            .find(|s| s.account_guid == "groceries")
            .unwrap();
        assert_eq!(groceries.memo.as_deref(), Some("weekly shop"));
    }

    #[test]
    fn changing_one_split_amount_resets_only_that_split() {
        let conn = setup_two_accounts();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('household', 'Household', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        let guid = reconciled_tx(&conn);
        let before = split_rows(&conn, &guid);
        let checking = before.iter().find(|r| r.1 == "checking").unwrap().clone();

        // Groceries 42.10 becomes 40.00 + a new 2.10 household split; the
        // reconciled checking side is untouched.
        let mut edited = input_for(&conn, &guid);
        edited.splits[1].amount = Units::from_cents(4_000);
        edited.splits.push(SplitInput {
            guid: None,
            account_guid: "household".to_string(),
            amount: Units::from_cents(210),
            quantity: None,
            memo: None,
        });
        let err = update_transaction_inner(&conn, &guid, edited.clone()).unwrap_err();
        assert!(err.to_string().contains("reconcile"), "unexpected: {err}");
        assert_eq!(
            split_rows(&conn, &guid),
            before,
            "refused edit wrote nothing"
        );

        edited.unreconcile = true;
        update_transaction_inner(&conn, &guid, edited).expect("confirmed edit runs");
        let after = split_rows(&conn, &guid);
        assert_eq!(after.len(), 3);
        assert!(after.contains(&checking), "checking split kept as it was");
        let groceries = after.iter().find(|r| r.1 == "groceries").unwrap();
        let old_groceries = before.iter().find(|r| r.1 == "groceries").unwrap();
        assert_eq!(groceries.0, old_groceries.0, "edited split keeps its GUID");
        assert_eq!((groceries.2, groceries.3.as_str()), (400_000, "n"));
        let household = after.iter().find(|r| r.1 == "household").unwrap();
        assert_eq!((household.2, household.3.as_str()), (21_000, "n"));

        // Only the checking split still belongs to the statement.
        let linked: Vec<String> = conn
            .prepare("SELECT split_guid FROM reconcile_batch_splits")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(linked, vec![checking.0]);
    }

    #[test]
    fn moving_or_removing_a_reconciled_split_needs_confirmation() {
        let conn = setup_two_accounts();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('household', 'Household', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        let guid = reconciled_tx(&conn);

        let mut moved = input_for(&conn, &guid);
        moved.splits[1].account_guid = "household".to_string();
        assert!(update_transaction_inner(&conn, &guid, moved).is_err());

        // A GUID the transaction doesn't have counts as a new split, so the
        // stored one it replaces is removed.
        let mut replaced = input_for(&conn, &guid);
        replaced.splits[1].guid = Some("not-a-split".to_string());
        assert!(update_transaction_inner(&conn, &guid, replaced).is_err());

        // An unlocked split moves freely.
        conn.execute(
            "UPDATE splits SET reconcile_state = 'n'
             WHERE tx_guid = ?1 AND account_guid = 'groceries'",
            params![guid],
        )
        .unwrap();
        let mut moved = input_for(&conn, &guid);
        moved.splits[1].account_guid = "household".to_string();
        update_transaction_inner(&conn, &guid, moved).expect("unlocked split moves");
        let after = split_rows(&conn, &guid);
        let checking = after.iter().find(|r| r.1 == "checking").unwrap();
        assert_eq!(checking.3, "y");
        assert!(after.iter().any(|r| r.1 == "household"));
    }

    #[test]
    fn create_and_update_carry_tags() {
        let conn = setup_bulk();
        let guid = create_transaction_inner(&conn, tagged_input(&["Trip", "work"])).unwrap();
        assert_eq!(tag_names(&conn, &guid), vec!["Trip", "work"]);

        // `None` leaves tags alone; `Some` replaces them.
        update_transaction_inner(&conn, &guid, balanced_input()).unwrap();
        assert_eq!(tag_names(&conn, &guid), vec!["Trip", "work"]);
        update_transaction_inner(&conn, &guid, tagged_input(&["trip"])).unwrap();
        assert_eq!(tag_names(&conn, &guid), vec!["Trip"]);

        // A bad tag fails the whole save.
        let err = create_transaction_inner(&conn, tagged_input(&["a,b"])).unwrap_err();
        assert_eq!(err.kind(), "validation");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM transactions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 3, "two seeded rows plus the one created above");
    }

    #[test]
    fn update_without_notes_keeps_them() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        let notes = |conn: &Connection| -> Option<String> {
            conn.query_row(
                "SELECT notes FROM transactions WHERE guid = ?1",
                params![guid],
                |r| r.get(0),
            )
            .unwrap()
        };

        // `None` leaves notes alone; a blank string clears them.
        let without = TxInput {
            notes: None,
            ..balanced_input()
        };
        update_transaction_inner(&conn, &guid, without).unwrap();
        assert_eq!(notes(&conn).as_deref(), Some("test"));
        let blank = TxInput {
            notes: Some(String::new()),
            ..balanced_input()
        };
        update_transaction_inner(&conn, &guid, blank).unwrap();
        assert_eq!(notes(&conn), None);
    }

    #[test]
    fn create_and_update_carry_the_payee() {
        let conn = setup_bulk();
        let guid = create_transaction_inner(&conn, payee_input(" Mercadona ")).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Mercadona"));

        // `None` leaves the payee alone, a name replaces it, blank clears it.
        update_transaction_inner(&conn, &guid, balanced_input()).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Mercadona"));
        update_transaction_inner(&conn, &guid, payee_input("mercadona")).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Mercadona"));
        update_transaction_inner(&conn, &guid, payee_input("Gadis")).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Gadis"));
        update_transaction_inner(&conn, &guid, payee_input("  ")).unwrap();
        assert_eq!(payee_of(&conn, &guid), None);

        let err = create_transaction_inner(&conn, payee_input(&"x".repeat(101))).unwrap_err();
        assert_eq!(err.kind(), "validation");
    }

    mod exact_balances {
        use super::*;
        use crate::accounts::fetch_accounts_inner;
        use crate::db::init_db;
        use crate::units::{Units, VALUE_UNITS};
        use proptest::prelude::*;

        const ACCOUNTS: [(&str, &str); 6] = [
            ("bank", "BANK"),
            ("cash", "CASH"),
            ("card", "CREDIT"),
            ("food", "EXPENSE"),
            ("salary", "INCOME"),
            ("opening", "EQUITY"),
        ];

        fn book() -> Connection {
            let conn = Connection::open_in_memory().unwrap();
            init_db(&conn).unwrap();
            conn.execute(
                "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
                 VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur')",
                [],
            )
            .unwrap();
            for (guid, kind) in ACCOUNTS {
                conn.execute(
                    "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
                     VALUES (?1, ?1, ?2, 'root', 0, 'c-eur')",
                    params![guid, kind],
                )
                .unwrap();
            }
            conn
        }

        /// Up to 10M per leg with any of the 4 allowed decimals, plus the
        /// balancing leg, as the editor sends them (exact `Units`).
        fn balanced_splits() -> impl Strategy<Value = Vec<SplitInput>> {
            prop::collection::vec(
                (0..ACCOUNTS.len(), -100_000_000_000i64..=100_000_000_000),
                1..8,
            )
            .prop_flat_map(|legs| (Just(legs), 0..ACCOUNTS.len()))
            .prop_map(|(legs, last_account)| {
                let rest: i64 = legs.iter().map(|(_, units)| units).sum();
                legs.into_iter()
                    .chain(std::iter::once((last_account, -rest)))
                    .map(|(account, units)| SplitInput {
                        guid: None,
                        account_guid: ACCOUNTS[account].0.to_string(),
                        amount: Units::new(units),
                        quantity: None,
                        memo: None,
                    })
                    .collect()
            })
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// Any balanced set of manual splits is accepted and sums to
            /// exactly zero, on disk and in the account balances.
            #[test]
            fn balanced_manual_splits_sum_to_exactly_zero(
                txs in prop::collection::vec(balanced_splits(), 1..5)
            ) {
                let conn = book();
                for splits in txs {
                    let guid = create_transaction_inner(
                        &conn,
                        TxInput {
                            post_date: "2024-03-01".to_string(),
                            description: None,
                            num: None,
                            notes: None,
                            splits,
                            unreconcile: false,
                            tags: None,
                            payee: None,
                        },
                    )
                    .expect("balanced splits are accepted");
                    let total: Units = conn
                        .query_row(
                            &format!("SELECT SUM({VALUE_UNITS}) FROM splits s WHERE s.tx_guid = ?1"),
                            params![guid],
                            |r| r.get(0),
                        )
                        .unwrap();
                    prop_assert_eq!(total, Units::ZERO);
                }
                let accounts = fetch_accounts_inner(&conn).unwrap();
                prop_assert_eq!(accounts.balance_check, Units::ZERO);
                let leaves: Units = accounts.trees.iter().map(|n| {
                    if utils::is_credit_normal(&n.account_type) { -n.balance } else { n.balance }
                }).sum();
                prop_assert_eq!(leaves, Units::ZERO);
            }
        }
    }
}
