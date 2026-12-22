# Data and reports

How imports, prices, reconciliation, backups and reports behave. The rules that apply most often are summarised in [AGENTS.md](../AGENTS.md); keep both in step.

- **Import and export:** [CSV import](#csv-import), [Import rules](#import-rules), [CSV exports](#csv-exports)
- **Transactions:** [Filters](#transaction-filters), [Bulk edits](#bulk-transaction-edits), [Tags](#tags), [Payees](#payees), [Attachments](#attachments), [Schedules](#schedules)
- **Reconciliation:** [Reconciliation](#reconciliation), [Statement files](#statement-files), [Statement matching](#statement-matching), [Transit check](#transit-check)
- **Investments:** [Prices and exchange rates](#prices-and-exchange-rates), [Investment returns](#investment-returns), [Dividends](#dividends), [Realized gains](#realized-gains)
- **Reports:** [Cash flow](#cash-flow), [Spending](#spending-report), [Tax summary](#tax-summary), [Balance sheet](#balance-sheet), [Accounts tree](#accounts-tree)
- **Book data:** [Backups](#backups), [Clear all data](#clear-all-data)

## CSV import

CSV import (`/import/csv`) is detect → map → preview → commit for `.csv`/`.txt`/`.tsv`. The detect SHA-256 is echoed through preview and commit, so a changed file aborts. Commits remember the mapping per header signature (`csv_import_presets`) unless `rememberMapping: false`.

## Import rules

Import rules pick the category for the first rule (priority order) whose pattern `contains`/`equals` the row's description; the mapping step's offset account is the fallback. Rules apply inside `parse_file_rows`, so preview and commit agree.

## CSV exports

CSV exports are written in Rust in one command each (`export_transactions_csv`, `export_accounts_csv`): no full-book payload crosses IPC. The transactions export deliberately ignores the visibility window so future-dated rows survive, and a round trip back flags them as errors.

## Transaction filters

The Transactions list filters by account and category (`Filters.accountGuid`/`categoryGuid`, `?account=`/`?category=`, chips in `TransactionFilters`). A category is an INCOME or EXPENSE account (`isCategory` in `simple-entry.ts`). Each filter matches a split in that account or any sub-account, and both can be set at once.

The Accounts column reads from → to (`account-flow.ts`: the account whose splits net below zero pays the one above), anything else as Split.

## Bulk transaction edits

Bulk edits (`bulk_edit_transactions`: delete, move splits between same-commodity accounts, rename, tags, payee) target explicit GUIDs, or "all matching" list filters plus the `expectedCount` the user saw, refused when the count changed.

Actions that rewrite splits skip cleared and reconciled ones and report `skippedLocked`. Renames, tags and payees touch no splits, so they apply to locked transactions too.

## Tags

Code: `tags.rs`, `$lib/features/tags/tag-utils.ts`.

Tags label whole transactions, not splits: `tags` (name unique ignoring case) + `transaction_tags` (FK cascade on both sides, so deletes clean links up).

- **Writing.** Callers send tag names in `TxInput.tags` and `set_transaction_tags` resolves or creates them; `None` leaves an edited transaction's tags alone.
- **Finding.** Lists filter with `Filters.tagGuid` (`?tag=` on `/transactions`), and search matches tag names through `push_tx_date_search`.
- **Bulk.** `addTag`/`removeTag` skip no locked rows.
- **Renaming** onto another tag's name merges them.
- **Name rules** (40 chars, no commas, 20 per transaction) live in `tags.rs`, mirrored in `tag-utils.ts`.

## Payees

Code: `payees.rs`.

Payees name who a transaction was with: `payees` (name unique ignoring case) + `transactions.payee_guid` (`ON DELETE SET NULL`, so deleting a payee only clears it).

- **Writing.** Callers send a name in `TxInput.payee` (`None` leaves an edited transaction's payee alone, blank clears it) and `set_transaction_payee` resolves or creates it. Schedule templates carry `payee` and posting applies it.
- **Finding.** Lists filter with `Filters.payeeGuid` (`?payee=` on `/transactions`, a removable chip), and search matches payee names.
- **Bulk.** `setPayee` skips no locked rows.
- **Renaming** onto another payee's name merges them (the Payees page, `/payees`).
- **Export.** The transactions export appends a `Payee` column.

**Filling from a payee.** Picking a payee on a new transaction (not an edit, duplicate or `prefill`) copies the accounts and amounts of its latest visible transaction (`fetch_payee_template`, no memos) while the splits are still as the form set them, with a Clear note that lasts until a split is edited. App setting `fillFromPayee` (on the Payees page) turns it off.

**Notes.** Keep the payee out of `notes` and split memos. The transaction and schedule forms have no notes field: `TxInput.notes`/`ScheduleInput.notes` `None` leaves stored notes alone (a blank string clears them).

## Attachments

Code: `attachments.rs`, `$lib/features/transactions/attachment-utils.ts`.

The transaction form stages attachments picked before a create save in `pendingAttachments` and attaches them with `addAttachments` right after `createTransaction`; a failed attach leaves the transaction saved. Extension and count rules live in `attachment-utils.ts`, mirrored from `attachments.rs`.

Opening one (`attachments::open_preview`/`stage_preview`) writes a plaintext copy into `AppState::preview_dir` (`<app cache>/attachment-previews`). It:

- re-validates the sanitized filename's extension against the allowlist;
- hashes unsafe GUID prefixes (`preview_guid_key`);
- refuses symlink preview dirs;
- writes the copy exclusively (`create_new`, `0700`/`0600` on Unix).

Deleting the attachment removes its copies. `clear_preview_dir` sweeps the folder on startup, book switch or close and quit, keeping files younger than `PREVIEW_GRACE` for a viewer still opening them.

## Schedules

Skipped occurrences are counted in `recurring_schedules.skipped_count` and count toward `max_occurrences` like posted ones, so a skip-only schedule can complete and an edit cannot replay skipped dates.

Per-schedule options are columns:

- `auto_post` schedules are posted by `post_due_schedules`, which the layout runs once per opened book (`auto-post.ts`).
- `spread_total` treats the template amounts as a total split across `max_occurrences` by cumulative cent rounding, so the slices sum exactly and each balances.

## Reconciliation

Code: `reconcile.rs`, `$lib/features/reconcile/`.

A finished reconciliation records exactly the splits it promoted in `reconcile_batches`/`reconcile_batch_splits`, and Undo last statement reopens that batch. Splits reconciled outside Spendo (imported books) only show their last date and can't be reopened. Nothing is written until Finish.

**What counts as uncleared.** Asset accounts often have no statement (a device being depreciated), so their uncleared splits count as work, in the sidebar badge, the Overview and the Reconcile page's "needing attention", only once a batch exists for them (`reconcile::COUNTS_UNCLEARED`, `countsUncleared`). They can be reconciled either way, and every other reconcilable type always counts.

**Editing reconciled transactions.** An edit diffs the splits by `SplitInput.guid` (`plan_split_changes`): header and memo edits keep every split, its state and its batch. Only removing a split or changing its account or amounts resets it to `'n'` and drops it from its batch, which for a cleared or reconciled split needs `unreconcile` (the form asks, mirrored in `locked-splits.ts`).

## Statement files

Code: `statement_files.rs`, `$lib/features/reconcile/statement-files.ts`.

Statement files (PDF, statement CSV or a picture) live in `reconcile_statement_files`, at most `MAX_STATEMENT_FILES` per batch. They are validated through `attachments::prepare_file` with their own allowlist, mirrored in `statement-files.ts`. Backups' attachment bytes count them too.

- **Finish** takes `statementPaths` (the matched CSV by default, plus picked or dropped files), reads them before the lock and inserts them in its transaction. Its dialog lists the waiting files and can delete them.
- **The Finished statements card** lists every batch (`fetch_reconcile_statements`, files left out on an unmigrated pre-v8 book) and adds, opens (the attachment preview folder) and deletes files.
- **Undo** (also an older Spendo's) leaves a batch's files waiting on the account, because `batch_guid` is `ON DELETE SET NULL`. The next Finish adopts them, never refused over them: the cap applies to new files only.

## Statement matching

The reconcile page matches a statement CSV (picked or dropped, `useFileDrop`).

**Reading it.** `csv_detect` plus the header signature's saved preset (else the columns dialog, `statement-columns.ts`), then `parse_statement_csv` reads dated, signed rows plus an optional running balance (`CsvMapping.balanceCol`, kept by the importer's presets too). When asked, it remembers the columns in the same `csv_import_presets` row (target = this account, the importer's offset kept).

**Matching** is pure (`statement-match.ts`): exact display amount, dates at most `MATCH_WINDOW_DAYS` (3) apart, one-to-one, closest first, then augmenting paths so no match is lost. Lines after the statement date, or unmatched up to the last reconciled date, are set aside.

**Applying it.** Matches are ticked once per statement (an untick sticks), and the latest line's balance prefills the ending balance and date. Create opens `TransactionForm` with `prefill` in a dialog so unsaved ticks survive.

## Transit check

The transit check (`transit.rs`) pairs legs in the book's clearing account (book setting `transit_account`, toggled from the account page's overflow menu) with an opposite-value leg at most 14 days apart; what's left shows on that account's page.

## Prices and exchange rates

Code: `price_source.rs`, `yahoo.rs`, `ecb.rs`, `fx.rs`, `manual_prices.rs`, `prices/`.

Prices are fetched through a `PriceSource` (a history per symbol, plus a name), never taken from the source book.

**Securities** come from Yahoo; per-commodity overrides live in `symbol_overrides`. Only one candidate symbol wins per commodity (the first with a history, in derivation order).

**Exchange rates** (each book currency in the report currency) come from the ECB's euro reference rates: one download per refresh (the 90-day feed, the full history only when a rate needs older days), crosses computed through EUR. A currency counts as published only when the feed's latest day has it. Yahoo's `<FROM><TO>=X` pairs are fetched only for the rates the ECB didn't give (a currency it doesn't publish, or its feed failed).

**Origin.** Each written row records its `PriceOrigin` in `prices.source` (`yahoo`, `ecb`, `manual`; NULL = unknown, from before v6 or an older Spendo). The Prices tab of a holding shows it. `manual` is in `PriceOrigin::ALL` but never in `FETCHED`.

**Refreshing.** A refresh replaces only rows with a source in `PriceOrigin::FETCHED` or NULL. Its incremental start (`latest_dates`) counts fetched rows only, and it skips securities in `manual_price_commodities` entirely (no lookup, no error). Prices, exchange rates included, are written per commodity GUID, never resolved by mnemonic, which can repeat across namespaces.

**Manual prices** (added and edited on the Prices tab) are securities-only `prices` rows with source `manual` and guid `<commodity>-<date>-manual`: one per day, dated today at the latest, stored as an exact decimal fraction.

**Reading.** Every read that values or lists security prices goes through `prices::DAY_PRICES`, never `FROM prices` directly (exchange rates in `fx.rs` have no manual rows). It gives one row per commodity and day, by the date's first ten characters: the manual price over a fetched one, else the later time, then the later guid. The manual guid sorts after the fetched one so older readers agree.

## Investment returns

Investment returns replay lots in `lots.rs` on every request (never stored), FIFO or average cost per book setting `cost_basis_method`.

`portfolio/returns.rs::load_return_inputs` nets investment splits per (transaction, commodity), so moves between accounts aren't sales, and adds the transaction's EXPENSE splits (fees) to its trades by traded value. `cost_basis` stays net cash invested; `open_cost_basis`/`unrealized_gain`/`realized_gain` come from the lots, and XIRR uses the same fee-inclusive events.

## Dividends

Dividends (`dividends.rs`) are income transactions that touch a holding's investment account with only a zero-amount split or a share purchase (reinvestment); one with a sale or a value-only split is a gain booking, not a dividend. Transactions without investment splits count through `dividend_links` (income account → commodity, guarded on account delete like import rules).

Amounts are net of the transaction's EXPENSE splits (withholding), which are therefore not added to share cost. Dividends feed `dividends`, `total_return` and XIRR.

`/transactions/new?dividend=<commodityGuid>` prefills the dividend shape (zero split on the holding's largest account, first linked dividend account) through `TransactionForm`'s `prefill` prop.

## Realized gains

Realized gains (`/portfolio/gains`, sidebar group Investments with Portfolio) come from `portfolio::realized_gains_inner`, one row per lot a sale consumed. The CSV export (`export_realized_gains_csv`) reuses it so the file always matches the page.

## Cash flow

The cash flow report (`/reports/pnl`, `reports.rs`) sets income against expenses over a period and the one before it. In a book where an expense account has a tax role, own or inherited (`tax::tax_accounts`), it tells taxes apart from spending: `total_expenses` = `total_taxes` + `total_spending`, `tax_split` carries both trees (`None` without tax accounts) and `PnlTrendPoint.taxes` the monthly part.

`expense_rows`, `total_expenses` and net income always include taxes: the Accounts page reads them, and assigning a role must never move them.

The page then shows Income, Taxes (closing with take-home, income less taxes) and Spending (closing with net income), `?section=` opens one of them (`pnlSections` in `pnl-utils.ts`), and the savings rate is net income over take-home.

Taxes count on their post date, so an annual return falls in the year it is paid here and in the year before in the tax summary. Without tax accounts the page keeps Income against Expenses.

## Spending report

The spending report (`/reports/spending`, `spending.rs`) reuses the cash flow report's monthly buckets (exact `Units` per currency and month, converted at that month-end rate), so its total matches that report's `total_spending` to the unit. The Overview's "Spending this month" shows the same `total_spending`.

Tax accounts are left out of every figure and of the category tree; `excluded_taxes` says how much that was below the current parent, shown with a link to Cash flow's Taxes section. Opening a tax account itself (`?category=`) lists its taxes.

Categories are the children of `?category=` (default: the single expense root's children, or every root when there are several), each rolling up its descendants; a parent's own splits list as a separate `ownSplits` row.

The chart gives the eight largest their own `--series-N` hue in fixed order and folds the rest into Other (`spending-utils.ts`); never add generated hues.

## Tax summary

The tax summary (`/reports/tax?year=`, `tax.rs`) sums the year's activity per tax role (`tax_roles`, inherited by sub-accounts; income roles only on INCOME accounts, the rest on EXPENSE) from the cash flow monthly buckets, so totals match that report to the unit.

- **Settlements.** `tax_settlement` postings count for the year before (`SETTLEMENT_LAG_YEARS`): keep annual return payments and refunds in their own account, never in the withholding account.
- **Realized gains** come from `realized_gains_inner`, rounded to units from the lot replay.
- **Deductible expenses** are the EXPENSE splits of transactions carrying the book setting `tax_deductible_tag`.
- **Taxes and spending.** An expense role also moves its accounts from spending to taxes in Cash flow, Spending and the Overview (see [Cash flow](#cash-flow)); budgets and account balances ignore roles.
- **Guards.** Tax roles guard account deletion like dividend links.
- **Export.** `export_tax_summary_csv` reuses `fetch_tax_summary_inner`.

## Balance sheet

The balance sheet (`/reports/balance-sheet?asOf=&compare=month|year|yoy`, `fetch_balance_sheet`) values the account tree through a date with `accounts::accounts_as_of`: splits up to that day (still capped by the visibility window), FX via `get_fx_map(as_of)` and prices via `PriceHistory::price_as_of`, the same rule as the net worth trend. No date means "now", identical to `fetch_accounts`.

The comparison is a second valuation; rows pair by account GUID in `buildBalanceSheet`.

## Accounts tree

The accounts tree (`/accounts`, `account-tree.ts`) shows balances for balance-sheet sections, but income and expenses show this fiscal year from `fetch_pnl_report` (rolled-up rows, a missing row is zero, section totals `totalIncome`/`totalExpenses`), labelled with the range up to today. If that fetch fails they fall back to balances labelled "all time".

Parent rows count their sub-accounts' transactions (`subtreeTxCount`), and an account's type shows only where its section doesn't imply it.

## Backups

Code: `backups.rs`.

Backups are snapshots in `<app data>/backups/<stem>-<path hash>/`, named `<UTC stamp>Z_<reason>.spendo`.

- **Daily and manual** backups use chunked SQLite online page copy (`rusqlite::backup::Backup::step(256)`) on a dedicated `SQLITE_OPEN_READ_ONLY` connection under per-batch `rw.read()` so UI reads never stall. Daily ones run 20 s after a book opens, then hourly checks look for a missing one; book setting `auto_backup` turns them off, and books without transactions are skipped.
- **Safety** backups: bulk changes (CSV commit, bulk transaction edits, Clear all data, restore) call `backups::before_change`, with filesystem prep and publish outside the DB lock, and abort if it fails.
- **Retention** keeps 7 daily and 10 safety snapshots and never prunes manual ones.
- **Sizes.** `fetch_backups` also reports the folder's total bytes and the live book's attachment bytes (each snapshot carries them), both taken from the locked connection's book with the folder walk outside the lock.
- **Which book.** The snapshot's book always comes from `Connection::path()` under the lock, never `db_path`.
- **Restore** copies pages into the live connection with the SQLite backup API and bumps `book_generation`; the frontend goes through `restoreBackupFile` in `book-actions.ts`.

## Clear all data

`clear_app_db` (`settings.rs`) drops every table in the book and recreates `SCHEMA` (stamping `CURRENT_VERSION`), and bumps `book_generation` so in-flight price writes are discarded.
