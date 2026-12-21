//! Detects a book file replaced or changed behind the open connection.
//!
//! Sync tools (Syncthing & co.) update a file by writing a temp copy and
//! renaming it over the original. A connection opened before that keeps
//! pointing at the old, now unlinked inode: every later write lands there and
//! is lost when the app quits. So the identity of the file each connection
//! opened is recorded, checked before every checked DB command
//! (`db::with_conn`) and refreshed after it, so our own writes never count as
//! a change. A mismatch fails the command with `AppError::BookChanged` and the
//! frontend reopens the book (`books::reload_changed_book`). A rename-over
//! *during* a writing command is caught afterwards: the orphaned write is kept
//! as a sync conflict copy and the command fails the same way
//! (`keep_write_if_replaced`).
//!
//! Records are keyed by the connection's own file name (`Connection::path`),
//! so in-memory connections (placeholder, tests) are never watched and a
//! process-wide registry stays correct with one active book.

use rusqlite::Connection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use crate::db::{self, AppError};

/// What a file looked like when last seen by this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    /// `(device, inode)` on Unix, the only platforms Spendo supports (macOS
    /// and Linux). Elsewhere it is `None`: a rename-over is then caught only
    /// when size or mtime differ.
    file_id: Option<(u64, u64)>,
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FileChange {
    Unchanged,
    /// Same file, different size or mtime: written by someone else.
    Modified,
    /// Another file now sits at the path (rename-over).
    Replaced,
    /// Nothing (readable) at the path anymore.
    Missing,
}

impl FileIdentity {
    pub(crate) fn read(path: &Path) -> Option<FileIdentity> {
        let meta = std::fs::metadata(path).ok()?;
        Some(FileIdentity {
            file_id: file_id(&meta),
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }

    fn same_file(&self, other: &FileIdentity) -> bool {
        self.file_id == other.file_id
    }
}

#[cfg(unix)]
fn file_id(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn file_id(_meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// Compare the recorded identity with what is on disk now.
pub(crate) fn compare(recorded: &FileIdentity, current: Option<&FileIdentity>) -> FileChange {
    match current {
        None => FileChange::Missing,
        Some(now) if !recorded.same_file(now) => FileChange::Replaced,
        Some(now) if now != recorded => FileChange::Modified,
        Some(_) => FileChange::Unchanged,
    }
}

fn registry() -> &'static Mutex<HashMap<String, FileIdentity>> {
    static WATCHED: OnceLock<Mutex<HashMap<String, FileIdentity>>> = OnceLock::new();
    WATCHED.get_or_init(Default::default)
}

/// Pre-verified identities staged right before a `run_swap_blocking` closure
/// returns `Ok`, consumed by the immediate [`watch`] call in `db::with_swap_conn`.
/// That guarantees a rename-over in the window between opening a file and
/// `with_swap_conn` calling `watch(&conn)` can never record the new file's
/// inode under an open connection pinned to the old inode.
fn staged_watches() -> &'static Mutex<HashMap<String, FileIdentity>> {
    static STAGED: OnceLock<Mutex<HashMap<String, FileIdentity>>> = OnceLock::new();
    STAGED.get_or_init(Default::default)
}

/// File name of a file-backed connection; `None` for in-memory ones.
fn book_file(conn: &Connection) -> Option<String> {
    conn.path().filter(|p| !p.is_empty()).map(str::to_string)
}

/// Verify that the file `conn` just opened still matches the identity captured
/// immediately before `Connection::open` (guarding against a rename-over
/// between capture and open, or during open-time migration).
///
/// When `allow_own_writes` is false (read-only open), any change on disk fails
/// with `AppError::BookChanged`. When true (a writable open that may have
/// migrated, converted WAL, or seeded defaults), size/mtime updates on the same
/// file (`same_file`) are accepted while replacement or removal fails.
///
/// Returns the verified on-disk identity to pass into [`stage_verified_watch`].
pub(crate) fn verify_opened(
    conn: &Connection,
    before_open: Option<&FileIdentity>,
    allow_own_writes: bool,
) -> Result<Option<FileIdentity>, AppError> {
    let Some(path) = book_file(conn) else {
        return Ok(None);
    };
    let current = FileIdentity::read(Path::new(&path));
    if let Some(before) = before_open {
        let unchanged = match compare(before, current.as_ref()) {
            FileChange::Unchanged => true,
            FileChange::Modified => allow_own_writes,
            FileChange::Replaced | FileChange::Missing => false,
        };
        if !unchanged {
            return Err(AppError::BookChanged(
                "This book was updated on another device while opening. Please try again"
                    .to_string(),
            ));
        }
    }
    Ok(current)
}

/// Confirm `conn`'s file on disk still matches `expected` (captured right after
/// opening) and stage that exact identity for the immediate [`watch`] call in
/// `db::with_swap_conn`. Call only as the final fallible step before a
/// `run_swap_blocking` closure returns `Ok`.
pub(crate) fn stage_verified_watch(
    conn: &Connection,
    expected: Option<&FileIdentity>,
) -> Result<(), AppError> {
    let Some(path) = book_file(conn) else {
        return Ok(());
    };
    let Some(expected) = expected else {
        return Ok(());
    };
    let current = FileIdentity::read(Path::new(&path));
    if compare(expected, current.as_ref()) != FileChange::Unchanged {
        return Err(AppError::BookChanged(
            "This book was updated on another device while opening. Please try again".to_string(),
        ));
    }
    db::lock(staged_watches()).insert(path, expected.clone());
    Ok(())
}

/// For an in-place rewrite inside `run_swap_blocking` (such as restore): verify
/// the path still holds the same file `conn` originally opened (keeping a
/// conflict copy and returning `BookChanged` if it was replaced or removed) and
/// stage its updated identity for the immediate [`watch`] call in
/// `db::with_swap_conn`.
pub(crate) fn stage_same_file_watch(conn: &Connection) -> Result<(), AppError> {
    let Some(path) = book_file(conn) else {
        return Ok(());
    };
    let recorded = db::lock(registry()).get(&path).cloned();
    let Some(recorded) = recorded else {
        return Ok(());
    };
    let current = FileIdentity::read(Path::new(&path));
    match compare(&recorded, current.as_ref()) {
        FileChange::Unchanged | FileChange::Modified => {
            if let Some(now) = current {
                db::lock(staged_watches()).insert(path, now);
            }
            Ok(())
        }
        FileChange::Replaced | FileChange::Missing => keep_write_if_replaced(conn),
    }
}

/// Start watching the file `conn` has open, replacing any earlier record for
/// that path. Call right after opening a book (startup, open, create, Save As,
/// reload) — never on a connection that may already be stale.
pub(crate) fn watch(conn: &Connection) {
    let Some(path) = book_file(conn) else { return };
    let identity = db::lock(staged_watches())
        .remove(&path)
        .or_else(|| FileIdentity::read(Path::new(&path)));
    let mut watched = db::lock(registry());
    match identity {
        Some(identity) => {
            watched.insert(path, identity);
        }
        None => {
            watched.remove(&path);
        }
    }
}

/// Return the path and recorded identity currently watched for `conn`, if any.
pub(crate) fn watched_identity(conn: &Connection) -> Option<(PathBuf, FileIdentity)> {
    let path = book_file(conn)?;
    let identity = db::lock(registry()).get(&path).cloned()?;
    Some((PathBuf::from(path), identity))
}

/// Fail with `BookChanged` when the file `conn` opened is no longer the one
/// on disk. Unwatched connections always pass.
pub(crate) fn ensure_unchanged(conn: &Connection) -> Result<(), AppError> {
    let Some(path) = book_file(conn) else {
        return Ok(());
    };
    let watched = db::lock(registry());
    let Some(recorded) = watched.get(&path) else {
        return Ok(());
    };
    match compare(recorded, FileIdentity::read(Path::new(&path)).as_ref()) {
        FileChange::Unchanged => Ok(()),
        FileChange::Missing => Err(AppError::BookChanged(
            "The book file was moved or deleted, so nothing was saved".to_string(),
        )),
        FileChange::Modified | FileChange::Replaced => Err(AppError::BookChanged(
            "This book was updated on another device, so nothing was saved".to_string(),
        )),
    }
}

/// Device token in the conflict copies Spendo writes itself, in the slot
/// where Syncthing puts its short device ID.
pub(crate) const CONFLICT_DEVICE: &str = "SPENDO";

/// Call after a checked command wrote: when the file was renamed over (or
/// removed) while it ran, the write committed into the orphaned inode, which
/// is freed once the connection closes. Copy that inode next to the book as a
/// sync conflict copy (`VACUUM INTO` still reads it through the open
/// connection), so the banner and `/sync-conflict` review offer it, and fail
/// with `BookChanged` so the caller isn't told it saved and the frontend
/// reloads the new file. The record is left alone: the next check still sees
/// the replacement.
pub(crate) fn keep_write_if_replaced(conn: &Connection) -> Result<(), AppError> {
    let Some(path) = book_file(conn) else {
        return Ok(());
    };
    let change = {
        let watched = db::lock(registry());
        let Some(recorded) = watched.get(&path) else {
            return Ok(());
        };
        compare(recorded, FileIdentity::read(Path::new(&path)).as_ref())
    };
    let what = match change {
        FileChange::Unchanged | FileChange::Modified => return Ok(()),
        FileChange::Replaced => "This book changed on another device while saving",
        FileChange::Missing => "The book file was moved or deleted while saving",
    };
    match write_conflict_copy(conn, Path::new(&path)) {
        Ok(_) => Err(AppError::BookChanged(format!(
            "{what}. Your change is in a conflict copy"
        ))),
        Err(e) => {
            log::error!("keeping a write to a replaced book failed: {e}");
            Err(AppError::BookChanged(format!(
                "{what}, and we couldn't keep your change: {e}"
            )))
        }
    }
}

/// `VACUUM INTO` the connection's database at
/// `<stem>.sync-conflict-<YYYYMMDD>-<HHMMSS>-SPENDO[n].<ext>` next to `book`,
/// through a hidden `.partial` file so a sync tool never picks up half a copy.
fn write_conflict_copy(conn: &Connection, book: &Path) -> Result<PathBuf, String> {
    let dir = book.parent().ok_or("the book has no folder")?;
    let stem = book.file_stem().ok_or("the book has no file name")?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let target = (0..100)
        .map(|n| {
            let device = match n {
                0 => CONFLICT_DEVICE.to_string(),
                n => format!("{CONFLICT_DEVICE}{n}"),
            };
            let mut name = stem.to_os_string();
            name.push(format!(".sync-conflict-{stamp}-{device}"));
            if let Some(ext) = book.extension() {
                name.push(".");
                name.push(ext);
            }
            dir.join(name)
        })
        .find(|candidate| !candidate.exists())
        .ok_or("too many conflict copies this second")?;
    let mut partial_name = std::ffi::OsString::from(".");
    partial_name.push(target.file_name().unwrap_or_default());
    partial_name.push(".partial");
    let partial = dir.join(partial_name);
    std::fs::remove_file(&partial).ok();
    let escaped = partial.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{escaped}';"))
        .map_err(|e| e.to_string())?;
    std::fs::rename(&partial, &target).map_err(|e| {
        std::fs::remove_file(&partial).ok();
        e.to_string()
    })?;
    Ok(target)
}

/// Adopt our own writes after a checked command: record the new size and
/// mtime, but only while the path still holds the same file. A rename-over
/// that happened mid-command stays detected for the next one.
pub(crate) fn refresh(conn: &Connection) {
    let Some(path) = book_file(conn) else { return };
    let mut watched = db::lock(registry());
    let Some(recorded) = watched.get_mut(&path) else {
        return;
    };
    if let Some(now) = FileIdentity::read(Path::new(&path)) {
        if recorded.same_file(&now) {
            *recorded = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use std::path::PathBuf;
    use std::time::Duration;

    fn identity(file_id: (u64, u64), len: u64, secs: u64) -> FileIdentity {
        FileIdentity {
            file_id: Some(file_id),
            len,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
        }
    }

    #[test]
    fn compare_tells_unchanged_modified_replaced_and_missing_apart() {
        let recorded = identity((1, 10), 4096, 100);
        assert_eq!(
            compare(&recorded, Some(&recorded.clone())),
            FileChange::Unchanged
        );
        assert_eq!(
            compare(&recorded, Some(&identity((1, 10), 8192, 100))),
            FileChange::Modified
        );
        assert_eq!(
            compare(&recorded, Some(&identity((1, 10), 4096, 200))),
            FileChange::Modified
        );
        // Same size and mtime but another inode: a rename-over.
        assert_eq!(
            compare(&recorded, Some(&identity((1, 11), 4096, 100))),
            FileChange::Replaced
        );
        assert_eq!(compare(&recorded, None), FileChange::Missing);
    }

    fn tmp_book(tag: &str) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("spendo-book-file-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.spendo");
        (dir, path)
    }

    fn open(path: &Path) -> Connection {
        let conn = db::connect_db(&path.to_path_buf()).unwrap();
        db::init_db(&conn).unwrap();
        conn
    }

    fn insert_commodity(conn: &Connection, guid: &str) {
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES (?1, 'X', 'CURRENCY')",
            [guid],
        )
        .unwrap();
    }

    #[test]
    fn own_writes_are_adopted_after_refresh() {
        let (dir, path) = tmp_book("own");
        let conn = open(&path);
        watch(&conn);
        assert!(ensure_unchanged(&conn).is_ok());
        insert_commodity(&conn, "c-1");
        refresh(&conn);
        assert!(ensure_unchanged(&conn).is_ok());
        drop(conn);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_renamed_over_file_is_detected() {
        let (dir, path) = tmp_book("replaced");
        let conn = open(&path);
        watch(&conn);

        // What a sync tool does: write a temp copy, rename it over the book.
        let incoming = dir.join(".syncthing.book.spendo.tmp");
        {
            let other = open(&incoming);
            insert_commodity(&other, "c-remote");
        }
        std::fs::rename(&incoming, &path).unwrap();

        let err = ensure_unchanged(&conn).unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        // Refreshing must not adopt the new file as ours.
        refresh(&conn);
        assert!(ensure_unchanged(&conn).is_err());

        // Reopening (the reload path) watches the new file.
        let reopened = open(&path);
        watch(&reopened);
        assert!(ensure_unchanged(&reopened).is_ok());
        let remote: i64 = reopened
            .query_row(
                "SELECT COUNT(*) FROM commodities WHERE guid = 'c-remote'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remote, 1);
        drop((conn, reopened));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Done-when of the issue: a write after a rename-over is refused, not
    /// silently written into the orphaned file.
    #[test]
    fn checked_commands_refuse_to_write_after_a_rename_over() {
        let (dir, path) = tmp_book("refused");
        let conn = open(&path);
        watch(&conn);
        let db = Database::unobserved(conn);
        db::with_conn(&db, "test::write", |conn| {
            insert_commodity(conn, "c-before");
            Ok(())
        })
        .unwrap();

        let incoming = dir.join("incoming.spendo");
        drop(open(&incoming));
        std::fs::rename(&incoming, &path).unwrap();

        let mut ran = false;
        let err = db::with_conn(&db, "test::write", |conn| {
            ran = true;
            insert_commodity(conn, "c-lost");
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        assert!(!ran, "the closure must not run on a replaced book");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn count_commodity(conn: &Connection, guid: &str) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM commodities WHERE guid = ?1",
            [guid],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// A rename-over while a command runs (after the check, before COMMIT):
    /// the write lands in the orphaned inode. It must not report success, the
    /// write must survive as a conflict copy the banner lists, and reload
    /// must still adopt the new file.
    #[test]
    fn a_write_during_a_rename_over_fails_and_is_kept_as_a_conflict_copy() {
        let (dir, path) = tmp_book("mid-command");
        let conn = open(&path);
        watch(&conn);
        let db = Database::unobserved(conn);

        let incoming = dir.join("incoming.spendo");
        {
            let other = open(&incoming);
            insert_commodity(&other, "c-remote");
        }
        let err = db::with_conn(&db, "test::write", |conn| {
            db::with_tx_err(conn, || -> Result<(), AppError> {
                insert_commodity(conn, "c-mine");
                // The sync tool renames over the book mid-transaction.
                std::fs::rename(&incoming, &path).unwrap();
                insert_commodity(conn, "c-mine-2");
                Ok(())
            })
        })
        .unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        assert!(err.to_string().contains("conflict copy"), "{err}");

        let copies = crate::sync_conflicts::find_conflicts(&path);
        assert_eq!(copies.len(), 1, "{copies:?}");
        assert_eq!(copies[0].device.as_deref(), Some(CONFLICT_DEVICE));
        assert!(copies[0].saved_at.is_some());
        let copy = db::connect_book_read_only(Path::new(&copies[0].path)).unwrap();
        assert_eq!(count_commodity(&copy, "c-mine"), 1);
        assert_eq!(count_commodity(&copy, "c-mine-2"), 1);
        assert_eq!(count_commodity(&copy, "c-remote"), 0);
        drop(copy);
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".partial"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // The replacement stays detected, so reload (`reload_changed_book`
        // probes with a no-op) still swaps in the new file.
        let probe = db::with_conn(&db, "test::probe", |_| Ok(())).unwrap_err();
        assert_eq!(probe.kind(), "bookChanged");
        db::with_swap_conn(&db, "test::reload", |conn| {
            *conn = open(&path);
            Ok(())
        })
        .unwrap();
        db::with_conn(&db, "test::read", |conn| {
            assert_eq!(count_commodity(conn, "c-remote"), 1);
            assert_eq!(count_commodity(conn, "c-mine"), 0);
            Ok(())
        })
        .unwrap();
        drop(db);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A write transaction that starts after a mid-command rename-over is
    /// refused by SQLite (`SQLITE_READONLY_DBMOVED`); that reports the change,
    /// not a read-only book, and nothing was written to keep.
    #[test]
    fn a_write_started_after_a_rename_over_reports_the_change() {
        let (dir, path) = tmp_book("dbmoved");
        let conn = open(&path);
        watch(&conn);
        let db = Database::unobserved(conn);
        let incoming = dir.join("incoming.spendo");
        drop(open(&incoming));

        let err = db::with_conn(&db, "test::write", |conn| {
            std::fs::rename(&incoming, &path).unwrap();
            conn.execute(
                "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-x', 'X', 'CURRENCY')",
                [],
            )?;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.kind(), "bookChanged", "{err}");
        assert!(crate::sync_conflicts::find_conflicts(&path).is_empty());
        drop(db);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Reads that overlap a rename-over keep their result and leave no copy;
    /// the next command reports the change.
    #[test]
    fn a_read_during_a_rename_over_writes_no_conflict_copy() {
        let (dir, path) = tmp_book("mid-read");
        let conn = open(&path);
        watch(&conn);
        let db = Database::unobserved(conn);
        let incoming = dir.join("incoming.spendo");
        drop(open(&incoming));

        let count = db::with_conn(&db, "test::read", |conn| {
            std::fs::rename(&incoming, &path).unwrap();
            Ok(count_commodity(conn, "c-none"))
        })
        .unwrap();
        assert_eq!(count, 0);
        assert!(crate::sync_conflicts::find_conflicts(&path).is_empty());
        let next = db::with_conn(&db, "test::read", |_| Ok(())).unwrap_err();
        assert_eq!(next.kind(), "bookChanged");
        drop(db);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_deleted_file_is_detected() {
        let (dir, path) = tmp_book("deleted");
        let conn = open(&path);
        watch(&conn);
        std::fs::remove_file(&path).unwrap();
        assert!(ensure_unchanged(&conn).is_err());
        drop(conn);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn in_memory_connections_are_never_watched() {
        let conn = db::open_placeholder().unwrap();
        watch(&conn);
        assert!(ensure_unchanged(&conn).is_ok());
    }

    #[test]
    fn verify_opened_and_stage_watch_reject_rename_over_between_open_and_watch() {
        let (dir, path) = tmp_book("open-race");
        drop(open(&path));

        // Capture pre-open identity, open the file, then replace the file on disk
        // before verification.
        let before = FileIdentity::read(&path);
        let conn = open(&path);
        let incoming = dir.join("incoming.spendo");
        drop(open(&incoming));
        std::fs::rename(&incoming, &path).unwrap();

        let err = verify_opened(&conn, before.as_ref(), false).unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        let err = verify_opened(&conn, before.as_ref(), true).unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        drop(conn);

        // Now verify passes, then a rename-over happens before stage_verified_watch.
        let before = FileIdentity::read(&path);
        let conn = open(&path);
        let verified = verify_opened(&conn, before.as_ref(), true).unwrap();
        assert!(verified.is_some());

        let incoming2 = dir.join("incoming2.spendo");
        drop(open(&incoming2));
        std::fs::rename(&incoming2, &path).unwrap();

        let err = stage_verified_watch(&conn, verified.as_ref()).unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        drop(conn);

        // When stage_verified_watch succeeds and a rename-over happens right before
        // `watch(&conn)` runs, `watch` records the staged (pre-rename) identity so
        // the very next `ensure_unchanged` catches the replacement instead of
        // watching the new file's inode.
        let before = FileIdentity::read(&path);
        let conn = open(&path);
        let verified = verify_opened(&conn, before.as_ref(), true).unwrap();
        stage_verified_watch(&conn, verified.as_ref()).unwrap();

        let incoming3 = dir.join("incoming3.spendo");
        drop(open(&incoming3));
        std::fs::rename(&incoming3, &path).unwrap();

        watch(&conn);
        assert_eq!(ensure_unchanged(&conn).unwrap_err().kind(), "bookChanged");

        drop(conn);
        std::fs::remove_dir_all(&dir).ok();
    }
}
