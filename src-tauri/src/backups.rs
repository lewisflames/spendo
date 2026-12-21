//! Automatic book snapshots. Each book gets its own folder under
//! `<app data>/backups/`, filled by SQLite online page copies of the live
//! database: one `daily` snapshot per calendar day (on open plus an hourly
//! check), a safety snapshot right before every bulk change (CSV
//! import, Clear all data, restore), and `manual` ones from Settings.
//!
//! The book a snapshot belongs to is always read from the locked connection
//! (`Connection::path`), never from `AppState::db_path`: that path is updated
//! only after a swap releases the DB lock, so it can briefly name the old book.

use chrono::{DateTime, Local, NaiveDateTime, Utc};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::State;

use crate::db::{self, AppError, AppState, Database};
use crate::home::{get_summary, OpenedBook};

/// Daily snapshots kept per book (one per day, so about a week back).
const KEEP_DAILY: usize = 7;
/// Safety snapshots (`before*` reasons) kept per book, newest first.
const KEEP_SAFETY: usize = 10;
/// How often the background thread checks for a missing daily snapshot.
const DAILY_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// Delay before the first background check after launch.
const STARTUP_DELAY: std::time::Duration = std::time::Duration::from_secs(15);
/// Delay before running a daily backup check after `open_book`, so it never
/// contends with Overview's initial queries for `db.conn`.
const OPEN_BACKUP_DELAY: std::time::Duration = std::time::Duration::from_secs(20);

const EXTENSION: &str = "spendo";
/// UTC timestamp at the start of every snapshot file name.
const STAMP_FORMAT: &str = "%Y%m%dT%H%M%S%.3f";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BackupReason {
    Daily,
    Manual,
    BeforeImport,
    BeforeClear,
    BeforeRestore,
    BeforeBulkEdit,
    BeforeMigrate,
}

impl BackupReason {
    const ALL: [BackupReason; 7] = [
        BackupReason::Daily,
        BackupReason::Manual,
        BackupReason::BeforeImport,
        BackupReason::BeforeClear,
        BackupReason::BeforeRestore,
        BackupReason::BeforeBulkEdit,
        BackupReason::BeforeMigrate,
    ];

    /// File-name token (kebab-case so names stay readable in a file manager).
    fn token(self) -> &'static str {
        match self {
            BackupReason::Daily => "daily",
            BackupReason::Manual => "manual",
            BackupReason::BeforeImport => "before-import",
            BackupReason::BeforeClear => "before-clear",
            BackupReason::BeforeRestore => "before-restore",
            BackupReason::BeforeBulkEdit => "before-bulk-edit",
            BackupReason::BeforeMigrate => "before-migrate",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.token() == token)
    }

    fn is_safety(self) -> bool {
        matches!(
            self,
            BackupReason::BeforeImport
                | BackupReason::BeforeClear
                | BackupReason::BeforeRestore
                | BackupReason::BeforeBulkEdit
                | BackupReason::BeforeMigrate
        )
    }
}

#[derive(Serialize, Debug, Clone, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntry {
    pub file_name: String,
    pub created_at: DateTime<Utc>,
    pub reason: BackupReason,
    pub byte_size: u64,
}

#[derive(Serialize, Debug, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BackupList {
    /// Snapshot folder of the active book; `None` while book-less.
    pub folder: Option<String>,
    pub backups: Vec<BackupEntry>,
    /// Bytes of every file in the snapshot folder, stray ones included.
    pub total_bytes: u64,
    /// Attachment bytes in the live book: what each new snapshot carries.
    pub attachment_bytes: u64,
}

/// Snapshot folder for `book`: `<stem>-<hash>`, where the hash of the
/// canonical path keeps two `book.spendo` files in different folders apart.
fn backup_dir(app_data_dir: &Path, book: &Path) -> PathBuf {
    let canonical = book.canonicalize().unwrap_or_else(|_| book.to_path_buf());
    let digest = crate::utils::hex_digest(Sha256::digest(canonical.to_string_lossy().as_bytes()));
    let stem = book
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let safe: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(40)
        .collect();
    let hash = &digest[..8];
    let name = if safe.is_empty() {
        hash.to_string()
    } else {
        format!("{safe}-{hash}")
    };
    app_data_dir.join("backups").join(name)
}

/// Raw book path from `conn` (`None` for the in-memory placeholder), without
/// touching the filesystem (safe to call under the DB lock).
pub(crate) fn book_path_for_conn(conn: &Connection) -> Option<PathBuf> {
    conn.path().filter(|p| !p.is_empty()).map(PathBuf::from)
}

/// Folder for the book behind `conn`, or `None` for the in-memory placeholder.
fn dir_for_conn(app_data_dir: &Path, conn: &Connection) -> Option<PathBuf> {
    book_path_for_conn(conn).map(|p| backup_dir(app_data_dir, &p))
}

fn file_name_for(created: DateTime<Utc>, reason: BackupReason) -> String {
    format!(
        "{}Z_{}.{EXTENSION}",
        created.format(STAMP_FORMAT),
        reason.token()
    )
}

/// Parse a snapshot file name. Anything else in the folder (partials, files
/// the user dropped there, path-like input from IPC) yields `None`.
fn parse_file_name(name: &str) -> Option<(DateTime<Utc>, BackupReason)> {
    if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
        return None;
    }
    let stem = name.strip_suffix(&format!(".{EXTENSION}"))?;
    let (stamp, token) = stem.split_once("Z_")?;
    let created = NaiveDateTime::parse_from_str(stamp, STAMP_FORMAT).ok()?;
    Some((created.and_utc(), BackupReason::from_token(token)?))
}

/// Snapshots in `dir`, newest first. A missing folder is an empty list.
fn list_entries(dir: &Path) -> Result<Vec<BackupEntry>, AppError> {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(AppError::Io(format!(
                "We couldn't read the backups folder: {e}"
            )))
        }
    };
    let mut entries = Vec::new();
    for item in read {
        let item =
            item.map_err(|e| AppError::Io(format!("We couldn't read the backups folder: {e}")))?;
        let Some(file_name) = item.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some((created_at, reason)) = parse_file_name(&file_name) else {
            continue;
        };
        let meta = match item.metadata() {
            Ok(meta) => meta,
            // Removed while listing (retention running): nothing to list.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(AppError::Io(format!("We couldn't read a backup: {e}"))),
        };
        if !meta.is_file() {
            continue;
        }
        entries.push(BackupEntry {
            file_name,
            created_at,
            reason,
            byte_size: meta.len(),
        });
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    Ok(entries)
}

/// Total size of the regular files directly in `dir` (snapshots are flat).
/// A missing folder is zero.
fn folder_bytes(dir: &Path) -> Result<u64, AppError> {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            return Err(AppError::Io(format!(
                "We couldn't read the backups folder: {e}"
            )))
        }
    };
    let mut total = 0u64;
    for item in read {
        let item =
            item.map_err(|e| AppError::Io(format!("We couldn't read the backups folder: {e}")))?;
        let meta = match item.metadata() {
            Ok(meta) => meta,
            // Removed while listing (retention running): nothing to count.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(AppError::Io(format!("We couldn't read a backup: {e}"))),
        };
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

/// Bytes of attachment content in the book behind `conn`: transaction
/// attachments plus statement files kept with finished reconciliations.
pub(crate) fn attachment_bytes(conn: &Connection) -> Result<u64, AppError> {
    let total: i64 = conn.query_row(
        "SELECT COALESCE(SUM(byte_size), 0) FROM attachments",
        [],
        |r| r.get(0),
    )?;
    let statements = crate::statement_files::statement_file_bytes(conn)?;
    Ok(u64::try_from(total).unwrap_or(0) + statements)
}

fn prune_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Drop daily and safety snapshots beyond their retention; manual ones stay
/// until the user deletes them. `protect` is never removed (the file a restore
/// is about to read). Removal failures only log: retention is housekeeping and
/// must never fail the snapshot that triggered it.
fn prune(dir: &Path, protect: Option<&str>) -> Result<(), AppError> {
    let _guard = db::lock(prune_lock());
    let entries = list_entries(dir)?;
    let mut daily = 0;
    let mut safety = 0;
    for entry in entries {
        let count = if entry.reason == BackupReason::Daily {
            &mut daily
        } else if entry.reason.is_safety() {
            &mut safety
        } else {
            continue;
        };
        *count += 1;
        let keep = if entry.reason == BackupReason::Daily {
            KEEP_DAILY
        } else {
            KEEP_SAFETY
        };
        if *count > keep && protect != Some(entry.file_name.as_str()) {
            match std::fs::remove_file(dir.join(&entry.file_name)) {
                Ok(()) => log::info!("pruned backup {}", entry.file_name),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => log::warn!("could not prune backup {}: {e}", entry.file_name),
            }
        }
    }
    Ok(())
}

fn prune_best_effort(dir: &Path, protect: Option<&str>) {
    if let Err(e) = prune(dir, protect) {
        log::warn!("backup pruning failed: {e}");
    }
}

/// Run retention pruning off the caller's thread (and off `db.conn`) when a
/// Tokio runtime is active; synchronous unit tests prune inline so temp dirs
/// clean up deterministically.
fn schedule_prune(dir: PathBuf, protect: Option<String>) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(move || prune_best_effort(&dir, protect.as_deref()));
    } else {
        prune_best_effort(&dir, protect.as_deref());
    }
}

/// Pages copied per chunk during a non-blocking online backup (~1 MiB at 4 KiB
/// page size). `rw.read()` is released between batches so queued writers never
/// stall for the whole backup.
const BACKUP_PAGES_PER_STEP: i32 = 256;
const MAX_BACKUP_BUSY_RETRIES: u32 = 50;

/// Prepared destination paths for an online snapshot, created outside the DB
/// lock so `canonicalize`, directory creation, and stale `.partial` cleanup
/// never hold `db.rw`.
struct PreparedSnapshot {
    dir: PathBuf,
    created_at: DateTime<Utc>,
    file_name: String,
    target: PathBuf,
    partial: PathBuf,
    reason: BackupReason,
}

/// Prepared safety snapshot whose directory lookup (`canonicalize`),
/// `create_dir_all`, and stale `.partial` cleanup already ran off-lock. Drops
/// any unpublished `.partial` file automatically on error/abort.
pub(crate) struct PreparedSafetySnapshot {
    book_path: PathBuf,
    prep: PreparedSnapshot,
    published: bool,
}

impl Drop for PreparedSafetySnapshot {
    fn drop(&mut self) {
        if !self.published {
            std::fs::remove_file(&self.prep.partial).ok();
        }
    }
}

fn prepare_snapshot_paths(dir: &Path, reason: BackupReason) -> Result<PreparedSnapshot, AppError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| AppError::Io(format!("We couldn't create the backups folder: {e}")))?;
    let created_at = Utc::now();
    let file_name = file_name_for(created_at, reason);
    let target = dir.join(&file_name);
    let partial = dir.join(format!(".{file_name}.partial"));
    std::fs::remove_file(&partial).ok();
    Ok(PreparedSnapshot {
        dir: dir.to_path_buf(),
        created_at,
        file_name,
        target,
        partial,
        reason,
    })
}

/// Copy `src` into a fresh rollback-journal `.partial` file using SQLite's
/// online backup API in one call (used by safety snapshots under the writer
/// lock and synchronous tests).
fn online_copy_from_conn(src: &Connection, partial: &Path) -> Result<(), AppError> {
    let result = (|| -> Result<(), rusqlite::Error> {
        let mut dst = Connection::open(partial)?;
        {
            let backup = Backup::new(src, &mut dst)?;
            match backup.step(-1)? {
                StepResult::Done => {}
                _ => {
                    return Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                        Some("backup source busy".to_string()),
                    ))
                }
            }
        }
        db::use_rollback_journal(&dst)?;
        Ok(())
    })();
    if let Err(e) = result {
        std::fs::remove_file(partial).ok();
        return Err(AppError::Io(format!("We couldn't back up the book: {e}")));
    }
    Ok(())
}

/// Copy a file-backed book into `partial` in [`BACKUP_PAGES_PER_STEP`]-page
/// chunks from a dedicated `SQLITE_OPEN_READ_ONLY` connection under per-batch
/// `rw.read()`. Concurrent UI reads run unblocked, and releasing `rw.read()`
/// between batches lets waiting writers commit without stalling. Returns
/// `Ok(false)` (cleaning up `partial`) if the active book changes mid-backup.
fn online_backup_to_partial(
    db: &Database,
    book_path: &Path,
    expected_gen: u64,
    partial: &Path,
) -> Result<bool, AppError> {
    let src = db::connect_book_read_only(book_path)
        .map_err(|e| AppError::Io(format!("We couldn't open the book to back it up: {e}")))?;
    let mut dst = Connection::open(partial).map_err(|e| {
        std::fs::remove_file(partial).ok();
        AppError::Io(format!("We couldn't create the backup file: {e}"))
    })?;

    let copy_outcome: Result<bool, AppError> = (|| {
        let backup = Backup::new(&src, &mut dst)
            .map_err(|e| AppError::Io(format!("We couldn't start the backup: {e}")))?;
        let mut first_batch = true;
        let mut busy_retries = 0u32;
        loop {
            let step = {
                let _guard = db.read_guard();
                if db.generation() != expected_gen {
                    return Ok(false);
                }
                if first_batch {
                    crate::book_file::ensure_unchanged(&src)?;
                    first_batch = false;
                }
                let res = backup.step(BACKUP_PAGES_PER_STEP);
                if matches!(res, Ok(StepResult::Done)) {
                    crate::book_file::ensure_unchanged(&src)?;
                }
                res
            };
            match step {
                Ok(StepResult::Done) => return Ok(true),
                Ok(StepResult::More) => {
                    busy_retries = 0;
                    std::thread::yield_now();
                }
                Ok(StepResult::Busy | StepResult::Locked) => {
                    busy_retries += 1;
                    if busy_retries > MAX_BACKUP_BUSY_RETRIES {
                        return Err(AppError::Io(
                            "The book is busy. Please try the backup again".to_string(),
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(_) => std::thread::yield_now(),
                Err(e) => return Err(AppError::Io(format!("We couldn't back up the book: {e}"))),
            }
        }
    })();
    drop(src);

    match copy_outcome {
        Ok(true) => {
            if let Err(e) = db::use_rollback_journal(&dst) {
                drop(dst);
                std::fs::remove_file(partial).ok();
                return Err(AppError::Io(format!("We couldn't back up the book: {e}")));
            }
            drop(dst);
            Ok(true)
        }
        Ok(false) => {
            drop(dst);
            std::fs::remove_file(partial).ok();
            Ok(false)
        }
        Err(e) => {
            drop(dst);
            std::fs::remove_file(partial).ok();
            Err(e)
        }
    }
}

/// Atomically publish a completed `.partial` snapshot without pruning yet.
fn publish_snapshot(prep: &PreparedSnapshot) -> Result<u64, AppError> {
    std::fs::rename(&prep.partial, &prep.target).map_err(|e| {
        std::fs::remove_file(&prep.partial).ok();
        AppError::Io(format!("We couldn't save the backup: {e}"))
    })?;
    let byte_size = std::fs::metadata(&prep.target)
        .map(|m| m.len())
        .unwrap_or(0);
    log::info!("saved backup {}", prep.target.display());
    Ok(byte_size)
}

/// Publish a completed `.partial` snapshot and run retention pruning (runs
/// outside the DB lock).
fn finalize_snapshot(
    prep: PreparedSnapshot,
    protect: Option<&str>,
) -> Result<BackupEntry, AppError> {
    let byte_size = publish_snapshot(&prep)?;
    prune(&prep.dir, protect)?;
    Ok(BackupEntry {
        file_name: prep.file_name,
        created_at: prep.created_at,
        reason: prep.reason,
        byte_size,
    })
}

/// Prepare a safety snapshot off the DB lock (`canonicalize`, `create_dir_all`,
/// stale `.partial` removal). Call from `run_io` before entering `run_blocking`.
pub(crate) fn prepare_safety_snapshot(
    app_data_dir: &Path,
    book_path: &Path,
    reason: BackupReason,
) -> Result<PreparedSafetySnapshot, AppError> {
    let dir = backup_dir(app_data_dir, book_path);
    let prep = prepare_snapshot_paths(&dir, reason).map_err(|e| {
        log::error!("{} backup failed, change refused: {e}", reason.token());
        AppError::Io(format!(
            "We couldn't take a safety backup, so nothing was changed. {e}"
        ))
    })?;
    Ok(PreparedSafetySnapshot {
        book_path: book_path.to_path_buf(),
        prep,
        published: false,
    })
}

/// Write the safety snapshot's SQLite pages into the pre-created `.partial`
/// file while holding the writer lock (zero `canonicalize`, `create_dir_all`,
/// or `rename` under the lock).
pub(crate) fn write_safety_partial(
    conn: &Connection,
    prepared: &PreparedSafetySnapshot,
) -> Result<(), AppError> {
    db::ensure_writable(conn)?;
    if book_path_for_conn(conn).as_deref() != Some(prepared.book_path.as_path()) {
        return Err(AppError::Validation(
            "Book changed while the operation was preparing. Please try again".to_string(),
        ));
    }
    online_copy_from_conn(conn, &prepared.prep.partial).map_err(|e| {
        log::error!(
            "{} backup failed, change refused: {e}",
            prepared.prep.reason.token()
        );
        AppError::Io(format!(
            "We couldn't take a safety backup, so nothing was changed. {e}"
        ))
    })
}

/// Rename a written safety `.partial` snapshot into place and prune old
/// safety snapshots off the DB lock (`run_io`).
pub(crate) fn publish_safety_snapshot(
    mut prepared: PreparedSafetySnapshot,
    protect: Option<&str>,
) -> Result<(), AppError> {
    prepared.published = true;
    publish_snapshot(&prepared.prep)?;
    prune_best_effort(&prepared.prep.dir, protect);
    Ok(())
}

/// Copy the live book into `dir` in one synchronous step (used by tests).
#[cfg(test)]
fn snapshot_into(
    conn: &Connection,
    dir: &Path,
    reason: BackupReason,
    protect: Option<&str>,
) -> Result<BackupEntry, AppError> {
    let prep = prepare_snapshot_paths(dir, reason)?;
    online_copy_from_conn(conn, &prep.partial)?;
    finalize_snapshot(prep, protect)
}

/// Write and atomically publish a safety snapshot into `dir`, without running
/// retention pruning yet (sync helper for migrations & tests).
fn safety_snapshot_in_dir(
    conn: &Connection,
    dir: &Path,
    reason: BackupReason,
) -> Result<(), AppError> {
    db::ensure_writable(conn)?;
    let prep = prepare_snapshot_paths(dir, reason).map_err(|e| {
        log::error!("{} backup failed, change refused: {e}", reason.token());
        AppError::Io(format!(
            "We couldn't take a safety backup, so nothing was changed. {e}"
        ))
    })?;
    online_copy_from_conn(conn, &prep.partial)
        .and_then(|()| publish_snapshot(&prep).map(|_| ()))
        .map_err(|e| {
            log::error!("{} backup failed, change refused: {e}", reason.token());
            AppError::Io(format!(
                "We couldn't take a safety backup, so nothing was changed. {e}"
            ))
        })
}

/// Safety snapshot before a bulk change (synchronous helper for migrations and
/// unit tests). Async commands use [`prepare_safety_snapshot`] +
/// [`write_safety_partial`] + [`publish_safety_snapshot`] so `canonicalize`,
/// `create_dir_all`, `rename`, and pruning run outside the DB lock.
pub(crate) fn before_change(
    conn: &Connection,
    app_data_dir: &Path,
    reason: BackupReason,
) -> Result<(), AppError> {
    db::ensure_writable(conn)?;
    let Some(dir) = dir_for_conn(app_data_dir, conn) else {
        return Ok(());
    };
    safety_snapshot_in_dir(conn, &dir, reason)?;
    schedule_prune(dir, None);
    Ok(())
}

/// Take today's daily snapshot unless the book has one already, the setting
/// is off, or the book holds no transactions yet (sync helper for tests).
#[cfg(test)]
fn daily_snapshot_inner(
    conn: &Connection,
    app_data_dir: &Path,
) -> Result<Option<BackupEntry>, AppError> {
    let Some(dir) = dir_for_conn(app_data_dir, conn) else {
        return Ok(None);
    };
    if !crate::settings::auto_backup_enabled(conn)? {
        return Ok(None);
    }
    let has_transactions: bool =
        conn.query_row("SELECT EXISTS (SELECT 1 FROM transactions)", [], |r| {
            r.get(0)
        })?;
    if !has_transactions {
        return Ok(None);
    }
    let today = Local::now().date_naive();
    let taken_today = list_entries(&dir)?.iter().any(|e| {
        e.reason == BackupReason::Daily && e.created_at.with_timezone(&Local).date_naive() == today
    });
    if taken_today {
        return Ok(None);
    }
    snapshot_into(conn, &dir, BackupReason::Daily, None).map(Some)
}

fn run_daily_check(db: &Database, app_data_dir: &Path) {
    if let Err(e) = run_daily_check_inner(db, app_data_dir) {
        log::error!("daily backup failed: {e}");
    }
}

/// Run the daily check with filesystem walks (`canonicalize`, `list_entries`,
/// `create_dir_all`, `rename`, `prune`) outside the DB lock and chunked
/// read-only online page copy under per-batch `rw.read()`, so UI reads never
/// wait on daily backups and writers never stall for the full copy.
fn run_daily_check_inner(
    db: &Database,
    app_data_dir: &Path,
) -> Result<Option<BackupEntry>, AppError> {
    let eligible = db::with_read_conn(db, "backups::daily_check", |conn| {
        let Some(book_path) = book_path_for_conn(conn) else {
            return Ok(None);
        };
        if !crate::settings::auto_backup_enabled(conn)? {
            return Ok(None);
        }
        let has_transactions: bool =
            conn.query_row("SELECT EXISTS (SELECT 1 FROM transactions)", [], |r| {
                r.get(0)
            })?;
        if !has_transactions {
            return Ok(None);
        }
        Ok(Some((book_path, db.generation())))
    })?;
    let Some((book_path, expected_gen)) = eligible else {
        return Ok(None);
    };

    let dir = backup_dir(app_data_dir, &book_path);
    let today = Local::now().date_naive();
    let taken_today = list_entries(&dir)?.iter().any(|e| {
        e.reason == BackupReason::Daily && e.created_at.with_timezone(&Local).date_naive() == today
    });
    if taken_today {
        return Ok(None);
    }

    let prep = prepare_snapshot_paths(&dir, BackupReason::Daily)?;
    // Re-check that auto-backup is still enabled on the same book generation
    // before copying pages.
    let still_eligible = db::with_read_conn(db, "backups::daily_recheck", |conn| {
        if db.generation() != expected_gen || book_path_for_conn(conn).as_ref() != Some(&book_path)
        {
            return Ok(false);
        }
        crate::settings::auto_backup_enabled(conn)
    })?;
    if !still_eligible {
        std::fs::remove_file(&prep.partial).ok();
        return Ok(None);
    }
    let wrote = online_backup_to_partial(db, &book_path, expected_gen, &prep.partial)?;
    if !wrote {
        return Ok(None);
    }
    finalize_snapshot(prep, None).map(Some)
}

/// Daily check for a book that was just opened, deferred by
/// [`OPEN_BACKUP_DELAY`] so Overview's initial reads run uncontested.
pub(crate) fn spawn_daily_check(db: Arc<Database>, app_data_dir: PathBuf) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(OPEN_BACKUP_DELAY).await;
        let _ =
            tauri::async_runtime::spawn_blocking(move || run_daily_check(&db, &app_data_dir)).await;
    });
}

/// Background thread: check shortly after startup (so the copy doesn't hold
/// the DB lock while the first pages load), then hourly so a session left open
/// across midnight still gets its next daily snapshot.
pub(crate) fn start_daily_thread(db: Arc<Database>, app_data_dir: PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(STARTUP_DELAY);
        loop {
            run_daily_check(&db, &app_data_dir);
            std::thread::sleep(DAILY_CHECK_INTERVAL);
        }
    });
}

#[cfg(test)]
fn require_dir(app_data_dir: &Path, conn: &Connection) -> Result<PathBuf, AppError> {
    dir_for_conn(app_data_dir, conn).ok_or_else(|| AppError::Validation("No book open".to_string()))
}

/// Resolve a snapshot file name from IPC inside `dir`.
fn resolve_backup(dir: &Path, file_name: &str) -> Result<PathBuf, AppError> {
    if parse_file_name(file_name).is_none() {
        return Err(AppError::Validation(format!("Not a backup: {file_name}")));
    }
    let path = dir.join(file_name);
    if !path.is_file() {
        return Err(AppError::NotFound(
            "That backup is gone. It may have been deleted".to_string(),
        ));
    }
    Ok(path)
}

/// A copy of an older-version snapshot, migrated before it is restored so an
/// unmigrated book never goes live. Removed (with its journal) on drop.
struct StagedSource(PathBuf);

impl Drop for StagedSource {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
        let mut journal = self.0.as_os_str().to_os_string();
        journal.push("-journal");
        std::fs::remove_file(PathBuf::from(journal)).ok();
    }
}

/// Open the snapshot to restore from at the current schema version: as is
/// when it already is (or is newer but still writable here, like a book
/// `migrations::book_access` opens read-write), else through a migrated
/// staging copy in `dir`. Any other snapshot from a newer Spendo is refused.
fn open_restore_source(
    dir: &Path,
    source_path: &Path,
) -> Result<(Connection, Option<StagedSource>), AppError> {
    let open_err = |e: rusqlite::Error| AppError::Io(format!("We couldn't open that backup: {e}"));
    let source = db::connect_read_only(source_path).map_err(open_err)?;
    let version = crate::migrations::schema_version(&source)?;
    if version == crate::migrations::CURRENT_VERSION {
        return Ok((source, None));
    }
    if version > crate::migrations::CURRENT_VERSION {
        if crate::migrations::book_access(&source)? == crate::migrations::BookAccess::ReadWrite {
            return Ok((source, None));
        }
        return Err(AppError::Validation(
            "That backup was saved by a newer Spendo. Update to restore it".to_string(),
        ));
    }
    drop(source);
    let staged = StagedSource(dir.join(format!(".restore-{}.partial", uuid::Uuid::new_v4())));
    std::fs::copy(source_path, &staged.0)
        .map_err(|e| AppError::Io(format!("We couldn't read that backup: {e}")))?;
    let conn = db::connect_db(&staged.0).map_err(open_err)?;
    // The snapshot itself is the way back, so no extra backup.
    crate::migrations::migrate(&conn, None)?;
    Ok((conn, Some(staged)))
}

/// Validated and (when older) migrated restore source, prepared outside
/// `db.conn` before taking a `beforeRestore` safety snapshot.
struct PreparedRestore {
    source: Connection,
    staged: Option<StagedSource>,
    source_path: PathBuf,
}

fn prepare_restore(dir: &Path, file_name: &str) -> Result<PreparedRestore, AppError> {
    let source_path = resolve_backup(dir, file_name)?;
    crate::books::validate_spendo_db(&source_path)?;
    let (source, staged) = open_restore_source(dir, &source_path)?;
    Ok(PreparedRestore {
        source,
        staged,
        source_path,
    })
}

/// Apply an already-validated and migrated restore source into the live book:
/// writes the `beforeRestore` safety partial (unless already written by the
/// caller), copies pages via the SQLite backup API, heals journal mode / stamp
/// / roots, and returns the summary alongside any `StagedSource` for cleanup
/// outside the DB lock (after `source` is closed).
fn apply_restore_with_safety(
    conn: &mut Connection,
    prepared: PreparedRestore,
    safety: Option<&PreparedSafetySnapshot>,
    sync_safety_dir: Option<&Path>,
) -> Result<(crate::home::DataSummary, Option<StagedSource>), AppError> {
    db::ensure_writable(conn)?;
    if let Some(safety) = safety {
        write_safety_partial(conn, safety)?;
    } else if let Some(dir) = sync_safety_dir {
        safety_snapshot_in_dir(conn, dir, BackupReason::BeforeRestore)?;
    }
    let PreparedRestore {
        source,
        staged,
        source_path,
    } = prepared;
    {
        let backup = Backup::new(&source, conn)?;
        match backup.step(-1)? {
            StepResult::Done => {}
            _ => {
                return Err(AppError::Io(
                    "The book is busy. Please try the restore again".to_string(),
                ))
            }
        }
    }
    // Close the source connection before `staged` is dropped and unlinked.
    drop(source);
    conn.flush_prepared_statement_cache();
    // Heal the restored content the same way an open does. The page copy
    // brings the snapshot's journal mode along, and snapshots of books from
    // before rollback-journal mode carry WAL.
    db::use_rollback_journal(conn)?;
    db::stamp_app_id(conn);
    crate::init::ensure_default_roots(conn)?;
    log::info!("restored backup {}", source_path.display());
    Ok((get_summary(conn)?, staged))
}

#[cfg(test)]
fn apply_restore(
    conn: &mut Connection,
    dir: &Path,
    prepared: PreparedRestore,
) -> Result<(crate::home::DataSummary, Option<StagedSource>), AppError> {
    apply_restore_with_safety(conn, prepared, None, Some(dir))
}

/// Replace the live book's content with a snapshot (sync helper for tests).
/// Validates and stages/migrates the snapshot *before* taking the
/// `beforeRestore` safety snapshot, so an unreadable or newer-version snapshot
/// never creates a spurious backup or prunes valid safety snapshots.
#[cfg(test)]
fn restore_backup_inner(
    conn: &mut Connection,
    app_data_dir: &Path,
    file_name: &str,
) -> Result<crate::home::DataSummary, AppError> {
    db::ensure_writable(conn)?;
    let dir = require_dir(app_data_dir, conn)?;
    let prepared = prepare_restore(&dir, file_name)?;
    let (summary, staged) = apply_restore(conn, &dir, prepared)?;
    drop(staged);
    prune_best_effort(&dir, Some(file_name));
    Ok(summary)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_backups(state: State<'_, AppState>) -> Result<BackupList, AppError> {
    // Book path and attachment bytes come from the same locked connection, so a
    // racing swap can't pair one book's snapshots with another's attachments.
    // Path canonicalization and the folder walk then run outside the lock.
    let (book_path, attachment_bytes) = db::run_read_blocking(state.db.clone(), move |conn| {
        let Some(book_path) = book_path_for_conn(conn) else {
            return Ok((None, 0));
        };
        Ok((Some(book_path), attachment_bytes(conn)?))
    })
    .await?;
    let Some(book_path) = book_path else {
        return Ok(BackupList {
            folder: None,
            backups: Vec::new(),
            total_bytes: 0,
            attachment_bytes: 0,
        });
    };
    let app_data_dir = state.app_data_dir.clone();
    let (folder, backups, total_bytes) = db::run_io(move || {
        let dir = backup_dir(&app_data_dir, &book_path);
        let folder = dir.to_string_lossy().to_string();
        Ok((folder, list_entries(&dir)?, folder_bytes(&dir)?))
    })
    .await?;
    Ok(BackupList {
        folder: Some(folder),
        backups,
        total_bytes,
        attachment_bytes,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn create_backup(state: State<'_, AppState>) -> Result<BackupEntry, AppError> {
    let generation = state.book_generation.clone();
    let (book_path, expected_gen) = db::run_read_blocking(state.db.clone(), move |conn| {
        let book_path = book_path_for_conn(conn)
            .ok_or_else(|| AppError::Validation("No book open".to_string()))?;
        Ok((book_path, generation.load(Ordering::SeqCst)))
    })
    .await?;
    let app_data_dir = state.app_data_dir.clone();
    let prep_book = book_path.clone();
    let prep = db::run_io(move || {
        let dir = backup_dir(&app_data_dir, &prep_book);
        prepare_snapshot_paths(&dir, BackupReason::Manual)
    })
    .await?;
    let partial = prep.partial.clone();
    let db = state.db.clone();
    let wrote =
        db::run_io(move || online_backup_to_partial(&db, &book_path, expected_gen, &partial))
            .await?;
    if !wrote {
        db::ensure_same_book(&state.book_generation, expected_gen)?;
    }
    db::run_io(move || finalize_snapshot(prep, None)).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_backup(state: State<'_, AppState>, file_name: String) -> Result<(), AppError> {
    // Derive the active book from `Connection::path()` (module invariant), then
    // canonicalize and delete inside `run_io` so neither the DB lock nor a Tokio
    // worker ever blocks on filesystem I/O.
    let book = db::run_read_blocking(state.db.clone(), |conn| {
        book_path_for_conn(conn).ok_or_else(|| AppError::Validation("No book open".to_string()))
    })
    .await?;
    let app_data_dir = state.app_data_dir.clone();
    db::run_io(move || {
        let dir = backup_dir(&app_data_dir, &book);
        let path = resolve_backup(&dir, &file_name)?;
        std::fs::remove_file(path)
            .map_err(|e| AppError::Io(format!("We couldn't delete that backup: {e}")))
    })
    .await
}

/// Restore a snapshot into the open book in place (same file, same path).
/// Content changes wholesale, so this bumps `book_generation` like a swap.
#[tauri::command]
#[specta::specta]
pub async fn restore_backup(
    state: State<'_, AppState>,
    file_name: String,
) -> Result<OpenedBook, AppError> {
    state.startup.wait().await;
    let _transition = crate::books::lock_transition().await;
    let generation = state.book_generation.clone();
    let (book_path, expected_gen) = db::run_blocking(state.db.clone(), move |conn| {
        db::ensure_writable(conn)?;
        let book_path = book_path_for_conn(conn)
            .ok_or_else(|| AppError::Validation("No book open".to_string()))?;
        Ok((book_path, generation.load(Ordering::SeqCst)))
    })
    .await?;

    // Validate, open, and (for older schemas) copy & migrate the snapshot
    // outside the DB lock, then prepare the `beforeRestore` destination paths
    // (canonicalize + create_dir_all) before taking the write lock.
    let app_data_dir = state.app_data_dir.clone();
    let prep_name = file_name.clone();
    let (prepared, safety) = db::run_io(move || {
        let dir = backup_dir(&app_data_dir, &book_path);
        let prepared = prepare_restore(&dir, &prep_name)?;
        let safety =
            prepare_safety_snapshot(&app_data_dir, &book_path, BackupReason::BeforeRestore)?;
        Ok((prepared, safety))
    })
    .await?;

    // SAFETY: like Save As, writing the safety partial + page copy must run
    // against the live connection under `run_swap_blocking`.
    // `keep_write_if_replaced` + `stage_same_file_watch` guard against a
    // mid-restore rename-over so `with_swap_conn` never calls `watch(&conn)`
    // on a replacement file.
    let generation = state.book_generation.clone();
    let (summary, settings, book_generation, staged, safety) =
        db::run_swap_blocking(state.db.clone(), move |conn| {
            db::ensure_same_book(&generation, expected_gen)?;
            // Swaps skip the book-file check; a restore writes in place, so it
            // must not land in a file another device already replaced.
            crate::book_file::ensure_unchanged(conn)?;
            let (summary, staged) = apply_restore_with_safety(conn, prepared, Some(&safety), None)?;
            let settings = crate::settings::get_book_settings_inner(conn)?;
            crate::book_file::keep_write_if_replaced(conn)?;
            crate::book_file::stage_same_file_watch(conn)?;
            let book_generation = generation.fetch_add(1, Ordering::SeqCst) + 1;
            Ok((summary, settings, book_generation, staged, safety))
        })
        .await?;

    // Drop any staged migration temp file, rename the safety backup into place,
    // and prune old safety backups off the DB lock and off Tokio workers.
    let _ = db::run_io(move || {
        drop(staged);
        if let Err(e) = publish_safety_snapshot(safety, Some(&file_name)) {
            log::warn!("couldn't publish before-restore safety backup: {e}");
        }
        Ok(())
    })
    .await;

    Ok(OpenedBook {
        has_data: true,
        book_generation,
        summary,
        settings,
        book_holder: state.presence.holder(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spendo-backups-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stamped file-backed book with one transaction.
    fn book_with_tx(path: &Path) -> Connection {
        let conn = db::connect_db(&path.to_path_buf()).unwrap();
        db::init_db(&conn).unwrap();
        db::stamp_app_id(&conn);
        crate::init::ensure_default_roots(&conn).unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES ('t1', '2026-01-02', 'Coffee')",
            [],
        )
        .unwrap();
        conn
    }

    fn tx_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM transactions", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn file_names_round_trip_and_reject_foreign_input() {
        let created = DateTime::parse_from_rfc3339("2026-10-24T17:56:17.353Z")
            .unwrap()
            .with_timezone(&Utc);
        for reason in BackupReason::ALL {
            let name = file_name_for(created, reason);
            assert_eq!(parse_file_name(&name), Some((created, reason)), "{name}");
        }
        assert_eq!(
            file_name_for(created, BackupReason::BeforeImport),
            "20261024T175617.353Z_before-import.spendo"
        );
        for bad in [
            "book.spendo",
            "20261024T175617.353Z_weekly.spendo",
            "20261024T175617.353Z_daily.db",
            ".20261024T175617.353Z_daily.spendo.partial",
            "../20261024T175617.353Z_daily.spendo",
            "x/20261024T175617.353Z_daily.spendo",
        ] {
            assert_eq!(parse_file_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn usage_totals_the_folder_and_the_attachments() {
        let app = tmp_dir("usage");
        let conn = book_with_tx(&app.join("book.spendo"));
        let dir = dir_for_conn(&app, &conn).unwrap();
        assert_eq!(folder_bytes(&dir).unwrap(), 0, "no folder yet");
        assert_eq!(attachment_bytes(&conn).unwrap(), 0);

        conn.execute(
            "INSERT INTO attachments (guid, tx_guid, filename, mime_type, byte_size, data, created_at)
             VALUES ('a1', 't1', 'a.pdf', 'application/pdf', 3000, zeroblob(3000), '2026-01-02'),
                    ('a2', 't1', 'b.png', 'image/png', 1200, zeroblob(1200), '2026-01-02')",
            [],
        )
        .unwrap();
        assert_eq!(attachment_bytes(&conn).unwrap(), 4200);
        // Statement files kept with a reconciliation count too.
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type) VALUES ('bank', 'Bank', 'BANK')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reconcile_statement_files
               (guid, account_guid, filename, mime_type, byte_size, data, created_at)
             VALUES ('sf1', 'bank', 's.pdf', 'application/pdf', 800, zeroblob(800), '2026-01-02')",
            [],
        )
        .unwrap();
        assert_eq!(attachment_bytes(&conn).unwrap(), 5000);

        let entry = snapshot_into(&conn, &dir, BackupReason::Manual, None).unwrap();
        assert!(
            entry.byte_size > 5000,
            "the snapshot carries the attachments"
        );
        std::fs::write(dir.join("notes.txt"), b"12345").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        assert_eq!(
            folder_bytes(&dir).unwrap(),
            entry.byte_size + 5,
            "every file counts, folders don't"
        );
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn backup_dirs_differ_per_book_path() {
        let app = Path::new("/data");
        let a = backup_dir(app, Path::new("/home/a/book.spendo"));
        let b = backup_dir(app, Path::new("/home/b/book.spendo"));
        assert_ne!(a, b);
        assert!(a.starts_with("/data/backups"));
        let name = a.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("book-"), "{name}");
        // Odd characters are dropped, never turned into path segments.
        let odd = backup_dir(app, Path::new("/x/../ü b.spendo"));
        assert_eq!(odd.parent().unwrap(), Path::new("/data/backups"));
    }

    #[test]
    fn placeholder_books_are_never_snapshotted() {
        let app = tmp_dir("placeholder");
        let conn = db::open_placeholder().unwrap();
        before_change(&conn, &app, BackupReason::BeforeClear).unwrap();
        assert_eq!(daily_snapshot_inner(&conn, &app).unwrap(), None);
        assert!(!app.join("backups").exists());
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn daily_snapshot_is_taken_once_per_day() {
        let app = tmp_dir("daily");
        let conn = book_with_tx(&app.join("book.spendo"));
        let first = daily_snapshot_inner(&conn, &app).unwrap();
        assert!(first.is_some());
        assert_eq!(daily_snapshot_inner(&conn, &app).unwrap(), None);
        let dir = dir_for_conn(&app, &conn).unwrap();
        let entries = list_entries(&dir).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].reason, BackupReason::Daily);
        assert!(entries[0].byte_size > 0);
        // Snapshots are stamped books that open like any other.
        crate::books::validate_spendo_db(&dir.join(&entries[0].file_name)).unwrap();
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn daily_snapshot_skips_empty_books_and_the_off_setting() {
        let app = tmp_dir("daily-skip");
        let path = app.join("book.spendo");
        let conn = db::connect_db(&path).unwrap();
        db::init_db(&conn).unwrap();
        assert_eq!(daily_snapshot_inner(&conn, &app).unwrap(), None);

        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t1', '2026-01-02')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('auto_backup', 'off')",
            [],
        )
        .unwrap();
        assert_eq!(daily_snapshot_inner(&conn, &app).unwrap(), None);
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn retention_keeps_manual_and_trims_the_rest() {
        let app = tmp_dir("prune");
        let dir = app.join("snapshots");
        std::fs::create_dir_all(&dir).unwrap();
        let base = Utc::now();
        let write = |i: i64, reason| {
            let name = file_name_for(base - chrono::Duration::hours(i), reason);
            std::fs::write(dir.join(name), "x").unwrap();
        };
        for i in 0..10 {
            write(i, BackupReason::Daily);
        }
        for i in 0..12 {
            write(100 + i, BackupReason::BeforeImport);
            write(200 + i, BackupReason::Manual);
        }
        write(300, BackupReason::BeforeClear);
        let oldest_safety = file_name_for(
            base - chrono::Duration::hours(300),
            BackupReason::BeforeClear,
        );

        prune(&dir, Some(&oldest_safety)).unwrap();
        let entries = list_entries(&dir).unwrap();
        let count = |r| entries.iter().filter(|e| e.reason == r).count();
        assert_eq!(count(BackupReason::Daily), KEEP_DAILY);
        assert_eq!(count(BackupReason::Manual), 12);
        // Ten safety snapshots, plus the protected one past the limit.
        assert_eq!(count(BackupReason::BeforeImport), KEEP_SAFETY);
        assert!(entries.iter().any(|e| e.file_name == oldest_safety));

        prune(&dir, None).unwrap();
        assert!(!dir.join(&oldest_safety).exists());
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn restore_replaces_content_and_keeps_a_way_back() {
        let app = tmp_dir("restore");
        let mut conn = book_with_tx(&app.join("book.spendo"));
        let dir = dir_for_conn(&app, &conn).unwrap();
        let snap = snapshot_into(&conn, &dir, BackupReason::Manual, None).unwrap();

        conn.execute("DELETE FROM transactions", []).unwrap();
        assert_eq!(tx_count(&conn), 0);

        let summary = restore_backup_inner(&mut conn, &app, &snap.file_name).unwrap();
        assert_eq!(summary.total_transactions, 1);
        assert_eq!(tx_count(&conn), 1);
        let id: i32 = conn
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .unwrap();
        assert_eq!(id, db::SPENDO_APP_ID);

        // The pre-restore state (no transactions) was saved first.
        let entries = list_entries(&dir).unwrap();
        let undo = entries
            .iter()
            .find(|e| e.reason == BackupReason::BeforeRestore)
            .expect("before-restore snapshot");
        restore_backup_inner(&mut conn, &app, &undo.file_name).unwrap();
        assert_eq!(tx_count(&conn), 0);
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn snapshots_and_restores_keep_the_book_in_rollback_journal_mode() {
        let app = tmp_dir("journal");
        let path = app.join("book.spendo");
        let mut conn = book_with_tx(&path);
        let journal = |c: &Connection| -> String {
            c.query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(journal(&conn), "delete");
        let dir = dir_for_conn(&app, &conn).unwrap();
        let snap = snapshot_into(&conn, &dir, BackupReason::Manual, None).unwrap();
        let snap_conn = Connection::open(dir.join(&snap.file_name)).unwrap();
        assert_eq!(journal(&snap_conn), "delete");
        drop(snap_conn);

        // A snapshot taken back when books ran in WAL mode.
        let old_name = file_name_for(Utc::now() - chrono::Duration::days(1), BackupReason::Manual);
        let old = Connection::open(dir.join(&old_name)).unwrap();
        // lint-allow(no-wal): builds a snapshot from when books ran in WAL mode
        old.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
        db::init_db(&old).unwrap();
        db::stamp_app_id(&old);
        drop(old);

        restore_backup_inner(&mut conn, &app, &old_name).unwrap();
        assert_eq!(tx_count(&conn), 0);
        assert_eq!(journal(&conn), "delete");
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES ('t2', '2026-01-03', 'Tea')",
            [],
        )
        .unwrap();
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        assert!(!wal.exists());
        drop(conn);
        let reopened = db::connect_db(&path).unwrap();
        assert_eq!(journal(&reopened), "delete");
        assert_eq!(tx_count(&reopened), 1);
        std::fs::remove_dir_all(&app).ok();
    }

    /// A snapshot file in `dir` saved at `version`: the frozen version 1
    /// fixture (legacy tables included) when older, the current schema when
    /// newer, that only a Spendo of that version can write.
    fn snapshot_at_version(dir: &Path, version: i32) -> String {
        std::fs::create_dir_all(dir).unwrap();
        let name = file_name_for(Utc::now() - chrono::Duration::days(1), BackupReason::Manual);
        let old = db::connect_db(&dir.join(&name)).unwrap();
        if version < crate::migrations::CURRENT_VERSION {
            assert_eq!(version, 1, "only a version 1 fixture exists");
            old.execute_batch(include_str!("migrations/fixtures/v1.sql"))
                .unwrap();
        } else {
            db::init_db(&old).unwrap();
            old.execute(
                "UPDATE book_meta SET value = ?1 WHERE key = 'min_writer_version'",
                [version],
            )
            .unwrap();
        }
        db::stamp_app_id(&old);
        old.pragma_update(None, "user_version", version).unwrap();
        name
    }

    #[test]
    fn restoring_an_older_snapshot_migrates_it() {
        let app = tmp_dir("restore-old");
        let mut conn = book_with_tx(&app.join("book.spendo"));
        let dir = dir_for_conn(&app, &conn).unwrap();
        let name = snapshot_at_version(&dir, 1);
        let before = std::fs::read(dir.join(&name)).unwrap();

        restore_backup_inner(&mut conn, &app, &name).unwrap();
        assert_eq!(
            crate::migrations::schema_version(&conn).unwrap(),
            crate::migrations::CURRENT_VERSION
        );
        let legacy: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'change_log')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!legacy);
        // The snapshot itself is untouched and the staging copy is gone.
        assert_eq!(std::fs::read(dir.join(&name)).unwrap(), before);
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn restoring_a_newer_snapshot_is_refused() {
        let app = tmp_dir("restore-new");
        let mut conn = book_with_tx(&app.join("book.spendo"));
        let dir = dir_for_conn(&app, &conn).unwrap();
        let name = snapshot_at_version(&dir, crate::migrations::CURRENT_VERSION + 1);
        let err = restore_backup_inner(&mut conn, &app, &name).unwrap_err();
        assert_eq!(err.kind(), "validation");
        assert!(err.to_string().contains("newer Spendo"), "{err}");
        assert_eq!(tx_count(&conn), 1);
        // Validation happens before any safety snapshot is taken, so no
        // `beforeRestore` snapshot is created on a refused restore.
        assert!(list_entries(&dir)
            .unwrap()
            .iter()
            .all(|e| e.reason != BackupReason::BeforeRestore));
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn restoring_a_newer_snapshot_this_version_can_write_keeps_it() {
        let app = tmp_dir("restore-new-compatible");
        let mut conn = book_with_tx(&app.join("book.spendo"));
        let dir = dir_for_conn(&app, &conn).unwrap();
        let name = snapshot_at_version(&dir, crate::migrations::CURRENT_VERSION + 1);
        let snapshot = db::connect_db(&dir.join(&name)).unwrap();
        snapshot
            .execute(
                "UPDATE book_meta SET value = ?1 WHERE key = 'min_writer_version'",
                [crate::migrations::CURRENT_VERSION],
            )
            .unwrap();
        drop(snapshot);

        restore_backup_inner(&mut conn, &app, &name).unwrap();
        assert_eq!(
            crate::migrations::schema_version(&conn).unwrap(),
            crate::migrations::CURRENT_VERSION + 1
        );
        assert_eq!(tx_count(&conn), 0);
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn restore_rejects_unknown_and_foreign_files() {
        let app = tmp_dir("restore-reject");
        let mut conn = book_with_tx(&app.join("book.spendo"));
        let err = restore_backup_inner(&mut conn, &app, "../book.spendo").unwrap_err();
        assert_eq!(err.kind(), "validation");
        let missing = file_name_for(Utc::now(), BackupReason::Manual);
        let err = restore_backup_inner(&mut conn, &app, &missing).unwrap_err();
        assert_eq!(err.kind(), "notFound");

        // A non-book under a valid name fails validation and changes nothing.
        let dir = dir_for_conn(&app, &conn).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&missing), "not sqlite").unwrap();
        assert!(restore_backup_inner(&mut conn, &app, &missing).is_err());
        assert_eq!(tx_count(&conn), 1);
        assert!(list_entries(&dir)
            .unwrap()
            .iter()
            .all(|e| e.reason != BackupReason::BeforeRestore));
        std::fs::remove_dir_all(&app).ok();
    }

    /// `VACUUM INTO` only reads the book: the hourly daily check must not
    /// make every mounted page refetch.
    #[test]
    fn a_snapshot_is_not_reported_as_a_write() {
        let dir = tmp_dir("unreported");
        let app = dir.join("app");
        let conn = book_with_tx(&dir.join("book.spendo"));
        let writes = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let sink = writes.clone();
        let db = Database::new(conn, Arc::default(), move |_, _| {
            sink.fetch_add(1, Ordering::SeqCst);
        });
        run_daily_check(&db, &app);
        let taken = db::with_conn(&db, "test::list", |conn| {
            list_entries(&require_dir(&app, conn)?)
        })
        .unwrap();
        assert_eq!(taken.len(), 1);
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        drop(db);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn mid_restore_rename_over_fails_and_does_not_watch_replacement() {
        let app = tmp_dir("restore-mid-replace");
        let book_path = app.join("book.spendo");
        let conn = book_with_tx(&book_path);
        crate::book_file::watch(&conn);
        let dir = dir_for_conn(&app, &conn).unwrap();
        let snap = snapshot_into(&conn, &dir, BackupReason::Manual, None).unwrap();

        // Remove the transaction in the live book, then prepare restore of the
        // 1-transaction snapshot outside `db.conn`.
        conn.execute("DELETE FROM transactions", []).unwrap();
        crate::book_file::refresh(&conn);
        let prepared = prepare_restore(&dir, &snap.file_name).unwrap();

        let incoming = app.join("incoming.spendo");
        {
            let other = book_with_tx(&incoming);
            other
                .execute(
                    "INSERT INTO transactions (guid, post_date, description) VALUES ('t-remote', '2026-02-01', 'Remote')",
                    [],
                )
                .unwrap();
        }

        let db = Arc::new(Database::unobserved(conn));
        let swap_dir = dir.clone();
        let swap_book = book_path.clone();
        let swap_incoming = incoming.clone();
        let err = db::run_swap_blocking(db.clone(), move |conn| {
            crate::book_file::ensure_unchanged(conn)?;
            let (_summary, staged) = apply_restore(conn, &swap_dir, prepared)?;
            // Simulate another device renaming a synced copy over the book
            // after `apply_restore` wrote into the original inode.
            std::fs::rename(&swap_incoming, &swap_book).unwrap();
            crate::book_file::keep_write_if_replaced(conn)?;
            crate::book_file::stage_same_file_watch(conn)?;
            drop(staged);
            Ok(())
        })
        .await
        .unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        assert!(err.to_string().contains("conflict copy"), "{err}");

        // The restored write landed in a conflict copy next to the book.
        let copies = crate::sync_conflicts::find_conflicts(&book_path);
        assert_eq!(copies.len(), 1, "{copies:?}");
        let copy_conn = db::connect_book_read_only(Path::new(&copies[0].path)).unwrap();
        assert_eq!(tx_count(&copy_conn), 1);
        drop(copy_conn);

        // `with_swap_conn` must NOT have called `watch(&conn)` on the new file:
        // subsequent commands still detect `BookChanged`.
        let next = db::with_conn(&db, "test::probe", |_| Ok(())).unwrap_err();
        assert_eq!(next.kind(), "bookChanged");

        drop(db);
        std::fs::remove_dir_all(&app).ok();
    }

    #[test]
    fn chunked_online_backup_copies_book_and_aborts_on_generation_change() {
        let app = tmp_dir("chunked-online");
        let book_path = app.join("book.spendo");
        let conn = book_with_tx(&book_path);
        crate::book_file::watch(&conn);
        let generation = Arc::new(std::sync::atomic::AtomicU64::new(5));
        let db = Database::new(conn, generation.clone(), |_, _| {});

        let dir = backup_dir(&app, &book_path);
        let prep = prepare_snapshot_paths(&dir, BackupReason::Manual).unwrap();
        assert!(online_backup_to_partial(&db, &book_path, 5, &prep.partial).unwrap());
        let entry = finalize_snapshot(prep, None).unwrap();
        let snap_path = dir.join(&entry.file_name);
        crate::books::validate_spendo_db(&snap_path).unwrap();
        let snap = Connection::open(&snap_path).unwrap();
        assert_eq!(tx_count(&snap), 1);
        let mode: String = snap
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
        drop(snap);

        // Stale expected_gen aborts cleanly and leaves no `.partial` file behind.
        let prep2 = prepare_snapshot_paths(&dir, BackupReason::Manual).unwrap();
        let partial2 = prep2.partial.clone();
        generation.fetch_add(1, Ordering::SeqCst);
        assert!(!online_backup_to_partial(&db, &book_path, 5, &partial2).unwrap());
        assert!(!partial2.exists());

        drop(db);
        std::fs::remove_dir_all(&app).ok();
    }
}
