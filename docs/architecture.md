# Architecture

How the app-level features work and why. The rules that apply most often are summarised in [AGENTS.md](../AGENTS.md); keep both in step.

- [Open book](#open-book)
- [Refresh after writes](#refresh-after-writes)
- [Amounts and units](#amounts-and-units)
- [Schema versions](#schema-versions)
- [Undo](#undo)
- [Device presence](#device-presence)
- [Sync conflict copies](#sync-conflict-copies)
- [Journal ignore check](#journal-ignore-check)
- [Single instance and file association](#single-instance-and-file-association)
- [Window state](#window-state)
- [Title bar](#title-bar)
- [Updates](#updates)
- [Logging](#logging)
- [Security and HTTP](#security-and-http)

## Open book

Code: `db.rs`, `book_file.rs`, `books.rs`.

One active `.spendo` book is opened in place. `Database` holds an `RwLock<DbConnections>` with one writer plus 3 pooled `SQLITE_OPEN_READ_ONLY` readers for file-backed books. `run_read_blocking` checks out a pooled reader under `rw.read()`, throttling the read-side `stat()` to 500 ms; writes and `reload_changed_book` always `stat()` immediately.

### Swapping books

Every connection swap (`run_swap_blocking`, under `rw.write()`) drops and rebuilds the reader pool and bumps `book_generation` while the DB lock is held. Long-running network writes capture the generation before fetching and abort if it changed.

### Startup

Startup creates the main window immediately and opens or migrates the remembered book on a background task gated by `AppState::startup` (`StartupGate`). Cold boot coalesces initial state through `bootstrap_session`; `OpenedBook` also carries `settings` and `bookHolder` synchronously on every open, switch and reload.

### Connection settings

- Books carry `PRAGMA application_id` (`SPENDO_APP_ID`).
- They run in rollback-journal mode (`db::use_rollback_journal`, on open and after a restore) so synced folders always hold committed data. Never switch books to WAL.
- `db::configure_connection` sets `foreign_keys = ON`, `cache_size = -32000`, `temp_store = MEMORY`, a 128-entry prepared-statement cache and a 5 s busy timeout. It leaves `mmap_size` off so synced-folder replacements never `SIGBUS`.
- Bulk writes (migrations, CSV import, bulk edits, price refresh) finish with `PRAGMA optimize;`.

### When a sync tool replaces the file

Sync tools replace the file by renaming a copy over it, which would orphan the open connection.

- `book_file.rs` records the file's identity (inode, size, mtime) per connection. `db::with_conn` (every `run_blocking`) refuses to run when it changed (`AppError::BookChanged`, kind `bookChanged`) and adopts our own writes afterwards.
- A rename-over while a command runs fails it too: SQLite refuses a write transaction started after it (`SQLITE_READONLY_DBMOVED`, mapped to `BookChanged`).
- A command that committed into the orphaned file has it copied next to the book as a `…sync-conflict-<stamp>-SPENDO…` copy (`book_file::keep_write_if_replaced`) before reporting `bookChanged`, so the banner offers the lost change.
- Swaps (`run_swap_blocking`) skip the check and re-watch the new connection, so in-place rewrites through one (restore) call `book_file::ensure_unchanged` themselves.

The frontend reopens through `reload_changed_book` (`reloadBookIfChanged` in `book-actions.ts`) on window focus and after any `bookChanged` rejection, staying on the page; `bookRevision` makes `useAsyncData` refetch.

## Refresh after writes

**Backend.** `db::with_conn` (every `run_blocking`) compares `total_changes()` around a command and, when it moved, `Database::on_write` emits `book-mutated` with `{ bookGeneration, domains }` (`db::mutation_domains`), after releasing the lock. Failed commands that touched rows are reported too (the counter includes rolled-back rows, and a command may have committed part of its work), except `bookChanged`. Swaps never are: their `OpenedBook` result carries the new summary, settings, holder and generation.

**Frontend.** `book-mutations.ts` drops events older than the session's `bookGeneration`, unions `domains` across a 50 ms burst and waits out a navigation. It then bumps `dataRevision` and the affected per-domain revisions (`accountsRevision`, `tagsRevision`, `payeesRevision`, `reconcileRevision`, `settingsRevision`), and calls `refreshSession()` unless only non-summary domains (`settings`, `reconcile`, `tags`, `payees`) changed. Every mounted `useAsyncData` and the nav badges refetch, so never call `refreshSession()` after a mutation, call `reload()` after your own writes, or pass revision props around.

**`useAsyncData`** holds fetched payloads in `$state.raw` and supports a 24-entry revision-keyed LRU `cacheKey` (cleared by `resetReadCache()` on book switch, close, reload and takeover). Post-write refetches run in the background (no `loading` while data is on screen, so nothing dims or loses focus). A page that seeds editable state from fetched data must keep what the user changed (`carryMarks` on the reconcile page).

**Reads must not write.** A command a page reads through must never write, or pages refetch in a loop. `visibility_tests::read_commands_write_nothing` runs every `fetch_`/`get_`/`search_`/`list_`/`review_`/`check_` command with writes refused, and a new one fails until it runs there or joins `NOT_BOOK_READS`.

## Amounts and units

Code: `units.rs`, `$lib/utils/units.ts`, `$lib/utils/quantity.ts`.

| Type       | One unit | Column                  | SQL expression          |
| ---------- | -------- | ----------------------- | ----------------------- |
| `Units`    | 1/10000  | `splits.value_units`    | `units::VALUE_UNITS`    |
| `Quantity` | 1/10^8   | `splits.quantity_units` | `units::QUANTITY_UNITS` |

**What is exact.** These are `Units` throughout: reconcile, account balances (tree, ledger, running balances, `balance_check`), budgets, schedule previews, report totals (cash flow buckets and trend, spending, tax summary) and split amounts (transaction and schedule inputs and details, transaction totals, CSV import rows, transit legs, sync-conflict diffs). Sum splits in SQL and compare with `is_zero()`, never an epsilon.

**Quantities.** Entered ones are capped at `Quantity::MAX_ABS` so they stay safe JS integers, and `SplitDetail.quantity` is `None` when it equals the amount.

**Conversions.**

- Imports convert to units at the boundary (`insert_split_rows`); `from_fraction` (half away from zero) is only for pre-v4 fractions.
- `utils::RAW_AMOUNT`/`QUANTITY_AMOUNT` are the same columns as `f64`, for estimates only.
- Schedule `template_json` keeps decimal JSON numbers (`units::json_decimal`) so older versions still read it.
- FX conversion (`fx::convert_units`) and market values (`Units::from_f64`) round to the nearest unit; same-currency amounts stay exact.
- Budget pacing prorates with `Units::mul_div_round` and spread slices are whole cents, both in integers; only percentages stay `f64`.

**In TypeScript.** Over IPC `Units` and `Quantity` are branded `number`s. `units.ts` has `fromUnits` to format or chart, `addUnits`/`sumUnits`, and `decimalToUnits`/`unitsToDecimal` for exact text; `quantity.ts` likewise. Formatters and `<Amount value>` take `Decimal`, which refuses a branded number, so pass `units=` or convert first. The split editor evaluates input as exact fractions and rounds once (`parseAmount`/`parseQuantity`).

## Schema versions

Code: `migrations.rs`, `schema.rs`.

A book stores its version in `PRAGMA user_version`. `schema::SCHEMA` is always the latest (`CURRENT_VERSION`) and `init_db` stamps it on new books. Every open (`books::connect_book`: open, reload, Save As, startup) migrates older books through the ordered `MIGRATIONS` (`fn(&Transaction)`), after a `beforeMigrate` snapshot, in one transaction with foreign keys off that rolls back on any failure or new `foreign_key_check` violation. Migrations run `PRAGMA optimize;` after committing. Unversioned books count as version 1 once every v1 table exists.

### Changing the schema

A schema change means, in one change:

1. a new migration with its `Breaks`;
2. the same change in `schema::SCHEMA`;
3. a frozen fixture of the old version in `src-tauri/src/migrations/fixtures/`.

Never edit a released migration. Additive ones (`Breaks::Nothing`) may only add tables, or columns that are nullable or have a default, and no constraint older writers don't know to keep, so rows an older Spendo inserts stay valid. Anything else raises the minimums.

### Compatibility with other versions

Since v5 `book_meta` holds `min_reader_version` and `min_writer_version`. Each `MIGRATIONS` entry declares what it `Breaks` for older versions (`Nothing`, `Writers` or `Readers`), the minimums follow from those declarations (`MIN_READER_VERSION`/`MIN_WRITER_VERSION`, 4/10 as of v10), and new and migrated books are stamped with them.

A book with a higher version (saved by a newer Spendo) is never migrated; `migrations::book_access` decides how it opens:

| Condition                                                           | Access                                    |
| ------------------------------------------------------------------- | ----------------------------------------- |
| `CURRENT_VERSION >= min_writer_version`                             | read-write, device presence applies       |
| only `CURRENT_VERSION >= min_reader_version`, or no minimums stored | read-only                                 |
| below `min_reader_version`                                          | refused (`AppError` of kind `validation`) |

Read-only opens go through `db::connect_book_read_only`: nothing is seeded, SQLite refuses writes (`AppError::ReadOnly`, kind `readOnly`), `backups::before_change` refuses before snapshotting and auto-post skips. `DataSummary.readOnly` shows `ReadOnlyBanner` in the layout's notice area, naming the book format needed to edit (`DataSummary.minWriterVersion`).

Restore migrates an older snapshot on a staged copy before the page copy, takes a newer one this version can write as it is, and refuses the rest.

### History

| Version | Breaks  | Change                                                                                                                   |
| ------- | ------- | ------------------------------------------------------------------------------------------------------------------------ |
| v2      | Nothing | Drops tables that only early builds used                                                                                 |
| v3      | Readers | Core tables become `STRICT` with foreign keys and `CHECK`s; budgets store `amount_cents`                                 |
| v4      | Readers | Splits store `value_units` and `quantity_units` instead of GnuCash fractions, without the `reconciled` cache             |
| v5      | Nothing | `book_meta` with the reader and writer minimums                                                                          |
| v6      | Nothing | `prices` gets a nullable `source`                                                                                        |
| v7      | Writers | `manual_price_commodities` marks securities priced by hand only                                                          |
| v8      | Nothing | `reconcile_statement_files` keeps statement files with a finished reconciliation                                         |
| v9      | Nothing | Query indexes added, the ones they subsume dropped                                                                       |
| v10     | Writers | `idx_transactions_desc_lower_guid` and the FTS5 trigram index `tx_fts` speed up description sorting and substring search |

Details worth knowing:

- **v3** covers `commodities`, `accounts`, `transactions`, `splits`, `prices`, `budgets` and `recurring_schedules`. The `CHECK`s require a valid `account_type`, `prices.value_denom > 0` and a valid `YYYY-MM-DD` at the start of `post_date`. IPC sends budget amounts as `Units`, refused below a cent. Deleting a transaction cascades to its splits; accounts, parents and commodities in use can't be deleted. The migration fixes or removes orphan rows first and logs what it changed.
- **v4** leaves `reconcile_state` as the only reconcile state. The migration rounds finer fractions half away from zero, exactly as reads did, and logs each rounded split's GUID.
- **v6** puts no `CHECK` on `source`, so later sources stay additive.
- **v7** breaks writers because a v5 refresh deletes every price in its date range whatever its source, manual prices included.
- **v9** adds `idx_prices_day_rank_desc`, `idx_accounts_commodity_guid`, `idx_reconcile_batch_splits_split`, `idx_splits_account_rec_tx`, `idx_splits_tx_account` and the partial `idx_transactions_payee_date`. It drops the duplicates `idx_transactions_post_date` and `idx_budgets_account_year`, and the narrower `idx_splits_tx_guid`, `idx_splits_account_guid` and `idx_transactions_payee`.
- **v10** keeps `tx_fts` current through `tx_fts_ids` and sync triggers on `transactions`, `splits`, `transaction_tags`, `payees` and `tags`; older writers cannot maintain it. `sql::push_tx_date_search` uses it for queries of 3 characters or more.

## Undo

Code: `undo.rs`, `$lib/features/undo/undo-actions.ts`.

**Recording.** `undo::record` runs a mutating command under a SQLite session (rusqlite's `session` feature, which builds bindgen, so libclang is a build dependency) attached to every non-FTS table (`table_filter` excludes `tx_fts*` so SQLite triggers keep `tx_fts` in sync). It pushes the inverted changeset, with a label, on the in-memory `AppState::undo` stack (50 entries, 64 MiB; a larger change isn't recorded). The stack empties whenever `book_generation` moves, so swaps, reloads, restore and Clear all data need no extra call; nothing is persisted.

Recorded today: `create_transaction` (returns only the GUID), `update_transaction` and `delete_transaction` (both return the `UndoEntry`), and `bulk_edit_transactions` (`BulkEditResult.undo`). A new undoable command wraps its `_inner` in `undo::record` and returns the entry.

**Applying.** `undo_change` (an entry's id, or the newest) applies the inverse in one transaction with foreign keys off. It aborts on any conflict (a row changed or gone since) and on any new `foreign_key_check` violation on touched tables and their FK children (`ChangesetIter` + `migrations::foreign_key_violations_in`), so it never overwrites or orphans. A refused entry is dropped, and undoing a bulk entry takes a `before_change` snapshot first.

**Frontend.** `toastUndoable` adds the Undo action (tooltip: not kept across restarts) and the layout maps Ctrl/Cmd+Z outside text fields to `undoLastChange()`; the page refreshes as after any write.

## Device presence

Code: `presence.rs`, `$lib/stores/book-holder.svelte.ts`.

While a book is open writable, each device keeps `.<file name>-presence/<device id>.json` next to it, with the id from `<app data>/device.json`, the host name, a `since` claim and a heartbeat (every 2 minutes from a background thread and on focus; stale after 10).

- `books::connect_book` asks `Presence::decide` before connecting: another device's fresh claim (the latest `since` wins) opens the book read-only and unmigrated (`db::connect_book_read_only`).
- `Presence::adopt` writes or removes our marker after every swap, close and quit.
- `reload_changed_book` also reopens when `needs_reopen` (taken over → read-only, holder gone → writable); `take_over_book` claims it now.
- The layout's notice area shows `BookHolderBanner` (`fetch_book_holder`) instead of `ReadOnlyBanner` while another device holds it.
- Book setting `device_presence` (`off`) skips all of it.

Marker I/O never fails an open. Never share one file between devices.

## Sync conflict copies

Code: `sync_conflicts.rs`, `$lib/stores/sync-conflicts.svelte.ts`.

Syncthing renames the losing version to `<stem>.sync-conflict-<YYYYMMDD>-<HHMMSS>-<device>.<ext>` next to the book. `list_sync_conflicts` finds them (called by the layout on every opened or reloaded book and on focus), and `SyncConflictBanner` shows the newest one not dismissed (localStorage `spendo-dismissed-sync-conflicts`, by path).

`/sync-conflict?file=` reviews one. `review_sync_conflict` takes a file name only (resolved next to the active book), reads the copy with `SQLITE_OPEN_READ_ONLY` outside the DB lock and diffs transactions by GUID. The copy is never migrated, so it reads only what every version has: payees from `transactions.payee_guid` or the pre-v3 `transaction_payees`, split amounts from `value_units`/`quantity_units` or the pre-v4 fractions through `from_fraction`.

Never write, merge or delete a copy; "Open that copy" is a normal book switch.

## Journal ignore check

Code: `sync_ignore.rs`, `$lib/stores/journal-ignore.svelte.ts`.

`check_journal_ignore` reads the `.stignore` nearest the book (stopping at a `.stfolder` root without one) and evaluates its patterns against `<book>-journal` like Syncthing: first match wins, `(?i)`/`(?d)`/`!` prefixes, case-folded by default on macOS. It returns a warning with the line to add only when no pattern matches; `#include`, `#escape`, unparseable globs and a negation matching the journal give none rather than a guess.

The layout checks it on the same triggers as conflict copies. `JournalIgnoreBanner` links to the README's sync section (by its heading anchor, so keep that heading); its dismissal lasts until restart. Never write the `.stignore`.

## Single instance and file association

Code: `launch.rs`.

`tauri-plugin-single-instance` is registered before every other plugin, in release builds only, so `tauri:dev` never hands over to an installed Spendo and quits.

- **Second launch.** It focuses the window and exits. A book path among its arguments (`book_arg`, resolved against the launch's directory) waits in `PendingOpen`, and the `book-open-requested` event makes the layout call `openRequestedBook` (`book-actions.ts`), which takes it with `take_pending_book_open` (also once after the bootstrap) and opens it through `openBookAt`.
- **First launch.** Its own book argument (`launch_book`, non-UTF-8 converted lossily) is requested at the end of `setup`, which then skips reopening the remembered book.
- **macOS** sends documents as `RunEvent::Opened` (`open_urls`, at launch and while running).
- Any other launch path that carries a book calls `launch::request_open`.

The `.spendo` association spans three places, which `the_file_association_agrees_across_bundle_files` keeps in step:

- `bundle.fileAssociations` (MIME `application/x-spendo`, exported UTI `com.spendo.desktop.book`);
- `spendo.desktop` (`Exec=spendo %f`, `MimeType=`);
- `packaging/linux/spendo.xml` (the shared-mime-info type, installed through the deb and AppImage `files`).

## Window state

Code: `lib.rs::window_state_plugin`.

`tauri-plugin-window-state` restores size, position and maximized state only, never decorations or visibility, which the platform configs and the title bar setting own. It reads `<app config dir>/.window-state.json`, written on a graceful quit: per device, never in the book. A saved position on no connected monitor is skipped. A second launch exits before any window exists, so it neither restores nor saves.

## Title bar

Code: `title_bar.rs`, `$lib/stores/title-bar.svelte.ts`.

macOS keeps its Overlay title bar (`tauri.macos.conf.json`). On Linux, `run` turns off `create` for the config's window and `setup` builds `main` from it (`create_main_window`, after `AppState` is managed), with the desktop's decorations unless this device chose Spendo's own bar.

The choice lives in `<app config dir>/title-bar.json` (`{"style":"native"|"custom"}`, missing or unreadable means native): per device beside `.window-state.json`, never in the book or localStorage, since Rust reads it before the window exists. So a change applies after a restart (Settings → Appearance, Linux only, with Restart now); never toggle `set_decorations` live.

`fetch_title_bar` returns the saved `style` and the `current` one the window was created with (`LaunchTitleBar`), and `TitleBar` follows `current`: `custom` keeps the drag region, double-click maximize and `WindowControls`; `native` leaves the same `h-10` row as a plain toolbar (sidebar trigger, back/forward, palette).

## Updates

Code: `updates.rs`, `$lib/stores/updates.svelte.ts`, `update-schedule.ts`, on top of `tauri-plugin-updater`.

**When it checks.** The layout runs `startAutoUpdateChecks` in the desktop shell unless app setting `autoUpdateCheck` (the About page's Updates card) is off: 15 s after startup, then a day after the last answered check (manual ones count) or an hour after a failed one. It wakes at least every 15 minutes and on focus so sleep can't stretch the timer.

**What it shows.** Background checks are quiet: they change nothing until answered and a failure only logs, so an offline check never hides a found update. A found one shows the sidebar footer's `UPDATE_NAV_ITEM` (`updateNavEntry`), linking to `/about#updates`; nothing installs without the user.

**Who installs** comes from `fetch_install_kind`, decided from the bundler's binary marker (`platform::bundle_type`):

| Install                                                                              | Kind             | What the user gets                    |
| ------------------------------------------------------------------------------------ | ---------------- | ------------------------------------- |
| deb/rpm (the AUR's `spendo-bin` is the release deb), or an unmarked binary in `/usr` | `packageManager` | "Update through your package manager" |
| A running AppImage (`APPIMAGE` set), or a macOS binary inside a `.app`               | `selfUpdate`     | Installs from the About page          |
| Anything else (dev, `--no-bundle`, extracted AppImage)                               | `unbundled`      | A link to the release                 |

Never offer `installUpdate` to anything but `selfUpdate`: the plugin replaces an AppImage for unknown bundle types.

## Logging

Code: `logging.rs`, `src/hooks.client.ts`, `$lib/utils/error-log.ts`.

`logging.rs` sends the `log` macros (and the frontend's) through `tauri-plugin-log` to `<app log dir>/spendo.log` (1 MB, four rotated files kept, UTC) and stderr; About → Logs opens the folder (`open_logs_folder`).

`src/hooks.client.ts` forwards uncaught errors, unhandled rejections and SvelteKit's `handleError` through `error-log.ts` (message and stack only, 50 per session). `@tauri-apps/plugin-log` is in `optimizeDeps.include` because the dependency scan skips the hook.

Never log amounts, payees, descriptions, notes or file contents: a book path at most.

## Security and HTTP

`src-tauri/capabilities/default.json` grants explicit, minimal permissions (including URL-scoped `opener:allow-open-url`), and `src-tauri/tauri.conf.json` sets a strict CSP (`default-src 'self'`, `script-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'`).

`reqwest` uses `gzip` with `rustls-no-provider`, and `lib.rs::run` installs the single `ring` TLS crypto provider shared with `tauri-plugin-updater` so no second TLS stack is linked.
