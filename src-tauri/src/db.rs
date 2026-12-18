use rusqlite::{Connection, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tauri::{AppHandle, Emitter, Runtime};

/// The active book's connection, shared by every command. [`with_conn`]
/// calls `on_write` after a command that wrote, so mounted pages refetch
/// without each command (or page) having to ask for it.
pub struct Database {
    pub(crate) conn: Mutex<Connection>,
    /// The same counter as `AppState::book_generation`.
    generation: Arc<AtomicU64>,
    on_write: Box<dyn Fn(u64) + Send + Sync>,
}

impl Database {
    /// `on_write` gets the `book_generation` the write landed in. It runs
    /// after the DB lock is released, on the command's blocking thread.
    pub fn new(
        conn: Connection,
        generation: Arc<AtomicU64>,
        on_write: impl Fn(u64) + Send + Sync + 'static,
    ) -> Self {
        Database {
            conn: Mutex::new(conn),
            generation,
            on_write: Box::new(on_write),
        }
    }

    /// A database nobody listens to.
    #[cfg(test)]
    pub(crate) fn unobserved(conn: Connection) -> Self {
        Database::new(conn, Arc::default(), |_| {})
    }
}

/// Frontend event: a command wrote to the open book (`book-mutations.ts`).
const BOOK_MUTATED: &str = "book-mutated";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BookMutated {
    book_generation: u64,
}

/// The app's [`Database`] `on_write`: tell the frontend.
pub fn emit_book_mutated<R: Runtime>(app: AppHandle<R>) -> impl Fn(u64) + Send + Sync {
    move |book_generation| {
        if let Err(e) = app.emit(BOOK_MUTATED, BookMutated { book_generation }) {
            log::warn!("couldn't notify the window of a write: {e}");
        }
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
    pub db_path: Mutex<Option<PathBuf>>,
    /// Tauri app-data dir: home of the `last_book.json` sidecar.
    pub app_data_dir: PathBuf,
    /// Which device holds the active book (`presence`).
    pub presence: Arc<crate::presence::Presence>,
    /// `<app cache>/attachment-previews`: the copies `open_attachment` hands
    /// to the system viewer, cleared by `attachments::clear_preview_dir`.
    pub preview_dir: PathBuf,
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

/// Run a closure with the DB connection on a blocking thread. Every DB-touching
/// command must go through here so the tokio runtime threads are never blocked
/// while the global mutex is held.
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
pub(crate) fn with_conn<T>(
    db: &Database,
    command: &str,
    f: impl FnOnce(&mut Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut conn = lock(&db.conn);
    crate::book_file::ensure_unchanged(&conn)?;
    let changes_before = conn.total_changes();
    let result = guarded(&mut conn, command, f);
    let wrote = conn.total_changes() != changes_before;
    if wrote && result.is_ok() {
        crate::book_file::keep_write_if_replaced(&conn)?;
    }
    if wrote {
        crate::book_file::refresh(&conn);
    }
    // Swaps bump it under the same lock, so this is the book written to.
    let generation = db.generation.load(Ordering::SeqCst);
    drop(conn);
    if wrote && !matches!(result, Err(AppError::BookChanged(_))) {
        (db.on_write)(generation);
    }
    result
}

/// [`with_conn`] for book swaps: no file check up front (switching away from,
/// or reloading, a replaced book must work), and a successful closure starts
/// watching whatever file the connection now has open. Never reports a write:
/// the frontend adopts the new book, and refetches, from the swap's result.
fn with_swap_conn<T>(
    db: &Database,
    command: &str,
    f: impl FnOnce(&mut Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut conn = lock(&db.conn);
    let result = guarded(&mut conn, command, f);
    if result.is_ok() {
        crate::book_file::watch(&conn);
    }
    result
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
#[allow(dead_code)] // only describes the type for the bindings
struct BackendError {
    kind: BackendErrorKind,
    message: String,
}

/// [`AppError::kind`] values.
#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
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
    #[cfg_attr(not(test), allow(dead_code))]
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

const SCHEMA: &str = "
-- Core tables are STRICT with foreign keys between them (schema version 3);
-- split amounts are integer units (version 4); `book_meta` holds the
-- compatibility minimums (version 5); prices record their source (version 6),
-- hand-entered ones too (`manual`, version 7); finished reconciliations keep
-- their statement files (version 8); query performance indexes (version 9).
-- Account deletion stays guarded in `accounts_mut.rs`; the FKs back it up.
CREATE TABLE IF NOT EXISTS commodities (
	guid TEXT PRIMARY KEY,
	mnemonic TEXT NOT NULL,
	namespace TEXT NOT NULL,
	fullname TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS accounts (
	guid TEXT PRIMARY KEY,
	name TEXT NOT NULL,
	account_type TEXT NOT NULL CHECK (account_type IN ('ROOT', 'ASSET', 'BANK', 'CASH', 'STOCK',
		'MUTUAL', 'FUND', 'CURRENCY', 'RECEIVABLE', 'LIABILITY', 'CREDIT', 'PAYABLE', 'INCOME',
		'EXPENSE', 'EQUITY', 'TRADING')),
	parent_guid TEXT REFERENCES accounts(guid),
	code TEXT,
	description TEXT,
	placeholder INTEGER DEFAULT 0,
	commodity_guid TEXT REFERENCES commodities(guid)
) STRICT;

-- `post_date` starts with a valid `YYYY-MM-DD` (older imports may carry a time
-- after it). At most one payee per transaction; deleting the payee clears it.
CREATE TABLE IF NOT EXISTS transactions (
	guid TEXT PRIMARY KEY,
	post_date TEXT NOT NULL CHECK (date(substr(post_date, 1, 10)) IS substr(post_date, 1, 10)),
	description TEXT,
	num TEXT,
	notes TEXT,
	payee_guid TEXT REFERENCES payees(guid) ON DELETE SET NULL
) STRICT;

CREATE TABLE IF NOT EXISTS splits (
	guid TEXT PRIMARY KEY,
	tx_guid TEXT NOT NULL REFERENCES transactions(guid) ON DELETE CASCADE,
	account_guid TEXT NOT NULL REFERENCES accounts(guid),
	value_units INTEGER NOT NULL,
	quantity_units INTEGER NOT NULL,
	reconcile_state TEXT,
	memo TEXT
) STRICT;

-- `source` names where a price came from (`prices::PriceOrigin`: `yahoo`,
-- `ecb`); NULL for prices stored before version 6 or by an older Spendo.
-- No CHECK, so newer versions can add sources older writers keep.
CREATE TABLE IF NOT EXISTS prices (
	guid TEXT PRIMARY KEY,
	commodity_guid TEXT NOT NULL REFERENCES commodities(guid) ON DELETE CASCADE,
	currency_guid TEXT NOT NULL REFERENCES commodities(guid) ON DELETE CASCADE,
	value_num INTEGER NOT NULL,
	value_denom INTEGER NOT NULL CHECK (value_denom > 0),
	date TEXT NOT NULL,
	source TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS idx_transactions_post_date_guid ON transactions(post_date, guid);
CREATE INDEX IF NOT EXISTS idx_splits_tx_account ON splits(tx_guid, account_guid);
CREATE INDEX IF NOT EXISTS idx_splits_account_rec_tx ON splits(account_guid, COALESCE(reconcile_state, 'n'), tx_guid);
CREATE INDEX IF NOT EXISTS idx_accounts_account_type ON accounts(account_type);
CREATE INDEX IF NOT EXISTS idx_accounts_parent_guid ON accounts(parent_guid);
CREATE INDEX IF NOT EXISTS idx_accounts_commodity_guid ON accounts(commodity_guid);
CREATE INDEX IF NOT EXISTS idx_prices_commodity_guid_date ON prices(commodity_guid, date);
CREATE INDEX IF NOT EXISTS idx_prices_currency_guid_date ON prices(currency_guid, date);
CREATE INDEX IF NOT EXISTS idx_prices_day_rank_desc ON prices(commodity_guid, substr(date, 1, 10) DESC, (source IS 'manual') DESC, date DESC, guid DESC);
CREATE INDEX IF NOT EXISTS idx_commodities_mnemonic ON commodities(mnemonic);
CREATE INDEX IF NOT EXISTS idx_transactions_payee_date ON transactions(payee_guid, post_date DESC) WHERE payee_guid IS NOT NULL;

-- Yearly budget per expense account, in hundredths of the report currency.
CREATE TABLE IF NOT EXISTS budgets (
	guid TEXT PRIMARY KEY,
	account_guid TEXT NOT NULL REFERENCES accounts(guid) ON DELETE CASCADE,
	year INTEGER NOT NULL,
	amount_cents INTEGER NOT NULL CHECK (amount_cents > 0),
	created_at TEXT NOT NULL,
	UNIQUE (account_guid, year)
) STRICT;

CREATE TABLE IF NOT EXISTS refresh_log (
	id INTEGER PRIMARY KEY AUTOINCREMENT,
	refreshed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS symbol_overrides (
	commodity_guid TEXT PRIMARY KEY,
	symbol TEXT NOT NULL
);

-- Securities priced by hand only (version 7): a price refresh skips them
-- instead of reporting a failed lookup. The prices themselves are `prices`
-- rows with source `manual`. The flag goes with its commodity.
CREATE TABLE IF NOT EXISTS manual_price_commodities (
	commodity_guid TEXT PRIMARY KEY REFERENCES commodities(guid) ON DELETE CASCADE
) STRICT;

-- Files attached to a transaction. Bytes live in the book itself
-- so the `.spendo` file stays portable (Save As copies them via VACUUM INTO).
-- Up to one `MAX_ATTACHMENTS_PER_TX` rows per transaction (enforced in
-- `attachments.rs`, not by schema); adding files accumulates. Deleting a
-- transaction removes its attachments through the FK cascade.
CREATE TABLE IF NOT EXISTS attachments (
	guid TEXT PRIMARY KEY,
	tx_guid TEXT NOT NULL REFERENCES transactions(guid) ON DELETE CASCADE,
	filename TEXT NOT NULL,
	mime_type TEXT NOT NULL,
	byte_size INTEGER NOT NULL,
	data BLOB NOT NULL,
	created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_attachments_tx_guid ON attachments(tx_guid);

-- Recurring transaction schedules (Scheduled feature). Future intent lives
-- here, never in `transactions`: rows there must stay within the visibility
-- window (`VISIBLE_TX_FILTER`) and the manual future-date block. A schedule
-- holds a serialized `TxInput`-shaped template; posting materializes one real
-- transaction per due occurrence and advances `next_due_date`. `NULL`
-- `next_due_date` means completed (end date / occurrence cap reached).
-- Skipped occurrences count toward `max_occurrences` like posted ones.
-- `auto_post` posts due occurrences when the book opens; `spread_total` treats
-- the template amounts as a total divided across `max_occurrences` (e.g.
-- depreciating a device).
CREATE TABLE IF NOT EXISTS recurring_schedules (
	guid TEXT PRIMARY KEY,
	name TEXT NOT NULL,
	frequency TEXT NOT NULL,
	interval_mult INTEGER NOT NULL DEFAULT 1,
	start_date TEXT NOT NULL,
	end_date TEXT,
	max_occurrences INTEGER,
	occurrences_posted INTEGER NOT NULL DEFAULT 0,
	skipped_count INTEGER NOT NULL DEFAULT 0,
	next_due_date TEXT,
	active INTEGER NOT NULL DEFAULT 1,
	auto_post INTEGER NOT NULL DEFAULT 0,
	spread_total INTEGER NOT NULL DEFAULT 0,
	template_json TEXT NOT NULL,
	created_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_schedules_active_due ON recurring_schedules(active, next_due_date);

-- Finished reconciliation batches. Persisting the membership (not inferring it
-- from transaction dates) is what lets Undo last statement reopen exactly the
-- splits a Finish promoted, even when one was dated before the previous
-- batch's last transaction. Splits reconciled outside Spendo (imported books)
-- have no batch and can't be reopened. Rows are deleted by reopen; ON DELETE
-- CASCADE clears mappings.
CREATE TABLE IF NOT EXISTS reconcile_batches (
	guid TEXT PRIMARY KEY,
	account_guid TEXT NOT NULL REFERENCES accounts(guid) ON DELETE CASCADE,
	finished_at TEXT NOT NULL,
	through_date TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_reconcile_batches_account ON reconcile_batches(account_guid, finished_at);

CREATE TABLE IF NOT EXISTS reconcile_batch_splits (
	batch_guid TEXT NOT NULL REFERENCES reconcile_batches(guid) ON DELETE CASCADE,
	split_guid TEXT NOT NULL REFERENCES splits(guid) ON DELETE CASCADE,
	PRIMARY KEY (batch_guid, split_guid)
);

CREATE INDEX IF NOT EXISTS idx_reconcile_batch_splits_split ON reconcile_batch_splits(split_guid);

-- Statement files kept with a finished reconciliation (version 8): a PDF,
-- the statement CSV or a picture, at most `MAX_STATEMENT_FILES` per batch
-- (enforced in `statement_files.rs`). Bytes live in the book like
-- `attachments`. A file whose batch is deleted (Undo last statement, here or
-- in an older Spendo) keeps its account and waits, `batch_guid` NULL, for
-- that account's next Finish; deleting the account removes it.
CREATE TABLE IF NOT EXISTS reconcile_statement_files (
	guid TEXT PRIMARY KEY,
	account_guid TEXT NOT NULL REFERENCES accounts(guid) ON DELETE CASCADE,
	batch_guid TEXT REFERENCES reconcile_batches(guid) ON DELETE SET NULL,
	filename TEXT NOT NULL,
	mime_type TEXT NOT NULL,
	byte_size INTEGER NOT NULL,
	data BLOB NOT NULL,
	created_at TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_reconcile_statement_files_account ON reconcile_statement_files(account_guid, batch_guid);
CREATE INDEX IF NOT EXISTS idx_reconcile_statement_files_batch ON reconcile_statement_files(batch_guid);

-- Saved CSV import mapping presets, keyed by a hash of the normalized header
-- row. Book-scoped convenience config, dropped by `clear_db` like any other
-- table.
CREATE TABLE IF NOT EXISTS csv_import_presets (
	signature TEXT PRIMARY KEY,
	name TEXT NOT NULL,
	mapping_json TEXT NOT NULL,
	updated_at TEXT NOT NULL
);

-- Description-match rules that pick the category (offset account) for a CSV
-- import row. User config, so account deletion is guarded instead of
-- cascading silently.
CREATE TABLE IF NOT EXISTS import_rules (
	id INTEGER PRIMARY KEY AUTOINCREMENT,
	priority INTEGER NOT NULL,
	match_type TEXT NOT NULL,
	pattern TEXT NOT NULL,
	account_guid TEXT NOT NULL REFERENCES accounts(guid) ON DELETE CASCADE,
	created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_import_rules_priority ON import_rules(priority, id);

-- Target allocation per commodity for the portfolio rebalance calculator.
-- Book-scoped user config like `import_rules`. A target dies with its
-- commodity through the FK cascade.
CREATE TABLE IF NOT EXISTS allocation_targets (
	commodity_guid TEXT PRIMARY KEY REFERENCES commodities(guid) ON DELETE CASCADE,
	target_pct REAL NOT NULL
);

-- Income accounts whose postings are dividends of one holding, for books
-- that don't record a zero-amount split on the stock account.
-- User config like `import_rules`: account deletion is guarded instead of
-- cascading silently.
CREATE TABLE IF NOT EXISTS dividend_links (
	account_guid TEXT PRIMARY KEY REFERENCES accounts(guid) ON DELETE CASCADE,
	commodity_guid TEXT NOT NULL REFERENCES commodities(guid) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_dividend_links_commodity ON dividend_links(commodity_guid);

-- Free-form labels on whole transactions (a trip, a project, deductible).
-- Names are unique ignoring case. A tag outlives its last transaction until
-- it is deleted from Settings; links die with either side (FK cascade, so
-- transaction deletes clean them up).
CREATE TABLE IF NOT EXISTS tags (
	guid TEXT PRIMARY KEY,
	name TEXT NOT NULL UNIQUE COLLATE NOCASE,
	created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS transaction_tags (
	tx_guid TEXT NOT NULL REFERENCES transactions(guid) ON DELETE CASCADE,
	tag_guid TEXT NOT NULL REFERENCES tags(guid) ON DELETE CASCADE,
	PRIMARY KEY (tx_guid, tag_guid)
);

CREATE INDEX IF NOT EXISTS idx_transaction_tags_tag ON transaction_tags(tag_guid);

-- Who a transaction was with (a shop, a person, an employer), linked from
-- `transactions.payee_guid`. Names are unique ignoring case.
CREATE TABLE IF NOT EXISTS payees (
	guid TEXT PRIMARY KEY,
	name TEXT NOT NULL UNIQUE COLLATE NOCASE,
	created_at TEXT NOT NULL
);

-- Tax role per account for the tax summary; descendants inherit the nearest
-- ancestor's role. User config like `import_rules`: account deletion is
-- guarded instead of cascading silently.
CREATE TABLE IF NOT EXISTS tax_roles (
	account_guid TEXT PRIMARY KEY REFERENCES accounts(guid) ON DELETE CASCADE,
	role TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
	key TEXT PRIMARY KEY,
	value TEXT NOT NULL
);

-- The oldest schema versions that can still read and write this book
-- (`min_reader_version`, `min_writer_version`; version 5), from what each
-- migration declares it breaks (`migrations::Breaks`).
CREATE TABLE IF NOT EXISTS book_meta (
	key TEXT PRIMARY KEY,
	value INTEGER NOT NULL
) STRICT;
";

/// Refusal for any write on a read-only book.
const READ_ONLY_MESSAGE: &str = "This book is read-only, so nothing was changed";

/// Create the current schema in a new (empty or just cleared) book and record
/// its version. `SCHEMA` is always the latest version; existing books reach it
/// through `migrations::migrate` instead, so a schema change also needs a
/// migration (see `migrations`).
pub fn init_db(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA)?;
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
    conn.set_prepared_statement_cache_capacity(64);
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

/// Open a book as the active one, read-only: [`connect_read_only`] plus the
/// connection settings of [`connect_db`], keeping the file's journal mode.
/// SQLite then refuses every write (`AppError::ReadOnly`).
pub fn connect_book_read_only(db_path: &Path) -> Result<Connection> {
    let conn = connect_read_only(db_path)?;
    configure_connection(&conn, false)?;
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

/// Full database reset: drops every table in the book (whatever version
/// created it) and recreates the current `SCHEMA`. Used by Settings → Clear
/// all data and when creating a book over an existing file.
pub fn clear_db(conn: &Connection) -> Result<()> {
    let tables: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_>>()?
    };
    let fk = ForeignKeysGuard::disable(conn)?;
    let drops = tables.iter().try_for_each(|table| {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS \"{}\";",
            table.replace('"', "\"\"")
        ))
    });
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
    fn last_book_sidecar_round_trips() {
        let dir = std::env::temp_dir().join(format!("spendo-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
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
        assert!(!db.conn.is_poisoned());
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
        assert!(lock(&db.conn).is_autocommit());
        assert_eq!(count_rows(&db).unwrap(), 0);
    }

    #[test]
    fn poisoned_lock_is_recovered() {
        let db = shared_db();
        let poisoner = db.clone();
        std::thread::spawn(move || {
            let _guard = lock(&poisoner.conn);
            panic!("poison");
        })
        .join()
        .unwrap_err();
        assert!(db.conn.is_poisoned());
        assert_eq!(count_rows(&db).unwrap(), 0);
    }

    /// A database recording the generation of every reported write.
    fn observed_db() -> (Arc<Database>, Arc<AtomicU64>, Arc<Mutex<Vec<u64>>>) {
        let conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn, false).unwrap();
        init_db(&conn).unwrap();
        let generation = Arc::new(AtomicU64::new(3));
        let writes: Arc<Mutex<Vec<u64>>> = Arc::default();
        let sink = writes.clone();
        let db = Database::new(conn, generation.clone(), move |g| lock(&sink).push(g));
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
        with_conn(&db, "test::write", |conn| {
            insert_tag(conn, "a")?;
            insert_tag(conn, "b")
        })
        .unwrap();
        assert_eq!(*lock(&writes), [3], "one report per command");

        generation.fetch_add(1, Ordering::SeqCst);
        tauri::async_runtime::block_on(run_blocking(db.clone(), |conn| insert_tag(conn, "c")))
            .unwrap();
        assert_eq!(*lock(&writes), [3, 4]);

        with_conn(&db, "test::read", |conn| {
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
        assert_eq!(*lock(&writes), [3, 4]);
    }

    #[test]
    fn the_report_runs_after_the_lock_is_released() {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        let slot: Arc<std::sync::OnceLock<Arc<Database>>> = Arc::default();
        let free = Arc::new(Mutex::new(false));
        let (db_slot, seen) = (slot.clone(), free.clone());
        let db = Arc::new(Database::new(conn, Arc::default(), move |_| {
            *lock(&seen) = db_slot.get().unwrap().conn.try_lock().is_ok();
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
        assert_eq!(*lock(&writes), [3], "committed work is shown");

        with_conn(&db, "test::rolled_back", |conn| {
            with_tx_err(conn, || -> Result<(), AppError> {
                insert_tag(conn, "gone")?;
                Err(AppError::Validation("no".to_string()))
            })
        })
        .unwrap_err();
        assert_eq!(*lock(&writes), [3, 3]);
        let tags: i64 = lock(&db.conn)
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
        let db = Database::new(conn, Arc::default(), move |g| lock(&sink).push(g));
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
        let payload = serde_json::to_value(BookMutated { book_generation: 3 }).unwrap();
        assert_eq!(payload, serde_json::json!({ "bookGeneration": 3 }));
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
        with_conn(&db, "test::clear", |conn| {
            clear_db(conn)?;
            generation.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
        assert_eq!(*lock(&writes), [4]);
    }
}
