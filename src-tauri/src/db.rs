use rusqlite::{Connection, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Runtime};

use crate::book_file::FileIdentity;

/// Fixed pool of `SQLITE_OPEN_READ_ONLY` connections opened per file-backed
/// book so concurrent UI read commands execute in parallel under `rw.read()`.
const READER_POOL_SIZE: usize = 3;

/// Read-side `stat()` throttle for `book_file::ensure_unchanged`. Writes and
/// `reload_changed_book` always `stat()` immediately.
const READ_STAT_TTL: Duration = Duration::from_millis(500);

pub(crate) struct DbConnections {
    pub(crate) writer: Mutex<Connection>,
    /// Whether `writer` itself is opened read-only (e.g., held by another
    /// device or saved by a newer Spendo). Pooled readers are always
    /// `SQLITE_OPEN_READ_ONLY`, so read commands read this flag instead of
    /// calling `conn.is_readonly(MAIN_DB)` on a pooled reader.
    writer_read_only: bool,
    /// Fixed pool of `SQLITE_OPEN_READ_ONLY` connections for file-backed books.
    /// Empty for in-memory placeholder / unit tests (readers fall back to `writer`).
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
    watched_identity: Mutex<Option<(PathBuf, FileIdentity, Instant)>>,
}

/// The active book's connections, shared by every command. Concurrent reads
/// acquire `rw.read()` and run on pooled `SQLITE_OPEN_READ_ONLY` connections;
/// writes and book swaps acquire `rw.write()`. [`with_conn`] calls `on_write`
/// after a command that wrote, so mounted pages refetch without each command
/// (or page) having to ask for it.
pub struct Database {
    pub(crate) rw: RwLock<DbConnections>,
    /// The same counter as `AppState::book_generation`.
    generation: Arc<AtomicU64>,
    on_write: Box<dyn Fn(u64, Vec<String>) + Send + Sync>,
}

impl Database {
    /// `on_write` gets the `book_generation` the write landed in and the
    /// coarse mutation domains touched. It runs after the DB lock is released,
    /// on the command's blocking thread.
    pub fn new(
        conn: Connection,
        generation: Arc<AtomicU64>,
        on_write: impl Fn(u64, Vec<String>) + Send + Sync + 'static,
    ) -> Self {
        let writer_read_only = conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false);
        let readers = open_reader_pool(&conn);
        let watched =
            crate::book_file::watched_identity(&conn).map(|(path, id)| (path, id, Instant::now()));
        Database {
            rw: RwLock::new(DbConnections {
                writer: Mutex::new(conn),
                writer_read_only,
                readers,
                next_reader: AtomicUsize::new(0),
                watched_identity: Mutex::new(watched),
            }),
            generation,
            on_write: Box::new(on_write),
        }
    }

    /// A database nobody listens to.
    #[cfg(test)]
    pub(crate) fn unobserved(conn: Connection) -> Self {
        Database::new(conn, Arc::default(), |_, _| {})
    }

    /// Shared read lock for read-only consumers that manage their own
    /// read-only SQLite connection (such as chunked online backups).
    pub(crate) fn read_guard(&self) -> RwLockReadGuard<'_, DbConnections> {
        read_lock(&self.rw)
    }

    /// Current `book_generation`.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
}

/// Open [`READER_POOL_SIZE`] read-only connections for a file-backed book.
/// Returns empty for in-memory connections (placeholder, unit tests), where
/// read commands fall back to `writer`.
fn open_reader_pool(writer: &Connection) -> Vec<Mutex<Connection>> {
    let Some(path) = writer.path().filter(|p| !p.is_empty()) else {
        return Vec::new();
    };
    let path = Path::new(path);
    let mut readers = Vec::with_capacity(READER_POOL_SIZE);
    for _ in 0..READER_POOL_SIZE {
        match connect_book_read_only(path) {
            Ok(conn) => readers.push(Mutex::new(conn)),
            Err(e) => {
                log::warn!("couldn't open pooled reader for {}: {e}", path.display());
                break;
            }
        }
    }
    readers
}

/// Frontend event: a command wrote to the open book (`book-mutations.ts`).
const BOOK_MUTATED: &str = "book-mutated";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BookMutated {
    book_generation: u64,
    domains: Vec<String>,
}

/// Derive coarse mutation domain tags from a `run_blocking` command name.
/// Must never omit a domain that a command mutates; unknown commands fall back
/// to `["all"]`.
pub(crate) fn mutation_domains(command: &str) -> Vec<String> {
    let domains: &[&str] = match command {
        "transactions::create_transaction"
        | "transactions::update_transaction"
        | "transactions::delete_transaction"
        | "transactions::bulk_edit_transactions" => &["transactions", "tags", "payees"],
        "attachments::add_attachments" | "attachments::delete_attachment" => &["transactions"],
        "accounts_mut::create_account"
        | "accounts_mut::update_account"
        | "accounts_mut::delete_account" => &["accounts"],
        "tags::rename_tag" | "tags::delete_tag" => &["tags", "transactions"],
        "payees::rename_payee" | "payees::delete_payee" => &["payees", "transactions"],
        "prices::refresh_prices"
        | "prices::set_symbol_override"
        | "prices::delete_symbol_override"
        | "manual_prices::save_manual_price"
        | "manual_prices::delete_manual_price"
        | "manual_prices::set_manual_prices_only"
        | "portfolio::save_allocation_targets"
        | "dividends::set_dividend_links" => &["prices"],
        "budgets::set_budget_year_amount" | "budgets::delete_budget_year" => &["budgets"],
        "schedules::create_schedule"
        | "schedules::update_schedule"
        | "schedules::delete_schedule"
        | "schedules::set_schedule_active"
        | "schedules::skip_schedule_occurrence" => &["schedules"],
        "schedules::post_schedule_occurrence" => &["schedules", "transactions", "tags", "payees"],
        "reconcile::mark_reconcile_splits"
        | "statement_files::add_reconcile_statement_files"
        | "statement_files::delete_reconcile_statement_file" => &["reconcile"],
        "reconcile::finish_reconciliation" | "reconcile::reopen_last_reconciliation" => {
            &["reconcile", "transactions"]
        }
        "settings::set_book_setting"
        | "import_rules::create_import_rule"
        | "import_rules::update_import_rule"
        | "import_rules::delete_import_rule"
        | "import_rules::move_import_rule"
        | "tax::save_tax_roles"
        | "csv_import::delete_csv_preset"
        | "csv_import::statement::parse_statement_csv" => &["settings"],
        "settings::clear_app_db"
        | "undo::undo_change"
        | "csv_import::csv_commit"
        | "schedules::post_due_schedules"
        | "init::set_base_currency" => &["all"],
        _ => &["all"],
    };
    domains.iter().map(|d| (*d).to_string()).collect()
}

/// The app's [`Database`] `on_write`: tell the frontend.
pub fn emit_book_mutated<R: Runtime>(app: AppHandle<R>) -> impl Fn(u64, Vec<String>) + Send + Sync {
    move |book_generation, domains| {
        if let Err(e) = app.emit(
            BOOK_MUTATED,
            BookMutated {
                book_generation,
                domains,
            },
        ) {
            log::warn!("couldn't notify the window of a write: {e}");
        }
    }
}

/// Readiness gate for background startup book open/migration (`lib.rs`).
/// Session and book-lifecycle commands await [`Self::wait`] so the frontend
/// never observes a false book-less state while the remembered book is opening
/// or migrating, while the OS window paints immediately.
#[derive(Clone)]
pub struct StartupGate {
    rx: tokio::sync::watch::Receiver<bool>,
}

impl StartupGate {
    pub fn ready() -> Self {
        let (_tx, rx) = tokio::sync::watch::channel(true);
        Self { rx }
    }

    pub fn pending() -> (tokio::sync::watch::Sender<bool>, Self) {
        let (tx, rx) = tokio::sync::watch::channel(false);
        (tx, Self { rx })
    }

    /// Resolves once background startup book open/migration finishes.
    pub async fn wait(&self) {
        if *self.rx.borrow() {
            return;
        }
        let mut rx = self.rx.clone();
        let _ = rx.wait_for(|ready| *ready).await;
    }
}

pub struct AppState {
    pub db: Arc<Database>,
    /// Bumped on every connection swap (open/create/save-as) while the DB lock
    /// is held. Long-running callers that await the network (price refresh,
    /// import) capture it before their fetch and discard the write if it
    /// changed, so results can never land in a different book.
    pub book_generation: Arc<AtomicU64>,
    /// Recent changes that can be undone (`undo`), emptied whenever
    /// `book_generation` moves.
    pub undo: Arc<crate::undo::UndoStack>,
    /// Absolute path of the active book file. `None` while on the in-memory
    /// placeholder (no book opened or created yet) — see `books::fetch_active_book`.
    pub db_path: Arc<Mutex<Option<PathBuf>>>,
    /// Tauri app-data dir: home of the `last_book.json` sidecar.
    pub app_data_dir: PathBuf,
    /// Which device holds the active book (`presence`).
    pub presence: Arc<crate::presence::Presence>,
    /// `<app cache>/attachment-previews`: the copies `open_attachment` hands
    /// to the system viewer, cleared by `attachments::clear_preview_dir`.
    pub preview_dir: PathBuf,
    /// Readiness gate for background startup book open/migration.
    pub startup: StartupGate,
}

impl AppState {
    /// Sweep the attachment previews off the async thread (book switch,
    /// close). Never fails the caller: cleanup is best effort.
    pub async fn clear_previews(&self) {
        let dir = self.preview_dir.clone();
        let _ = run_io(move || {
            crate::attachments::clear_preview_dir(&dir);
            Ok(())
        })
        .await;
    }
}

/// Magic stamped via `PRAGMA application_id` on every Spendo book so
/// `books::validate_spendo_db` can tell our files apart from other SQLite
/// databases.
pub const SPENDO_APP_ID: i32 = 0x5350_4e44; // 'SPND'

impl AppState {
    /// Reject an export/attachment target that resolves to the active book.
    /// Those writes use `std::fs::write`, which truncates — exporting onto the
    /// live `.spendo` file would destroy the book.
    pub fn ensure_not_active_book(&self, target: &Path) -> Result<(), AppError> {
        let active = lock(&self.db_path).clone();
        if let Some(active) = active {
            if crate::utils::same_path(&active, target) {
                return Err(AppError::Validation(
                    "Choose a file other than the open book".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// Run a write (or immediate-stat probe) closure with the exclusive DB writer
/// connection on a blocking thread. Every DB-mutating command must go through
/// here so the tokio runtime threads are never blocked while the lock is held.
pub async fn run_blocking<T, F>(db: Arc<Database>, f: F) -> Result<T, AppError>
where
    F: FnOnce(&Connection) -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    let command = command_name::<F>();
    tauri::async_runtime::spawn_blocking(move || with_conn(&db, command, |conn| f(conn)))
        .await
        .map_err(task_failed)?
}

/// Run a read-only closure on a blocking thread under `rw.read()`, checking out
/// one of the pooled `SQLITE_OPEN_READ_ONLY` connections (or `writer` for
/// in-memory placeholder/test databases). Skips write-only checks and throttles
/// read-side `stat()` to [`READ_STAT_TTL`].
pub async fn run_read_blocking<T, F>(db: Arc<Database>, f: F) -> Result<T, AppError>
where
    F: FnOnce(&Connection) -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    let command = command_name::<F>();
    tauri::async_runtime::spawn_blocking(move || with_read_conn(&db, command, f))
        .await
        .map_err(task_failed)?
}

/// Like [`run_read_blocking`], also passing whether the active book's *writer*
/// connection was opened read-only (pooled readers are always read-only, so
/// commands returning `DataSummary.read_only` must read this flag instead of
/// `conn.is_readonly(MAIN_DB)`).
pub async fn run_read_blocking_ro<T, F>(db: Arc<Database>, f: F) -> Result<T, AppError>
where
    F: FnOnce(&Connection, bool) -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    let command = command_name::<F>();
    tauri::async_runtime::spawn_blocking(move || with_read_conn_ro(&db, command, f))
        .await
        .map_err(task_failed)?
}

/// Lock a mutex even if an earlier panic poisoned it. The guarded state is
/// still consistent: DB writes go through [`with_tx_err`], whose transaction
/// rolls back on drop (unwinding included), and [`with_conn`] rolls back
/// anything a panic left open. Refusing the lock instead would fail every
/// later command until restart.
#[expect(
    clippy::disallowed_methods,
    reason = "the one place that locks a mutex; everything else calls this"
)]
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn read_lock<T>(rw: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    rw.read().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn write_lock<T>(rw: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    rw.write().unwrap_or_else(PoisonError::into_inner)
}

/// Lock the connection and run `f`, turning a panic into
/// `AppError::Internal` (logged with the command's name) instead of letting
/// it unwind through the guard. A transaction the panic left open is rolled
/// back, so the next command starts from a clean connection.
///
/// The book file is checked first (`book_file::ensure_unchanged`): a command
/// on a connection whose file another device replaced fails with
/// `AppError::BookChanged` instead of writing into the orphaned file. A
/// successful command that wrote while the file was replaced fails the same
/// way, its write kept as a conflict copy (`book_file::keep_write_if_replaced`).
/// Our own writes are adopted afterwards (`book_file::refresh`).
///
/// A command that wrote reports it through `Database::on_write`, failed ones
/// included: `total_changes()` also counts rolled back rows, but a command can
/// fail after committing part of its work (`post_due_schedules` commits each
/// occurrence), and a needless refetch is cheaper than a stale page. Only
/// `BookChanged` stays quiet: the frontend reloads the whole book for it.
/// Commands a refetch runs must therefore never write, or pages refetch in a
/// loop (`visibility_tests::read_commands_write_nothing`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileMode {
    Off,
    Slow,
    All,
}

fn profile_mode() -> ProfileMode {
    static MODE: std::sync::OnceLock<ProfileMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("SPENDO_PROFILE").as_deref() {
        Ok("all") | Ok("ALL") => ProfileMode::All,
        Ok("1") => ProfileMode::Slow,
        _ => ProfileMode::Off,
    })
}

/// Optional zero-overhead-when-off command profiler gated on `SPENDO_PROFILE`
/// (`1` logs commands >= 5 ms, `all` logs every command).
struct ProfileGuard<'a> {
    command: &'a str,
    mode: ProfileMode,
    start: std::time::Instant,
    locked: Option<std::time::Instant>,
}

impl<'a> ProfileGuard<'a> {
    fn enter(command: &'a str) -> Option<Self> {
        let mode = profile_mode();
        (mode != ProfileMode::Off).then(|| Self {
            command,
            mode,
            start: std::time::Instant::now(),
            locked: None,
        })
    }

    fn mark_locked(&mut self) {
        self.locked = Some(std::time::Instant::now());
    }
}

impl Drop for ProfileGuard<'_> {
    fn drop(&mut self) {
        let now = std::time::Instant::now();
        let (lock_wait_ms, exec_ms) = match self.locked {
            Some(locked) => (
                locked.duration_since(self.start).as_secs_f64() * 1000.0,
                now.duration_since(locked).as_secs_f64() * 1000.0,
            ),
            None => (now.duration_since(self.start).as_secs_f64() * 1000.0, 0.0),
        };
        if self.mode == ProfileMode::All || (lock_wait_ms + exec_ms) >= 5.0 {
            log::debug!(
                "profile {}: lock_wait_ms={lock_wait_ms:.2} exec_ms={exec_ms:.2}",
                self.command
            );
        }
    }
}

fn cache_watched_identity(conns: &DbConnections, conn: &Connection) {
    *lock(&conns.watched_identity) =
        crate::book_file::watched_identity(conn).map(|(path, id)| (path, id, Instant::now()));
}

fn ensure_unchanged_throttled(conns: &DbConnections, conn: &Connection) -> Result<(), AppError> {
    let Some(path) = conn.path().filter(|p| !p.is_empty()) else {
        return Ok(());
    };
    {
        let cached = lock(&conns.watched_identity);
        if let Some((ref cached_path, _, checked_at)) = *cached {
            if cached_path == Path::new(path) && checked_at.elapsed() < READ_STAT_TTL {
                return Ok(());
            }
        }
    }
    match crate::book_file::ensure_unchanged(conn) {
        Ok(()) => {
            cache_watched_identity(conns, conn);
            Ok(())
        }
        Err(e) => {
            *lock(&conns.watched_identity) = None;
            Err(e)
        }
    }
}

pub(crate) fn with_read_conn<T>(
    db: &Database,
    command: &str,
    f: impl FnOnce(&Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    with_read_conn_ro(db, command, |conn, _| f(conn))
}

pub(crate) fn with_read_conn_ro<T>(
    db: &Database,
    command: &str,
    f: impl FnOnce(&Connection, bool) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut prof = ProfileGuard::enter(command);
    let conns = read_lock(&db.rw);
    let conn = if conns.readers.is_empty() {
        lock(&conns.writer)
    } else {
        let n = conns.readers.len();
        let start = conns.next_reader.fetch_add(1, Ordering::Relaxed) % n;
        let mut chosen = None;
        for offset in 0..n {
            if let Ok(guard) = conns.readers[(start + offset) % n].try_lock() {
                chosen = Some(guard);
                break;
            }
        }
        chosen.unwrap_or_else(|| lock(&conns.readers[start]))
    };
    if let Some(p) = prof.as_mut() {
        p.mark_locked();
    }
    ensure_unchanged_throttled(&conns, &conn)?;
    let read_only = conns.writer_read_only;
    let result = guarded_read(&conn, command, |c| f(c, read_only));
    drop(conn);
    drop(conns);
    drop(prof);
    result
}

pub(crate) fn with_conn<T>(
    db: &Database,
    command: &str,
    f: impl FnOnce(&mut Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut prof = ProfileGuard::enter(command);
    let conns = write_lock(&db.rw);
    let mut conn = lock(&conns.writer);
    if let Some(p) = prof.as_mut() {
        p.mark_locked();
    }
    if let Err(e) = crate::book_file::ensure_unchanged(&conn) {
        *lock(&conns.watched_identity) = None;
        return Err(e);
    }
    let changes_before = conn.total_changes();
    let result = guarded(&mut conn, command, f);
    let wrote = conn.total_changes() != changes_before;
    if wrote && result.is_ok() {
        if let Err(e) = crate::book_file::keep_write_if_replaced(&conn) {
            *lock(&conns.watched_identity) = None;
            return Err(e);
        }
    }
    if wrote {
        crate::book_file::refresh(&conn);
    }
    if !matches!(result, Err(AppError::BookChanged(_))) {
        cache_watched_identity(&conns, &conn);
    } else {
        *lock(&conns.watched_identity) = None;
    }
    // Swaps bump it under the same lock, so this is the book written to.
    let generation = db.generation.load(Ordering::SeqCst);
    drop(conn);
    drop(conns);
    drop(prof);
    if wrote && !matches!(result, Err(AppError::BookChanged(_))) {
        (db.on_write)(generation, mutation_domains(command));
    }
    result
}

/// [`with_conn`] for book swaps: no file check up front (switching away from,
/// or reloading, a replaced book must work), drops all old pooled readers
/// before running so unlinked inodes and file locks are released, and a
/// successful closure starts watching whatever file the connection now has open
/// and rebuilds the reader pool. Never reports a write: the frontend adopts the
/// new book, and refetches, from the swap's result.
pub(crate) fn with_swap_conn<T>(
    db: &Database,
    command: &str,
    f: impl FnOnce(&mut Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut prof = ProfileGuard::enter(command);
    let mut conns = write_lock(&db.rw);
    // Drop old read-only connections before mutating or swapping the writer
    // connection so unlinked inodes are freed and in-place restores/checkpoints
    // never collide with open reader handles.
    conns.readers.clear();
    if let Some(p) = prof.as_mut() {
        p.mark_locked();
    }
    let result = {
        let mut conn = lock(&conns.writer);
        guarded(&mut conn, command, f)
    };
    if result.is_ok() {
        let (read_only, readers, watched) = {
            let conn = lock(&conns.writer);
            crate::book_file::watch(&conn);
            (
                conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false),
                open_reader_pool(&conn),
                crate::book_file::watched_identity(&conn)
                    .map(|(path, id)| (path, id, Instant::now())),
            )
        };
        conns.writer_read_only = read_only;
        conns.readers = readers;
        *lock(&conns.watched_identity) = watched;
    } else {
        *lock(&conns.watched_identity) = None;
        let readers = {
            let conn = lock(&conns.writer);
            // Rebuild readers only if the still-active book is unchanged on disk;
            // if it was replaced, leave readers empty so none open the new inode.
            if crate::book_file::ensure_unchanged(&conn).is_ok() {
                open_reader_pool(&conn)
            } else {
                Vec::new()
            }
        };
        conns.readers = readers;
    }
    drop(conns);
    drop(prof);
    result
}

fn guarded_read<T>(
    conn: &Connection,
    command: &str,
    f: impl FnOnce(&Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(conn)));
    match outcome {
        Ok(result) => result,
        Err(payload) => {
            let message = panic_message(payload.as_ref());
            log::error!("panic in {command}: {message}");
            if !conn.is_autocommit() {
                if let Err(e) = conn.execute_batch("ROLLBACK") {
                    log::error!("rollback after panic in {command} failed: {e}");
                }
            }
            Err(AppError::Internal(format!(
                "Unexpected error in {command}: {message}"
            )))
        }
    }
}

fn guarded<T>(
    conn: &mut Connection,
    command: &str,
    f: impl FnOnce(&mut Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(conn)));
    match outcome {
        Ok(result) => result,
        Err(payload) => {
            let message = panic_message(payload.as_ref());
            log::error!("panic in {command}: {message}");
            if !conn.is_autocommit() {
                if let Err(e) = conn.execute_batch("ROLLBACK") {
                    log::error!("rollback after panic in {command} failed: {e}");
                }
            }
            Err(AppError::Internal(format!(
                "Unexpected error in {command}: {message}"
            )))
        }
    }
}

/// The command a `run_blocking` closure belongs to, from its type name
/// (`spendo_app_lib::transactions::create_transaction::{{closure}}::{{closure}}`
/// → `transactions::create_transaction`).
fn command_name<F>() -> &'static str {
    let mut name = std::any::type_name::<F>();
    while let Some(outer) = name.strip_suffix("::{{closure}}") {
        name = outer;
    }
    name.strip_prefix("spendo_app_lib::").unwrap_or(name)
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_string()
    }
}

fn task_failed(e: tauri::Error) -> AppError {
    AppError::Internal(format!("Background task failed: {}", e))
}

/// Run a synchronous, non-DB closure (file hashing, reading, writing) on a
/// blocking thread so async commands never stall a tokio worker on disk I/O.
/// Mirrors [`run_blocking`] without the connection lock.
pub async fn run_io<T, F>(f: F) -> Result<T, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(task_failed)?
}

/// Run `f` inside a SQLite transaction on a shared `&Connection`.
/// Uses `unchecked_transaction()` (shared-borrow) because every command holds
/// only `&Connection` via `run_blocking`. Drop rolls back on error; commit
/// only on `Ok`. Replaces manual `BEGIN`/`COMMIT`/`ROLLBACK` blocks.
#[expect(
    clippy::disallowed_methods,
    reason = "the transaction helper everything else goes through"
)]
pub fn with_tx_err<T, E>(conn: &Connection, f: impl FnOnce() -> Result<T, E>) -> Result<T, E>
where
    E: From<rusqlite::Error>,
{
    let tx = conn.unchecked_transaction().map_err(E::from)?;
    let out = f()?;
    tx.commit().map_err(E::from)?;
    Ok(out)
}

/// RAII guard that disables `PRAGMA foreign_keys` for a scope and restores it
/// to `ON` on drop (including panic unwind) or via [`Self::restore`].
///
/// `PRAGMA foreign_keys` cannot change while a transaction is active, so call
/// [`Self::disable`] outside any transaction and keep the guard alive until
/// after the transaction has committed or rolled back.
pub(crate) struct ForeignKeysGuard<'a> {
    conn: &'a Connection,
    restored: bool,
}

impl<'a> ForeignKeysGuard<'a> {
    pub(crate) fn disable(conn: &'a Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        Ok(Self {
            conn,
            restored: false,
        })
    }

    pub(crate) fn restore(mut self) -> Result<()> {
        self.restored = true;
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")
    }
}

impl Drop for ForeignKeysGuard<'_> {
    fn drop(&mut self) {
        if !self.restored {
            if let Err(e) = self.conn.execute_batch("PRAGMA foreign_keys = ON;") {
                log::error!("failed to restore foreign_keys pragma: {e}");
            }
        }
    }
}

/// Abort a background operation whose active book changed while it was
/// preparing (file hashing, CSV parsing, network fetch). Call this **inside**
/// the `run_blocking` closure that performs the write: connection swaps also
/// take the DB lock, so the check is authoritative once the lock is held.
pub(crate) fn ensure_same_book(book_generation: &AtomicU64, expected: u64) -> Result<(), AppError> {
    if book_generation.load(Ordering::SeqCst) != expected {
        return Err(AppError::Validation(
            "Book changed while the operation was preparing. Please try again".to_string(),
        ));
    }
    Ok(())
}

/// Typed backend error returned by every `*_inner` helper and every
/// `#[tauri::command]`. It crosses IPC as `{ kind, message }` (see the
/// `Serialize` impl and `BackendError` in `$lib/tauri.ts`), so the frontend
/// branches on `kind` instead of matching message text.
#[derive(Debug)]
pub enum AppError {
    NotFound(String),
    Validation(String),
    /// Filesystem or network failure outside the database.
    Io(String),
    Db(DbError),
    /// Panicked command or failed background task: a bug, not user input.
    Internal(String),
    /// The book file was replaced, changed or removed behind the open
    /// connection (see `book_file`); nothing ran, the frontend reloads.
    BookChanged(String),
    /// A write on a book opened read-only (saved by a newer Spendo, see
    /// `migrations`); SQLite refused it, so nothing changed.
    ReadOnly(String),
}

impl AppError {
    /// Wire name of the variant (`BackendErrorKind` on the frontend).
    pub fn kind(&self) -> &'static str {
        match self {
            AppError::NotFound(_) => "notFound",
            AppError::Validation(_) => "validation",
            AppError::Io(_) => "io",
            AppError::Db(_) => "db",
            AppError::Internal(_) => "internal",
            AppError::BookChanged(_) => "bookChanged",
            AppError::ReadOnly(_) => "readOnly",
        }
    }
}

impl serde::Serialize for AppError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = serializer.serialize_struct("AppError", 2)?;
        out.serialize_field("kind", self.kind())?;
        out.serialize_field("message", &self.to_string())?;
        out.end()
    }
}

/// Wire shape of [`AppError`], exported to the bindings as `BackendError`.
#[derive(serde::Serialize, specta::Type)]
struct BackendError {
    kind: BackendErrorKind,
    message: String,
}

/// [`AppError::kind`] values.
#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[expect(dead_code, reason = "only describes the wire enum for specta bindings")]
enum BackendErrorKind {
    NotFound,
    Validation,
    Io,
    Db,
    Internal,
    BookChanged,
    ReadOnly,
}

impl specta::Type for AppError {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        BackendError::definition(types)
    }
}

/// A database failure with its message plus the extended SQLite result code,
/// so callers can match failure kinds (e.g. foreign-key) without substrings.
#[derive(Debug)]
pub struct DbError {
    pub message: String,
    pub extended_code: Option<i32>,
}

impl DbError {
    // No production caller matches FK failures yet; kept as the typed matcher.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "typed FK matcher kept for callers and tests")
    )]
    pub fn is_foreign_key(&self) -> bool {
        self.extended_code == Some(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY)
    }

    pub fn is_unique(&self) -> bool {
        self.extended_code == Some(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppError::NotFound(m)
            | AppError::Validation(m)
            | AppError::Io(m)
            | AppError::Internal(m)
            | AppError::BookChanged(m)
            | AppError::ReadOnly(m) => write!(f, "{m}"),
            AppError::Db(e) => write!(f, "{}", e.message),
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> AppError {
        let extended_code = match &e {
            rusqlite::Error::SqliteFailure(err, _) => {
                // SQLite refuses to start a write once the file was renamed
                // over or unlinked behind the connection (see `book_file`).
                if err.extended_code == rusqlite::ffi::SQLITE_READONLY_DBMOVED {
                    return AppError::BookChanged(
                        "This book changed on another device while saving, so nothing was saved"
                            .to_string(),
                    );
                }
                if err.code == rusqlite::ErrorCode::ReadOnly {
                    return AppError::ReadOnly(READ_ONLY_MESSAGE.to_string());
                }
                Some(err.extended_code)
            }
            _ => None,
        };
        AppError::Db(DbError {
            message: e.to_string(),
            extended_code,
        })
    }
}

/// Run a mutable closure with the DB connection on a blocking thread. This is
/// the swap-path counterpart of [`run_blocking`]: book switching must replace
/// the `Connection` itself (`*conn = new_conn`), which needs `&mut`. Same
/// rule applies — callers must do file I/O (validate, connect new file) before
/// entering, and never lock directly inside an `async fn`.
///
/// Unlike `run_blocking` it skips the book-file check (see [`with_swap_conn`]),
/// so in-place rewrites such as a restore must call
/// `book_file::ensure_unchanged` themselves.
pub async fn run_swap_blocking<T, F>(db: Arc<Database>, f: F) -> Result<T, AppError>
where
    F: FnOnce(&mut Connection) -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    let command = command_name::<F>();
    tauri::async_runtime::spawn_blocking(move || with_swap_conn(&db, command, f))
        .await
        .map_err(task_failed)?
}

/// Refusal for any write on a read-only book.
const READ_ONLY_MESSAGE: &str = "This book is read-only, so nothing was changed";

/// Create the current schema in a new (empty or just cleared) book and record
/// its version. `schema::SCHEMA` is always the latest version; existing books
/// reach it through `migrations::migrate` instead, so a schema change also
/// needs a migration (see `migrations`).
pub fn init_db(conn: &Connection) -> Result<()> {
    conn.execute_batch(crate::schema::SCHEMA)?;
    crate::migrations::stamp_current(conn)
}

/// Refuse up front when the book is read-only, before work that would only
/// fail at its first write (a safety snapshot, a bulk change).
pub(crate) fn ensure_writable(conn: &Connection) -> Result<(), AppError> {
    if conn.is_readonly(rusqlite::MAIN_DB)? {
        return Err(AppError::ReadOnly(READ_ONLY_MESSAGE.to_string()));
    }
    Ok(())
}

pub fn connect_db(db_path: &PathBuf) -> Result<Connection> {
    let conn = Connection::open(db_path)?;
    configure_connection(&conn, true)?;
    Ok(conn)
}

/// Shared connection configuration: FK enforcement, connection-local page cache
/// and in-memory temp store, prepared statement caching, a busy timeout so a
/// second process or tool touching the file waits instead of failing instantly
/// with `database is locked`, and rollback-journal mode for file-backed books
/// (in-memory DBs have no journal file). Deliberately leaves `mmap_size` off
/// so sync tools replacing the file never trigger `SIGBUS`.
fn configure_connection(conn: &Connection, file_backed: bool) -> Result<()> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA cache_size = -32000;
         PRAGMA temp_store = MEMORY;",
    )?;
    conn.set_prepared_statement_cache_capacity(128);
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    if file_backed {
        use_rollback_journal(conn)?;
    }
    Ok(())
}

/// Keep every commit in the main file: books live in synced folders
/// (Syncthing, Dropbox, iCloud), which copy the `.spendo` file but must ignore
/// SQLite's sidecars, so WAL would leave the latest saves behind in
/// `<book>-wal` until a checkpoint. The journal mode is stored in the file, so
/// this also converts books created in WAL mode: SQLite checkpoints them and
/// removes their `-wal`/`-shm`. A conversion blocked by another process still
/// holding the book open is logged, not fatal; the next open retries it.
pub fn use_rollback_journal(conn: &Connection) -> Result<()> {
    match conn.pragma_update_and_check(None, "journal_mode", "DELETE", |r| r.get::<_, String>(0)) {
        Ok(mode) if mode.eq_ignore_ascii_case("delete") => Ok(()),
        Ok(mode) => {
            log::warn!("book stayed in {mode} journal mode");
            Ok(())
        }
        Err(rusqlite::Error::SqliteFailure(e, _))
            if matches!(
                e.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            log::warn!("book is busy, it stays in WAL mode until the next open");
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Fresh in-memory placeholder book (schema, no rows) for the book-less state:
/// startup before any New/Open, and `books::close_book`.
pub fn open_placeholder() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    configure_connection(&conn, false)?;
    init_db(&conn)?;
    Ok(conn)
}

/// Open a file strictly read-only: never changes its journal mode or writes
/// anything next to it.
pub fn connect_read_only(db_path: &Path) -> Result<Connection> {
    Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
}

/// Apply [`connect_book_read_only`]'s settings to an already-open read-only
/// connection (e.g. promoting a validation probe into the active connection
/// without reopening the file).
pub(crate) fn configure_read_only_connection(conn: &Connection) -> Result<()> {
    configure_connection(conn, false)
}

/// Open a book as the active one, read-only: [`connect_read_only`] plus the
/// connection settings of [`connect_db`], keeping the file's journal mode.
/// SQLite then refuses every write (`AppError::ReadOnly`).
pub fn connect_book_read_only(db_path: &Path) -> Result<Connection> {
    let conn = connect_read_only(db_path)?;
    configure_read_only_connection(&conn)?;
    Ok(conn)
}

/// Stamp a freshly created or adopted book with our `application_id` magic so
/// `books::validate_spendo_db` recognizes it on later opens. Writes only when
/// the id differs: setting a PRAGMA to its current value still bumps the
/// header's change counter and the file's mtime, so an unconditional stamp
/// would make every open a new version for sync tools to ship. Never fails an
/// open if the PRAGMA itself errors: it only logs it.
pub fn stamp_app_id(conn: &Connection) {
    let current: rusqlite::Result<i32> =
        conn.query_row("PRAGMA application_id", [], |row| row.get(0));
    if matches!(current, Ok(id) if id == SPENDO_APP_ID) {
        return;
    }
    if let Err(e) = conn.pragma_update(None, "application_id", SPENDO_APP_ID) {
        log::warn!("couldn't stamp the book's application id: {e}");
    }
}

/// Best-effort WAL checkpoint before a book switch: books run in rollback-journal
/// mode, so this only matters for one whose conversion was blocked
/// (`use_rollback_journal`), flushing its `-wal` back into the main file. A
/// no-op otherwise; never fails the caller.
pub fn checkpoint(conn: &Connection) {
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").ok();
}

/// Full database reset: drops every table in the book (whatever version
/// created it) and recreates the current `SCHEMA`. Used by Settings → Clear
/// all data and when creating a book over an existing file.
pub fn clear_db(conn: &Connection) -> Result<()> {
    let fk = ForeignKeysGuard::disable(conn)?;
    // Drop the FTS5 virtual table before scanning `sqlite_master`: SQLite drops
    // its shadow tables (`tx_fts_*`) with it, and dropping shadow tables
    // directly raises an error.
    let drops = (|| -> Result<()> {
        conn.execute_batch(
            "DROP TABLE IF EXISTS tx_fts;
             DROP TABLE IF EXISTS tx_fts_ids;",
        )?;
        let tables: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table'
                   AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                   AND name NOT LIKE 'tx\\_fts\\_%' ESCAPE '\\'",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<Result<_>>()?
        };
        tables.iter().try_for_each(|table| {
            conn.execute_batch(&format!(
                "DROP TABLE IF EXISTS \"{}\";",
                table.replace('"', "\"\"")
            ))
        })
    })();
    // Restore foreign keys on every path: a failed drop (or panic) must not
    // leave the live connection with FK enforcement off (orphan handling
    // depends on real FK errors).
    let restore = fk.restore();
    drops?;
    restore?;
    init_db(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_error_serializes_kind_and_message() {
        let cases = [
            (AppError::NotFound("gone".into()), "notFound"),
            (AppError::Validation("bad".into()), "validation"),
            (AppError::Io("disk".into()), "io"),
            (AppError::Internal("bug".into()), "internal"),
            (AppError::from(rusqlite::Error::QueryReturnedNoRows), "db"),
        ];
        for (err, kind) in cases {
            let message = err.to_string();
            assert_eq!(
                serde_json::to_value(&err).unwrap(),
                serde_json::json!({ "kind": kind, "message": message })
            );
        }
    }

    fn tmp_book(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("spendo-db-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.spendo");
        (dir, path)
    }

    fn sidecar(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        PathBuf::from(name)
    }

    fn journal_mode(conn: &Connection) -> String {
        conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn saves_reach_the_main_file_while_the_book_is_open() {
        let (dir, path) = tmp_book("delete-mode");
        let conn = connect_db(&path).unwrap();
        assert_eq!(journal_mode(&conn), "delete");
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES ('k', 'v')",
            [],
        )
        .unwrap();

        // A copy of just the main file (what a sync tool ignoring sidecars
        // sees) already holds the save, with the app's connection still open.
        assert!(!sidecar(&path, "-wal").exists());
        let copy = dir.join("copy.spendo");
        std::fs::copy(&path, &copy).unwrap();
        let other = Connection::open(&copy).unwrap();
        let value: String = other
            .query_row("SELECT value FROM app_settings WHERE key = 'k'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(value, "v");
        drop(conn);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn opening_a_wal_book_converts_it_and_removes_its_sidecars() {
        let (dir, path) = tmp_book("wal-convert");
        let legacy = Connection::open(&path).unwrap();
        // lint-allow(no-wal): builds the old WAL book this test converts back
        legacy.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
        init_db(&legacy).unwrap();
        legacy
            .execute(
                "INSERT INTO app_settings (key, value) VALUES ('k', 'v')",
                [],
            )
            .unwrap();
        // Keep the last commit in the `-wal` file only.
        legacy
            .execute_batch("PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        legacy
            .execute(
                "UPDATE app_settings SET value = 'latest' WHERE key = 'k'",
                [],
            )
            .unwrap();
        // Copy the book with its uncheckpointed `-wal`, as left by a crash.
        let path = {
            let src = path;
            let dst = dir.join("legacy.spendo");
            std::fs::copy(&src, &dst).unwrap();
            std::fs::copy(sidecar(&src, "-wal"), sidecar(&dst, "-wal")).unwrap();
            drop(legacy);
            dst
        };
        assert!(sidecar(&path, "-wal").exists());

        let conn = connect_db(&path).unwrap();
        assert_eq!(journal_mode(&conn), "delete");
        assert!(!sidecar(&path, "-wal").exists());
        assert!(!sidecar(&path, "-shm").exists());
        let value: String = conn
            .query_row("SELECT value FROM app_settings WHERE key = 'k'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(value, "latest");
        drop(conn);

        // The mode is stored in the file: a plain reopen stays in DELETE mode.
        let reopened = Connection::open(&path).unwrap();
        assert_eq!(journal_mode(&reopened), "delete");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    #[test]
    fn unique_error_matches_extended_code() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE u (x TEXT UNIQUE); INSERT INTO u VALUES ('a');")
            .unwrap();
        let err = AppError::from(conn.execute("INSERT INTO u VALUES ('a')", []).unwrap_err());
        assert!(matches!(err, AppError::Db(ref e) if e.is_unique() && !e.is_foreign_key()));
    }

    #[test]
    fn fk_error_matches_extended_code_not_message() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE fk_parent (id INTEGER PRIMARY KEY);
             CREATE TABLE fk_child (id INTEGER REFERENCES fk_parent(id));
             INSERT INTO fk_parent VALUES (1);
             INSERT INTO fk_child VALUES (1);",
        )
        .unwrap();
        // Real foreign-key violation: deleting the referenced parent.
        let fk_err = conn
            .execute("DELETE FROM fk_parent WHERE id = 1", [])
            .unwrap_err();
        // Other constraint failures must NOT classify as FK violations
        // (an old substring match misclassified them as FK errors).
        let unique_err = conn
            .execute("INSERT INTO fk_parent VALUES (1)", [])
            .unwrap_err();

        // AppError preserves the code through conversion for typed matching.
        let app_err = AppError::from(fk_err);
        assert!(matches!(app_err, AppError::Db(ref e) if e.is_foreign_key()));
        let app_unique = AppError::from(unique_err);
        assert!(matches!(app_unique, AppError::Db(ref e) if !e.is_foreign_key()));
        assert_eq!(
            app_unique.to_string(),
            "UNIQUE constraint failed: fk_parent.id"
        );
    }

    #[test]
    fn with_tx_commits_and_rolls_back() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        with_tx_err(&conn, || -> Result<(), AppError> {
            conn.execute(
                "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c1', 'EUR', 'CURRENCY')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM commodities", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);

        let err = with_tx_err(&conn, || -> Result<(), AppError> {
            conn.execute(
                "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c2', 'USD', 'CURRENCY')",
                [],
            )?;
            Err(AppError::Validation("boom".to_string()))
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "boom");
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM commodities WHERE guid = 'c2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn init_creates_current_schema() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        // Second run is idempotent.
        init_db(&conn).unwrap();

        let tables = table_names(&conn);
        for expected in [
            "accounts",
            "allocation_targets",
            "app_settings",
            "attachments",
            "book_meta",
            "budgets",
            "commodities",
            "payees",
            "prices",
            "recurring_schedules",
            "reconcile_batch_splits",
            "reconcile_batches",
            "reconcile_statement_files",
            "refresh_log",
            "splits",
            "symbol_overrides",
            "manual_price_commodities",
            "tags",
            "tax_roles",
            "transaction_tags",
            "transactions",
            "tx_fts",
            "tx_fts_ids",
        ] {
            assert!(tables.contains(&expected.to_string()), "missing {expected}");
        }

        for expected in [
            "idx_prices_day_rank_desc",
            "idx_accounts_commodity_guid",
            "idx_reconcile_batch_splits_split",
            "idx_splits_account_rec_tx",
            "idx_splits_tx_account",
            "idx_transactions_payee_date",
            "idx_transactions_desc_lower_guid",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [expected],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "missing index {expected}");
        }
        for dropped in [
            "idx_transactions_post_date",
            "idx_budgets_account_year",
            "idx_splits_tx_guid",
            "idx_splits_account_guid",
            "idx_transactions_payee",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [dropped],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "redundant index {dropped} should not exist");
        }
    }

    #[test]
    fn configure_connection_applies_tuning_pragmas() {
        let (dir, path) = tmp_book("tuning");
        let conn = connect_db(&path).unwrap();
        init_db(&conn).unwrap();
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        let cache: i64 = conn
            .query_row("PRAGMA cache_size", [], |r| r.get(0))
            .unwrap();
        let temp: i64 = conn
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
        assert_eq!(cache, -32000);
        assert_eq!(temp, 2); // MEMORY
        drop(conn);

        let ro = connect_book_read_only(&path).unwrap();
        let ro_cache: i64 = ro.query_row("PRAGMA cache_size", [], |r| r.get(0)).unwrap();
        let ro_temp: i64 = ro.query_row("PRAGMA temp_store", [], |r| r.get(0)).unwrap();
        assert_eq!(ro_cache, -32000);
        assert_eq!(ro_temp, 2);
        drop(ro);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn foreign_keys_guard_restores_on_restore_drop_and_panic() {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn, false).unwrap();
        init_db(&conn).unwrap();
        let fk_enabled = |c: &Connection| -> bool {
            c.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
                .unwrap()
                == 1
        };
        assert!(fk_enabled(&conn));

        // Explicit restore.
        let guard = ForeignKeysGuard::disable(&conn).unwrap();
        assert!(!fk_enabled(&conn));
        guard.restore().unwrap();
        assert!(fk_enabled(&conn));

        // Implicit drop.
        {
            let _guard = ForeignKeysGuard::disable(&conn).unwrap();
            assert!(!fk_enabled(&conn));
        }
        assert!(fk_enabled(&conn));

        // Panic unwind (including with an active transaction rolled back first).
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = ForeignKeysGuard::disable(&conn).unwrap();
            let _ = with_tx_err(&conn, || -> Result<(), AppError> {
                conn.execute(
                    "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-p', 'EUR', 'CURRENCY')",
                    [],
                )?;
                panic!("unwind inside fk guard");
            });
        }));
        assert!(panicked.is_err());
        assert!(fk_enabled(&conn), "FK must be restored after panic unwind");
        assert!(conn.is_autocommit());
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM commodities", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn clear_resets_data_and_schema() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY')",
            [],
        )
        .unwrap();
        // Attachment bytes must not survive a reset: their parent transaction
        // is gone and the drop list must include the new table.
        conn.execute_batch(
            "INSERT INTO transactions (guid, post_date) VALUES ('t-reset', '2024-01-01');
             INSERT INTO attachments (guid, tx_guid, filename, mime_type, byte_size, data, created_at)
             VALUES ('a-reset', 't-reset', 'receipt.pdf', 'application/pdf', 1, X'00', '2024-01-01T00:00:00Z');",
        )
        .unwrap();
        // Book-scoped config (allocation targets) must not survive a reset
        // either, or a later import could resurrect the old GUID and apply a
        // target the user already cleared.
        conn.execute(
            "INSERT INTO allocation_targets (commodity_guid, target_pct) VALUES ('c-eur', 50)",
            [],
        )
        .unwrap();

        // Tags and tax roles are book config too.
        conn.execute_batch(
            "INSERT INTO tags (guid, name, created_at) VALUES ('g-reset', 'trip', '2024-01-01T00:00:00Z');
             INSERT INTO transaction_tags (tx_guid, tag_guid) VALUES ('t-reset', 'g-reset');
             INSERT INTO payees (guid, name, created_at) VALUES ('p-reset', 'Renfe', '2024-01-01T00:00:00Z');
             UPDATE transactions SET payee_guid = 'p-reset' WHERE guid = 't-reset';",
        )
        .unwrap();

        clear_db(&conn).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM commodities", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
        let tags: i64 = conn
            .query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tags, 0);
        let payees: i64 = conn
            .query_row("SELECT COUNT(*) FROM payees", [], |r| r.get(0))
            .unwrap();
        assert_eq!(payees, 0);
        let attachments: i64 = conn
            .query_row("SELECT COUNT(*) FROM attachments", [], |r| r.get(0))
            .unwrap();
        assert_eq!(attachments, 0);
        let targets: i64 = conn
            .query_row("SELECT COUNT(*) FROM allocation_targets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(targets, 0);
        // Foreign-key enforcement must survive the reset on every path.
        let fk_on: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk_on, 1);
        // Schema is usable again right after the reset.
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-usd', 'USD', 'CURRENCY')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn clear_purges_leftover_tables() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        let fresh = table_names(&conn);
        // Tables older builds created and the current SCHEMA no longer has.
        conn.execute_batch(
            "CREATE TABLE change_log (id INTEGER PRIMARY KEY);
             CREATE TABLE change_snapshots (entry_id INTEGER);
             CREATE TABLE manual_prices (commodity_guid TEXT, date TEXT);",
        )
        .unwrap();

        clear_db(&conn).unwrap();

        assert_eq!(table_names(&conn), fresh);
    }

    #[test]
    fn stamp_sets_application_id() {
        let conn = Connection::open_in_memory().unwrap();
        stamp_app_id(&conn);
        let id: i32 = conn
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .unwrap();
        assert_eq!(id, SPENDO_APP_ID);
    }

    #[test]
    fn placeholder_has_schema_and_no_rows() {
        let conn = open_placeholder().unwrap();
        let tables = table_names(&conn);
        assert!(tables.contains(&"accounts".to_string()));
        assert!(tables.contains(&"transactions".to_string()));
        let accounts: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(accounts, 0);
    }

    #[test]
    fn ensure_same_book_rejects_stale_generation() {
        let generation = AtomicU64::new(7);
        assert!(ensure_same_book(&generation, 7).is_ok());
        generation.fetch_add(1, Ordering::SeqCst);
        assert!(ensure_same_book(&generation, 7).is_err());
    }

    fn shared_db() -> Arc<Database> {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (x INTEGER)").unwrap();
        Arc::new(Database::unobserved(conn))
    }

    fn count_rows(db: &Arc<Database>) -> Result<i64, AppError> {
        tauri::async_runtime::block_on(run_blocking(db.clone(), |conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))?)
        }))
    }

    #[test]
    fn panic_in_run_blocking_leaves_later_commands_working() {
        let db = shared_db();
        let err = tauri::async_runtime::block_on(run_blocking(db.clone(), |conn| {
            with_tx_err(conn, || -> Result<(), AppError> {
                conn.execute("INSERT INTO t VALUES (1)", [])?;
                panic!("boom");
            })
        }))
        .unwrap_err();
        assert_eq!(err.kind(), "internal");
        let message = err.to_string();
        assert!(message.contains("boom"), "{message}");
        assert!(
            message.contains("db::tests::panic_in_run_blocking_leaves_later_commands_working"),
            "{message}"
        );
        assert!(!read_lock(&db.rw).writer.is_poisoned());
        // The panicked insert rolled back and the connection still serves.
        assert_eq!(count_rows(&db).unwrap(), 0);
    }

    #[test]
    fn panic_with_open_transaction_rolls_it_back() {
        let db = shared_db();
        let err = tauri::async_runtime::block_on(run_swap_blocking(
            db.clone(),
            |conn| -> Result<(), AppError> {
                conn.execute_batch("BEGIN; INSERT INTO t VALUES (1);")?;
                panic!("mid-transaction");
            },
        ))
        .unwrap_err();
        assert_eq!(err.kind(), "internal");
        assert!(lock(&read_lock(&db.rw).writer).is_autocommit());
        assert_eq!(count_rows(&db).unwrap(), 0);
    }

    #[test]
    fn poisoned_lock_is_recovered() {
        let db = shared_db();
        let poisoner = db.clone();
        std::thread::spawn(move || {
            let conns = read_lock(&poisoner.rw);
            let _guard = lock(&conns.writer);
            panic!("poison");
        })
        .join()
        .unwrap_err();
        assert!(read_lock(&db.rw).writer.is_poisoned());
        assert_eq!(count_rows(&db).unwrap(), 0);
    }

    /// A database recording the generation and domains of every reported write.
    #[expect(clippy::type_complexity, reason = "compact test fixture tuple")]
    fn observed_db() -> (
        Arc<Database>,
        Arc<AtomicU64>,
        Arc<Mutex<Vec<(u64, Vec<String>)>>>,
    ) {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn, false).unwrap();
        init_db(&conn).unwrap();
        let generation = Arc::new(AtomicU64::new(3));
        let writes: Arc<Mutex<Vec<(u64, Vec<String>)>>> = Arc::default();
        let sink = writes.clone();
        let db = Database::new(conn, generation.clone(), move |g, d| {
            lock(&sink).push((g, d))
        });
        (Arc::new(db), generation, writes)
    }

    fn insert_tag(conn: &Connection, name: &str) -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO tags (guid, name, created_at) VALUES (?1, ?1, '2026-01-01')",
            [name],
        )?;
        Ok(())
    }

    #[test]
    fn a_write_is_reported_once_with_its_generation_and_a_read_never() {
        let (db, generation, writes) = observed_db();
        with_conn(&db, "tags::rename_tag", |conn| {
            insert_tag(conn, "a")?;
            insert_tag(conn, "b")
        })
        .unwrap();
        assert_eq!(
            *lock(&writes),
            vec![(3, vec!["tags".to_string(), "transactions".to_string()])],
            "one report per command"
        );

        generation.fetch_add(1, Ordering::SeqCst);
        tauri::async_runtime::block_on(run_blocking(db.clone(), |conn| insert_tag(conn, "c")))
            .unwrap();
        assert_eq!(
            lock(&writes).iter().map(|(g, _)| *g).collect::<Vec<_>>(),
            [3, 4]
        );

        with_conn(&db, "test::read", |conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM tags", [], |r| r.get::<_, i64>(0))?)
        })
        .unwrap();
        with_read_conn(&db, "test::pooled_read", |conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM tags", [], |r| r.get::<_, i64>(0))?)
        })
        .unwrap();
        // A statement that matched no row changed nothing either.
        with_conn(&db, "test::noop", |conn| {
            Ok(conn.execute("DELETE FROM tags WHERE guid = 'none'", [])?)
        })
        .unwrap();
        with_conn(&db, "test::refused", |_| -> Result<(), AppError> {
            Err(AppError::Validation("no".to_string()))
        })
        .unwrap_err();
        assert_eq!(lock(&writes).len(), 2);
    }

    #[test]
    fn the_report_runs_after_the_lock_is_released() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        let slot: Arc<std::sync::OnceLock<Arc<Database>>> = Arc::default();
        let free = Arc::new(Mutex::new(false));
        let (db_slot, seen) = (slot.clone(), free.clone());
        let db = Arc::new(Database::new(conn, Arc::default(), move |_, _| {
            *lock(&seen) = db_slot.get().unwrap().rw.try_write().is_ok();
        }));
        slot.set(db.clone()).ok().unwrap();
        with_conn(&db, "test::write", |conn| insert_tag(conn, "a")).unwrap();
        assert!(*lock(&free));
    }

    /// `total_changes()` counts rolled back rows, so a failed write reports
    /// too. That over-report is wanted: the counter can't tell it from a
    /// command that committed some of its work before failing.
    #[test]
    fn a_failed_command_that_touched_rows_is_reported() {
        let (db, _, writes) = observed_db();
        with_conn(&db, "test::partial", |conn| -> Result<(), AppError> {
            with_tx_err(conn, || insert_tag(conn, "kept"))?;
            Err(AppError::Internal("later step failed".to_string()))
        })
        .unwrap_err();
        assert_eq!(
            lock(&writes).iter().map(|(g, _)| *g).collect::<Vec<_>>(),
            [3],
            "committed work is shown"
        );

        with_conn(&db, "test::rolled_back", |conn| {
            with_tx_err(conn, || -> Result<(), AppError> {
                insert_tag(conn, "gone")?;
                Err(AppError::Validation("no".to_string()))
            })
        })
        .unwrap_err();
        assert_eq!(
            lock(&writes).iter().map(|(g, _)| *g).collect::<Vec<_>>(),
            [3, 3]
        );
        let tags: i64 = lock(&read_lock(&db.rw).writer)
            .query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tags, 1);
    }

    /// The frontend reloads the book for `bookChanged`; refetching through
    /// the orphaned connection as well would only fail again.
    #[test]
    fn a_write_to_a_replaced_book_is_not_reported() {
        let (dir, path) = tmp_book("mutated-replaced");
        let conn = connect_db(&path).unwrap();
        init_db(&conn).unwrap();
        crate::book_file::watch(&conn);
        let writes: Arc<Mutex<Vec<u64>>> = Arc::default();
        let sink = writes.clone();
        let db = Database::new(conn, Arc::default(), move |g, _| lock(&sink).push(g));
        let incoming = dir.join("incoming.spendo");
        drop(connect_db(&incoming).unwrap());
        let err = with_conn(&db, "test::write", |conn| {
            with_tx_err(conn, || {
                insert_tag(conn, "a")?;
                std::fs::rename(&incoming, &path).unwrap();
                Ok::<_, AppError>(())
            })
        })
        .unwrap_err();
        assert_eq!(err.kind(), "bookChanged");
        assert!(lock(&writes).is_empty());
        drop(db);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The listener is hand-written, so nothing else ties the two ends.
    #[test]
    fn the_frontend_listens_for_the_emitted_event() {
        let listener = include_str!("../../src/lib/features/book/book-mutations.ts");
        assert!(listener.contains(&format!("const BOOK_MUTATED = '{BOOK_MUTATED}';")));
        assert!(listener.contains("event.payload.bookGeneration"));
        let payload = serde_json::to_value(BookMutated {
            book_generation: 3,
            domains: vec!["transactions".to_string()],
        })
        .unwrap();
        assert_eq!(
            payload,
            serde_json::json!({ "bookGeneration": 3, "domains": ["transactions"] })
        );
    }

    /// A swap's result already carries the new book to the frontend.
    #[test]
    fn swaps_are_not_reported() {
        let (db, _, writes) = observed_db();
        tauri::async_runtime::block_on(run_swap_blocking(db, |conn| insert_tag(conn, "a")))
            .unwrap();
        assert!(lock(&writes).is_empty());
    }

    /// Clear all data goes through `run_blocking`, not a swap: it reports the
    /// generation it bumped to, so the frontend doesn't drop it as stale.
    #[test]
    fn clearing_a_book_is_reported_with_the_new_generation() {
        let (db, generation, writes) = observed_db();
        with_conn(&db, "settings::clear_app_db", |conn| {
            clear_db(conn)?;
            generation.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
        assert_eq!(*lock(&writes), vec![(4, vec!["all".to_string()])]);
    }

    #[test]
    fn mutation_domains_cover_every_write_family() {
        assert_eq!(
            mutation_domains("transactions::create_transaction"),
            vec!["transactions", "tags", "payees"]
        );
        assert_eq!(
            mutation_domains("transactions::update_transaction"),
            vec!["transactions", "tags", "payees"]
        );
        assert_eq!(
            mutation_domains("transactions::delete_transaction"),
            vec!["transactions", "tags", "payees"]
        );
        assert_eq!(
            mutation_domains("attachments::add_attachments"),
            vec!["transactions"]
        );
        assert_eq!(
            mutation_domains("csv_import::statement::parse_statement_csv"),
            vec!["settings"]
        );
        assert_eq!(
            mutation_domains("settings::set_book_setting"),
            vec!["settings"]
        );
        assert_eq!(
            mutation_domains("reconcile::mark_reconcile_splits"),
            vec!["reconcile"]
        );
        assert_eq!(
            mutation_domains("reconcile::finish_reconciliation"),
            vec!["reconcile", "transactions"]
        );
        assert_eq!(mutation_domains("settings::clear_app_db"), vec!["all"]);
        assert_eq!(mutation_domains("undo::undo_change"), vec!["all"]);
        assert_eq!(mutation_domains("csv_import::csv_commit"), vec!["all"]);
        assert_eq!(
            mutation_domains("schedules::post_due_schedules"),
            vec!["all"]
        );
        assert_eq!(mutation_domains("unknown::command"), vec!["all"]);
    }

    #[test]
    fn reader_pool_runs_concurrent_reads_and_rebuilds_on_swap() {
        let (dir, path) = tmp_book("reader-pool");
        let conn = connect_db(&path).unwrap();
        init_db(&conn).unwrap();
        insert_tag(&conn, "seed").unwrap();
        crate::book_file::watch(&conn);

        let db = Arc::new(Database::unobserved(conn));
        assert_eq!(read_lock(&db.rw).readers.len(), READER_POOL_SIZE);

        // Two reads enter `with_read_conn` simultaneously and meet at a barrier,
        // proving they hold distinct pooled connections concurrently under `rw.read()`.
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let db = db.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                with_read_conn_ro(&db, "test::parallel_read", |conn, read_only| {
                    assert!(!read_only, "writer is writable even though reader is RO");
                    assert!(conn.is_readonly(rusqlite::MAIN_DB)?);
                    barrier.wait();
                    let cnt: i64 = conn.query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0))?;
                    Ok(cnt)
                })
                .unwrap()
            }));
        }
        for h in handles {
            assert_eq!(h.join().unwrap(), 1);
        }

        // Swapping to a read-only file connection updates `writer_read_only`
        // and rebuilds the reader pool; swapping to an in-memory placeholder
        // clears the reader pool cleanly.
        let ro_conn = connect_book_read_only(&path).unwrap();
        with_swap_conn(&db, "test::swap_ro", |live| {
            *live = ro_conn;
            Ok(())
        })
        .unwrap();
        assert_eq!(read_lock(&db.rw).readers.len(), READER_POOL_SIZE);
        with_read_conn_ro(&db, "test::check_ro", |_, read_only| {
            assert!(read_only);
            Ok(())
        })
        .unwrap();

        let placeholder = open_placeholder().unwrap();
        with_swap_conn(&db, "test::swap_mem", |live| {
            *live = placeholder;
            Ok(())
        })
        .unwrap();
        assert!(read_lock(&db.rw).readers.is_empty());

        drop(db);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reads_throttle_stat_while_writes_detect_replacement_immediately() {
        let (dir, path) = tmp_book("stat-throttle");
        let conn = connect_db(&path).unwrap();
        init_db(&conn).unwrap();
        crate::book_file::watch(&conn);
        let db = Database::unobserved(conn);

        // Replace the file immediately after opening (within READ_STAT_TTL).
        let incoming = dir.join("incoming.spendo");
        let other = connect_db(&incoming).unwrap();
        init_db(&other).unwrap();
        drop(other);
        std::fs::rename(&incoming, &path).unwrap();

        // Within the 500 ms TTL, pooled reads skip `stat()`.
        assert!(with_read_conn(&db, "test::read_cached", |_| Ok(())).is_ok());

        // Expire the cached timestamp: the next read calls `stat()` and catches it.
        {
            let conns = read_lock(&db.rw);
            let mut watched = lock(&conns.watched_identity);
            if let Some((_, _, ref mut ts)) = *watched {
                *ts = Instant::now() - READ_STAT_TTL - Duration::from_millis(50);
            }
        }
        let err = with_read_conn(&db, "test::read_expired", |_| Ok(())).unwrap_err();
        assert_eq!(err.kind(), "bookChanged");

        // Writes ALWAYS `stat()` immediately, even when cache was just refreshed.
        let conn2 = connect_db(&path).unwrap();
        crate::book_file::watch(&conn2);
        let db2 = Database::unobserved(conn2);
        let incoming2 = dir.join("incoming2.spendo");
        let other2 = connect_db(&incoming2).unwrap();
        init_db(&other2).unwrap();
        drop(other2);
        std::fs::rename(&incoming2, &path).unwrap();
        let err = with_conn(&db2, "test::write_immediate", |_| Ok(())).unwrap_err();
        assert_eq!(err.kind(), "bookChanged");

        drop((db, db2));
        std::fs::remove_dir_all(&dir).ok();
    }
}
