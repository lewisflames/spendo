//! Undo of recent changes through SQLite's session extension.
//!
//! A recorded command runs under a [`Session`] attached to every table, so
//! its changeset holds exactly the rows it touched (foreign-key cascades
//! included). The inverse is kept in memory on a bounded [`UndoStack`]; undo
//! applies it with a conflict handler that aborts on any row changed since,
//! so it never overwrites later work. Nothing is persisted: the stack belongs
//! to one connection and empties whenever `book_generation` moves (open,
//! reload, Save As, close, restore, Clear all data).

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
use rusqlite::hooks::Action;
use rusqlite::session::{ChangesetIter, ConflictAction, ConflictType, Session};
use rusqlite::Connection;
use serde::Serialize;
use tauri::State;

use crate::db::{self, run_blocking, AppError, AppState};

/// Entries kept; older ones fall off the bottom.
const MAX_ENTRIES: usize = 50;
/// Memory cap for all inverses together (attachments travel inside them). A
/// single change larger than this is not recorded at all.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// One undoable change, as the toast and Ctrl/Cmd+Z see it.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UndoEntry {
    pub id: u32,
    /// The change undoing reverts, sentence case ("Transaction deleted").
    pub label: String,
}

struct Entry {
    public: UndoEntry,
    inverse: Arc<[u8]>,
    /// Bulk changes take a safety snapshot before they are undone, like the
    /// bulk edit itself.
    bulk: bool,
}

struct Inner {
    generation: u64,
    next_id: u32,
    bytes: usize,
    entries: VecDeque<Entry>,
}

/// In-memory undo stack of the active book. Every access first drops entries
/// recorded under another `book_generation`, so a swap clears it without each
/// swap path having to remember to.
pub struct UndoStack {
    book_generation: Arc<AtomicU64>,
    inner: Mutex<Inner>,
}

impl UndoStack {
    pub fn new(book_generation: Arc<AtomicU64>) -> Self {
        let generation = book_generation.load(Ordering::SeqCst);
        UndoStack {
            book_generation,
            inner: Mutex::new(Inner {
                generation,
                next_id: 1,
                bytes: 0,
                entries: VecDeque::new(),
            }),
        }
    }

    /// The stack for the current book, emptied first if the book changed.
    fn current(&self) -> std::sync::MutexGuard<'_, Inner> {
        let mut inner = db::lock(&self.inner);
        let generation = self.book_generation.load(Ordering::SeqCst);
        if inner.generation != generation {
            inner.generation = generation;
            inner.entries.clear();
            inner.bytes = 0;
        }
        inner
    }

    fn push(&self, label: String, inverse: Arc<[u8]>, bulk: bool) -> Option<UndoEntry> {
        if inverse.len() > MAX_BYTES {
            log::info!(
                "change too large to undo ({} bytes), not recorded",
                inverse.len()
            );
            return None;
        }
        let mut inner = self.current();
        let id = inner.next_id;
        inner.next_id = inner.next_id.wrapping_add(1).max(1);
        inner.bytes += inverse.len();
        let public = UndoEntry { id, label };
        inner.entries.push_back(Entry {
            public: public.clone(),
            inverse,
            bulk,
        });
        while inner.entries.len() > MAX_ENTRIES || inner.bytes > MAX_BYTES {
            let Some(old) = inner.entries.pop_front() else {
                break;
            };
            inner.bytes -= old.inverse.len();
        }
        Some(public)
    }

    /// Position of `id`, or of the newest entry when `None`.
    fn position(inner: &Inner, id: Option<u32>) -> Result<usize, AppError> {
        match id {
            None => inner
                .entries
                .len()
                .checked_sub(1)
                .ok_or_else(|| AppError::NotFound("There’s nothing to undo".to_string())),
            Some(id) => inner
                .entries
                .iter()
                .position(|e| e.public.id == id)
                .ok_or_else(|| {
                    AppError::NotFound("This change can no longer be undone".to_string())
                }),
        }
    }

    /// Whether the target entry (`id`, or the newest) is a bulk edit requiring
    /// a safety snapshot before undoing.
    fn is_bulk(&self, id: Option<u32>) -> bool {
        let inner = self.current();
        Self::position(&inner, id)
            .ok()
            .is_some_and(|idx| inner.entries[idx].bulk)
    }

    fn remove(&self, id: u32) {
        let mut inner = self.current();
        if let Some(i) = inner.entries.iter().position(|e| e.public.id == id) {
            if let Some(old) = inner.entries.remove(i) {
                inner.bytes -= old.inverse.len();
            }
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.current().entries.len()
    }
}

/// Run a mutating command and put its inverse on the stack. `label` names the
/// change from the command's result; `None` (or a change that wrote nothing)
/// records nothing. Run it outside any open transaction, like the command.
pub(crate) fn record<T>(
    conn: &Connection,
    stack: &UndoStack,
    bulk: bool,
    label: impl FnOnce(&T) -> Option<String>,
    f: impl FnOnce() -> Result<T, AppError>,
) -> Result<(T, Option<UndoEntry>), AppError> {
    let mut session = Session::new(conn)?;
    // Exclude `tx_fts`, `tx_fts_ids` and FTS5 shadow tables (`tx_fts_*`): the
    // SQLite triggers keep `tx_fts` in sync during both writes and `apply_strm`.
    session.table_filter(Some(|t: &str| !t.starts_with("tx_fts")));
    session.attach::<&str>(None)?;
    let out = f()?;
    // The change is committed now; failing to record it must not report the
    // command as failed.
    let entry = match label(&out) {
        Some(label) if !session.is_empty() => match inverse_of_bounded(&mut session, MAX_BYTES) {
            Ok(inverse) => stack.push(label, inverse, bulk),
            Err(InverseError::TooLarge) => {
                log::info!("change too large to undo (>{MAX_BYTES} bytes), not recorded");
                None
            }
            Err(InverseError::Db(e)) => {
                log::error!("couldn't record a change for undo: {e}");
                None
            }
        },
        _ => None,
    };
    Ok((out, entry))
}

const UNDO_TOO_LARGE: &str = "undo changeset exceeded memory cap";

/// Sink for SQLite session streaming that aborts once `limit` bytes would be
/// exceeded, so huge changes (e.g. bulk-deleting transactions with large
/// attachments) never buffer unbounded memory before being discarded.
struct BoundedWriter {
    buf: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl BoundedWriter {
    fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            limit,
            exceeded: false,
        }
    }

    fn into_inner(self) -> Vec<u8> {
        self.buf
    }
}

impl std::io::Write for BoundedWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.limit {
            self.exceeded = true;
            return Err(std::io::Error::other(UNDO_TOO_LARGE));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
enum InverseError {
    TooLarge,
    Db(rusqlite::Error),
}

fn inverse_of_bounded(session: &mut Session<'_>, limit: usize) -> Result<Arc<[u8]>, InverseError> {
    let mut changeset = BoundedWriter::new(limit);
    if let Err(e) = session.changeset_strm(&mut changeset) {
        return Err(if changeset.exceeded {
            InverseError::TooLarge
        } else {
            InverseError::Db(e)
        });
    }
    let changeset = changeset.into_inner();
    let mut inverse = BoundedWriter::new(limit);
    if let Err(e) = rusqlite::session::invert_strm(&mut changeset.as_slice(), &mut inverse) {
        return Err(if inverse.exceeded {
            InverseError::TooLarge
        } else {
            InverseError::Db(e)
        });
    }
    drop(changeset);
    Ok(Arc::from(inverse.into_inner()))
}

/// Why an inverse couldn't be applied: the entry is useless from now on.
enum Refused {
    Changed,
    Linked,
}

impl Refused {
    fn error(&self) -> AppError {
        AppError::Validation(
            match self {
                Refused::Changed => {
                    "This can’t be undone: what it changed was edited or deleted since"
                }
                Refused::Linked => "This can’t be undone: other records were linked to it since",
            }
            .to_string(),
        )
    }
}

/// Undo entry `id` (the newest when `None`). A refused undo drops the entry,
/// since it would only be refused again; other failures keep it.
#[cfg(test)]
pub(crate) fn undo_inner(
    conn: &Connection,
    stack: &UndoStack,
    id: Option<u32>,
    app_data_dir: Option<&std::path::Path>,
) -> Result<UndoEntry, AppError> {
    undo_inner_with_safety(conn, stack, id, app_data_dir, None).map(|(entry, _)| entry)
}

fn undo_inner_with_safety(
    conn: &Connection,
    stack: &UndoStack,
    id: Option<u32>,
    app_data_dir: Option<&std::path::Path>,
    prepared_safety: Option<&crate::backups::PreparedSafetySnapshot>,
) -> Result<(UndoEntry, bool), AppError> {
    let (public, inverse, bulk) = {
        let inner = stack.current();
        let entry = &inner.entries[UndoStack::position(&inner, id)?];
        (entry.public.clone(), Arc::clone(&entry.inverse), entry.bulk)
    };
    db::ensure_writable(conn)?;
    let mut used_prepared = false;
    if bulk {
        if let Some(safety) = prepared_safety {
            crate::backups::write_safety_partial(conn, safety)?;
            used_prepared = true;
        } else if let Some(dir) = app_data_dir {
            crate::backups::before_change(conn, dir, crate::backups::BackupReason::BeforeBulkEdit)?;
        }
    }
    match apply_inverse(conn, &inverse)? {
        Ok(()) => {
            stack.remove(public.id);
            Ok((public, used_prepared))
        }
        Err(refused) => {
            stack.remove(public.id);
            Err(refused.error())
        }
    }
}

/// Determine which tables could possibly gain a foreign-key violation when
/// `inverse` is applied:
/// - Any table with an `INSERT` or `UPDATE` in `inverse` that has outgoing FKs
///   (e.g. a restored split whose `account_guid` was deleted since).
/// - Any child table whose FK references a table with a `DELETE` in `inverse`
///   (e.g. `transaction_tags` linked to a transaction whose insert is being
///   undone), or references a non-PK column of an `UPDATE`d table.
///
/// Discovering FKs from `sqlite_master` + `pragma_foreign_key_list` keeps this
/// future-proof across schema versions while skipping huge unaffected tables
/// like `prices` on every transaction/split undo.
fn fk_tables_for_changeset(conn: &Connection, inverse: &[u8]) -> Result<Vec<String>, AppError> {
    let mut outgoing_touched: HashSet<String> = HashSet::new();
    let mut deleted_parents: HashSet<String> = HashSet::new();

    {
        let mut cursor = inverse;
        let reader: &mut dyn std::io::Read = &mut cursor;
        let mut iter = ChangesetIter::start_strm(&reader)?;
        while let Some(item) = iter.next()? {
            let op = item.op()?;
            let table = op.table_name().to_ascii_lowercase();
            match op.code() {
                Action::SQLITE_INSERT | Action::SQLITE_UPDATE => {
                    outgoing_touched.insert(table);
                }
                Action::SQLITE_DELETE => {
                    deleted_parents.insert(table);
                }
                _ => {
                    outgoing_touched.insert(table.clone());
                    deleted_parents.insert(table);
                }
            }
        }
    }

    if outgoing_touched.is_empty() && deleted_parents.is_empty() {
        return Ok(Vec::new());
    }

    // Collect primary-key column names for `UPDATE`/`INSERT`ed tables so a
    // child FK referencing a non-PK column is still checked conservatively.
    let mut pk_cols: std::collections::HashMap<String, HashSet<String>> =
        std::collections::HashMap::new();
    {
        let mut pk_stmt =
            conn.prepare_cached("SELECT name FROM pragma_table_info(?1) WHERE pk > 0")?;
        for table in &outgoing_touched {
            let cols: HashSet<String> = pk_stmt
                .query_map([table], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|c| c.to_ascii_lowercase())
                .collect();
            pk_cols.insert(table.clone(), cols);
        }
    }

    let all_tables: Vec<String> = {
        let mut stmt = conn.prepare_cached(
            "SELECT name FROM sqlite_master
             WHERE type = 'table'
               AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
               AND name NOT LIKE 'tx\\_fts%' ESCAPE '\\'",
        )?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };

    let mut fk_stmt =
        conn.prepare_cached("SELECT \"table\", \"to\" FROM pragma_foreign_key_list(?1)")?;
    let mut check: Vec<String> = Vec::new();
    for table in all_tables {
        let lower = table.to_ascii_lowercase();
        let fks: Vec<(String, Option<String>)> = fk_stmt
            .query_map([&table], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        if fks.is_empty() {
            continue;
        }
        let own_outgoing = outgoing_touched.contains(&lower);
        let parent_affected = fks.iter().any(|(parent, to_col)| {
            let parent_lower = parent.to_ascii_lowercase();
            if deleted_parents.contains(&parent_lower) {
                return true;
            }
            if let (Some(col), Some(pks)) = (to_col.as_deref(), pk_cols.get(&parent_lower)) {
                return !pks.contains(&col.to_ascii_lowercase());
            }
            false
        });
        if own_outgoing || parent_affected {
            check.push(table);
        }
    }
    check.sort_unstable();
    Ok(check)
}

/// Apply `inverse` in one transaction, or nothing. Foreign keys are off while
/// it runs: with them on, deleting a row would cascade to children the
/// changeset also deletes, which then look "already gone" and abort a clean
/// undo. Links are checked afterwards instead, scoped to tables touched by the
/// changeset and their FK children: any new violation (a row since linked to
/// one the undo removes, an account since deleted that a restored split needs)
/// refuses the undo.
fn apply_inverse(conn: &Connection, inverse: &[u8]) -> Result<Result<(), Refused>, AppError> {
    let tables = fk_tables_for_changeset(conn, inverse)?;
    let table_refs: Vec<&str> = tables.iter().map(String::as_str).collect();
    // `foreign_keys` can't change inside a transaction, so it is switched off
    // around it and restored on every path (including unwind).
    let fk = db::ForeignKeysGuard::disable(conn)?;
    let result = db::with_tx_err(conn, || {
        let violations_before = if table_refs.is_empty() {
            0
        } else {
            crate::migrations::foreign_key_violations_in(conn, &table_refs)?
        };
        let applied = conn.apply_strm(
            &mut &inverse[..],
            None::<fn(&str) -> bool>,
            |_: ConflictType, _| ConflictAction::SQLITE_CHANGESET_ABORT,
        );
        match applied {
            Ok(()) => {}
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::OperationAborted =>
            {
                return Err(Undo::Refused(Refused::Changed));
            }
            Err(e) => return Err(Undo::Failed(e.into())),
        }
        if !table_refs.is_empty()
            && crate::migrations::foreign_key_violations_in(conn, &table_refs)? > violations_before
        {
            return Err(Undo::Refused(Refused::Linked));
        }
        Ok(())
    });
    let restore = fk.restore();
    let outcome = match result {
        Ok(()) => Ok(Ok(())),
        Err(Undo::Refused(refused)) => Ok(Err(refused)),
        Err(Undo::Failed(e)) => Err(e),
    };
    restore?;
    outcome
}

/// Inner error of [`apply_inverse`]'s transaction, so a refusal rolls it back
/// like any failure.
enum Undo {
    Refused(Refused),
    Failed(AppError),
}

impl From<rusqlite::Error> for Undo {
    fn from(e: rusqlite::Error) -> Self {
        Undo::Failed(e.into())
    }
}

/// Undo a recorded change: `id` from its toast, or the newest one
/// (Ctrl/Cmd+Z). Refused when the rows it touched changed since.
#[tauri::command]
#[specta::specta]
pub async fn undo_change(
    state: State<'_, AppState>,
    id: Option<u32>,
) -> Result<UndoEntry, AppError> {
    let prepared_safety = if state.undo.is_bulk(id) {
        let book_path = db::run_read_blocking_ro(state.db.clone(), |conn, read_only| {
            if read_only {
                return Ok(None);
            }
            Ok(crate::backups::book_path_for_conn(conn))
        })
        .await?;
        match book_path {
            Some(path) => {
                let app_data_dir = state.app_data_dir.clone();
                Some(
                    db::run_io(move || {
                        crate::backups::prepare_safety_snapshot(
                            &app_data_dir,
                            &path,
                            crate::backups::BackupReason::BeforeBulkEdit,
                        )
                    })
                    .await?,
                )
            }
            None => None,
        }
    } else {
        None
    };

    let stack = state.undo.clone();
    let app_data_dir = state.app_data_dir.clone();
    let (entry, safety_to_publish) = run_blocking(state.db.clone(), move |conn| {
        let (entry, used_prepared) = undo_inner_with_safety(
            conn,
            &stack,
            id,
            Some(&app_data_dir),
            prepared_safety.as_ref(),
        )?;
        Ok((entry, if used_prepared { prepared_safety } else { None }))
    })
    .await?;

    if let Some(safety) = safety_to_publish {
        let _ = db::run_io(move || {
            if let Err(e) = crate::backups::publish_safety_snapshot(safety, None) {
                log::warn!("couldn't publish before-bulk-undo safety backup: {e}");
            }
            Ok(())
        })
        .await;
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    fn setup() -> (Connection, UndoStack, Arc<AtomicU64>) {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('eur', 'EUR', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, commodity_guid) VALUES
               ('root', 'Root', 'ROOT', NULL, 'eur'),
               ('bank', 'Bank', 'BANK', 'root', 'eur'),
               ('food', 'Food', 'EXPENSE', 'root', 'eur'),
               ('fun', 'Fun', 'EXPENSE', 'root', 'eur');
             INSERT INTO transactions (guid, post_date, description) VALUES
               ('t1', '2026-01-05', 'Groceries');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state) VALUES
               ('s1', 't1', 'bank', -100000, -100000000, 'n'),
               ('s2', 't1', 'food', 100000, 100000000, 'n');
             INSERT INTO tags (guid, name, created_at) VALUES ('g1', 'trip', '2026-01-01');
             INSERT INTO transaction_tags (tx_guid, tag_guid) VALUES ('t1', 'g1');",
        )
        .unwrap();
        let generation = Arc::new(AtomicU64::new(0));
        let stack = UndoStack::new(generation.clone());
        (conn, stack, generation)
    }

    fn rec(conn: &Connection, stack: &UndoStack, label: &str, sql: &str) -> Option<UndoEntry> {
        record(
            conn,
            stack,
            false,
            |_| Some(label.to_string()),
            || db::with_tx_err(conn, || conn.execute_batch(sql).map_err(AppError::from)),
        )
        .unwrap()
        .1
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn description(conn: &Connection) -> Option<String> {
        conn.query_row(
            "SELECT description FROM transactions WHERE guid = 't1'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn undoing_a_delete_restores_cascaded_rows() {
        let (conn, stack, _) = setup();
        let entry = rec(
            &conn,
            &stack,
            "Delete transaction",
            "DELETE FROM transactions WHERE guid = 't1'",
        )
        .unwrap();
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM splits"), 0);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM transaction_tags"), 0);

        let undone = undo_inner(&conn, &stack, None, None).unwrap();
        assert_eq!(undone, entry);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM transactions"), 1);
        assert_eq!(count(&conn, "SELECT SUM(value_units) FROM splits"), 0);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM splits"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM transaction_tags"), 1);
        assert_eq!(stack.len(), 0);
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1, "foreign keys are back on");
    }

    #[test]
    fn undoing_an_insert_deletes_parent_and_children() {
        let (conn, stack, _) = setup();
        rec(
            &conn,
            &stack,
            "Add transaction",
            "INSERT INTO transactions (guid, post_date) VALUES ('t2', '2026-01-06');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
               VALUES ('s3', 't2', 'bank', 5, 5), ('s4', 't2', 'fun', -5, -5);",
        )
        .unwrap();
        undo_inner(&conn, &stack, None, None).unwrap();
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM transactions"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM splits"), 2);
    }

    #[test]
    fn undoing_an_edit_restores_old_values() {
        let (conn, stack, _) = setup();
        rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE transactions SET description = 'Dinner' WHERE guid = 't1';
             UPDATE splits SET account_guid = 'fun' WHERE guid = 's2';",
        )
        .unwrap();
        undo_inner(&conn, &stack, None, None).unwrap();
        assert_eq!(description(&conn).as_deref(), Some("Groceries"));
        let account: String = conn
            .query_row(
                "SELECT account_guid FROM splits WHERE guid = 's2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(account, "food");
    }

    #[test]
    fn undo_aborts_when_a_row_changed_since() {
        let (conn, stack, _) = setup();
        let entry = rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE transactions SET description = 'Dinner' WHERE guid = 't1';
             UPDATE splits SET value_units = 200000 WHERE guid = 's2';
             UPDATE splits SET value_units = -200000 WHERE guid = 's1';",
        )
        .unwrap();
        // A later edit outside the stack.
        conn.execute(
            "UPDATE transactions SET description = 'Lunch' WHERE guid = 't1'",
            [],
        )
        .unwrap();

        let err = undo_inner(&conn, &stack, Some(entry.id), None).unwrap_err();
        assert!(matches!(err, AppError::Validation(_)), "{err:?}");
        // Nothing was half-applied, and the useless entry is gone.
        assert_eq!(description(&conn).as_deref(), Some("Lunch"));
        assert_eq!(
            count(&conn, "SELECT value_units FROM splits WHERE guid = 's2'"),
            200000
        );
        assert_eq!(stack.len(), 0);
    }

    #[test]
    fn undo_aborts_when_a_deleted_row_is_gone() {
        let (conn, stack, _) = setup();
        rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE transactions SET num = '7' WHERE guid = 't1'",
        )
        .unwrap();
        conn.execute("DELETE FROM transactions WHERE guid = 't1'", [])
            .unwrap();
        assert!(undo_inner(&conn, &stack, None, None).is_err());
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM transactions"), 0);
    }

    #[test]
    fn undo_refuses_to_orphan_rows_linked_since() {
        let (conn, stack, _) = setup();
        rec(
            &conn,
            &stack,
            "Add transaction",
            "INSERT INTO transactions (guid, post_date) VALUES ('t2', '2026-01-06');",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transaction_tags (tx_guid, tag_guid) VALUES ('t2', 'g1')",
            [],
        )
        .unwrap();
        let err = undo_inner(&conn, &stack, None, None).unwrap_err();
        assert!(err.to_string().contains("linked"), "{err}");
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM transactions WHERE guid = 't2'"),
            1
        );
    }

    #[test]
    fn undo_refuses_to_restore_rows_whose_parent_is_gone() {
        let (conn, stack, _) = setup();
        rec(
            &conn,
            &stack,
            "Delete transaction",
            "DELETE FROM transactions WHERE guid = 't1'",
        )
        .unwrap();
        conn.execute("DELETE FROM accounts WHERE guid = 'food'", [])
            .unwrap();
        assert!(undo_inner(&conn, &stack, None, None).is_err());
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM transactions"), 0);
    }

    #[test]
    fn an_older_entry_undoes_on_its_own() {
        let (conn, stack, _) = setup();
        let first = rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE transactions SET num = '7' WHERE guid = 't1'",
        )
        .unwrap();
        let second = rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE splits SET memo = 'x' WHERE guid = 's1'",
        )
        .unwrap();
        assert_ne!(first.id, second.id);
        undo_inner(&conn, &stack, Some(first.id), None).unwrap();
        let num: Option<String> = conn
            .query_row("SELECT num FROM transactions WHERE guid = 't1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(num, None);
        assert_eq!(stack.len(), 1);
        assert!(undo_inner(&conn, &stack, Some(first.id), None).is_err());
    }

    #[test]
    fn changes_that_write_nothing_are_not_recorded() {
        let (conn, stack, _) = setup();
        assert!(rec(
            &conn,
            &stack,
            "Edit",
            "UPDATE transactions SET num = NULL WHERE guid = 'x'"
        )
        .is_none());
        let failed = record(
            &conn,
            &stack,
            false,
            |_: &()| Some("Edit".into()),
            || Err(AppError::Validation("no".into())),
        );
        assert!(failed.is_err());
        assert_eq!(stack.len(), 0);
        let err = undo_inner(&conn, &stack, None, None).unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
    }

    #[test]
    fn a_book_change_clears_the_stack() {
        let (conn, stack, generation) = setup();
        let entry = rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE transactions SET num = '7' WHERE guid = 't1'",
        )
        .unwrap();
        generation.fetch_add(1, Ordering::SeqCst);
        assert_eq!(stack.len(), 0);
        assert!(matches!(
            undo_inner(&conn, &stack, Some(entry.id), None),
            Err(AppError::NotFound(_))
        ));
        // Ids keep counting, so an old toast can't undo a new entry.
        let next = rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE transactions SET num = '8' WHERE guid = 't1'",
        )
        .unwrap();
        assert!(next.id > entry.id);
    }

    #[test]
    fn the_stack_is_bounded() {
        let (conn, stack, _) = setup();
        for i in 0..(MAX_ENTRIES + 5) {
            rec(
                &conn,
                &stack,
                "Edit transaction",
                &format!("UPDATE transactions SET num = '{i}' WHERE guid = 't1'"),
            )
            .unwrap();
        }
        assert_eq!(stack.len(), MAX_ENTRIES);
    }

    #[test]
    fn undo_on_a_read_only_book_is_refused() {
        let (conn, stack, _) = setup();
        rec(
            &conn,
            &stack,
            "Edit transaction",
            "UPDATE transactions SET num = '7' WHERE guid = 't1'",
        )
        .unwrap();
        conn.execute_batch("PRAGMA query_only = ON;").unwrap();
        let err = undo_inner(&conn, &stack, None, None).unwrap_err();
        assert!(!matches!(err, AppError::NotFound(_)));
        conn.execute_batch("PRAGMA query_only = OFF;").unwrap();
        // Still there to retry.
        assert_eq!(stack.len(), 1);
    }

    /// Applying an inverse changeset counts as a write, so an undo refreshes
    /// mounted pages like the change it reverts (`db::with_conn`).
    #[test]
    fn an_undo_is_reported_as_a_write() {
        let (conn, stack, generation) = setup();
        record(
            &conn,
            &stack,
            false,
            |_: &()| Some("Tag renamed".to_string()),
            || {
                conn.execute("UPDATE tags SET name = 'other' WHERE guid = 'g1'", [])?;
                Ok(())
            },
        )
        .unwrap();
        let writes = Arc::new(AtomicU64::new(0));
        let sink = writes.clone();
        let db = db::Database::new(conn, generation, move |_, _| {
            sink.fetch_add(1, Ordering::SeqCst);
        });
        db::with_conn(&db, "test::undo", |conn| {
            undo_inner(conn, &stack, None, None)
        })
        .unwrap();
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn bounded_writer_and_session_streaming_abort_past_cap() {
        use std::io::Write;
        let mut writer = BoundedWriter::new(4);
        assert_eq!(writer.write(b"ab").unwrap(), 2);
        assert_eq!(writer.write(b"cd").unwrap(), 2);
        assert!(!writer.exceeded);
        let err = writer.write(b"e").unwrap_err();
        assert!(writer.exceeded);
        assert!(err.to_string().contains(UNDO_TOO_LARGE), "{err}");
        assert_eq!(writer.into_inner(), b"abcd");

        // End-to-end with a real SQLite session: a blob change exceeding the
        // streaming cap returns `TooLarge` instead of buffering the whole blob.
        let (conn, _, _) = setup();
        let big_blob = vec![0x42u8; 4096];
        let mut session = Session::new(&conn).unwrap();
        session.attach::<&str>(None).unwrap();
        conn.execute(
            "INSERT INTO attachments (guid, tx_guid, filename, mime_type, byte_size, data, created_at)
             VALUES ('a-big', 't1', 'big.pdf', 'application/pdf', 4096, ?1, '2026-01-01')",
            [&big_blob],
        )
        .unwrap();
        assert!(matches!(
            inverse_of_bounded(&mut session, 1024),
            Err(InverseError::TooLarge)
        ));
        let inverse = inverse_of_bounded(&mut session, 16 * 1024).unwrap();
        assert!(inverse.len() > 4096);
    }

    #[test]
    fn apply_inverse_restores_foreign_keys_on_refusal_and_error() {
        let (conn, stack, _) = setup();
        let fk_on = |c: &Connection| -> i64 {
            c.query_row("PRAGMA foreign_keys", [], |r| r.get(0))
                .unwrap()
        };

        // Malformed changeset triggers an error inside `apply_inverse`.
        assert!(apply_inverse(&conn, b"not-a-valid-changeset").is_err());
        assert_eq!(fk_on(&conn), 1, "FK restored after apply_strm error");

        // Refused::Changed also leaves foreign keys enabled.
        rec(
            &conn,
            &stack,
            "Edit",
            "UPDATE transactions SET num = '1' WHERE guid = 't1'",
        )
        .unwrap();
        conn.execute("UPDATE transactions SET num = '2' WHERE guid = 't1'", [])
            .unwrap();
        assert!(undo_inner(&conn, &stack, None, None).is_err());
        assert_eq!(fk_on(&conn), 1, "FK restored after conflict refusal");

        // Refused::Linked also leaves foreign keys enabled.
        rec(
            &conn,
            &stack,
            "Add",
            "INSERT INTO transactions (guid, post_date) VALUES ('t2', '2026-01-06')",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transaction_tags (tx_guid, tag_guid) VALUES ('t2', 'g1')",
            [],
        )
        .unwrap();
        assert!(undo_inner(&conn, &stack, None, None).is_err());
        assert_eq!(fk_on(&conn), 1, "FK restored after FK check refusal");
    }

    #[test]
    fn scoped_fk_check_skips_prices_for_tx_and_split_undos() {
        let (conn, stack, _) = setup();
        // Transaction update: only checks `transactions` itself, skipping `splits` and `prices`.
        rec(
            &conn,
            &stack,
            "Edit tx",
            "UPDATE transactions SET description = 'Updated' WHERE guid = 't1'",
        )
        .unwrap();
        let inv = Arc::clone(&stack.current().entries.back().unwrap().inverse);
        let tables = fk_tables_for_changeset(&conn, &inv).unwrap();
        assert_eq!(tables, vec!["transactions"]);
        assert!(!tables.iter().any(|t| t == "prices"));

        // Transaction delete (inverse inserts tx + splits + transaction_tags): skips `prices`.
        rec(
            &conn,
            &stack,
            "Delete tx",
            "DELETE FROM transactions WHERE guid = 't1'",
        )
        .unwrap();
        let inv = Arc::clone(&stack.current().entries.back().unwrap().inverse);
        let tables = fk_tables_for_changeset(&conn, &inv).unwrap();
        assert!(tables.iter().any(|t| t == "transactions"));
        assert!(tables.iter().any(|t| t == "splits"));
        assert!(tables.iter().any(|t| t == "transaction_tags"));
        assert!(!tables.iter().any(|t| t == "prices"));

        // Transaction insert (inverse deletes tx): checks FK children of `transactions`, skips `prices`.
        rec(
            &conn,
            &stack,
            "Add tx",
            "INSERT INTO transactions (guid, post_date) VALUES ('t9', '2026-01-08')",
        )
        .unwrap();
        let inv = Arc::clone(&stack.current().entries.back().unwrap().inverse);
        let tables = fk_tables_for_changeset(&conn, &inv).unwrap();
        assert!(tables.iter().any(|t| t == "splits"));
        assert!(tables.iter().any(|t| t == "attachments"));
        assert!(tables.iter().any(|t| t == "transaction_tags"));
        assert!(!tables.iter().any(|t| t == "prices"));
    }

    #[test]
    fn fts_stays_in_sync_across_create_update_delete_undo_and_vacuum() {
        let (conn, stack, _) = setup();
        let fts_hits = |c: &Connection, term: &str| -> Vec<String> {
            let mut stmt = c
                .prepare("SELECT tx_guid FROM tx_fts WHERE tx_fts MATCH ?1 ORDER BY tx_guid")
                .unwrap();
            stmt.query_map([crate::sql::fts5_trigram_query(term)], |r| r.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };

        // Initial seed tx 't1' has description 'Groceries' and tag 'trip'.
        assert_eq!(fts_hits(&conn, "grocer"), vec!["t1"]);
        assert_eq!(fts_hits(&conn, "trip"), vec!["t1"]);

        // 1. Create + undo create.
        rec(
            &conn,
            &stack,
            "Add tx",
            "INSERT INTO payees (guid, name, created_at) VALUES ('p1', 'Roastery', '2026-01-01');
             INSERT INTO transactions (guid, post_date, description, payee_guid) VALUES ('t2', '2026-01-06', 'Morning Espresso', 'p1');
             INSERT INTO splits (guid, tx_guid, account_guid, memo, value_units, quantity_units)
               VALUES ('s3', 't2', 'bank', 'oatmilk', -50000, -50000000),
                      ('s4', 't2', 'food', NULL, 50000, 50000000);
             INSERT INTO transaction_tags (tx_guid, tag_guid) VALUES ('t2', 'g1');",
        )
        .unwrap();
        assert_eq!(fts_hits(&conn, "espres"), vec!["t2"]);
        assert_eq!(fts_hits(&conn, "roast"), vec!["t2"]);
        assert_eq!(fts_hits(&conn, "oatm"), vec!["t2"]);
        assert_eq!(fts_hits(&conn, "trip"), vec!["t1", "t2"]);

        undo_inner(&conn, &stack, None, None).unwrap();
        assert!(fts_hits(&conn, "espres").is_empty());
        assert!(fts_hits(&conn, "roast").is_empty());
        assert!(fts_hits(&conn, "oatm").is_empty());
        assert_eq!(fts_hits(&conn, "trip"), vec!["t1"]);

        // 2. Update description + split memo + undo update.
        rec(
            &conn,
            &stack,
            "Edit tx",
            "UPDATE transactions SET description = 'Farmers Market' WHERE guid = 't1';
             UPDATE splits SET memo = 'apples' WHERE guid = 's1';",
        )
        .unwrap();
        assert!(fts_hits(&conn, "grocer").is_empty());
        assert_eq!(fts_hits(&conn, "market"), vec!["t1"]);
        assert_eq!(fts_hits(&conn, "appl"), vec!["t1"]);

        undo_inner(&conn, &stack, None, None).unwrap();
        assert_eq!(fts_hits(&conn, "grocer"), vec!["t1"]);
        assert!(fts_hits(&conn, "market").is_empty());
        assert!(fts_hits(&conn, "appl").is_empty());

        // 3. Delete + undo delete restores description and tag in FTS.
        rec(
            &conn,
            &stack,
            "Delete tx",
            "DELETE FROM transactions WHERE guid = 't1'",
        )
        .unwrap();
        assert!(fts_hits(&conn, "grocer").is_empty());
        assert!(fts_hits(&conn, "trip").is_empty());

        undo_inner(&conn, &stack, None, None).unwrap();
        assert_eq!(fts_hits(&conn, "grocer"), vec!["t1"]);
        assert_eq!(fts_hits(&conn, "trip"), vec!["t1"]);

        // 4. Payee / tag rename and FK-cascaded delete keep FTS accurate.
        conn.execute(
            "INSERT INTO payees (guid, name, created_at) VALUES ('p2', 'Bodega', '2026-01-01')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE transactions SET payee_guid = 'p2' WHERE guid = 't1'",
            [],
        )
        .unwrap();
        assert_eq!(fts_hits(&conn, "bodeg"), vec!["t1"]);
        conn.execute(
            "UPDATE payees SET name = 'CornerShop' WHERE guid = 'p2'",
            [],
        )
        .unwrap();
        assert!(fts_hits(&conn, "bodeg").is_empty());
        assert_eq!(fts_hits(&conn, "corner"), vec!["t1"]);
        conn.execute("DELETE FROM payees WHERE guid = 'p2'", [])
            .unwrap();
        assert!(fts_hits(&conn, "corner").is_empty());
        assert_eq!(fts_hits(&conn, "grocer"), vec!["t1"]);

        conn.execute("UPDATE tags SET name = 'holiday' WHERE guid = 'g1'", [])
            .unwrap();
        assert!(fts_hits(&conn, "trip").is_empty());
        assert_eq!(fts_hits(&conn, "holid"), vec!["t1"]);
        conn.execute("DELETE FROM tags WHERE guid = 'g1'", [])
            .unwrap();
        assert!(fts_hits(&conn, "holid").is_empty());
        assert_eq!(fts_hits(&conn, "grocer"), vec!["t1"]);

        // 5. VACUUM INTO preserves docid/rowid alignment so later updates/deletes stay valid.
        let dir = std::env::temp_dir().join(format!("spendo-undo-fts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy_path = dir.join("vacuumed.spendo");
        conn.execute("VACUUM INTO ?1", [copy_path.to_str().unwrap()])
            .unwrap();
        let copy = db::connect_db(&copy_path).unwrap();
        assert_eq!(fts_hits(&copy, "grocer"), vec!["t1"]);
        copy.execute(
            "UPDATE transactions SET description = 'Bakery' WHERE guid = 't1'",
            [],
        )
        .unwrap();
        assert!(fts_hits(&copy, "grocer").is_empty());
        assert_eq!(fts_hits(&copy, "baker"), vec!["t1"]);
        copy.execute("DELETE FROM transactions WHERE guid = 't1'", [])
            .unwrap();
        assert!(fts_hits(&copy, "baker").is_empty());
        drop(copy);
        std::fs::remove_dir_all(&dir).ok();
    }
}
