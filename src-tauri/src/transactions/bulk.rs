use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::backups::{self, BackupReason};
use crate::db::{with_tx_err, AppError};
use crate::payees;
use crate::sql;
use crate::tags;
use crate::undo::{self, UndoEntry, UndoStack};

use super::query::build_filter_conditions;
use super::Filters;

const MAX_IN_PARAMS: usize = sql::MAX_IN_PARAMS;

/// Which transactions a bulk edit touches: an explicit selection, or every row
/// matching the list filters ("Select all matching"). `expected_count` is the
/// total the user saw; a mismatch means the list changed underneath them
/// (another edit, an import, a book switch) and the edit is refused.
#[derive(Debug, Deserialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BulkTarget {
    Guids {
        guids: Vec<String>,
    },
    Matching {
        filters: Option<Filters>,
        expected_count: i64,
    },
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BulkAction {
    /// Delete whole transactions; attachments go with them (FK cascade).
    Delete,
    /// Repoint the splits posted to `from_account_guid` at `to_account_guid`
    /// (e.g. recategorize imported rows). Amounts stay as they are, so both
    /// accounts must share a commodity.
    MoveSplits {
        from_account_guid: String,
        to_account_guid: String,
    },
    /// Overwrite the description. Splits are untouched, so cleared and
    /// reconciled transactions are renamed too.
    SetDescription { description: String },
    /// Add a tag by name (created when missing). Tags live on the
    /// transaction, so cleared and reconciled ones are tagged too.
    AddTag { name: String },
    /// Remove one tag; the tag itself stays for other transactions.
    RemoveTag { tag_guid: String },
    /// Set the payee by name (created when missing); a blank name clears it.
    /// Splits are untouched, so cleared and reconciled ones change too.
    SetPayee { name: String },
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BulkEditInput {
    pub target: BulkTarget,
    pub action: BulkAction,
}

#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BulkEditResult {
    /// Transactions the action changed.
    pub changed: i64,
    /// Transactions left alone because the splits the action would rewrite
    /// are cleared or reconciled (that state belongs to the reconcile flow).
    pub skipped_locked: i64,
    /// The change as an undo entry (`undo`); `None` when nothing changed.
    pub undo: Option<UndoEntry>,
}

/// Validated bulk-edit plan built before taking a safety backup so invalid
/// requests and all-locked no-ops never copy the book or prune valid snapshots.
enum BulkPlan {
    Noop {
        skipped_locked: i64,
    },
    Delete {
        open: Vec<String>,
        skipped_locked: i64,
    },
    MoveSplits {
        open: Vec<String>,
        from: String,
        to: String,
        skipped_locked: i64,
    },
    SetDescription {
        guids: Vec<String>,
        description: String,
    },
    AddTag {
        guids: Vec<String>,
        name: String,
    },
    RemoveTag {
        guids: Vec<String>,
        tag_guid: String,
    },
    SetPayee {
        guids: Vec<String>,
        name: Option<String>,
    },
}

pub(super) fn resolve_bulk_guids(
    conn: &Connection,
    target: &BulkTarget,
) -> Result<Vec<String>, AppError> {
    let guids = match target {
        BulkTarget::Guids { guids } => {
            let mut guids = guids.clone();
            guids.sort();
            guids.dedup();
            guids
        }
        BulkTarget::Matching {
            filters,
            expected_count,
        } => {
            let w = build_filter_conditions(conn, filters, 0)?;
            let query_sql = format!("SELECT t.guid FROM transactions t{}", w.where_clause());
            let mut stmt = conn.prepare(&query_sql)?;
            let guids = stmt
                .query_map(sql::param_refs(&w.params).as_slice(), |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            if guids.len() as i64 != *expected_count {
                return Err(AppError::Validation(
                    "The list changed since you selected it. Check the selection and try again"
                        .to_string(),
                ));
            }
            guids
        }
    };
    if guids.is_empty() {
        return Err(AppError::Validation(
            "Select at least one transaction".to_string(),
        ));
    }
    Ok(guids)
}

/// Transactions among `guids` with a cleared or reconciled split, limited to
/// splits in `account_guid` when given.
fn locked_tx_guids(
    conn: &Connection,
    guids: &[String],
    account_guid: Option<&str>,
) -> Result<HashSet<String>, AppError> {
    let mut locked = HashSet::new();
    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let mut query_sql = format!(
            "SELECT DISTINCT tx_guid FROM splits
             WHERE tx_guid IN ({}) AND reconcile_state IN ('c', 'y')",
            sql::in_clause(chunk.len())
        );
        let mut params = sql::string_param_refs(chunk);
        if let Some(ref account) = account_guid {
            query_sql.push_str(&format!(" AND account_guid = ?{}", chunk.len() + 1));
            params.push(account);
        }
        let mut stmt = conn.prepare(&query_sql)?;
        let rows = stmt.query_map(params.as_slice(), |row| row.get::<_, String>(0))?;
        for row in rows {
            locked.insert(row?);
        }
    }
    Ok(locked)
}

/// Commodity of a postable account, with the same rules the editor applies
/// (no ROOT, no placeholders).
fn postable_account_commodity(
    conn: &Connection,
    guid: &str,
    role: &str,
) -> Result<Option<String>, AppError> {
    let row = conn
        .query_row(
            "SELECT COALESCE(placeholder, 0), account_type, commodity_guid
             FROM accounts WHERE guid = ?1",
            params![guid],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((placeholder, account_type, commodity)) = row else {
        return Err(AppError::NotFound(format!(
            "The {role} account wasn't found. It may have been removed"
        )));
    };
    if account_type == "ROOT" || placeholder != 0 {
        return Err(AppError::Validation(format!(
            "The {role} account just groups others. Pick a real one"
        )));
    }
    Ok(commodity)
}

/// Validate every target and action constraint (without writing any rows) and
/// confirm open work exists before any safety backup is taken.
fn prepare_bulk_edit(conn: &Connection, input: &BulkEditInput) -> Result<BulkPlan, AppError> {
    let guids = resolve_bulk_guids(conn, &input.target)?;
    match &input.action {
        BulkAction::Delete => {
            let locked = locked_tx_guids(conn, &guids, None)?;
            let open: Vec<String> = guids.into_iter().filter(|g| !locked.contains(g)).collect();
            if open.is_empty() {
                return Ok(BulkPlan::Noop {
                    skipped_locked: locked.len() as i64,
                });
            }
            Ok(BulkPlan::Delete {
                open,
                skipped_locked: locked.len() as i64,
            })
        }
        BulkAction::MoveSplits {
            from_account_guid,
            to_account_guid,
        } => {
            if from_account_guid == to_account_guid {
                return Err(AppError::Validation(
                    "Pick a different account to move to".to_string(),
                ));
            }
            // The source may be a placeholder (imported books post to them);
            // only the target has to accept new postings.
            let from_commodity: Option<String> = conn
                .query_row(
                    "SELECT commodity_guid FROM accounts WHERE guid = ?1",
                    params![from_account_guid],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(|| {
                    AppError::NotFound(
                        "The account to move from wasn't found. It may have been removed"
                            .to_string(),
                    )
                })?;
            let to_commodity = postable_account_commodity(conn, to_account_guid, "target")?;
            if from_commodity != to_commodity {
                return Err(AppError::Validation(
                    "Both accounts need the same currency or commodity".to_string(),
                ));
            }
            let locked = locked_tx_guids(conn, &guids, Some(from_account_guid))?;
            let open: Vec<String> = guids.into_iter().filter(|g| !locked.contains(g)).collect();
            if open.is_empty() {
                return Ok(BulkPlan::Noop {
                    skipped_locked: locked.len() as i64,
                });
            }
            Ok(BulkPlan::MoveSplits {
                open,
                from: from_account_guid.clone(),
                to: to_account_guid.clone(),
                skipped_locked: locked.len() as i64,
            })
        }
        BulkAction::SetDescription { description } => {
            let trimmed = description.trim();
            if trimmed.is_empty() {
                return Err(AppError::Validation("Enter a description".to_string()));
            }
            if trimmed.len() > 500 {
                return Err(AppError::Validation(
                    "Keep the description under 500 characters".to_string(),
                ));
            }
            Ok(BulkPlan::SetDescription {
                guids,
                description: trimmed.to_string(),
            })
        }
        BulkAction::AddTag { name } => {
            let normalized = tags::normalize_tag_name(name)?;
            // Look up an existing tag without inserting one yet so a failed
            // cap check leaves the DB completely untouched.
            let existing_guid: Option<String> = conn
                .query_row(
                    "SELECT guid FROM tags WHERE name = ?1",
                    params![normalized],
                    |row| row.get(0),
                )
                .optional()?;
            let mut full = 0i64;
            for chunk in guids.chunks(MAX_IN_PARAMS) {
                let mut params = sql::string_param_refs(chunk);
                let query_sql = if let Some(ref tg) = existing_guid {
                    params.push(tg);
                    format!(
                        "SELECT COUNT(*) FROM (
                             SELECT tx_guid FROM transaction_tags
                             WHERE tx_guid IN ({}) GROUP BY tx_guid
                             HAVING COUNT(*) >= {} AND SUM(tag_guid = ?{}) = 0
                         )",
                        sql::in_clause(chunk.len()),
                        tags::MAX_TAGS_PER_TX,
                        chunk.len() + 1
                    )
                } else {
                    format!(
                        "SELECT COUNT(*) FROM (
                             SELECT tx_guid FROM transaction_tags
                             WHERE tx_guid IN ({}) GROUP BY tx_guid
                             HAVING COUNT(*) >= {}
                         )",
                        sql::in_clause(chunk.len()),
                        tags::MAX_TAGS_PER_TX,
                    )
                };
                full +=
                    conn.query_row(&query_sql, params.as_slice(), |row| row.get::<_, i64>(0))?;
            }
            if full > 0 {
                return Err(AppError::Validation(format!(
                    "{full} of these already carry {} tags, the most one can have",
                    tags::MAX_TAGS_PER_TX
                )));
            }
            Ok(BulkPlan::AddTag {
                guids,
                name: normalized,
            })
        }
        BulkAction::RemoveTag { tag_guid } => {
            if tags::tag_name(conn, tag_guid)?.is_none() {
                return Err(AppError::NotFound(
                    "That tag is gone. It may have been deleted".to_string(),
                ));
            }
            Ok(BulkPlan::RemoveTag {
                guids,
                tag_guid: tag_guid.clone(),
            })
        }
        BulkAction::SetPayee { name } => {
            let normalized = payees::normalize_payee_name(name)?;
            Ok(BulkPlan::SetPayee {
                guids,
                name: normalized,
            })
        }
    }
}

fn execute_bulk_plan(conn: &Connection, plan: BulkPlan) -> Result<BulkEditResult, AppError> {
    match plan {
        BulkPlan::Noop { skipped_locked } => Ok(BulkEditResult {
            changed: 0,
            skipped_locked,
            undo: None,
        }),
        BulkPlan::Delete {
            open,
            skipped_locked,
        } => with_tx_err(conn, || {
            let mut changed = 0;
            for chunk in open.chunks(MAX_IN_PARAMS) {
                let in_list = sql::in_clause(chunk.len());
                let params = sql::string_param_refs(chunk);
                conn.execute(
                    &format!("DELETE FROM splits WHERE tx_guid IN ({in_list})"),
                    params.as_slice(),
                )?;
                changed += conn.execute(
                    &format!("DELETE FROM transactions WHERE guid IN ({in_list})"),
                    params.as_slice(),
                )? as i64;
            }
            Ok(BulkEditResult {
                changed,
                skipped_locked,
                undo: None,
            })
        }),
        BulkPlan::MoveSplits {
            open,
            from,
            to,
            skipped_locked,
        } => with_tx_err(conn, || {
            let mut changed = 0;
            let from_ref = from.as_str();
            let to_ref = to.as_str();
            for chunk in open.chunks(MAX_IN_PARAMS) {
                let in_list = sql::in_clause(chunk.len());
                let n = chunk.len();
                let mut params = sql::string_param_refs(chunk);
                params.push(&from_ref);
                changed += conn.query_row(
                    &format!(
                        "SELECT COUNT(DISTINCT tx_guid) FROM splits
                         WHERE tx_guid IN ({in_list}) AND account_guid = ?{}",
                        n + 1
                    ),
                    params.as_slice(),
                    |row| row.get::<_, i64>(0),
                )?;
                params.push(&to_ref);
                conn.execute(
                    &format!(
                        "UPDATE splits SET account_guid = ?{}
                         WHERE tx_guid IN ({in_list}) AND account_guid = ?{}",
                        n + 2,
                        n + 1
                    ),
                    params.as_slice(),
                )?;
            }
            Ok(BulkEditResult {
                changed,
                skipped_locked,
                undo: None,
            })
        }),
        BulkPlan::SetDescription { guids, description } => with_tx_err(conn, || {
            let mut changed = 0;
            let desc_ref = description.as_str();
            for chunk in guids.chunks(MAX_IN_PARAMS) {
                let mut params = sql::string_param_refs(chunk);
                params.push(&desc_ref);
                changed += conn.execute(
                    &format!(
                        "UPDATE transactions SET description = ?{} WHERE guid IN ({})",
                        chunk.len() + 1,
                        sql::in_clause(chunk.len())
                    ),
                    params.as_slice(),
                )? as i64;
            }
            Ok(BulkEditResult {
                changed,
                skipped_locked: 0,
                undo: None,
            })
        }),
        BulkPlan::AddTag { guids, name } => with_tx_err(conn, || {
            let tag_guid = tags::ensure_tag(conn, &name)?;
            let mut changed = 0;
            for chunk in guids.chunks(MAX_IN_PARAMS) {
                let mut params = sql::string_param_refs(chunk);
                params.push(&tag_guid);
                changed += conn.execute(
                    &format!(
                        "INSERT OR IGNORE INTO transaction_tags (tx_guid, tag_guid)
                         SELECT guid, ?{} FROM transactions WHERE guid IN ({})",
                        chunk.len() + 1,
                        sql::in_clause(chunk.len())
                    ),
                    params.as_slice(),
                )? as i64;
            }
            Ok(BulkEditResult {
                changed,
                skipped_locked: 0,
                undo: None,
            })
        }),
        BulkPlan::RemoveTag { guids, tag_guid } => with_tx_err(conn, || {
            let mut changed = 0;
            let tag_ref = tag_guid.as_str();
            for chunk in guids.chunks(MAX_IN_PARAMS) {
                let mut params = sql::string_param_refs(chunk);
                params.push(&tag_ref);
                changed += conn.execute(
                    &format!(
                        "DELETE FROM transaction_tags WHERE tx_guid IN ({}) AND tag_guid = ?{}",
                        sql::in_clause(chunk.len()),
                        chunk.len() + 1
                    ),
                    params.as_slice(),
                )? as i64;
            }
            Ok(BulkEditResult {
                changed,
                skipped_locked: 0,
                undo: None,
            })
        }),
        BulkPlan::SetPayee { guids, name } => with_tx_err(conn, || {
            let payee_guid = name
                .as_deref()
                .map(|n| payees::ensure_payee(conn, n))
                .transpose()?;
            let mut changed = 0;
            for chunk in guids.chunks(MAX_IN_PARAMS) {
                let mut params = sql::string_param_refs(chunk);
                params.push(&payee_guid);
                // Only rows whose payee actually changes count as changed.
                changed += conn.execute(
                    &format!(
                        "UPDATE transactions SET payee_guid = ?{n}
                         WHERE guid IN ({}) AND payee_guid IS NOT ?{n}",
                        sql::in_clause(chunk.len()),
                        n = chunk.len() + 1
                    ),
                    params.as_slice(),
                )? as i64;
            }
            Ok(BulkEditResult {
                changed,
                skipped_locked: 0,
                undo: None,
            })
        }),
    }
}

/// Pre-check a bulk edit under a read lock so invalid inputs and all-locked
/// no-ops return without preparing a safety backup directory or acquiring the
/// write lock.
pub(super) fn precheck_bulk_edit(
    conn: &Connection,
    input: &BulkEditInput,
) -> Result<Option<BulkEditResult>, AppError> {
    match prepare_bulk_edit(conn, input)? {
        BulkPlan::Noop { skipped_locked } => Ok(Some(BulkEditResult {
            changed: 0,
            skipped_locked,
            undo: None,
        })),
        _ => Ok(None),
    }
}

/// Full bulk-edit command core: validates inputs and verifies non-empty open
/// targets BEFORE taking a safety backup, records undo around the write, and
/// runs `PRAGMA optimize;` after committing actual mutations. Returns whether
/// `prepared_safety` was written so the caller publishes it off-lock.
pub(super) fn bulk_edit_with_prepared_safety(
    conn: &Connection,
    app_data_dir: &Path,
    stack: &UndoStack,
    input: BulkEditInput,
    prepared_safety: Option<&backups::PreparedSafetySnapshot>,
) -> Result<(BulkEditResult, bool), AppError> {
    let plan = prepare_bulk_edit(conn, &input)?;
    if let BulkPlan::Noop { skipped_locked } = plan {
        return Ok((
            BulkEditResult {
                changed: 0,
                skipped_locked,
                undo: None,
            },
            false,
        ));
    }
    let wrote_prepared = if let Some(safety) = prepared_safety {
        backups::write_safety_partial(conn, safety)?;
        true
    } else {
        backups::before_change(conn, app_data_dir, BackupReason::BeforeBulkEdit)?;
        false
    };
    let label = bulk_undo_label(&input.action);
    let (mut result, entry) = undo::record(
        conn,
        stack,
        true,
        |r: &BulkEditResult| (r.changed > 0).then(|| label(r.changed)),
        || execute_bulk_plan(conn, plan),
    )?;
    result.undo = entry;
    if result.changed > 0 {
        // Refresh query planner stats on the already-dirty book, strictly
        // outside `undo::record` so `sqlite_stat1` never enters the changeset.
        if let Err(e) = conn.execute_batch("PRAGMA optimize;") {
            log::warn!("PRAGMA optimize failed after bulk edit: {e}");
        }
    }
    Ok((result, wrote_prepared))
}

#[cfg(test)]
pub(super) fn bulk_edit_with_backup(
    conn: &Connection,
    app_data_dir: &Path,
    stack: &UndoStack,
    input: BulkEditInput,
) -> Result<BulkEditResult, AppError> {
    bulk_edit_with_prepared_safety(conn, app_data_dir, stack, input, None).map(|(r, _)| r)
}

#[cfg(test)]
fn bulk_edit_transactions_inner(
    conn: &Connection,
    input: BulkEditInput,
) -> Result<BulkEditResult, AppError> {
    let plan = prepare_bulk_edit(conn, &input)?;
    execute_bulk_plan(conn, plan)
}

/// Undo label of a bulk edit that changed `n` transactions.
fn bulk_undo_label(action: &BulkAction) -> impl FnOnce(i64) -> String {
    let what: fn(&str) -> String = match action {
        BulkAction::Delete => |n| format!("{n} deleted"),
        BulkAction::MoveSplits { .. } => |n| format!("{n} moved to another account"),
        BulkAction::SetDescription { .. } => |n| format!("{n} renamed"),
        BulkAction::AddTag { .. } => |n| format!("Tag added to {n}"),
        BulkAction::RemoveTag { .. } => |n| format!("Tag removed from {n}"),
        BulkAction::SetPayee { .. } => |n| format!("Payee set on {n}"),
    };
    move |n| {
        let noun = if n == 1 {
            "transaction"
        } else {
            "transactions"
        };
        what(&format!("{n} {noun}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::mutate::{
        create_transaction_inner, delete_transaction_inner, stored_splits, update_transaction_inner,
    };
    use super::super::query::fetch_transaction_inner;
    use super::super::test_helpers::*;
    use super::*;
    use crate::transactions::TxInput;

    fn guids_target(guids: &[&str]) -> BulkTarget {
        BulkTarget::Guids {
            guids: guids.iter().map(|g| g.to_string()).collect(),
        }
    }

    fn lock_tx(conn: &Connection, tx_guid: &str, account: &str) {
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y'
             WHERE tx_guid = ?1 AND account_guid = ?2",
            params![tx_guid, account],
        )
        .unwrap();
    }

    fn split_accounts(conn: &Connection, tx_guid: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT account_guid FROM splits WHERE tx_guid = ?1 ORDER BY account_guid")
            .unwrap();
        stmt.query_map(params![tx_guid], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    #[test]
    fn bulk_input_deserializes_from_ipc_shape() {
        let input: BulkEditInput = serde_json::from_value(serde_json::json!({
            "target": { "kind": "matching", "filters": { "search": "x" }, "expectedCount": 3 },
            "action": { "kind": "moveSplits", "fromAccountGuid": "a", "toAccountGuid": "b" }
        }))
        .unwrap();
        assert!(matches!(
            input.target,
            BulkTarget::Matching {
                expected_count: 3,
                ..
            }
        ));
        assert!(matches!(
            input.action,
            BulkAction::MoveSplits { ref from_account_guid, .. } if from_account_guid == "a"
        ));
    }

    #[test]
    fn deletes_edits_and_bulk_edits_can_be_undone() {
        let conn = setup_bulk();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let stack = undo::UndoStack::new(generation);
        let mut input = balanced_input();
        input.tags = Some(vec!["Trip".to_string()]);
        input.payee = Some("Gadis".to_string());
        let a = create_transaction_inner(&conn, input).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        let before = fetch_transaction_inner(&conn, &a).unwrap().unwrap();

        // Single delete: splits, tags and payee link come back.
        let ((), entry) = undo::record(
            &conn,
            &stack,
            false,
            |_| Some("Transaction deleted".into()),
            || delete_transaction_inner(&conn, &a, false),
        )
        .unwrap();
        let entry = entry.unwrap();
        assert!(fetch_transaction_inner(&conn, &a).unwrap().is_none());
        assert_eq!(
            undo::undo_inner(&conn, &stack, Some(entry.id), None).unwrap(),
            entry
        );
        let restored = fetch_transaction_inner(&conn, &a).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&restored).unwrap(),
            serde_json::to_value(&before).unwrap()
        );

        // Bulk move, labelled with what changed.
        let label = bulk_undo_label(&BulkAction::MoveSplits {
            from_account_guid: String::new(),
            to_account_guid: String::new(),
        });
        let (result, entry) = undo::record(
            &conn,
            &stack,
            true,
            |r: &BulkEditResult| (r.changed > 0).then(|| label(r.changed)),
            || {
                bulk_edit_transactions_inner(
                    &conn,
                    BulkEditInput {
                        target: guids_target(&[&a, &b]),
                        action: BulkAction::MoveSplits {
                            from_account_guid: "groceries".into(),
                            to_account_guid: "dining".into(),
                        },
                    },
                )
            },
        )
        .unwrap();
        assert_eq!(result.changed, 2);
        let entry = entry.unwrap();
        assert_eq!(entry.label, "2 transactions moved to another account");
        // An edit since touches one of the moved splits: the bulk undo is refused
        // whole, and nothing is overwritten.
        let mut edit = balanced_input();
        let stored = stored_splits(&conn, &b).unwrap();
        let guid_on = |account: &str| {
            stored
                .iter()
                .find(|s| s.account_guid == account)
                .map(|s| s.guid.clone())
        };
        edit.splits[0].guid = guid_on("checking");
        edit.splits[1].guid = guid_on("dining");
        update_transaction_inner(&conn, &b, edit).unwrap();
        assert!(undo::undo_inner(&conn, &stack, None, None).is_err());
        assert_eq!(split_accounts(&conn, &a), ["checking", "dining"]);
        assert_eq!(split_accounts(&conn, &b), ["checking", "groceries"]);
    }

    #[test]
    fn bulk_delete_skips_locked_transactions() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &b, "checking");

        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b, &a]),
                action: BulkAction::Delete,
            },
        )
        .unwrap();
        assert_eq!(
            result,
            BulkEditResult {
                changed: 1,
                skipped_locked: 1,
                undo: None,
            }
        );
        assert!(fetch_transaction_inner(&conn, &a).unwrap().is_none());
        assert!(fetch_transaction_inner(&conn, &b).unwrap().is_some());
        let orphans: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM splits WHERE tx_guid = ?1",
                params![a],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0);
    }

    #[test]
    fn bulk_move_repoints_only_open_splits_in_the_source_account() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        // Locked on the *other* side: the groceries split still moves.
        lock_tx(&conn, &b, "checking");
        let c = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &c, "groceries");

        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b, &c, "t1"]),
                action: BulkAction::MoveSplits {
                    from_account_guid: "groceries".into(),
                    to_account_guid: "dining".into(),
                },
            },
        )
        .unwrap();
        // t1 has no groceries split, so it is neither changed nor skipped.
        assert_eq!(
            result,
            BulkEditResult {
                changed: 2,
                skipped_locked: 1,
                undo: None,
            }
        );
        assert_eq!(split_accounts(&conn, &a), ["checking", "dining"]);
        assert_eq!(split_accounts(&conn, &b), ["checking", "dining"]);
        assert_eq!(split_accounts(&conn, &c), ["checking", "groceries"]);
    }

    #[test]
    fn bulk_move_rejects_bad_targets() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        for to in ["groceries", "placeholder", "root", "travel-usd", "missing"] {
            let err = bulk_edit_transactions_inner(
                &conn,
                BulkEditInput {
                    target: guids_target(&[&a]),
                    action: BulkAction::MoveSplits {
                        from_account_guid: "groceries".into(),
                        to_account_guid: to.into(),
                    },
                },
            )
            .unwrap_err();
            let expected_kind = if to == "missing" {
                "notFound"
            } else {
                "validation"
            };
            assert_eq!(err.kind(), expected_kind, "{to}: {err}");
        }
        assert_eq!(split_accounts(&conn, &a), ["checking", "groceries"]);
    }

    #[test]
    fn bulk_set_description_renames_locked_transactions_too() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &a, "checking");
        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, "t1"]),
                action: BulkAction::SetDescription {
                    description: "  Supermarket ".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(result.changed, 2);
        let detail = fetch_transaction_inner(&conn, &a).unwrap().unwrap();
        assert_eq!(
            detail.transaction.description.as_deref(),
            Some("Supermarket")
        );

        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::SetDescription {
                    description: "   ".into(),
                },
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
    }

    #[test]
    fn bulk_matching_target_uses_list_filters_and_expected_count() {
        let conn = setup_bulk();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('future', '2099-01-01')",
            [],
        )
        .unwrap();
        let filters = || {
            Some(Filters {
                search: None,
                date_from: Some("2024-01-01".into()),
                date_to: Some("2024-01-31".into()),
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            })
        };
        // Stale count: refuse instead of touching a different set of rows.
        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: BulkTarget::Matching {
                    filters: filters(),
                    expected_count: 2,
                },
                action: BulkAction::Delete,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");

        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: BulkTarget::Matching {
                    filters: filters(),
                    expected_count: 1,
                },
                action: BulkAction::Delete,
            },
        )
        .unwrap();
        assert_eq!(result.changed, 1);
        assert!(fetch_transaction_inner(&conn, "t1").unwrap().is_none());
        assert!(fetch_transaction_inner(&conn, "t2").unwrap().is_some());

        // No filters still respects the visibility window: `future` is not
        // part of "all matching".
        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: BulkTarget::Matching {
                    filters: None,
                    expected_count: 1,
                },
                action: BulkAction::Delete,
            },
        )
        .unwrap();
        assert_eq!(result.changed, 1);
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM transactions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1);
    }

    #[test]
    fn bulk_edit_requires_a_selection() {
        let conn = setup_bulk();
        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[]),
                action: BulkAction::Delete,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
    }

    #[test]
    fn bulk_tags_apply_to_locked_transactions_too() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, tagged_input(&["work"])).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &b, "checking");

        let added = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::AddTag {
                    name: " Deductible ".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(
            added,
            BulkEditResult {
                changed: 2,
                skipped_locked: 0,
                undo: None,
            }
        );
        assert_eq!(tag_names(&conn, &a), vec!["Deductible", "work"]);
        assert_eq!(tag_names(&conn, &b), vec!["Deductible"]);

        let work = tags::ensure_tag(&conn, "work").unwrap();
        let removed = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::RemoveTag { tag_guid: work },
            },
        )
        .unwrap();
        assert_eq!(removed.changed, 1, "only `a` carried it");
        assert_eq!(tag_names(&conn, &a), vec!["Deductible"]);
    }

    #[test]
    fn bulk_add_tag_respects_the_per_transaction_cap() {
        let conn = setup_bulk();
        let full: Vec<String> = (0..tags::MAX_TAGS_PER_TX)
            .map(|i| format!("t{i}"))
            .collect();
        let a = create_transaction_inner(
            &conn,
            TxInput {
                tags: Some(full),
                ..balanced_input()
            },
        )
        .unwrap();
        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::AddTag {
                    name: "one more".into(),
                },
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
        // Re-adding a tag it already has is fine.
        let again = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::AddTag { name: "t0".into() },
            },
        )
        .unwrap();
        assert_eq!(again.changed, 0);
    }

    #[test]
    fn bulk_set_payee_applies_to_locked_transactions_and_clears() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, payee_input("Kraken")).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &b, "checking");

        let set = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::SetPayee {
                    name: "kraken".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(set.changed, 1, "`a` already had Kraken");
        assert_eq!(payee_of(&conn, &b).as_deref(), Some("Kraken"));

        let cleared = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::SetPayee { name: " ".into() },
            },
        )
        .unwrap();
        assert_eq!(cleared.changed, 2);
        assert_eq!(payee_of(&conn, &a), None);
    }

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("spendo-bulk-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn bulk_edit_skips_safety_backup_on_validation_failure_or_all_locked_noop() {
        let dir = TempDir::new();
        let book_path = dir.0.join("book.spendo");
        let app_data_dir = dir.0.join("app-data");
        let conn = Connection::open(&book_path).unwrap();
        crate::db::init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur'),
                    ('groceries', 'Groceries', 'EXPENSE', 'root', 0, 'c-eur'),
                    ('dining', 'Dining', 'EXPENSE', 'root', 0, 'c-eur');",
        )
        .unwrap();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &a, "checking");
        let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let stack = undo::UndoStack::new(generation);

        let backups_root = app_data_dir.join("backups");
        let backup_count = || -> usize {
            if !backups_root.exists() {
                return 0;
            }
            std::fs::read_dir(&backups_root)
                .unwrap()
                .flat_map(|e| std::fs::read_dir(e.unwrap().path()).unwrap())
                .count()
        };

        // 1. Validation failures must NOT create a safety backup.
        assert!(bulk_edit_with_backup(
            &conn,
            &app_data_dir,
            &stack,
            BulkEditInput {
                target: guids_target(&[]),
                action: BulkAction::Delete,
            },
        )
        .is_err());
        assert!(bulk_edit_with_backup(
            &conn,
            &app_data_dir,
            &stack,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::SetDescription {
                    description: "   ".into(),
                },
            },
        )
        .is_err());
        assert!(bulk_edit_with_backup(
            &conn,
            &app_data_dir,
            &stack,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::MoveSplits {
                    from_account_guid: "groceries".into(),
                    to_account_guid: "groceries".into(),
                },
            },
        )
        .is_err());
        assert_eq!(backup_count(), 0, "failed validations must never back up");

        // 2. All-locked delete is a no-op and must NOT create a safety backup.
        let noop = bulk_edit_with_backup(
            &conn,
            &app_data_dir,
            &stack,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::Delete,
            },
        )
        .unwrap();
        assert_eq!(noop.changed, 0);
        assert_eq!(noop.skipped_locked, 1);
        assert!(noop.undo.is_none());
        assert_eq!(backup_count(), 0, "all-locked no-op must not back up");

        // 3. Valid bulk rename creates exactly one safety backup and records undo.
        let ok = bulk_edit_with_backup(
            &conn,
            &app_data_dir,
            &stack,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::SetDescription {
                    description: "Renamed".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(ok.changed, 1);
        assert!(ok.undo.is_some());
        assert_eq!(backup_count(), 1);

        // Undo still works cleanly after PRAGMA optimize ran post-commit.
        undo::undo_inner(&conn, &stack, None, None).unwrap();
        let after = fetch_transaction_inner(&conn, &a).unwrap().unwrap();
        assert_eq!(
            after.transaction.description.as_deref(),
            Some("Manual groceries")
        );
    }
}
