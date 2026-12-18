//! Current SQLite schema for new (empty or cleared) `.spendo` books.
//!
//! `SCHEMA` is always the latest version (`migrations::CURRENT_VERSION`);
//! existing books reach it through [`crate::migrations::migrate`] instead, so
//! any schema change also needs a migration and a frozen fixture.

pub(crate) const SCHEMA: &str = "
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
