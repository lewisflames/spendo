//! Schema versions and the migrations between them.
//!
//! A book records its schema version in `PRAGMA user_version`. `db::SCHEMA`
//! always creates the current version (`CURRENT_VERSION`) for new books;
//! existing books are brought up to it on open by [`migrate`], one ordered
//! step per version. Rules:
//!
//! - Never edit a released migration: add a new one and bump `CURRENT_VERSION`.
//! - Change `db::SCHEMA` in the same commit so a fresh book matches a migrated
//!   one (`migrated_books_match_a_fresh_one` checks it), and freeze a fixture of
//!   the old version in `migrations/fixtures/` for the tests.
//! - Every migration declares what it [`Breaks`] for older Spendo versions.
//!   An additive one (a new table, or a column that is nullable or has a
//!   default) breaks nothing: rows older code inserts must stay valid, so it
//!   never adds a `NOT NULL` column without a default or a constraint older
//!   writers don't know to keep. The declarations give the book's
//!   `book_meta` minimums ([`MIN_READER_VERSION`], [`MIN_WRITER_VERSION`]),
//!   stamped on every new and migrated book.
//! - Migrations run in one transaction with foreign keys off (so a table can be
//!   rebuilt without cascading), after a `beforeMigrate` safety snapshot. Any
//!   failure, including a new foreign-key violation, rolls the whole upgrade
//!   back and leaves the file as it was.
//! - A book from a newer Spendo (`user_version > CURRENT_VERSION`) is never
//!   migrated. [`book_access`] reads its minimums: it opens read-write when
//!   this version can still write it, read-only when it can only read it, and
//!   is refused otherwise (`books::connect_book`).

use rusqlite::{Connection, OptionalExtension, Transaction};
use std::path::Path;

use crate::backups::{self, BackupReason};
use crate::db::AppError;

/// Schema version `db::SCHEMA` creates and every opened book is migrated to.
pub const CURRENT_VERSION: i32 = 10;

/// What a migration breaks for Spendo versions older than it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Breaks {
    /// Additive (a new table, a nullable or defaulted column): older versions
    /// keep reading and writing the book, and rows they insert stay valid.
    Nothing,
    /// Older versions can still read the book but would write it incorrectly
    /// (an invariant they don't know to keep): they open it read-only.
    Writers,
    /// Older versions can't read it (a table or column they query is gone or
    /// means something else): they refuse to open it.
    Readers,
}

/// One upgrade step, run inside the migration transaction, and what it
/// breaks for older versions.
#[derive(Clone, Copy)]
pub(crate) struct Migration {
    run: fn(&Transaction) -> rusqlite::Result<()>,
    breaks: Breaks,
}

/// `MIGRATIONS[i]` upgrades a book from version `i + 1` to `i + 2`.
const MIGRATIONS: &[Migration] = &[
    Migration {
        run: drop_legacy_tables,
        breaks: Breaks::Nothing,
    },
    Migration {
        run: strict_core_tables,
        breaks: Breaks::Readers,
    },
    Migration {
        run: integer_split_units,
        breaks: Breaks::Readers,
    },
    Migration {
        run: book_meta,
        breaks: Breaks::Nothing,
    },
    Migration {
        run: price_source,
        breaks: Breaks::Nothing,
    },
    Migration {
        run: manual_prices,
        breaks: Breaks::Writers,
    },
    Migration {
        run: statement_files,
        breaks: Breaks::Nothing,
    },
    Migration {
        run: query_indexes,
        breaks: Breaks::Nothing,
    },
    Migration {
        run: fts_search_and_desc_index,
        breaks: Breaks::Writers,
    },
];

const _: () = assert!(MIGRATIONS.len() as i32 == CURRENT_VERSION - 1);

/// The oldest schema version that can read a book of `CURRENT_VERSION`: the
/// last migration that breaks readers.
pub const MIN_READER_VERSION: i32 = minimums(MIGRATIONS).0;
/// The oldest schema version that can write a book of `CURRENT_VERSION`: the
/// last migration that breaks readers or writers.
pub const MIN_WRITER_VERSION: i32 = minimums(MIGRATIONS).1;

/// `(min reader, min writer)` of a book that went through every step.
const fn minimums(steps: &[Migration]) -> (i32, i32) {
    let (mut reader, mut writer) = (1, 1);
    let mut i = 0;
    while i < steps.len() {
        let version = i as i32 + 2;
        match steps[i].breaks {
            Breaks::Nothing => {}
            Breaks::Writers => writer = version,
            Breaks::Readers => {
                reader = version;
                writer = version;
            }
        }
        i += 1;
    }
    (reader, writer)
}

/// Refused writes on a book saved by a newer Spendo.
pub const NEWER_BOOK_MESSAGE: &str = "This book was saved by a newer Spendo. Update to edit it";

/// Refusal to open a book whose format needs schema version `min_reader`.
pub(crate) fn unreadable_message(min_reader: i32) -> String {
    format!(
        "This book was saved by a newer Spendo and needs book format {min_reader} or later \
         (this one reads up to {CURRENT_VERSION}). Update to open it"
    )
}

/// Tables every version 1 book has. Unversioned books (saved before
/// versioning) are adopted as version 1 only when all of them exist; each
/// build since the last of them was added created them on open.
const V1_TABLES: &[&str] = &[
    "accounts",
    "allocation_targets",
    "app_settings",
    "attachments",
    "budgets",
    "commodities",
    "csv_import_presets",
    "dividend_links",
    "import_rules",
    "payees",
    "prices",
    "reconcile_batch_splits",
    "reconcile_batches",
    "recurring_schedules",
    "refresh_log",
    "schedule_options",
    "schedule_skips",
    "splits",
    "symbol_overrides",
    "tags",
    "tax_roles",
    "transaction_payees",
    "transaction_tags",
    "transactions",
];

/// v1 → v2: audit-log and manual-price tables early builds created and no
/// build reads anymore. Snapshots reference log entries, so they go first.
fn drop_legacy_tables(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DROP TABLE IF EXISTS change_snapshots;
         DROP TABLE IF EXISTS change_log;
         DROP TABLE IF EXISTS manual_prices;",
    )
}

/// v3 tables, frozen as `db::SCHEMA` first created them: the CREATE text must
/// match it exactly (`migrated_books_match_a_fresh_one`).
const V3_TABLES: &str = "
CREATE TABLE commodities (
	guid TEXT PRIMARY KEY,
	mnemonic TEXT NOT NULL,
	namespace TEXT NOT NULL,
	fullname TEXT
) STRICT;

CREATE TABLE accounts (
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

CREATE TABLE transactions (
	guid TEXT PRIMARY KEY,
	post_date TEXT NOT NULL CHECK (date(substr(post_date, 1, 10)) IS substr(post_date, 1, 10)),
	description TEXT,
	num TEXT,
	notes TEXT,
	payee_guid TEXT REFERENCES payees(guid) ON DELETE SET NULL
) STRICT;

CREATE TABLE splits (
	guid TEXT PRIMARY KEY,
	tx_guid TEXT NOT NULL REFERENCES transactions(guid) ON DELETE CASCADE,
	account_guid TEXT NOT NULL REFERENCES accounts(guid),
	value_num INTEGER NOT NULL,
	value_denom INTEGER NOT NULL CHECK (value_denom > 0),
	quantity_num INTEGER NOT NULL,
	quantity_denom INTEGER NOT NULL CHECK (quantity_denom > 0),
	reconcile_state TEXT,
	reconciled INTEGER DEFAULT 0,
	memo TEXT
) STRICT;

CREATE TABLE prices (
	guid TEXT PRIMARY KEY,
	commodity_guid TEXT NOT NULL REFERENCES commodities(guid) ON DELETE CASCADE,
	currency_guid TEXT NOT NULL REFERENCES commodities(guid) ON DELETE CASCADE,
	value_num INTEGER NOT NULL,
	value_denom INTEGER NOT NULL CHECK (value_denom > 0),
	date TEXT NOT NULL
) STRICT;

CREATE TABLE budgets (
	guid TEXT PRIMARY KEY,
	account_guid TEXT NOT NULL REFERENCES accounts(guid) ON DELETE CASCADE,
	year INTEGER NOT NULL,
	amount_cents INTEGER NOT NULL CHECK (amount_cents > 0),
	created_at TEXT NOT NULL,
	UNIQUE (account_guid, year)
) STRICT;

CREATE TABLE recurring_schedules (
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
";

/// Indexes of the rebuilt tables; their v2 copies go with the old tables.
const V3_INDEXES: &str = "
CREATE INDEX idx_transactions_post_date ON transactions(post_date);
CREATE INDEX idx_transactions_post_date_guid ON transactions(post_date, guid);
CREATE INDEX idx_splits_tx_guid ON splits(tx_guid);
CREATE INDEX idx_splits_account_guid ON splits(account_guid);
CREATE INDEX idx_accounts_account_type ON accounts(account_type);
CREATE INDEX idx_accounts_parent_guid ON accounts(parent_guid);
CREATE INDEX idx_prices_commodity_guid_date ON prices(commodity_guid, date);
CREATE INDEX idx_prices_currency_guid_date ON prices(currency_guid, date);
CREATE INDEX idx_commodities_mnemonic ON commodities(mnemonic);
CREATE INDEX idx_transactions_payee ON transactions(payee_guid);
CREATE INDEX idx_budgets_account_year ON budgets(account_guid, year);
CREATE INDEX idx_schedules_active_due ON recurring_schedules(active, next_due_date);
";

/// Tables v3 rebuilds. Each is renamed to `<name>_v2`, recreated from
/// `V3_TABLES` and filled from the old copy.
const V3_REBUILT: &[&str] = &[
    "commodities",
    "accounts",
    "transactions",
    "splits",
    "prices",
    "budgets",
    "recurring_schedules",
];

/// v2 → v3: fold the side tables into their rows (`schedule_skips` and
/// `schedule_options` into `recurring_schedules`, `transaction_payees` into
/// `transactions.payee_guid`), rebuild the core tables STRICT with foreign keys
/// and `CHECK`s, and store budgets in integer cents. Orphan rows are fixed or
/// removed first ([`clean_orphans`]) so the new keys hold; what changed is
/// logged, and the `beforeMigrate` snapshot keeps the original.
fn strict_core_tables(tx: &Transaction) -> rusqlite::Result<()> {
    for (what, n) in upgrade_to_v3(tx)? {
        log::warn!("schema upgrade removed or fixed {n} {what}");
    }
    Ok(())
}

/// [`strict_core_tables`], returning what the cleanup changed.
fn upgrade_to_v3(tx: &Transaction) -> rusqlite::Result<Vec<(String, usize)>> {
    let report = clean_orphans(tx)?;
    // Legacy rename leaves other tables' `REFERENCES accounts(guid)` pointing
    // at the name (not at the renamed `accounts_v2`), so they bind to the new
    // table once it exists.
    tx.pragma_update(None, "legacy_alter_table", true)?;
    let result = rebuild_core_tables(tx);
    let restore = tx.pragma_update(None, "legacy_alter_table", false);
    result?;
    restore?;
    Ok([report, drop_dangling_rows(tx)?].concat())
}

fn rebuild_core_tables(tx: &Transaction) -> rusqlite::Result<()> {
    for table in V3_REBUILT {
        tx.execute_batch(&format!("ALTER TABLE {table} RENAME TO {table}_v2;"))?;
    }
    tx.execute_batch(V3_TABLES)?;
    tx.execute_batch(
        "INSERT INTO commodities (guid, mnemonic, namespace, fullname)
         SELECT guid, mnemonic, namespace, fullname FROM commodities_v2;

         INSERT INTO accounts (guid, name, account_type, parent_guid, code, description,
                               placeholder, commodity_guid)
         SELECT guid, name, account_type, parent_guid, code, description, placeholder,
                commodity_guid
         FROM accounts_v2;

         INSERT INTO transactions (guid, post_date, description, num, notes, payee_guid)
         SELECT t.guid, t.post_date, t.description, t.num, t.notes, p.guid
         FROM transactions_v2 t
         LEFT JOIN transaction_payees tp ON tp.tx_guid = t.guid
         LEFT JOIN payees p ON p.guid = tp.payee_guid;

         INSERT INTO splits (guid, tx_guid, account_guid, value_num, value_denom, quantity_num,
                             quantity_denom, reconcile_state, reconciled, memo)
         SELECT guid, tx_guid, account_guid, value_num, value_denom, quantity_num,
                quantity_denom, reconcile_state, reconciled, memo
         FROM splits_v2;

         INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
         SELECT guid, commodity_guid, currency_guid, value_num, value_denom, date FROM prices_v2;

         INSERT INTO budgets (guid, account_guid, year, amount_cents, created_at)
         SELECT guid, account_guid, year, CAST(ROUND(amount * 100) AS INTEGER), created_at
         FROM budgets_v2;

         INSERT INTO recurring_schedules (guid, name, frequency, interval_mult, start_date,
             end_date, max_occurrences, occurrences_posted, skipped_count, next_due_date, active,
             auto_post, spread_total, template_json, created_at)
         SELECT r.guid, r.name, r.frequency, r.interval_mult, r.start_date, r.end_date,
                r.max_occurrences, r.occurrences_posted, COALESCE(k.skipped_count, 0),
                r.next_due_date, r.active, COALESCE(o.auto_post, 0), COALESCE(o.spread_total, 0),
                r.template_json, r.created_at
         FROM recurring_schedules_v2 r
         LEFT JOIN schedule_skips k ON k.schedule_guid = r.guid
         LEFT JOIN schedule_options o ON o.schedule_guid = r.guid;

         DROP TABLE schedule_skips;
         DROP TABLE schedule_options;
         DROP TABLE transaction_payees;",
    )?;
    for table in V3_REBUILT {
        tx.execute_batch(&format!("DROP TABLE {table}_v2;"))?;
    }
    tx.execute_batch(V3_INDEXES)
}

/// Rows the v3 keys and checks would reject, fixed where the data survives
/// (an account under a missing parent moves under the root) and removed where
/// it can't (a split of a missing transaction). Returns `(what, count)` for
/// each non-empty fix.
fn clean_orphans(tx: &Transaction) -> rusqlite::Result<Vec<(String, usize)>> {
    let root: Option<String> = {
        let mut stmt = tx.prepare("SELECT guid FROM accounts WHERE account_type = 'ROOT'")?;
        let roots: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        (roots.len() == 1).then(|| roots[0].clone())
    };
    let fixes: [(&str, &str); 7] = [
        (
            "accounts under a missing parent",
            "UPDATE accounts
             SET parent_guid = CASE WHEN account_type = 'ROOT' THEN NULL ELSE ?1 END
             WHERE parent_guid IS NOT NULL
               AND parent_guid NOT IN (SELECT guid FROM accounts)",
        ),
        (
            "accounts with a missing currency",
            "UPDATE accounts SET commodity_guid = NULL
             WHERE commodity_guid IS NOT NULL
               AND commodity_guid NOT IN (SELECT guid FROM commodities)",
        ),
        (
            "splits of a missing transaction",
            "DELETE FROM splits WHERE tx_guid NOT IN (SELECT guid FROM transactions)",
        ),
        (
            "splits in a missing account",
            "DELETE FROM splits WHERE account_guid NOT IN (SELECT guid FROM accounts)",
        ),
        (
            "prices of a missing commodity",
            "DELETE FROM prices
             WHERE commodity_guid NOT IN (SELECT guid FROM commodities)
                OR currency_guid NOT IN (SELECT guid FROM commodities)",
        ),
        (
            "payee links of a missing transaction or payee",
            "DELETE FROM transaction_payees
             WHERE tx_guid NOT IN (SELECT guid FROM transactions)
                OR payee_guid NOT IN (SELECT guid FROM payees)",
        ),
        (
            "budgets of zero or less",
            "DELETE FROM budgets WHERE CAST(ROUND(amount * 100) AS INTEGER) <= 0",
        ),
    ];
    let mut report = Vec::new();
    for (what, sql) in fixes {
        let n = if sql.contains("?1") {
            tx.execute(sql, [&root])?
        } else {
            tx.execute(sql, [])?
        };
        if n > 0 {
            report.push((what.to_string(), n));
        }
    }
    Ok(report)
}

/// Delete whatever still breaks a foreign key once the tables are rebuilt
/// (e.g. an attachment of a missing transaction), repeating because one
/// delete can orphan another row. Returns `(rows in <table>, count)`.
fn drop_dangling_rows(tx: &Transaction) -> rusqlite::Result<Vec<(String, usize)>> {
    let mut removed: std::collections::BTreeMap<String, usize> = Default::default();
    loop {
        let rows: Vec<(String, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT \"table\", rowid FROM pragma_foreign_key_check
                 WHERE rowid IS NOT NULL",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            rows
        };
        let mut deleted = 0;
        for (table, rowid) in rows {
            let sql = format!(
                "DELETE FROM \"{}\" WHERE rowid = ?1",
                table.replace('"', "\"\"")
            );
            let n = tx.execute(&sql, [rowid])?;
            deleted += n;
            *removed.entry(table).or_default() += n;
        }
        // Nothing left to delete (or rows `apply` will refuse): stop.
        if deleted == 0 {
            break;
        }
    }
    Ok(removed
        .into_iter()
        .map(|(table, n)| (format!("rows in {table} linked to missing records"), n))
        .collect())
}

/// v4 `splits`, frozen as `db::SCHEMA` first created it.
const V4_SPLITS: &str = "
CREATE TABLE splits (
	guid TEXT PRIMARY KEY,
	tx_guid TEXT NOT NULL REFERENCES transactions(guid) ON DELETE CASCADE,
	account_guid TEXT NOT NULL REFERENCES accounts(guid),
	value_units INTEGER NOT NULL,
	quantity_units INTEGER NOT NULL,
	reconcile_state TEXT,
	memo TEXT
) STRICT;
";

/// v3 → v4: store split values and quantities as integer counts of 1/10000
/// and 1/10^8 (`value_units`/`quantity_units`) instead of GnuCash fractions,
/// and drop the unused `reconciled` cache (`reconcile_state` is the truth).
/// Fractions finer than that round half away from zero, exactly as reads
/// rounded them before, so no balance moves; each rounded split is logged.
fn integer_split_units(tx: &Transaction) -> rusqlite::Result<()> {
    let rounded = upgrade_to_v4(tx)?;
    for guid in &rounded {
        log::warn!("schema upgrade rounded split {guid} to whole units");
    }
    if !rounded.is_empty() {
        log::warn!("schema upgrade rounded {} splits", rounded.len());
    }
    Ok(())
}

/// [`integer_split_units`], returning the GUIDs of the splits it rounded.
fn upgrade_to_v4(tx: &Transaction) -> rusqlite::Result<Vec<String>> {
    let rounded: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT guid FROM splits
             WHERE (value_num * 10000) % value_denom != 0
                OR (quantity_num * 100000000) % quantity_denom != 0
             ORDER BY guid",
        )?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        rows
    };
    // As in v3: `reconcile_batch_splits` keeps referencing `splits` by name.
    tx.pragma_update(None, "legacy_alter_table", true)?;
    let result = tx.execute_batch("ALTER TABLE splits RENAME TO splits_v3;");
    let restore = tx.pragma_update(None, "legacy_alter_table", false);
    result?;
    restore?;
    tx.execute_batch(V4_SPLITS)?;
    // The rounding `units::VALUE_UNITS` applied on read until v4, frozen.
    tx.execute_batch(
        "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units,
                             reconcile_state, memo)
         SELECT guid, tx_guid, account_guid,
                CASE WHEN 10000 % value_denom = 0
                     THEN value_num * (10000 / value_denom)
                     ELSE CAST(ROUND(value_num * 10000.0 / value_denom) AS INTEGER) END,
                CASE WHEN 100000000 % quantity_denom = 0
                     THEN quantity_num * (100000000 / quantity_denom)
                     ELSE CAST(ROUND(quantity_num * 100000000.0 / quantity_denom) AS INTEGER) END,
                reconcile_state, memo
         FROM splits_v3;

         DROP TABLE splits_v3;

         CREATE INDEX idx_splits_tx_guid ON splits(tx_guid);
         CREATE INDEX idx_splits_account_guid ON splits(account_guid);",
    )?;
    Ok(rounded)
}

/// `book_meta`, frozen as `db::SCHEMA` first created it.
const V5_BOOK_META: &str = "
CREATE TABLE book_meta (
	key TEXT PRIMARY KEY,
	value INTEGER NOT NULL
) STRICT;
";

/// v4 → v5: `book_meta`, which holds the oldest schema versions that can
/// still read and write the book (`min_reader_version`/`min_writer_version`,
/// stamped by [`apply`]). Older versions never look at it.
fn book_meta(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(V5_BOOK_META)
}

/// `prices` with its `source` column, frozen as `db::SCHEMA` first created
/// it: the CREATE text must match it exactly (`ALTER TABLE … ADD COLUMN`
/// would store it differently), so the table is rebuilt instead.
const V6_PRICES: &str = "
CREATE TABLE prices (
	guid TEXT PRIMARY KEY,
	commodity_guid TEXT NOT NULL REFERENCES commodities(guid) ON DELETE CASCADE,
	currency_guid TEXT NOT NULL REFERENCES commodities(guid) ON DELETE CASCADE,
	value_num INTEGER NOT NULL,
	value_denom INTEGER NOT NULL CHECK (value_denom > 0),
	date TEXT NOT NULL,
	source TEXT
) STRICT;

CREATE INDEX idx_prices_commodity_guid_date ON prices(commodity_guid, date);
CREATE INDEX idx_prices_currency_guid_date ON prices(currency_guid, date);
";

/// v5 → v6: `prices.source`, where each price came from (`yahoo`, `ecb`).
/// Nullable without a `CHECK`, so it breaks nothing: an older Spendo keeps
/// inserting prices (with no source) and reading the ones this one writes.
/// Existing prices keep a NULL source rather than a guess. Nothing references
/// `prices`, so the rebuild only moves its rows and indexes.
fn price_source(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE prices RENAME TO prices_v5;")?;
    // The old indexes follow the renamed table; drop them so the new ones
    // can take their names.
    tx.execute_batch(
        "DROP INDEX IF EXISTS idx_prices_commodity_guid_date;
         DROP INDEX IF EXISTS idx_prices_currency_guid_date;",
    )?;
    tx.execute_batch(V6_PRICES)?;
    tx.execute_batch(
        "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
         SELECT guid, commodity_guid, currency_guid, value_num, value_denom, date FROM prices_v5;
         DROP TABLE prices_v5;",
    )
}

/// `manual_price_commodities`, frozen as `db::SCHEMA` first created it.
const V7_MANUAL_PRICE_COMMODITIES: &str = "
CREATE TABLE manual_price_commodities (
	commodity_guid TEXT PRIMARY KEY REFERENCES commodities(guid) ON DELETE CASCADE
) STRICT;
";

/// v6 → v7: hand-entered prices. They are `prices` rows with source
/// `manual`, which need no schema change; the new table marks securities
/// priced by hand only, which a refresh skips.
///
/// Breaks writers: a version 5 Spendo refreshing a book deletes every price
/// in the fetched date range whatever its source, so it would delete manual
/// prices on days Yahoo also quotes. Version 6 keeps sources it doesn't know,
/// but the minimum can only name this version. Versions 4 and older (every
/// release so far) already open any newer book read-only, so this costs
/// nothing in practice. Older readers still read the book: a manual price's
/// guid sorts after the fetched one of its day, so they value it the same
/// way.
fn manual_prices(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(V7_MANUAL_PRICE_COMMODITIES)
}

/// `reconcile_statement_files`, frozen as `db::SCHEMA` first created it.
const V8_RECONCILE_STATEMENT_FILES: &str = "
CREATE TABLE reconcile_statement_files (
	guid TEXT PRIMARY KEY,
	account_guid TEXT NOT NULL REFERENCES accounts(guid) ON DELETE CASCADE,
	batch_guid TEXT REFERENCES reconcile_batches(guid) ON DELETE SET NULL,
	filename TEXT NOT NULL,
	mime_type TEXT NOT NULL,
	byte_size INTEGER NOT NULL,
	data BLOB NOT NULL,
	created_at TEXT NOT NULL
) STRICT;

CREATE INDEX idx_reconcile_statement_files_account ON reconcile_statement_files(account_guid, batch_guid);
CREATE INDEX idx_reconcile_statement_files_batch ON reconcile_statement_files(batch_guid);
";

/// v7 → v8: statement files kept with a finished reconciliation.
///
/// Breaks nothing: a new table that only references older ones. An older
/// Spendo never reads it; its Undo last statement deletes the batch row,
/// which leaves the file waiting on the account (`ON DELETE SET NULL`) as
/// this version's Undo does, and deleting an account or clearing the book
/// removes the files with it.
fn statement_files(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(V8_RECONCILE_STATEMENT_FILES)
}

/// v9 index changes, frozen as `db::SCHEMA` creates them: the `CREATE INDEX`
/// text must match `db::SCHEMA` exactly (`migrated_books_match_a_fresh_one`).
const V9_INDEXES: &str = "
DROP INDEX IF EXISTS idx_transactions_post_date;
DROP INDEX IF EXISTS idx_budgets_account_year;
DROP INDEX IF EXISTS idx_splits_tx_guid;
DROP INDEX IF EXISTS idx_splits_account_guid;
DROP INDEX IF EXISTS idx_transactions_payee;

CREATE INDEX IF NOT EXISTS idx_prices_day_rank_desc ON prices(commodity_guid, substr(date, 1, 10) DESC, (source IS 'manual') DESC, date DESC, guid DESC);
CREATE INDEX IF NOT EXISTS idx_accounts_commodity_guid ON accounts(commodity_guid);
CREATE INDEX IF NOT EXISTS idx_reconcile_batch_splits_split ON reconcile_batch_splits(split_guid);
CREATE INDEX IF NOT EXISTS idx_splits_account_rec_tx ON splits(account_guid, COALESCE(reconcile_state, 'n'), tx_guid);
CREATE INDEX IF NOT EXISTS idx_splits_tx_account ON splits(tx_guid, account_guid);
CREATE INDEX IF NOT EXISTS idx_transactions_payee_date ON transactions(payee_guid, post_date DESC) WHERE payee_guid IS NOT NULL;
";

/// v8 → v9: replace redundant and narrow indexes with covering/expression
/// indexes for hot queries (`DAY_PRICES`, holdings search, reconcile splits,
/// payee history, and `reconcile_batch_splits` FK deletes).
///
/// Breaks nothing: indexes only. Older writers (`>= 7`) keep reading and
/// writing the book and SQLite maintains the indexes automatically.
fn query_indexes(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(V9_INDEXES)
}

/// v10 search & sort objects, frozen as `db::SCHEMA` creates them: the DDL text
/// must match `db::SCHEMA` exactly (`migrated_books_match_a_fresh_one`).
const V10_SEARCH_DDL: &str = "
CREATE INDEX IF NOT EXISTS idx_transactions_desc_lower_guid ON transactions(COALESCE(LOWER(description), ''), guid);

CREATE TABLE IF NOT EXISTS tx_fts_ids (
	docid INTEGER PRIMARY KEY,
	tx_guid TEXT NOT NULL UNIQUE
) STRICT;

CREATE VIRTUAL TABLE IF NOT EXISTS tx_fts USING fts5(
	tx_guid UNINDEXED,
	text,
	tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tx_ai AFTER INSERT ON transactions
BEGIN
	INSERT OR IGNORE INTO tx_fts_ids (tx_guid) VALUES (NEW.guid);
	DELETE FROM tx_fts WHERE rowid = (SELECT docid FROM tx_fts_ids WHERE tx_guid = NEW.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE id.tx_guid = NEW.guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tx_au AFTER UPDATE OF description, num, notes, payee_guid ON transactions
WHEN COALESCE(OLD.description, '') != COALESCE(NEW.description, '')
  OR COALESCE(OLD.num, '') != COALESCE(NEW.num, '')
  OR COALESCE(OLD.notes, '') != COALESCE(NEW.notes, '')
  OR COALESCE(OLD.payee_guid, '') != COALESCE(NEW.payee_guid, '')
BEGIN
	DELETE FROM tx_fts WHERE rowid = (SELECT docid FROM tx_fts_ids WHERE tx_guid = NEW.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE id.tx_guid = NEW.guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tx_ad AFTER DELETE ON transactions
BEGIN
	DELETE FROM tx_fts WHERE rowid = (SELECT docid FROM tx_fts_ids WHERE tx_guid = OLD.guid);
	DELETE FROM tx_fts_ids WHERE tx_guid = OLD.guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_splits_ai AFTER INSERT ON splits
WHEN NEW.memo IS NOT NULL
BEGIN
	DELETE FROM tx_fts WHERE rowid = (SELECT docid FROM tx_fts_ids WHERE tx_guid = NEW.tx_guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE id.tx_guid = NEW.tx_guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_splits_au AFTER UPDATE OF memo, tx_guid ON splits
WHEN COALESCE(OLD.memo, '') != COALESCE(NEW.memo, '')
  OR OLD.tx_guid != NEW.tx_guid
BEGIN
	DELETE FROM tx_fts WHERE rowid IN (SELECT docid FROM tx_fts_ids WHERE tx_guid IN (OLD.tx_guid, NEW.tx_guid));
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE id.tx_guid IN (OLD.tx_guid, NEW.tx_guid);
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_splits_ad AFTER DELETE ON splits
WHEN OLD.memo IS NOT NULL
BEGIN
	DELETE FROM tx_fts WHERE rowid = (SELECT docid FROM tx_fts_ids WHERE tx_guid = OLD.tx_guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE id.tx_guid = OLD.tx_guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tt_ai AFTER INSERT ON transaction_tags
BEGIN
	DELETE FROM tx_fts WHERE rowid = (SELECT docid FROM tx_fts_ids WHERE tx_guid = NEW.tx_guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE id.tx_guid = NEW.tx_guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tt_ad AFTER DELETE ON transaction_tags
BEGIN
	DELETE FROM tx_fts WHERE rowid = (SELECT docid FROM tx_fts_ids WHERE tx_guid = OLD.tx_guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE id.tx_guid = OLD.tx_guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_payees_ai AFTER INSERT ON payees
BEGIN
	DELETE FROM tx_fts WHERE rowid IN (SELECT id.docid FROM tx_fts_ids id JOIN transactions t ON t.guid = id.tx_guid WHERE t.payee_guid = NEW.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE t.payee_guid = NEW.guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_payees_au AFTER UPDATE OF name ON payees
WHEN OLD.name != NEW.name
BEGIN
	DELETE FROM tx_fts WHERE rowid IN (SELECT id.docid FROM tx_fts_ids id JOIN transactions t ON t.guid = id.tx_guid WHERE t.payee_guid = NEW.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE t.payee_guid = NEW.guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_payees_bd BEFORE DELETE ON payees
BEGIN
	DELETE FROM tx_fts WHERE rowid IN (SELECT id.docid FROM tx_fts_ids id JOIN transactions t ON t.guid = id.tx_guid WHERE t.payee_guid = OLD.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		'' || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE t.payee_guid = OLD.guid;
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tags_ai AFTER INSERT ON tags
BEGIN
	DELETE FROM tx_fts WHERE rowid IN (SELECT id.docid FROM tx_fts_ids id JOIN transaction_tags tt ON tt.tx_guid = id.tx_guid WHERE tt.tag_guid = NEW.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE t.guid IN (SELECT tt.tx_guid FROM transaction_tags tt WHERE tt.tag_guid = NEW.guid);
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tags_au AFTER UPDATE OF name ON tags
WHEN OLD.name != NEW.name
BEGIN
	DELETE FROM tx_fts WHERE rowid IN (SELECT id.docid FROM tx_fts_ids id JOIN transaction_tags tt ON tt.tx_guid = id.tx_guid WHERE tt.tag_guid = NEW.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE t.guid IN (SELECT tt.tx_guid FROM transaction_tags tt WHERE tt.tag_guid = NEW.guid);
END;

CREATE TRIGGER IF NOT EXISTS trg_tx_fts_tags_bd BEFORE DELETE ON tags
BEGIN
	DELETE FROM tx_fts WHERE rowid IN (SELECT id.docid FROM tx_fts_ids id JOIN transaction_tags tt ON tt.tx_guid = id.tx_guid WHERE tt.tag_guid = OLD.guid);
	INSERT INTO tx_fts (rowid, tx_guid, text)
	SELECT id.docid, t.guid,
		COALESCE(t.description, '') || char(31) ||
		COALESCE(t.num, '') || char(31) ||
		COALESCE(t.notes, '') || char(31) ||
		COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
		COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
		COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid AND tt.tag_guid != OLD.guid), '')
	FROM tx_fts_ids id
	JOIN transactions t ON t.guid = id.tx_guid
	WHERE t.guid IN (SELECT tt.tx_guid FROM transaction_tags tt WHERE tt.tag_guid = OLD.guid);
END;
";

/// v9 → v10: add FTS5 trigram search (`tx_fts`, `tx_fts_ids` and sync triggers)
/// and the `idx_transactions_desc_lower_guid` description sort index, then
/// populate `tx_fts` for every existing transaction.
///
/// Breaks writers: older Spendo versions attach SQLite's session extension to
/// every table in `undo.rs` without excluding `tx_fts*` shadow tables, so an
/// older writer firing these triggers could record shadow rows and fail undo.
/// Older readers (`>= 4`) keep reading the book safely read-only.
fn fts_search_and_desc_index(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(V10_SEARCH_DDL)?;
    tx.execute_batch(
        "INSERT OR IGNORE INTO tx_fts_ids (tx_guid)
         SELECT guid FROM transactions;

         INSERT INTO tx_fts (rowid, tx_guid, text)
         SELECT id.docid, t.guid,
                COALESCE(t.description, '') || char(31) ||
                COALESCE(t.num, '') || char(31) ||
                COALESCE(t.notes, '') || char(31) ||
                COALESCE((SELECT p.name FROM payees p WHERE p.guid = t.payee_guid), '') || char(31) ||
                COALESCE((SELECT group_concat(m.memo, char(31)) FROM splits m WHERE m.tx_guid = t.guid AND m.memo IS NOT NULL), '') || char(31) ||
                COALESCE((SELECT group_concat(g.name, char(31)) FROM transaction_tags tt JOIN tags g ON g.guid = tt.tag_guid WHERE tt.tx_guid = t.guid), '')
         FROM tx_fts_ids id
         JOIN transactions t ON t.guid = id.tx_guid;",
    )
}

/// Schema version stored in the book (`0` for books saved before versioning).
pub fn schema_version(conn: &Connection) -> rusqlite::Result<i32> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// Record `CURRENT_VERSION` and its minimums in a book whose schema
/// `db::SCHEMA` just created.
pub(crate) fn stamp_current(conn: &Connection) -> rusqlite::Result<()> {
    stamp_minimums(conn, (MIN_READER_VERSION, MIN_WRITER_VERSION))?;
    conn.pragma_update(None, "user_version", CURRENT_VERSION)
}

fn stamp_minimums(conn: &Connection, (reader, writer): (i32, i32)) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO book_meta (key, value)
         VALUES ('min_reader_version', ?1), ('min_writer_version', ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [reader, writer],
    )?;
    Ok(())
}

/// `(min_reader_version, min_writer_version)` stored in the book, or `None`
/// when it has no `book_meta` (books before version 5) or either is missing.
pub(crate) fn stored_minimums(conn: &Connection) -> rusqlite::Result<Option<(i32, i32)>> {
    let has_meta: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'book_meta')",
        [],
        |r| r.get(0),
    )?;
    if !has_meta {
        return Ok(None);
    }
    let value = |key: &str| -> rusqlite::Result<Option<i32>> {
        conn.query_row("SELECT value FROM book_meta WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()
    };
    Ok(value("min_reader_version")?.zip(value("min_writer_version")?))
}

/// How this Spendo may open a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BookAccess {
    /// Our version or older (migrated on open), or newer with only changes
    /// this version can keep writing.
    ReadWrite,
    /// Newer, with a change this version would write incorrectly: editing it
    /// needs schema version `min_writer`.
    ReadOnly { min_writer: i32 },
    /// Newer, with a change this version can't read: opening it needs schema
    /// version `min_reader`.
    Refused { min_reader: i32 },
}

/// [`BookAccess`] for a book at schema `version` with `stored` minimums, for
/// a Spendo that knows up to `current`. A newer book without minimums (none
/// is written before version 5) opens read-only, as every newer book did.
fn access_for(version: i32, stored: Option<(i32, i32)>, current: i32) -> BookAccess {
    if version <= current {
        return BookAccess::ReadWrite;
    }
    let (reader, writer) = stored.unwrap_or((1, version));
    if reader > current {
        BookAccess::Refused { min_reader: reader }
    } else if writer > current {
        BookAccess::ReadOnly { min_writer: writer }
    } else {
        BookAccess::ReadWrite
    }
}

/// How this Spendo may open the book on `conn` (see [`BookAccess`]). Reads
/// `book_meta` only for a book newer than `CURRENT_VERSION`.
pub(crate) fn book_access(conn: &Connection) -> rusqlite::Result<BookAccess> {
    access_at(conn, CURRENT_VERSION)
}

fn access_at(conn: &Connection, current: i32) -> rusqlite::Result<BookAccess> {
    let version = schema_version(conn)?;
    if version <= current {
        return Ok(BookAccess::ReadWrite);
    }
    Ok(access_for(version, stored_minimums(conn)?, current))
}

/// Bring an open, writable book to `CURRENT_VERSION`. With `app_data_dir`, a
/// `beforeMigrate` snapshot is taken first and its failure aborts; without
/// one (a restore's staged copy, which is itself a backup) none is taken.
pub(crate) fn migrate(conn: &Connection, app_data_dir: Option<&Path>) -> Result<(), AppError> {
    run_migrations(conn, MIGRATIONS, app_data_dir)
}

fn run_migrations(
    conn: &Connection,
    migrations: &[Migration],
    app_data_dir: Option<&Path>,
) -> Result<(), AppError> {
    let target = migrations.len() as i32 + 1;
    let version = schema_version(conn)?;
    if version > target {
        // A newer book this version can still write is used as it is.
        return match access_at(conn, target)? {
            BookAccess::ReadWrite => Ok(()),
            _ => Err(AppError::ReadOnly(NEWER_BOOK_MESSAGE.to_string())),
        };
    }
    if version == target {
        return Ok(());
    }
    if version < 0 {
        return Err(AppError::Validation(format!(
            "This book has an unknown schema version ({version})"
        )));
    }
    if version == 0 {
        ensure_v1_tables(conn)?;
    }
    log::info!(
        "upgrading book from schema v{} to v{target}",
        version.max(1)
    );
    if let Some(dir) = app_data_dir {
        backups::before_change(conn, dir, BackupReason::BeforeMigrate)?;
    }
    // `foreign_keys` can't change inside a transaction, so it is switched off
    // around it and restored on every path (including unwind).
    let fk = crate::db::ForeignKeysGuard::disable(conn)?;
    let result = apply(conn, migrations, version.max(1));
    let restore = fk.restore();
    result.map_err(|e| {
        log::error!("book upgrade to schema v{target} failed, rolled back: {e}");
        AppError::Internal(format!(
            "We couldn't upgrade this book, so it was left as it was. {e}"
        ))
    })?;
    restore?;
    if let Err(e) = conn.execute_batch("PRAGMA optimize;") {
        log::warn!("PRAGMA optimize after book upgrade failed: {e}");
    }
    log::info!("book upgraded to schema v{target}");
    Ok(())
}

/// Run the steps of `migrations` after `version`, then stamp the last
/// version and its minimums, in one transaction; dropping it on any error
/// rolls everything back.
#[expect(
    clippy::disallowed_methods,
    reason = "the steps take the `&Transaction` itself and check foreign keys inside it"
)]
fn apply(conn: &Connection, migrations: &[Migration], version: i32) -> Result<(), AppError> {
    let tx = conn.unchecked_transaction()?;
    let violations_before = foreign_key_violations(&tx)?;
    for step in &migrations[(version - 1) as usize..] {
        (step.run)(&tx)?;
    }
    // Books may carry old violations; only new ones are the migration's fault.
    if foreign_key_violations(&tx)? > violations_before {
        return Err(AppError::Validation(
            "The upgrade would break links between records".to_string(),
        ));
    }
    stamp_minimums(&tx, minimums(migrations))?;
    tx.pragma_update(None, "user_version", migrations.len() as i32 + 1)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn foreign_key_violations(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
        r.get(0)
    })
}

/// Count foreign-key violations strictly in `tables`, avoiding scanning huge
/// unaffected tables (such as `prices`) on every single-row undo.
pub(crate) fn foreign_key_violations_in(
    conn: &Connection,
    tables: &[&str],
) -> rusqlite::Result<i64> {
    let mut stmt = conn.prepare_cached("SELECT COUNT(*) FROM pragma_foreign_key_check(?1)")?;
    let mut total = 0i64;
    for table in tables {
        let count: i64 = stmt.query_row([table], |r| r.get(0))?;
        total += count;
    }
    Ok(total)
}

fn ensure_v1_tables(conn: &Connection) -> Result<(), AppError> {
    let mut stmt =
        conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?;
    let mut missing = Vec::new();
    for table in V1_TABLES {
        if !stmt.exists([table])? {
            missing.push(*table);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    Err(AppError::Validation(format!(
        "This book is from an early Spendo build and is missing tables ({}). \
         Open it once with Spendo 0.7 to complete it",
        missing.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::units::{Quantity, Units};
    use rusqlite::OptionalExtension;
    use std::path::PathBuf;

    /// Today's books before versioning: the v1 schema with sample rows,
    /// including the legacy tables early builds left behind.
    const FIXTURE_V1: &str = include_str!("migrations/fixtures/v1.sql");
    /// A real-shaped version 2 household (see the file header).
    const FIXTURE_V2: &str = include_str!("migrations/fixtures/v2.sql");
    /// The same household at version 3, with imported fractions finer than a
    /// unit (see the file header).
    const FIXTURE_V3: &str = include_str!("migrations/fixtures/v3.sql");
    /// The version 3 household as a version 4 book stores it, before
    /// `book_meta`.
    const FIXTURE_V4: &str = include_str!("migrations/fixtures/v4.sql");
    /// The same household at version 5, with its minimums and prices
    /// without a source.
    const FIXTURE_V5: &str = include_str!("migrations/fixtures/v5.sql");
    /// The same household at version 6, with two prices that record their
    /// source.
    const FIXTURE_V6: &str = include_str!("migrations/fixtures/v6.sql");
    /// The same household at version 7, with a hand-entered price on a
    /// security priced by hand only.
    const FIXTURE_V7: &str = include_str!("migrations/fixtures/v7.sql");
    /// The same household at version 8, with a statement file kept on its
    /// finished reconciliation batch.
    const FIXTURE_V8: &str = include_str!("migrations/fixtures/v8.sql");
    /// The same household at version 9, with query performance indexes.
    const FIXTURE_V9: &str = include_str!("migrations/fixtures/v9.sql");

    /// Tables a version 3 book no longer has.
    const GONE_IN_V3: &[&str] = &[
        "change_log",
        "change_snapshots",
        "manual_prices",
        "schedule_skips",
        "schedule_options",
        "transaction_payees",
    ];

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spendo-migrate-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stamped book file built from `sql` at `user_version`.
    fn fixture_book(dir: &Path, sql: &str, version: i32) -> PathBuf {
        let path = dir.join("book.spendo");
        let conn = db::connect_db(&path).unwrap();
        conn.execute_batch(sql).unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
        db::stamp_app_id(&conn);
        path
    }

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// `(type, name, sql)` of every schema object (excluding SQLite's analyzer
    /// stats tables created by `PRAGMA optimize`), for comparing books.
    fn schema_of(conn: &Connection) -> Vec<(String, String, Option<String>)> {
        let mut stmt = conn
            .prepare(
                "SELECT type, name, sql FROM sqlite_master
                 WHERE name NOT LIKE 'sqlite\\_stat%' ESCAPE '\\'
                 ORDER BY type, name",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn assert_healthy(conn: &Connection) {
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        assert_eq!(foreign_key_violations(conn).unwrap(), 0);
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn backup_names(app: &Path) -> Vec<String> {
        let root = app.join("backups");
        let Ok(dirs) = std::fs::read_dir(&root) else {
            return Vec::new();
        };
        dirs.flat_map(|d| std::fs::read_dir(d.unwrap().path()).unwrap())
            .map(|f| f.unwrap().file_name().to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn fresh_books_are_current() {
        let conn = db::open_placeholder().unwrap();
        assert_eq!(schema_version(&conn).unwrap(), CURRENT_VERSION);
        assert!(run_migrations(&conn, MIGRATIONS, None).is_ok());
    }

    fn payee_of(conn: &Connection, tx: &str) -> Option<String> {
        conn.query_row(
            "SELECT p.name FROM transactions t JOIN payees p ON p.guid = t.payee_guid
             WHERE t.guid = ?1",
            [tx],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
    }

    #[test]
    fn fixtures_of_every_version_migrate_to_current() {
        // Unversioned books (0) are adopted as version 1, then upgraded.
        for (version, sql, txns, splits, payee) in [
            (0, FIXTURE_V1, 2, 4, ("t-1", "Mercado")),
            (1, FIXTURE_V1, 2, 4, ("t-1", "Mercado")),
            (2, FIXTURE_V2, 14, 32, ("t-rent1", "Landlord")),
            (3, FIXTURE_V3, 20, 46, ("t-rent1", "Landlord")),
            (4, FIXTURE_V4, 20, 46, ("t-rent1", "Landlord")),
            (5, FIXTURE_V5, 20, 46, ("t-rent1", "Landlord")),
            (6, FIXTURE_V6, 20, 46, ("t-rent1", "Landlord")),
            (7, FIXTURE_V7, 20, 46, ("t-rent1", "Landlord")),
            (8, FIXTURE_V8, 20, 46, ("t-rent1", "Landlord")),
            (9, FIXTURE_V9, 20, 46, ("t-rent1", "Landlord")),
        ] {
            let dir = tmp_dir(&format!("v{version}"));
            let app = dir.join("app");
            let path = fixture_book(&dir, sql, version);
            let conn = db::connect_db(&path).unwrap();
            migrate(&conn, Some(&app)).unwrap();

            assert_eq!(schema_version(&conn).unwrap(), CURRENT_VERSION);
            assert_eq!(
                stored_minimums(&conn).unwrap(),
                Some((MIN_READER_VERSION, MIN_WRITER_VERSION))
            );
            assert_healthy(&conn);
            let tables = table_names(&conn);
            for gone in GONE_IN_V3 {
                assert!(!tables.contains(&gone.to_string()), "{gone} survived");
            }
            // Data and foreign-key enforcement survive.
            assert_eq!(count(&conn, "transactions"), txns);
            assert_eq!(count(&conn, "splits"), splits);
            assert_eq!(payee_of(&conn, payee.0).as_deref(), Some(payee.1));
            let fk_on: i64 = conn
                .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
                .unwrap();
            assert_eq!(fk_on, 1);
            // A safety snapshot of the old version was taken first.
            let backups = backup_names(&app);
            assert_eq!(backups.len(), 1, "{backups:?}");
            assert!(
                backups[0].ends_with("Z_before-migrate.spendo"),
                "{backups:?}"
            );
            drop(conn);

            // Reopening is a no-op: no second snapshot.
            let conn = db::connect_db(&path).unwrap();
            migrate(&conn, Some(&app)).unwrap();
            assert_eq!(backup_names(&app).len(), 1);
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// An in-memory book from `sql` at `version`, foreign keys on like a
    /// real connection.
    fn memory_book(sql: &str, version: i32) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(sql).unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn
    }

    /// `(guid, value, quantity)` of every split of a book before version 4,
    /// its fractions read the way `Units`/`Quantity::from_fraction` round
    /// them.
    fn fraction_amounts(conn: &Connection) -> Vec<(String, Units, Quantity)> {
        let mut stmt = conn
            .prepare(
                "SELECT guid, value_num, value_denom, quantity_num, quantity_denom
                 FROM splits ORDER BY guid",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                Units::from_fraction(r.get(1)?, r.get(2)?),
                Quantity::from_fraction(r.get(3)?, r.get(4)?),
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// `(guid, value, quantity)` of every split of a current book.
    fn unit_amounts(conn: &Connection) -> Vec<(String, Units, Quantity)> {
        let mut stmt = conn
            .prepare("SELECT guid, value_units, quantity_units FROM splits ORDER BY guid")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn v3_keeps_every_amount_and_folds_the_side_tables() {
        let conn = memory_book(FIXTURE_V2, 2);
        let before = fraction_amounts(&conn);
        migrate(&conn, None).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), CURRENT_VERSION);
        assert_healthy(&conn);
        assert_eq!(unit_amounts(&conn), before);

        // Side tables became columns.
        let mut stmt = conn
            .prepare(
                "SELECT guid, skipped_count, auto_post, spread_total
                 FROM recurring_schedules ORDER BY guid",
            )
            .unwrap();
        let schedules: Vec<(String, i64, i64, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            schedules,
            [
                ("r-gym".to_string(), 0, 0, 0),
                ("r-laptop".to_string(), 0, 0, 1),
                ("r-rent".to_string(), 2, 1, 0),
            ]
        );
        assert_eq!(payee_of(&conn, "t-groc2").as_deref(), Some("Mercado"));
        assert_eq!(payee_of(&conn, "t-sal2").as_deref(), Some("Employer"));
        assert_eq!(payee_of(&conn, "t-open"), None);
        let linked: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM transactions WHERE payee_guid IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(linked, 6);

        // Budgets keep their cents.
        let mut stmt = conn
            .prepare("SELECT guid, amount_cents FROM budgets ORDER BY guid")
            .unwrap();
        let budgets: Vec<(String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            budgets,
            [
                ("b-food-24".to_string(), 300050),
                ("b-food-25".to_string(), 123456),
                ("b-rent-24".to_string(), 1080000),
            ]
        );
        let rows = crate::budgets::fetch_budget_vs_actual_inner(&conn, 2025).unwrap();
        let food = serde_json::to_value(&rows).unwrap();
        // 1234.56 in exact units (1/10000).
        assert_eq!(food[0]["budgetAmount"], 12_345_600, "{food}");

        // Nothing else was lost.
        for (table, n) in [
            ("reconcile_batch_splits", 3),
            ("attachments", 1),
            ("transaction_tags", 2),
            ("prices", 7),
        ] {
            assert_eq!(count(&conn, table), n, "{table}");
        }
    }

    #[test]
    fn v3_enforces_keys_and_checks() {
        let conn = memory_book(FIXTURE_V2, 2);
        migrate(&conn, None).unwrap();
        for bad in [
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES ('x', 'no-tx', 'a-bank', 100, 100)",
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES ('x', 't-open', 'a-gone', 100, 100)",
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES ('x', 't-open', 'a-bank', 1.5, 100)",
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES ('x', 't-open', 'a-bank', 100, NULL)",
            "INSERT INTO accounts (guid, name, account_type, parent_guid)
                 VALUES ('x', 'X', 'BANK', 'no-parent')",
            "INSERT INTO accounts (guid, name, account_type, parent_guid)
                 VALUES ('x', 'X', 'bank', 'a-root')",
            "INSERT INTO transactions (guid, post_date) VALUES ('x', '05/01/2024')",
            "INSERT INTO transactions (guid, post_date) VALUES ('x', '2024-02-30')",
            "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
                 VALUES ('x', 'no-commodity', 'c-eur', 1, 1, '2024-01-01')",
            "INSERT INTO budgets (guid, account_guid, year, amount_cents, created_at)
                 VALUES ('x', 'a-rent', 2025, 0, '2025-01-01')",
            "DELETE FROM accounts WHERE guid = 'a-food'",
        ] {
            assert!(conn.execute(bad, []).is_err(), "accepted: {bad}");
        }
        // The account types the check allows are exactly the app's.
        for account_type in crate::accounts_mut::ACCOUNT_TYPES.iter().chain(&["ROOT"]) {
            conn.execute(
                "INSERT INTO accounts (guid, name, account_type, parent_guid)
                 VALUES ('t', 'T', ?1, 'a-root')",
                [account_type],
            )
            .unwrap();
            conn.execute("DELETE FROM accounts WHERE guid = 't'", [])
                .unwrap();
        }
        // Deleting a transaction takes its splits; deleting a payee clears it.
        conn.execute("DELETE FROM transactions WHERE guid = 't-groc3'", [])
            .unwrap();
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM splits WHERE tx_guid = 't-groc3'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
        conn.execute("DELETE FROM payees WHERE guid = 'p-mercado'", [])
            .unwrap();
        assert_eq!(payee_of(&conn, "t-groc1"), None);
        assert_eq!(count(&conn, "transactions"), 13);
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "runs one step, which takes the `&Transaction` itself"
    )]
    fn v3_cleans_up_orphans_and_reports_them() {
        let conn = memory_book(FIXTURE_V2, 2);
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO splits (guid, tx_guid, account_guid, value_num, value_denom,
                 quantity_num, quantity_denom) VALUES
                 ('s-no-tx', 'gone-tx', 'a-bank', 100, 100, 100, 100),
                 ('s-no-acct', 't-open', 'gone-acct', 100, 100, 100, 100);
             INSERT INTO reconcile_batch_splits (batch_guid, split_guid)
                 VALUES ('rb-1', 's-no-tx');
             INSERT INTO accounts (guid, name, account_type, parent_guid, commodity_guid) VALUES
                 ('a-lost', 'Lost', 'BANK', 'gone-parent', 'c-eur'),
                 ('a-odd', 'Odd', 'BANK', 'a-assets', 'gone-commodity');
             INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
                 VALUES ('p-gone', 'gone-commodity', 'c-eur', 1, 1, '2024-01-01');
             INSERT INTO transaction_payees (tx_guid, payee_guid) VALUES ('t-cash', 'gone-payee');
             INSERT INTO attachments (guid, tx_guid, filename, mime_type, byte_size, data, created_at)
                 VALUES ('at-gone', 'gone-tx', 'x.pdf', 'application/pdf', 1, X'00', '2024-01-01');
             INSERT INTO budgets (guid, account_guid, year, amount, created_at)
                 VALUES ('b-tiny', 'a-fees', 2024, 0.004, '2024-01-01');",
        )
        .unwrap();
        // Run the step itself to see its report.
        let tx = conn.unchecked_transaction().unwrap();
        drop_legacy_tables(&tx).unwrap();
        let mut report = upgrade_to_v3(&tx).unwrap();
        tx.commit().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        report.sort();
        let report: Vec<(&str, usize)> = report.iter().map(|(w, n)| (w.as_str(), *n)).collect();
        assert_eq!(
            report,
            [
                ("accounts under a missing parent", 1),
                ("accounts with a missing currency", 1),
                ("budgets of zero or less", 1),
                ("payee links of a missing transaction or payee", 1),
                ("prices of a missing commodity", 1),
                ("rows in attachments linked to missing records", 1),
                (
                    "rows in reconcile_batch_splits linked to missing records",
                    1
                ),
                ("splits in a missing account", 1),
                ("splits of a missing transaction", 1),
            ]
        );
        assert_healthy(&conn);
        let (parent, commodity): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT (SELECT parent_guid FROM accounts WHERE guid = 'a-lost'),
                        (SELECT commodity_guid FROM accounts WHERE guid = 'a-odd')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(parent.as_deref(), Some("a-root"));
        assert_eq!(commodity, None);
        assert_eq!(count(&conn, "splits"), 32);
        assert_eq!(count(&conn, "reconcile_batch_splits"), 3);
        assert_eq!(payee_of(&conn, "t-cash"), None);
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "runs one step, which takes the `&Transaction` itself"
    )]
    fn v4_keeps_every_split_amount_and_reports_rounding() {
        let conn = memory_book(FIXTURE_V3, 3);
        let before = fraction_amounts(&conn);
        assert_eq!(before.len(), 46);
        let states: Vec<(String, Option<String>, Option<String>)> = {
            let mut stmt = conn
                .prepare("SELECT guid, reconcile_state, memo FROM splits ORDER BY guid")
                .unwrap();
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            rows
        };

        // Run the step itself (foreign keys off, as `migrate` does) to see
        // its report.
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let rounded = upgrade_to_v4(&tx).unwrap();
        tx.commit().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.pragma_update(None, "user_version", CURRENT_VERSION)
            .unwrap();
        assert_healthy(&conn);

        assert_eq!(
            rounded,
            [
                "s-ba2-b",
                "s-int-a",
                "s-int-b",
                "s-thirds-b",
                "s-thirds-c",
                "s-thirds-d"
            ]
        );
        let after = unit_amounts(&conn);
        assert_eq!(after, before);
        let amount = |guid: &str| after.iter().find(|s| s.0 == guid).unwrap().clone();
        // 100/3 and 200/6 round to the same unit; 0.123455 to the nearest one.
        assert_eq!(amount("s-thirds-b").1, Units::new(333_333));
        assert_eq!(amount("s-thirds-d").1, Units::new(333_333));
        assert_eq!(amount("s-ba2-b").2, Quantity::new(33_333_333));
        assert_eq!(amount("s-int-a").1, Units::new(1_235));
        assert_eq!(amount("s-int-b").1, Units::new(-1_235));
        // A thirds split's quantity matches its value's rounding.
        assert_eq!(amount("s-thirds-c").2, Quantity::new(3_333_333_333));
        // Exact fractions in any denominator convert exactly.
        assert_eq!(amount("s-coffee-a").1, Units::new(-5_000));
        assert_eq!(amount("s-coffee-b").1, Units::new(5_000));
        assert_eq!(amount("s-bv2-b").2, Quantity::new(150_000_000));

        // Reconcile states, memos and statement links survive; the
        // `reconciled` cache is gone.
        let mut stmt = conn
            .prepare("SELECT guid, reconcile_state, memo FROM splits ORDER BY guid")
            .unwrap();
        let kept: Vec<(String, Option<String>, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(kept, states);
        assert_eq!(count(&conn, "reconcile_batch_splits"), 3);
        let reconciled_column: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('splits') WHERE name = 'reconciled'")
            .unwrap()
            .exists([])
            .unwrap();
        assert!(!reconciled_column);
        // Statement links still follow their split.
        conn.execute("DELETE FROM transactions WHERE guid = 't-open'", [])
            .unwrap();
        assert_eq!(count(&conn, "reconcile_batch_splits"), 2);
    }

    #[test]
    fn migrated_books_match_a_fresh_one() {
        let fresh = db::open_placeholder().unwrap();
        for (sql, version) in [
            (FIXTURE_V1, 1),
            (FIXTURE_V2, 2),
            (FIXTURE_V3, 3),
            (FIXTURE_V4, 4),
            (FIXTURE_V5, 5),
            (FIXTURE_V6, 6),
            (FIXTURE_V7, 7),
            (FIXTURE_V8, 8),
            (FIXTURE_V9, 9),
        ] {
            let conn = memory_book(sql, version);
            migrate(&conn, None).unwrap();
            assert_eq!(
                schema_of(&conn),
                schema_of(&fresh),
                "from version {version}"
            );
            assert_eq!(
                stored_minimums(&conn).unwrap(),
                stored_minimums(&fresh).unwrap(),
                "from version {version}"
            );
        }
    }

    #[test]
    fn unversioned_books_missing_tables_are_refused() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE accounts (guid TEXT PRIMARY KEY);
             CREATE TABLE transactions (guid TEXT PRIMARY KEY);",
        )
        .unwrap();
        let err = migrate(&conn, None).unwrap_err();
        assert_eq!(err.kind(), "validation");
        assert!(err.to_string().contains("payees"), "{err}");
        assert_eq!(schema_version(&conn).unwrap(), 0);
    }

    fn failing_step(tx: &Transaction) -> rusqlite::Result<()> {
        tx.execute_batch("CREATE TABLE half_done (x INTEGER); SELECT * FROM no_such_table;")
    }

    #[test]
    fn failed_migration_leaves_the_file_untouched_with_its_backup() {
        let dir = tmp_dir("fail");
        let app = dir.join("app");
        let path = fixture_book(&dir, FIXTURE_V1, 1);
        let before = std::fs::read(&path).unwrap();

        let conn = db::connect_db(&path).unwrap();
        // The real step runs first, then one that fails half-way.
        let steps: &[Migration] = &[
            MIGRATIONS[0],
            Migration {
                run: failing_step,
                breaks: Breaks::Nothing,
            },
        ];
        let err = run_migrations(&conn, steps, Some(&app)).unwrap_err();
        assert!(err.to_string().contains("left as it was"), "{err}");

        // Rolled back: old version, legacy tables, no partial table, FKs on.
        assert_eq!(schema_version(&conn).unwrap(), 1);
        let tables = table_names(&conn);
        assert!(tables.contains(&"change_log".to_string()));
        assert!(!tables.contains(&"half_done".to_string()));
        let fk_on: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk_on, 1);
        drop(conn);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let backups = backup_names(&app);
        assert_eq!(backups.len(), 1, "{backups:?}");
        assert!(backups[0].ends_with("Z_before-migrate.spendo"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn migrations_that_break_foreign_keys_roll_back() {
        fn orphan_budget(tx: &Transaction) -> rusqlite::Result<()> {
            tx.execute_batch("DELETE FROM accounts WHERE guid = 'a-food'")
        }
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(FIXTURE_V1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        let steps: &[Migration] = &[Migration {
            run: orphan_budget,
            breaks: Breaks::Nothing,
        }];
        assert!(run_migrations(&conn, steps, None).is_err());
        assert_eq!(count(&conn, "budgets"), 1);
        assert_eq!(schema_version(&conn).unwrap(), 1);
    }

    /// A current book re-stamped as saved by a newer Spendo, with
    /// `minimums` in its `book_meta`.
    fn newer_book(minimums: (i32, i32)) -> Connection {
        let conn = db::open_placeholder().unwrap();
        stamp_minimums(&conn, minimums).unwrap();
        conn.pragma_update(None, "user_version", CURRENT_VERSION + 2)
            .unwrap();
        conn
    }

    #[test]
    fn newer_books_are_never_migrated() {
        let next = CURRENT_VERSION + 1;
        for minimums in [(1, next), (next, next), (1, 1)] {
            let conn = newer_book(minimums);
            let result = migrate(&conn, None);
            if minimums.1 > CURRENT_VERSION {
                assert_eq!(result.unwrap_err().kind(), "readOnly");
            } else {
                result.unwrap();
            }
            assert_eq!(schema_version(&conn).unwrap(), CURRENT_VERSION + 2);
            assert_eq!(stored_minimums(&conn).unwrap(), Some(minimums));
        }
    }

    #[test]
    fn migrations_declare_the_minimums_every_book_is_stamped_with() {
        // v3 and v4 rebuilt tables older versions read; v2, v5, v6, v8 and v9
        // only dropped unused tables or added additive schema; v7's manual
        // prices would be deleted by a v5 refresh; v10's FTS5 triggers break
        // older undo sessions that attach all tables.
        assert_eq!((MIN_READER_VERSION, MIN_WRITER_VERSION), (4, 10));
        let fresh = db::open_placeholder().unwrap();
        assert_eq!(stored_minimums(&fresh).unwrap(), Some((4, 10)));

        let step = |breaks| Migration {
            run: drop_legacy_tables,
            breaks,
        };
        use Breaks::*;
        assert_eq!(minimums(&[]), (1, 1));
        assert_eq!(minimums(&[step(Nothing), step(Nothing)]), (1, 1));
        assert_eq!(minimums(&[step(Readers), step(Writers)]), (2, 3));
        assert_eq!(
            minimums(&[step(Writers), step(Readers), step(Nothing)]),
            (3, 3)
        );
    }

    #[test]
    fn newer_books_open_by_what_their_minimums_allow() {
        let current = CURRENT_VERSION;
        let next = current + 1;
        // Ours and older books are always ours to write (and migrate).
        assert_eq!(access_for(current, None, current), BookAccess::ReadWrite);
        assert_eq!(access_for(1, Some((9, 9)), current), BookAccess::ReadWrite);
        // Newer with only additive changes since ours: still writable.
        assert_eq!(
            access_for(next + 3, Some((2, current)), current),
            BookAccess::ReadWrite
        );
        // A change older writers would get wrong: read-only, naming it.
        assert_eq!(
            access_for(next + 3, Some((current, next + 1)), current),
            BookAccess::ReadOnly {
                min_writer: next + 1
            }
        );
        // A change older readers can't follow: refused.
        assert_eq!(
            access_for(next, Some((next, next)), current),
            BookAccess::Refused { min_reader: next }
        );
        // No minimums recorded: read-only, as every newer book was.
        assert_eq!(
            access_for(next, None, current),
            BookAccess::ReadOnly { min_writer: next }
        );

        assert_eq!(
            book_access(&newer_book((1, current))).unwrap(),
            BookAccess::ReadWrite
        );
        assert_eq!(
            book_access(&newer_book((1, next))).unwrap(),
            BookAccess::ReadOnly { min_writer: next }
        );
        let conn = newer_book((1, 1));
        conn.execute("DELETE FROM book_meta WHERE key = 'min_writer_version'", [])
            .unwrap();
        assert_eq!(stored_minimums(&conn).unwrap(), None);
        assert_eq!(
            book_access(&conn).unwrap(),
            BookAccess::ReadOnly {
                min_writer: current + 2
            }
        );
    }

    #[test]
    fn books_before_version_5_have_no_minimums() {
        let conn = memory_book(FIXTURE_V4, 4);
        assert_eq!(stored_minimums(&conn).unwrap(), None);
        assert_eq!(book_access(&conn).unwrap(), BookAccess::ReadWrite);
    }

    /// `(guid, value_num, value_denom, date, source)` of every price.
    type PriceRow = (String, i64, i64, String, Option<String>);

    fn price_rows(conn: &Connection) -> Vec<PriceRow> {
        let mut stmt = conn
            .prepare("SELECT guid, value_num, value_denom, date, source FROM prices ORDER BY guid")
            .unwrap();
        stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    #[test]
    fn v6_keeps_every_price_with_an_unknown_source() {
        let conn = memory_book(FIXTURE_V5, 5);
        let mut stmt = conn
            .prepare("SELECT guid, value_num, value_denom, date FROM prices ORDER BY guid")
            .unwrap();
        let before: Vec<PriceRow> = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, None))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        drop(stmt);
        assert_eq!(before.len(), 7);

        migrate(&conn, None).unwrap();
        assert_healthy(&conn);
        assert_eq!(price_rows(&conn), before);
        // Its keys still hold.
        let insert = |guid: &str, commodity: &str| {
            conn.execute(
                "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom,
                                     date)
                 VALUES (?1, ?2, 'c-eur', 12500, 100, '2025-02-03')",
                [guid, commodity],
            )
        };
        assert!(insert("p-orphan", "c-missing").is_err());
        // What a version 5 Spendo inserts (no source) is still valid.
        insert("p-old-writer", "c-vwce").unwrap();
        assert_eq!(count(&conn, "prices"), 8);
    }

    #[test]
    fn v7_adds_manual_only_securities_and_keeps_older_writers_out() {
        let conn = memory_book(FIXTURE_V6, 6);
        let before = price_rows(&conn);
        assert_eq!(before.len(), 9);
        run_migrations(&conn, &MIGRATIONS[..6], None).unwrap();
        assert_healthy(&conn);
        assert_eq!(price_rows(&conn), before);
        assert_eq!(count(&conn, "manual_price_commodities"), 0);
        conn.execute(
            "INSERT INTO manual_price_commodities (commodity_guid) VALUES ('c-vwce')",
            [],
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO manual_price_commodities (commodity_guid) VALUES ('c-missing')",
                [],
            )
            .is_err());

        // A version 6 (or 5) Spendo can still read the book, but not write it.
        assert_eq!(
            access_at(&conn, 6).unwrap(),
            BookAccess::ReadOnly { min_writer: 7 }
        );
        assert_eq!(
            access_at(&conn, 4).unwrap(),
            BookAccess::ReadOnly { min_writer: 7 }
        );
        assert_eq!(access_at(&conn, 7).unwrap(), BookAccess::ReadWrite);
    }

    #[test]
    fn v8_keeps_statement_files_waiting_when_an_older_writer_reopens_a_batch() {
        let conn = memory_book(FIXTURE_V7, 7);
        run_migrations(&conn, &MIGRATIONS[..7], None).unwrap();
        assert_healthy(&conn);
        // Additive: a version 7 Spendo still writes the book.
        assert_eq!(access_at(&conn, 7).unwrap(), BookAccess::ReadWrite);
        assert_eq!(count(&conn, "reconcile_statement_files"), 0);
        assert_eq!(count(&conn, "manual_price_commodities"), 1);

        let insert = |guid: &str, account: &str, batch: Option<&str>| {
            conn.execute(
                "INSERT INTO reconcile_statement_files
                 (guid, account_guid, batch_guid, filename, mime_type, byte_size, data, created_at)
                 VALUES (?1, ?2, ?3, 'statement.pdf', 'application/pdf', 2, X'2550',
                         '2024-02-05T00:00:00Z')",
                rusqlite::params![guid, account, batch],
            )
        };
        insert("sf-1", "a-bank", Some("rb-1")).unwrap();
        assert!(insert("sf-orphan", "a-missing", None).is_err());
        assert!(insert("sf-no-batch", "a-bank", Some("rb-missing")).is_err());

        // What a version 7 Undo last statement does: delete the batch row.
        conn.execute("DELETE FROM reconcile_batches WHERE guid = 'rb-1'", [])
            .unwrap();
        let batch: Option<String> = conn
            .query_row(
                "SELECT batch_guid FROM reconcile_statement_files WHERE guid = 'sf-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(batch, None);
        assert_healthy(&conn);
    }

    #[test]
    fn v9_updates_indexes_and_stays_compatible_with_v7_and_v8_writers() {
        let conn = memory_book(FIXTURE_V8, 8);
        run_migrations(&conn, &MIGRATIONS[..8], None).unwrap();
        assert_healthy(&conn);
        assert_eq!(schema_version(&conn).unwrap(), 9);
        assert_eq!(stored_minimums(&conn).unwrap(), Some((4, 7)));
        assert_eq!(access_at(&conn, 8).unwrap(), BookAccess::ReadWrite);
        assert_eq!(access_at(&conn, 7).unwrap(), BookAccess::ReadWrite);
        assert_eq!(count(&conn, "reconcile_statement_files"), 1);

        let has_index = |name: &str| -> bool {
            conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };
        for added in [
            "idx_prices_day_rank_desc",
            "idx_accounts_commodity_guid",
            "idx_reconcile_batch_splits_split",
            "idx_splits_account_rec_tx",
            "idx_splits_tx_account",
            "idx_transactions_payee_date",
        ] {
            assert!(has_index(added), "missing v9 index {added}");
        }
        for dropped in [
            "idx_transactions_post_date",
            "idx_budgets_account_year",
            "idx_splits_tx_guid",
            "idx_splits_account_guid",
            "idx_transactions_payee",
        ] {
            assert!(!has_index(dropped), "dropped index {dropped} survived");
        }
    }

    #[test]
    fn v10_builds_fts_search_and_desc_index_and_keeps_older_writers_out() {
        let conn = memory_book(FIXTURE_V9, 9);
        migrate(&conn, None).unwrap();
        assert_healthy(&conn);
        assert_eq!(schema_version(&conn).unwrap(), CURRENT_VERSION);
        assert_eq!(stored_minimums(&conn).unwrap(), Some((4, 10)));
        assert_eq!(
            access_at(&conn, 9).unwrap(),
            BookAccess::ReadOnly { min_writer: 10 }
        );
        assert_eq!(
            access_at(&conn, 4).unwrap(),
            BookAccess::ReadOnly { min_writer: 10 }
        );
        assert_eq!(
            access_at(&conn, 3).unwrap(),
            BookAccess::Refused { min_reader: 4 }
        );
        assert_eq!(access_at(&conn, 10).unwrap(), BookAccess::ReadWrite);

        let has_desc_idx: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'idx_transactions_desc_lower_guid')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(has_desc_idx);

        // Existing rows from v9.sql are populated in tx_fts across every field.
        let search_guids = |term: &str| -> Vec<String> {
            let mut stmt = conn
                .prepare("SELECT tx_guid FROM tx_fts WHERE tx_fts MATCH ?1 ORDER BY tx_guid")
                .unwrap();
            stmt.query_map([format!("\"{}\"", term.replace('"', "\"\""))], |r| r.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(
            search_guids("Weekly shop"),
            ["t-groc1", "t-groc2", "t-groc3"]
        );
        assert_eq!(search_guids("101"), ["t-rent1"]);
        assert_eq!(search_guids("paid by card"), ["t-groc1"]);
        assert_eq!(search_guids("fruit"), ["t-groc1"]);
        assert_eq!(search_guids("Landlord"), ["t-rent1"]);
        assert_eq!(search_guids("home"), ["t-groc1", "t-rent1"]);

        // Renaming and deleting payees/tags updates tx_fts via triggers.
        conn.execute(
            "UPDATE payees SET name = 'Property Owner' WHERE guid = 'p-landlord'",
            [],
        )
        .unwrap();
        assert!(search_guids("Landlord").is_empty());
        assert_eq!(search_guids("Property"), ["t-rent1"]);

        conn.execute("DELETE FROM payees WHERE guid = 'p-landlord'", [])
            .unwrap();
        assert!(search_guids("Property").is_empty());

        conn.execute("UPDATE tags SET name = 'housing' WHERE guid = 'g-home'", [])
            .unwrap();
        assert!(search_guids("home").is_empty());
        assert_eq!(search_guids("housing"), ["t-groc1", "t-rent1"]);

        conn.execute("DELETE FROM tags WHERE guid = 'g-home'", [])
            .unwrap();
        assert!(search_guids("housing").is_empty());
    }

    #[test]
    fn migrate_does_not_touch_current_or_read_only_books() {
        let dir = tmp_dir("unchanged-v9");
        let path = dir.join("book.spendo");
        let conn = db::connect_db(&path).unwrap();
        db::init_db(&conn).unwrap();
        drop(conn);
        let before = std::fs::read(&path).unwrap();

        let conn = db::connect_db(&path).unwrap();
        migrate(&conn, None).unwrap();
        drop(conn);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let ro = db::connect_book_read_only(&path).unwrap();
        migrate(&ro, None).unwrap();
        drop(ro);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        std::fs::remove_dir_all(&dir).ok();
    }
}
