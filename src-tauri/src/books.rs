use crate::book_file::{self, FileIdentity};
use crate::db::AppError;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use tauri::State;

use crate::db::{self, AppState};
use crate::home::{get_summary, get_summary_with_read_only, HomeDataResult, OpenedBook};
use crate::migrations::{self, BookAccess};
use crate::presence::{Access, BookHolder, Claim, Presence};

fn transition_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Serialize overlapping book transitions (`open_book`, `create_book_at`,
/// `close_book`, `reload_changed_book`, `save_book_as`, `take_over_book`,
/// `restore_backup`) so `db.conn`, `db_path`, `last_book.json`, and `presence`
/// never interleave or drift.
pub(crate) async fn lock_transition() -> tokio::sync::MutexGuard<'static, ()> {
    transition_lock().lock().await
}

#[derive(Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ActiveBook {
    pub path: Option<String>,
}

/// Open `path` strictly read-only and verify its Spendo `application_id` stamp
/// on that same connection so callers (book open, conflict-copy review) never
/// pay for a second open just to validate the file.
pub(crate) fn open_validated_read_only(path: &Path) -> Result<rusqlite::Connection, AppError> {
    if !path.is_file() {
        return Err(AppError::Validation(format!(
            "File not found. We couldn't find it: {}",
            path.display()
        )));
    }
    let probe = db::connect_read_only(path)
        .map_err(|e| AppError::Io(format!("We couldn't open that file: {}", e)))?;

    let app_id: Result<i32, _> = probe.query_row("PRAGMA application_id", [], |row| row.get(0));
    match app_id {
        Ok(id) if id == db::SPENDO_APP_ID => Ok(probe),
        // Not a SQLite database at all.
        Err(_) => Err(AppError::Validation(format!(
            "Not a Spendo database. That isn't a Spendo book: {}",
            path.display()
        ))),
        Ok(_) => Err(AppError::Validation(format!(
            "Not a Spendo database: {}",
            path.display()
        ))),
    }
}

/// Check that `path` is an openable Spendo book: a Spendo `application_id`
/// stamp. Other SQLite databases and random files are rejected.
pub(crate) fn validate_spendo_db(path: &Path) -> Result<(), AppError> {
    validate_spendo_db_inner(path)
}

fn validate_spendo_db_inner(path: &Path) -> Result<(), AppError> {
    open_validated_read_only(path).map(|_| ())
}

/// Validate + [`connect_book_with_probe`]. File I/O happens here, before the
/// shared lock is touched.
#[cfg(test)]
pub(crate) fn open_book_inner(
    path: &Path,
    app_data_dir: &Path,
    presence: &Presence,
    claim: Claim,
) -> Result<(rusqlite::Connection, Access), AppError> {
    open_book_checked(path, app_data_dir, presence, claim).map(|(conn, access, _)| (conn, access))
}

pub(crate) fn open_book_checked(
    path: &Path,
    app_data_dir: &Path,
    presence: &Presence,
    claim: Claim,
) -> Result<(rusqlite::Connection, Access, Option<FileIdentity>), AppError> {
    let before_probe = FileIdentity::read(path);
    let probe = open_validated_read_only(path)?;
    connect_book_with_probe(
        path,
        probe,
        before_probe,
        Some(app_data_dir),
        presence,
        claim,
    )
}

/// Connect to a Spendo book file as the active book. One saved by a newer
/// Spendo (schema version above ours) is never migrated: it is refused when
/// its `book_meta` says this version can't read it, and opens read-only and
/// left exactly as it is when this version can't write it
/// (`migrations::book_access`). So does one another device holds
/// (`presence`; `claim` says how its markers count). Any other is migrated to
/// the current schema (with a safety snapshot when `app_data_dir` is given;
/// a newer one this version can write stays as it is), stamped, and gets any
/// missing canonical root accounts. The returned `Access` goes to
/// `Presence::adopt` once the connection is active.
///
/// Captures `FileIdentity::read(path)` immediately before opening and verifies
/// the file on disk still matches afterwards (`book_file::verify_opened`),
/// returning that verified identity so `run_swap_blocking` can confirm it again
/// before `watch` records the connection.
///
/// A book held elsewhere is not migrated: the device holding it already did,
/// unless it runs an older Spendo, and then pages may fail until Take over.
fn connect_book_checked(
    path: &Path,
    app_data_dir: Option<&Path>,
    presence: &Presence,
    claim: Claim,
) -> Result<(rusqlite::Connection, Access, Option<FileIdentity>), AppError> {
    let before_probe = FileIdentity::read(path);
    let probe = db::connect_read_only(path)
        .map_err(|e| AppError::Io(format!("Failed to open book: {}", e)))?;
    connect_book_with_probe(path, probe, before_probe, app_data_dir, presence, claim)
}

/// Complete a book open starting from an already-open read-only `probe`
/// connection: inspects schema version, book access and `device_presence` on
/// `probe`, promotes `probe` directly when opening read-only (1 SQLite open),
/// or drops it and opens writable (2 SQLite opens total).
fn connect_book_with_probe(
    path: &Path,
    probe: rusqlite::Connection,
    before_probe: Option<FileIdentity>,
    app_data_dir: Option<&Path>,
    presence: &Presence,
    claim: Claim,
) -> Result<(rusqlite::Connection, Access, Option<FileIdentity>), AppError> {
    let open_err = |e: rusqlite::Error| AppError::Io(format!("Failed to open book: {}", e));
    let version = migrations::schema_version(&probe).map_err(open_err)?;
    let book_access = migrations::book_access(&probe).map_err(open_err)?;
    let presence_on = crate::settings::device_presence_enabled(&probe)?;

    match book_access {
        BookAccess::ReadWrite => {}
        BookAccess::ReadOnly { min_writer } => {
            db::configure_read_only_connection(&probe).map_err(open_err)?;
            let identity = book_file::verify_opened(&probe, before_probe.as_ref(), false)?;
            log::info!(
                "opened {} read-only: schema v{version} needs v{min_writer} to write, this is v{}",
                path.display(),
                migrations::CURRENT_VERSION
            );
            return Ok((probe, Access::Untracked, identity));
        }
        BookAccess::Refused { min_reader } => {
            log::info!(
                "refused {}: schema v{version} needs v{min_reader} to read, this is v{}",
                path.display(),
                migrations::CURRENT_VERSION
            );
            return Err(AppError::Validation(migrations::unreadable_message(
                min_reader,
            )));
        }
    }
    let access = presence.decide(path, presence_on, claim);
    if matches!(access, Access::Elsewhere(_)) {
        db::configure_read_only_connection(&probe).map_err(open_err)?;
        let identity = book_file::verify_opened(&probe, before_probe.as_ref(), false)?;
        log::info!(
            "opened {} read-only: another device holds it",
            path.display()
        );
        return Ok((probe, access, identity));
    }
    drop(probe);
    let before = FileIdentity::read(path);
    let conn = db::connect_db(&path.to_path_buf()).map_err(open_err)?;
    migrations::migrate(&conn, app_data_dir)?;
    db::stamp_app_id(&conn);
    crate::init::ensure_default_roots(&conn)?;
    let identity = book_file::verify_opened(&conn, before.as_ref(), true)?;
    log::info!("opened {}", path.display());
    Ok((conn, access, identity))
}

#[cfg(test)]
fn connect_book(
    path: &Path,
    app_data_dir: Option<&Path>,
    presence: &Presence,
    claim: Claim,
) -> Result<(rusqlite::Connection, Access), AppError> {
    connect_book_checked(path, app_data_dir, presence, claim)
        .map(|(conn, access, _)| (conn, access))
}

/// Create (or replace) a `.spendo` file and seed it as an empty book.
/// `clear_db` on the fresh connection keeps this correct when the target is
/// the currently open file too (deleting it would leave the open connection
/// on an unlinked file; dropping tables does not).
fn create_book_at_checked(
    path: &Path,
    currency: &str,
) -> Result<(rusqlite::Connection, Option<FileIdentity>), AppError> {
    let mnemonic = crate::init::normalize_mnemonic(currency)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::Io(format!("Failed to create folder: {}", e)))?;
        }
    }
    let before = FileIdentity::read(path);
    let conn = db::connect_db(&path.to_path_buf())
        .map_err(|e| AppError::Io(format!("Failed to create book: {}", e)))?;
    let before = before.or_else(|| FileIdentity::read(path));
    db::clear_db(&conn).map_err(|e| AppError::Io(format!("Failed to init book: {}", e)))?;
    db::stamp_app_id(&conn);
    crate::init::seed_empty_book(&conn, &mnemonic)?;
    let identity = book_file::verify_opened(&conn, before.as_ref(), true)?;
    Ok((conn, identity))
}

#[cfg(test)]
fn create_book_at_inner(path: &Path, currency: &str) -> Result<rusqlite::Connection, AppError> {
    create_book_at_checked(path, currency).map(|(conn, _)| conn)
}

/// Escape a path for embedding in `VACUUM INTO '…'` (single quotes doubled).
fn escape_path_for_sql(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

/// Remove stale SQLite sidecars (`-wal`/`-shm`, rollback `-journal`) next to
/// `path`: after replacing a file at `path`, SQLite would otherwise replay an
/// old sidecar into the newly written book.
fn remove_sidecars(path: &Path) {
    for suffix in ["-wal", "-shm", "-journal"] {
        // Append to the OsString so non-UTF-8 paths keep their exact bytes.
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        std::fs::remove_file(PathBuf::from(name)).ok();
    }
}

/// Removes a `.partial` file (and any SQLite sidecars) on drop unless disarmed
/// after an atomic rename into place.
struct PartialBookGuard(Option<PathBuf>);

impl PartialBookGuard {
    fn defuse(&mut self) {
        self.0 = None;
    }
}

impl Drop for PartialBookGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            std::fs::remove_file(&path).ok();
            remove_sidecars(&path);
        }
    }
}

/// Copy the live book into a fresh stamped file at `new_path` atomically:
/// `VACUUM INTO` writes a hidden `.partial` temp file in the destination folder
/// and renames it over `new_path`, then sweeps any stale `-wal`/`-shm`/`-journal`
/// sidecars. If `VACUUM INTO` or `rename` fails, any existing file at `new_path`
/// stays untouched. The copy keeps the schema version, so a read-only (newer)
/// book stays read-only under its new name.
fn save_book_as_checked(
    conn: &rusqlite::Connection,
    new_path: &Path,
    presence: &Presence,
) -> Result<(rusqlite::Connection, Access, Option<FileIdentity>), AppError> {
    let file_name = new_path
        .file_name()
        .ok_or_else(|| AppError::Validation("Choose a valid file name".to_string()))?;
    let mut partial_name = std::ffi::OsString::from(".");
    partial_name.push(file_name);
    partial_name.push(format!(".{}.partial", uuid::Uuid::new_v4()));
    let partial = new_path.with_file_name(partial_name);
    let mut cleanup = PartialBookGuard(Some(partial.clone()));

    let escaped = escape_path_for_sql(&partial);
    conn.execute_batch(&format!("VACUUM INTO '{escaped}';"))
        .map_err(|e| AppError::Io(format!("Failed to save book: {}", e)))?;
    std::fs::rename(&partial, new_path)
        .map_err(|e| AppError::Io(format!("Failed to save book: {}", e)))?;
    cleanup.defuse();
    remove_sidecars(new_path);
    // A file we just wrote is ours, whatever markers sit next to it.
    connect_book_checked(new_path, None, presence, Claim::TakeOver)
}

#[cfg(test)]
fn save_book_as_inner(
    conn: &rusqlite::Connection,
    new_path: &Path,
    presence: &Presence,
) -> Result<(rusqlite::Connection, Access), AppError> {
    save_book_as_checked(conn, new_path, presence).map(|(conn, access, _)| (conn, access))
}

/// Swap the shared connection to `new_conn` and bump `generation`.
/// Checks `expected_generation` (when set, e.g. reload/take-over) and
/// summarizes the incoming book + stages its verified file identity *before*
/// swapping `*conn`: if any check fails, the live connection stays on the old
/// book untouched.
fn swap_in_book_checked(
    conn: &mut rusqlite::Connection,
    new_conn: rusqlite::Connection,
    opened_identity: Option<&FileIdentity>,
    expected_generation: Option<u64>,
    generation: &std::sync::atomic::AtomicU64,
    book_holder: Option<BookHolder>,
) -> Result<OpenedBook, AppError> {
    if let Some(expected) = expected_generation {
        db::ensure_same_book(generation, expected)?;
    }
    let summary = get_summary(&new_conn)?;
    let settings = crate::settings::get_book_settings_inner(&new_conn)?;
    book_file::stage_verified_watch(&new_conn, opened_identity)?;
    *conn = new_conn;
    Ok(OpenedBook {
        has_data: true,
        book_generation: generation.fetch_add(1, Ordering::SeqCst) + 1,
        summary,
        settings,
        book_holder,
    })
}

#[cfg(test)]
fn swap_in_book(
    conn: &mut rusqlite::Connection,
    new_conn: rusqlite::Connection,
    generation: &std::sync::atomic::AtomicU64,
) -> Result<OpenedBook, AppError> {
    swap_in_book_checked(conn, new_conn, None, None, generation, None)
}

/// Path of the sidecar remembering the last active book across restarts.
pub fn last_book_file(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("last_book.json")
}

/// Read the sidecar; missing/corrupt content means "no remembered book", never
/// an error — startup falls back to the welcome screen instead of crashing.
pub fn read_last_book(app_data_dir: &Path) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(last_book_file(app_data_dir)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let path = value.get("path")?.as_str()?;
    if path.is_empty() {
        return None;
    }
    Some(PathBuf::from(path))
}

/// Remember the active book. Called after every successful open/create/save-as;
/// a failure here must not fail the switch, so callers log and continue.
pub fn write_last_book(app_data_dir: &Path, path: &Path) -> Result<(), AppError> {
    let body = serde_json::json!({ "path": path.to_string_lossy() });
    std::fs::write(last_book_file(app_data_dir), body.to_string())
        .map_err(|e| AppError::Io(format!("Failed to remember open book: {}", e)))
}

/// Forget the active book (e.g. its file vanished). Never errors.
pub fn clear_last_book(app_data_dir: &Path) {
    std::fs::remove_file(last_book_file(app_data_dir)).ok();
}

async fn write_last_book_io(app_data_dir: &Path, path: &Path) {
    let dir = app_data_dir.to_path_buf();
    let path = path.to_path_buf();
    let res = db::run_io(move || {
        if let Err(e) = write_last_book(&dir, &path) {
            log::warn!("couldn't remember the active book: {e}");
        }
        Ok(())
    })
    .await;
    if let Err(e) = res {
        log::warn!("couldn't remember the active book: {e}");
    }
}

async fn clear_last_book_io(app_data_dir: &Path) {
    let dir = app_data_dir.to_path_buf();
    let _ = db::run_io(move || {
        clear_last_book(&dir);
        Ok(())
    })
    .await;
}

/// Swap the shared connection to `new_conn` and remember `new_path`.
/// Callers must hold [`lock_transition`] so `db.conn`, `db_path`,
/// `last_book.json`, and `presence` update as one serialized transition.
/// The sidecar write must not fail the switch, so it is logged, not bubbled.
/// `access` (from [`connect_book_checked`]) then updates this device's marker.
async fn activate_book(
    state: &State<'_, AppState>,
    new_path: PathBuf,
    new_conn: rusqlite::Connection,
    opened_identity: Option<FileIdentity>,
    access: Access,
    expected_generation: Option<u64>,
) -> Result<OpenedBook, AppError> {
    let generation = state.book_generation.clone();
    let book_holder = access.holder();
    let opened = db::run_swap_blocking(state.db.clone(), move |conn| {
        if let Some(expected) = expected_generation {
            db::ensure_same_book(&generation, expected)?;
        }
        db::checkpoint(conn);
        swap_in_book_checked(
            conn,
            new_conn,
            opened_identity.as_ref(),
            expected_generation,
            &generation,
            book_holder,
        )
    })
    .await?;
    // Brief path-mutex hold in async context: plain PathBuf swap, no I/O.
    let old_path = db::lock(&state.db_path).replace(new_path.clone());
    // Another book's previews go with it; reopening the same one (focus
    // reload, take over) keeps the file a viewer may be showing.
    if old_path.as_ref() != Some(&new_path) {
        state.clear_previews().await;
    }
    write_last_book_io(&state.app_data_dir, &new_path).await;
    adopt_presence(state, Some(new_path), access).await?;
    Ok(opened)
}

/// Hand the active book (and how we hold it) to `Presence::adopt`, off the
/// async thread: it writes or removes marker files.
async fn adopt_presence(
    state: &State<'_, AppState>,
    path: Option<PathBuf>,
    access: Access,
) -> Result<(), AppError> {
    let presence = state.presence.clone();
    db::run_io(move || {
        presence.adopt(path.as_deref(), access);
        Ok(())
    })
    .await
}

/// Close the active book and return to the book-less placeholder. Writes are
/// persisted live, so there is nothing to save; the checkpoint flushes a
/// leftover WAL (`db::checkpoint`) next to the closed file. The sidecar clear must not fail the
/// close, so it is logged, not bubbled.
#[tauri::command]
#[specta::specta]
pub async fn close_book(state: State<'_, AppState>) -> Result<HomeDataResult, AppError> {
    state.startup.wait().await;
    let _transition = lock_transition().await;
    let generation = state.book_generation.clone();
    let book_generation = db::run_swap_blocking(state.db.clone(), move |conn| {
        db::checkpoint(conn);
        let placeholder = db::open_placeholder()
            .map_err(|e| AppError::Io(format!("Failed to close book: {e}")))?;
        *conn = placeholder;
        Ok(generation.fetch_add(1, Ordering::SeqCst) + 1)
    })
    .await?;
    *db::lock(&state.db_path) = None;
    clear_last_book_io(&state.app_data_dir).await;
    state.clear_previews().await;
    adopt_presence(&state, None, Access::Untracked).await?;
    Ok(HomeDataResult {
        has_data: false,
        book_generation,
        summary: None,
    })
}

/// Active book path, or `null` while on the in-memory placeholder (fresh
/// install before any New/Open). Locks only the path mutex — a PathBuf clone
/// with no DB access — so no blocking-thread hop is needed.
#[tauri::command]
#[specta::specta]
pub async fn fetch_active_book(state: State<'_, AppState>) -> Result<ActiveBook, AppError> {
    state.startup.wait().await;
    let guard = db::lock(&state.db_path);
    Ok(ActiveBook {
        path: guard.as_ref().map(|p| p.to_string_lossy().to_string()),
    })
}

/// Which of the welcome screen's remembered book paths still point at a file,
/// so missing ones can be shown as such instead of failing on click.
#[tauri::command]
#[specta::specta]
pub async fn book_files_exist(paths: Vec<String>) -> Result<Vec<bool>, AppError> {
    db::run_io(move || Ok(book_files_exist_inner(&paths))).await
}

fn book_files_exist_inner(paths: &[String]) -> Vec<bool> {
    paths.iter().map(|p| Path::new(p).is_file()).collect()
}

#[tauri::command]
#[specta::specta]
pub async fn open_book(state: State<'_, AppState>, path: String) -> Result<OpenedBook, AppError> {
    state.startup.wait().await;
    let _transition = lock_transition().await;
    let new_path = PathBuf::from(&path);
    // Validate + connect on a blocking thread before touching shared state.
    let open_path = new_path.clone();
    let app_data_dir = state.app_data_dir.clone();
    let presence = state.presence.clone();
    let (new_conn, access, identity) =
        db::run_io(move || open_book_checked(&open_path, &app_data_dir, &presence, Claim::Open))
            .await?;
    let result = activate_book(&state, new_path, new_conn, identity, access, None).await?;
    crate::backups::spawn_daily_check(state.db.clone(), state.app_data_dir.clone());
    Ok(result)
}

/// Reopen the active book when its file changed behind the connection
/// (another device's sync replaced it; see `book_file`) or who holds it
/// changed (`presence`: another device took it over, so it reopens
/// read-only, or the one holding it let go, so it reopens writable). Runs on
/// window focus and after any command failed with `bookChanged`, and
/// refreshes this device's heartbeat. Returns `null` when nothing changed or
/// no book is open. Reopening goes through the normal swap path, so
/// `book_generation` bumps and in-flight writes are discarded.
#[tauri::command]
#[specta::specta]
pub async fn reload_changed_book(
    state: State<'_, AppState>,
) -> Result<Option<OpenedBook>, AppError> {
    state.startup.wait().await;
    let _transition = lock_transition().await;
    let expected_gen = state.book_generation.load(Ordering::SeqCst);
    let Some(path) = db::lock(&state.db_path).clone() else {
        return Ok(None);
    };
    // A checked no-op is the file check itself, taken under the DB lock.
    match db::run_blocking(state.db.clone(), |_| Ok(())).await {
        Ok(()) => {
            let presence = state.presence.clone();
            if !db::run_io(move || Ok(presence.needs_reopen())).await? {
                return Ok(None);
            }
        }
        Err(AppError::BookChanged(_)) => {}
        Err(e) => return Err(e),
    }
    reopen_active_book(&state, path, Claim::Keep, Some(expected_gen))
        .await
        .map(Some)
}

/// Make the active book writable on this device although another device
/// holds it (`presence`): our claim is now the latest, so that device
/// switches to read-only at its next focus check.
#[tauri::command]
#[specta::specta]
pub async fn take_over_book(state: State<'_, AppState>) -> Result<OpenedBook, AppError> {
    state.startup.wait().await;
    let _transition = lock_transition().await;
    let expected_gen = state.book_generation.load(Ordering::SeqCst);
    let Some(path) = db::lock(&state.db_path).clone() else {
        return Err(AppError::Validation("No book open".to_string()));
    };
    reopen_active_book(&state, path, Claim::TakeOver, Some(expected_gen)).await
}

async fn reopen_active_book(
    state: &State<'_, AppState>,
    path: PathBuf,
    claim: Claim,
    expected_generation: Option<u64>,
) -> Result<OpenedBook, AppError> {
    let open_path = path.clone();
    let app_data_dir = state.app_data_dir.clone();
    let presence = state.presence.clone();
    let (new_conn, access, identity) =
        db::run_io(move || open_book_checked(&open_path, &app_data_dir, &presence, claim)).await?;
    activate_book(state, path, new_conn, identity, access, expected_generation).await
}

/// The other device holding the active book, when it opened read-only
/// because of one (`presence`); `null` otherwise.
#[tauri::command]
#[specta::specta]
pub async fn fetch_book_holder(state: State<'_, AppState>) -> Result<Option<BookHolder>, AppError> {
    state.startup.wait().await;
    // `Presence::holder` locks only the in-memory state mutex (never disk I/O).
    Ok(state.presence.holder())
}

#[tauri::command]
#[specta::specta]
pub async fn create_book_at(
    state: State<'_, AppState>,
    path: String,
    currency: String,
) -> Result<OpenedBook, AppError> {
    state.startup.wait().await;
    let _transition = lock_transition().await;
    let new_path = PathBuf::from(&path);
    let create_path = new_path.clone();
    let (new_conn, identity) =
        db::run_io(move || create_book_at_checked(&create_path, &currency)).await?;
    // A new book is ours, whatever markers an old file there left behind.
    let access = Access::Holding {
        since: chrono::Utc::now(),
    };
    activate_book(&state, new_path, new_conn, identity, access, None).await
}

#[tauri::command]
#[specta::specta]
pub async fn save_book_as(
    state: State<'_, AppState>,
    path: String,
) -> Result<OpenedBook, AppError> {
    state.startup.wait().await;
    let _transition = lock_transition().await;
    let new_path = PathBuf::from(&path);
    // Saving onto the open file is a no-op: just re-report its summary. Compare
    // canonical forms off the async thread so `sub/../book.spendo` aliases are
    // caught without blocking a Tokio worker.
    let active = db::lock(&state.db_path).clone();
    let is_same = match active {
        Some(active) => {
            let candidate = new_path.clone();
            db::run_io(move || Ok(crate::utils::same_path(&active, &candidate))).await?
        }
        None => false,
    };
    if is_same {
        let generation = state.book_generation.clone();
        let book_holder = state.presence.holder();
        return db::run_read_blocking_ro(state.db.clone(), move |conn, read_only| {
            Ok(OpenedBook {
                has_data: true,
                book_generation: generation.load(Ordering::SeqCst),
                summary: get_summary_with_read_only(conn, read_only)?,
                settings: crate::settings::get_book_settings_inner(conn)?,
                book_holder,
            })
        })
        .await;
    }
    // Prepare only the destination parent folder on a blocking thread. Never
    // delete an existing destination file ahead of `VACUUM INTO`: the copy
    // lands in a hidden `.partial` file and renames atomically into place.
    let prepare_path = new_path.clone();
    db::run_io(move || {
        if let Some(parent) = prepare_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| AppError::Io(format!("Failed to create folder: {}", e)))?;
            }
        }
        Ok(())
    })
    .await?;
    // SAFETY: `VACUUM INTO` must run on the live connection, so this is the
    // one intentional exception to "file I/O before the DB lock". It runs on
    // the blocking thread via `run_swap_blocking` (never blocking a tokio
    // worker); the UI may briefly stall on very large books while SQLite
    // copies the file, then the fresh file is opened and swapped atomically.
    let fresh_path = new_path.clone();
    let generation = state.book_generation.clone();
    let presence = state.presence.clone();
    let (opened, access) = db::run_swap_blocking(state.db.clone(), move |conn| {
        book_file::ensure_unchanged(conn)?;
        let (fresh, access, identity) = save_book_as_checked(conn, &fresh_path, &presence)?;
        db::checkpoint(conn);
        let holder = access.holder();
        let opened =
            swap_in_book_checked(conn, fresh, identity.as_ref(), None, &generation, holder)?;
        Ok((opened, access))
    })
    .await?;
    *db::lock(&state.db_path) = Some(new_path.clone());
    state.clear_previews().await;
    write_last_book_io(&state.app_data_dir, &new_path).await;
    adopt_presence(&state, Some(new_path), access).await?;
    Ok(opened)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spendo-books-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn stamped_book(path: &Path) {
        let conn = db::connect_db(&path.to_path_buf()).unwrap();
        db::init_db(&conn).unwrap();
        db::stamp_app_id(&conn);
    }

    /// A device of its own, so tests never see each other's markers.
    fn presence() -> Presence {
        device(&uuid::Uuid::new_v4().to_string(), "test-host")
    }

    fn device(id: &str, name: &str) -> Presence {
        Presence::new(crate::presence::Device {
            id: id.to_string(),
            name: name.to_string(),
        })
    }

    #[test]
    fn a_book_held_on_another_device_opens_read_only_until_taken_over() {
        let dir = tmp_dir("held");
        let app = dir.join("app");
        let path = dir.join("shared.spendo");
        drop(create_book_at_inner(&path, "EUR").unwrap());

        let laptop = device("aaaa", "laptop");
        let (conn, access) = open_book_inner(&path, &app, &laptop, Claim::Open).unwrap();
        assert!(!get_summary(&conn).unwrap().read_only);
        laptop.adopt(Some(&path), access);

        let desktop = device("bbbb", "desktop");
        let (conn, access) = open_book_inner(&path, &app, &desktop, Claim::Open).unwrap();
        assert!(get_summary(&conn).unwrap().read_only);
        assert!(matches!(&access, Access::Elsewhere(m) if m.device_name == "laptop"));
        assert!(matches!(
            conn.execute("DELETE FROM accounts", [])
                .map_err(AppError::from),
            Err(AppError::ReadOnly(_))
        ));
        desktop.adopt(Some(&path), access);
        assert_eq!(desktop.holder().unwrap().device_name, "laptop");

        let (conn, access) = open_book_inner(&path, &app, &desktop, Claim::TakeOver).unwrap();
        assert!(!get_summary(&conn).unwrap().read_only);
        desktop.adopt(Some(&path), access);
        assert!(desktop.holder().is_none());
        assert!(laptop.needs_reopen());

        // The book's setting turns presence off: markers no longer count.
        set_presence_off(&conn);
        let (conn, access) = open_book_inner(&path, &app, &laptop, Claim::Open).unwrap();
        assert!(!get_summary(&conn).unwrap().read_only);
        assert_eq!(access, Access::Untracked);

        desktop.release();
        laptop.release();
        std::fs::remove_dir_all(&dir).ok();
    }

    fn set_presence_off(conn: &rusqlite::Connection) {
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('device_presence', 'off')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn book_files_exist_checks_each_path() {
        let dir = tmp_dir("exist");
        let book = dir.join("present.spendo");
        std::fs::write(&book, b"").unwrap();
        let paths = vec![
            book.to_string_lossy().to_string(),
            dir.join("missing.spendo").to_string_lossy().to_string(),
            dir.to_string_lossy().to_string(),
        ];
        assert_eq!(book_files_exist_inner(&paths), vec![true, false, false]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Regression: `activate_book` used to swap the live connection first and
    /// only then summarize, so a failing summary left the session on a book
    /// whose path was never recorded.
    #[test]
    fn failed_summary_leaves_the_old_book_active() {
        let mut live = db::open_placeholder().unwrap();
        live.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY')",
            [],
        )
        .unwrap();
        let generation = std::sync::atomic::AtomicU64::new(0);

        // Missing schema: `get_summary` fails with "no such table".
        let broken = rusqlite::Connection::open_in_memory().unwrap();
        let err = swap_in_book(&mut live, broken, &generation).unwrap_err();
        assert!(
            err.to_string().contains("no such table"),
            "unexpected: {err}"
        );
        assert_eq!(generation.load(Ordering::SeqCst), 0);

        // The live connection is untouched and still usable.
        let commodities: i64 = live
            .query_row("SELECT COUNT(*) FROM commodities", [], |r| r.get(0))
            .unwrap();
        assert_eq!(commodities, 1);
    }

    #[test]
    fn validate_accepts_stamped_books() {
        let dir = tmp_dir("accept");
        let stamped = dir.join("a.spendo");
        stamped_book(&stamped);
        assert!(validate_spendo_db_inner(&stamped).is_ok());

        // Unstamped Spendo-shaped files (pre-stamp builds) are rejected.
        let legacy = dir.join("legacy.db");
        {
            let conn = db::connect_db(&legacy.to_path_buf()).unwrap();
            db::init_db(&conn).unwrap();
        }
        assert!(validate_spendo_db_inner(&legacy).is_err());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn validate_rejects_non_books_and_missing_files() {
        let dir = tmp_dir("reject");
        assert!(validate_spendo_db_inner(&dir.join("nope.spendo"))
            .unwrap_err()
            .to_string()
            .contains("File not found"));

        let text = dir.join("notes.spendo");
        std::fs::write(&text, "hello, not sqlite").unwrap();
        assert!(validate_spendo_db_inner(&text)
            .unwrap_err()
            .to_string()
            .contains("Not a Spendo database"));

        let other = dir.join("other.db");
        let conn = db::connect_db(&other.to_path_buf()).unwrap();
        conn.execute("CREATE TABLE foo (id INTEGER)", []).unwrap();
        assert!(validate_spendo_db_inner(&other)
            .unwrap_err()
            .to_string()
            .contains("Not a Spendo database"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn create_then_open_round_trip() {
        let dir = tmp_dir("roundtrip");
        let path = dir.join("mine.spendo");
        let conn = create_book_at_inner(&path, "eur").unwrap();
        let accounts: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
            .unwrap();
        // ROOT + the five canonical category roots seeded by `seed_empty_book`.
        assert_eq!(accounts, 6);
        let id: i32 = conn
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .unwrap();
        assert_eq!(id, db::SPENDO_APP_ID);
        drop(conn);

        assert!(validate_spendo_db_inner(&path).is_ok());
        let conn = open_book_inner(&path, &dir.join("app"), &presence(), Claim::Open)
            .unwrap()
            .0;
        let summary = get_summary(&conn).unwrap();
        assert_eq!(summary.currency, "EUR");
        assert_eq!(summary.total_accounts, 6);

        // Creating again at the same path replaces cleanly (same-file safe).
        let conn = create_book_at_inner(&path, "USD").unwrap();
        assert_eq!(get_summary(&conn).unwrap().currency, "USD");

        assert!(create_book_at_inner(&path, "EURO").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A current book file re-stamped as saved by a newer Spendo whose
    /// `book_meta` asks for `(min reader, min writer)`.
    fn newer_book(path: &Path, (reader, writer): (i32, i32)) {
        let conn = create_book_at_inner(path, "EUR").unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES ('t1', '2024-01-02', 'Coffee')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE book_meta SET value = CASE key WHEN 'min_reader_version' THEN ?1 ELSE ?2 END",
            [reader, writer],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", migrations::CURRENT_VERSION + 1)
            .unwrap();
    }

    #[test]
    fn newer_books_open_read_only_and_refuse_every_write() {
        let dir = tmp_dir("newer");
        let app = dir.join("app");
        let path = dir.join("newer.spendo");
        let next = migrations::CURRENT_VERSION + 1;
        newer_book(&path, (migrations::MIN_READER_VERSION, next));
        let before = std::fs::read(&path).unwrap();

        let conn = open_book_inner(&path, &app, &presence(), Claim::Open)
            .unwrap()
            .0;
        assert!(get_summary(&conn).unwrap().read_only);
        assert_eq!(get_summary(&conn).unwrap().min_writer_version, Some(next));
        assert_eq!(get_summary(&conn).unwrap().total_transactions, 1);

        // SQLite refuses writes of any kind, typed as `readOnly`.
        let writes = [
            "INSERT INTO transactions (guid, post_date) VALUES ('t2', '2024-01-03')",
            "UPDATE transactions SET description = 'Tea'",
            "DELETE FROM transactions",
            "CREATE TABLE x (y INTEGER)",
            "PRAGMA user_version = 1",
        ];
        for sql in writes {
            let err = AppError::from(conn.execute_batch(sql).unwrap_err());
            assert_eq!(err.kind(), "readOnly", "{sql}");
        }
        let err = db::with_tx_err(&conn, || -> Result<(), AppError> {
            conn.execute("DELETE FROM splits", [])?;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.kind(), "readOnly");
        assert!(db::clear_db(&conn).is_err());
        // Bulk changes are refused before their safety snapshot.
        let err = crate::backups::before_change(
            &conn,
            &app,
            crate::backups::BackupReason::BeforeBulkEdit,
        )
        .unwrap_err();
        assert_eq!(err.kind(), "readOnly");
        assert!(!app.join("backups").exists());
        drop(conn);

        // Nothing was migrated, stamped or seeded.
        assert_eq!(std::fs::read(&path).unwrap(), before);

        // Save As keeps it read-only under the new name.
        let conn = open_book_inner(&path, &app, &presence(), Claim::Open)
            .unwrap()
            .0;
        let copy = dir.join("copy.spendo");
        let fresh = save_book_as_inner(&conn, &copy, &presence()).unwrap().0;
        assert!(get_summary(&fresh).unwrap().read_only);
        assert_eq!(
            migrations::schema_version(&fresh).unwrap(),
            migrations::CURRENT_VERSION + 1
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn newer_books_with_only_additive_changes_open_writable() {
        let dir = tmp_dir("newer-compatible");
        let app = dir.join("app");
        let path = dir.join("newer.spendo");
        newer_book(
            &path,
            (migrations::MIN_READER_VERSION, migrations::CURRENT_VERSION),
        );

        let (conn, access) = open_book_inner(&path, &app, &presence(), Claim::Open).unwrap();
        // Tracked like any writable book, unlike a read-only newer one.
        assert!(matches!(access, Access::Holding { .. }), "{access:?}");
        let summary = get_summary(&conn).unwrap();
        assert!(!summary.read_only);
        assert_eq!(summary.min_writer_version, None);
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES ('t2', '2024-01-03', 'Tea')",
            [],
        )
        .unwrap();
        // Never migrated, snapshotted or re-stamped down to our version.
        assert_eq!(
            migrations::schema_version(&conn).unwrap(),
            migrations::CURRENT_VERSION + 1
        );
        assert_eq!(
            migrations::stored_minimums(&conn).unwrap(),
            Some((migrations::MIN_READER_VERSION, migrations::CURRENT_VERSION))
        );
        assert!(!app.join("backups").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn newer_books_this_version_cannot_read_are_refused() {
        let dir = tmp_dir("newer-unreadable");
        let path = dir.join("newer.spendo");
        let next = migrations::CURRENT_VERSION + 1;
        newer_book(&path, (next, next));
        let before = std::fs::read(&path).unwrap();

        let err = open_book_inner(&path, &dir.join("app"), &presence(), Claim::Open).unwrap_err();
        assert_eq!(err.kind(), "validation");
        assert!(
            err.to_string()
                .contains(&format!("needs book format {next} or later")),
            "{err}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn current_books_open_writable_without_a_snapshot() {
        let dir = tmp_dir("current");
        let app = dir.join("app");
        let path = dir.join("book.spendo");
        drop(create_book_at_inner(&path, "EUR").unwrap());
        let conn = open_book_inner(&path, &app, &presence(), Claim::Open)
            .unwrap()
            .0;
        assert!(!get_summary(&conn).unwrap().read_only);
        assert_eq!(
            migrations::schema_version(&conn).unwrap(),
            migrations::CURRENT_VERSION
        );
        assert!(!app.join("backups").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// SQLite's file change counter: header bytes 24–27, big-endian.
    fn change_counter(path: &Path) -> u32 {
        let bytes = std::fs::read(path).unwrap();
        u32::from_be_bytes(bytes[24..28].try_into().unwrap())
    }

    #[test]
    fn opening_an_up_to_date_book_leaves_the_file_untouched() {
        let dir = tmp_dir("open-no-write");
        let app = dir.join("app");
        let path = dir.join("book.spendo");
        let conn = create_book_at_inner(&path, "EUR").unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES ('t1', '2024-01-02', 'Coffee')",
            [],
        )
        .unwrap();
        drop(conn);
        let counter = change_counter(&path);
        let bytes = std::fs::read(&path).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();

        // Open, reload and startup all go through `open_book_inner`.
        for _ in 0..2 {
            let conn = open_book_inner(&path, &app, &presence(), Claim::Open)
                .unwrap()
                .0;
            assert!(!get_summary(&conn).unwrap().read_only);
            drop(conn);
            assert_eq!(change_counter(&path), counter);
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            modified
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn books_without_the_application_id_get_it_on_open() {
        let dir = tmp_dir("open-stamps");
        let path = dir.join("book.spendo");
        let conn = create_book_at_inner(&path, "EUR").unwrap();
        conn.pragma_update(None, "application_id", 0).unwrap();
        drop(conn);

        let conn = connect_book(&path, None, &presence(), Claim::Open)
            .unwrap()
            .0;
        let id: i32 = conn
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .unwrap();
        assert_eq!(id, db::SPENDO_APP_ID);
        drop(conn);
        assert!(validate_spendo_db_inner(&path).is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_as_copies_content_into_a_fresh_stamped_file() {
        let dir = tmp_dir("save-as");
        let src = dir.join("src.spendo");
        let conn = create_book_at_inner(&src, "USD").unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-x', 'X', 'CURRENCY')",
            [],
        )
        .unwrap();

        let dst = dir.join("nested").join("dst.spendo");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::write(&dst, "stale, not a database").unwrap();
        let sidecars = ["-wal", "-shm", "-journal"].map(|s| format!("{}{s}", dst.display()));
        for sidecar in &sidecars {
            std::fs::write(sidecar, "stale").unwrap();
        }

        // Atomic replace: overwrites `dst` without pre-deleting it, and sweeps
        // stale sidecars after the rename.
        let fresh = save_book_as_inner(&conn, &dst, &presence()).unwrap().0;
        assert!(sidecars.iter().all(|s| !Path::new(s).exists()));
        let leftovers: Vec<_> = std::fs::read_dir(dst.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".partial"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let count: i64 = fresh
            .query_row(
                "SELECT COUNT(*) FROM commodities WHERE mnemonic = 'X'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        let id: i32 = fresh
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .unwrap();
        assert_eq!(id, db::SPENDO_APP_ID);
        let mode: String = fresh
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
        drop(fresh);
        drop(conn);

        assert!(validate_spendo_db_inner(&dst).is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_as_preserves_existing_destination_when_vacuum_or_rename_fails() {
        let dir = tmp_dir("save-as-preserve");
        let src = dir.join("src.spendo");
        let conn = create_book_at_inner(&src, "USD").unwrap();

        // Case 1: destination is an existing directory -> VACUUM INTO writes
        // `.partial`, `rename` fails, existing directory & contents survive and
        // `.partial` is cleaned up.
        let dst_dir = dir.join("existing-dir.spendo");
        std::fs::create_dir_all(&dst_dir).unwrap();
        let sentinel = dst_dir.join("keep.txt");
        std::fs::write(&sentinel, "do not touch").unwrap();
        assert!(save_book_as_inner(&conn, &dst_dir, &presence()).is_err());
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "do not touch");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".partial"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // Case 2: VACUUM INTO itself fails (an open transaction on `conn` makes
        // SQLite refuse `VACUUM INTO`) -> existing destination file is untouched.
        let existing_file = dir.join("existing.spendo");
        std::fs::write(&existing_file, "precious existing content").unwrap();
        let err = db::with_tx_err(&conn, || -> Result<(), AppError> {
            let err = save_book_as_inner(&conn, &existing_file, &presence()).unwrap_err();
            assert_eq!(err.kind(), "io");
            Ok(())
        });
        assert!(err.is_ok());
        assert_eq!(
            std::fs::read_to_string(&existing_file).unwrap(),
            "precious existing content"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".partial"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        drop(conn);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_reload_generation_aborts_swap_and_keeps_active_book() {
        let dir = tmp_dir("stale-reload");
        let book_a_path = dir.join("book-a.spendo");
        let book_b_path = dir.join("book-b.spendo");
        let conn_a = create_book_at_inner(&book_a_path, "EUR").unwrap();
        conn_a
            .execute(
                "INSERT INTO transactions (guid, post_date, description) VALUES ('tx-a', '2026-01-01', 'Book A')",
                [],
            )
            .unwrap();
        drop(conn_a);

        let conn_b = create_book_at_inner(&book_b_path, "USD").unwrap();
        conn_b
            .execute(
                "INSERT INTO transactions (guid, post_date, description) VALUES ('tx-b', '2026-01-02', 'Book B')",
                [],
            )
            .unwrap();

        let generation = std::sync::atomic::AtomicU64::new(1);
        // Simulate a reload that captured generation 1 while Book A was open,
        // then Book B took over (bumping generation to 2) before the reload
        // reached `swap_in_book_checked`.
        let expected_gen = generation.load(Ordering::SeqCst);
        let mut live = conn_b;
        generation.fetch_add(1, Ordering::SeqCst); // now 2 (Book B active)

        let (reopened_a, _, identity_a) =
            open_book_checked(&book_a_path, &dir.join("app"), &presence(), Claim::Keep).unwrap();
        let err = swap_in_book_checked(
            &mut live,
            reopened_a,
            identity_a.as_ref(),
            Some(expected_gen),
            &generation,
            None,
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
        assert!(err.to_string().contains("Book changed"), "{err}");
        assert_eq!(generation.load(Ordering::SeqCst), 2);
        // Book B is still active and untouched.
        let desc: String = live
            .query_row("SELECT description FROM transactions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(desc, "Book B");

        drop(live);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn last_book_sidecar_round_trips() {
        let dir = tmp_dir("last-book");
        // Missing sidecar means "no remembered book", not an error.
        assert_eq!(read_last_book(&dir), None);

        let book = dir.join("my.spendo");
        write_last_book(&dir, &book).unwrap();
        assert_eq!(read_last_book(&dir), Some(book.clone()));

        clear_last_book(&dir);
        assert_eq!(read_last_book(&dir), None);

        // Corrupt content also falls back to None.
        std::fs::write(last_book_file(&dir), "not json{").unwrap();
        assert_eq!(read_last_book(&dir), None);
        std::fs::write(last_book_file(&dir), r#"{"path":""}"#).unwrap();
        assert_eq!(read_last_book(&dir), None);

        std::fs::remove_dir_all(&dir).ok();
    }
}
