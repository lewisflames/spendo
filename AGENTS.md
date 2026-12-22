# spendo

Tauri v2 desktop app: static SvelteKit SPA (Svelte 5 runes, Tailwind v4, `@sveltejs/adapter-static`, no SSR) over a Rust (`rusqlite`) backend. Local-first personal finance manager with portable `.spendo` books. Split amounts are stored as integer units (`value_units`/`quantity_units`) with a `reconcile_state` per split.

Supported platforms are macOS and Linux. Windows is not (#43): keep `cfg` branches for other platforms compiling, but write no comment, test or code path that claims how Spendo behaves on Windows.

This file holds the rules. How each feature works, and why, is in `docs/`: read the matching section before changing a feature, and update it in the same change.

| Doc                                          | Covers                                                                                                                                         |
| -------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| [docs/architecture.md](docs/architecture.md) | Open book, refresh after writes, units, schema versions, undo, device presence, sync conflicts, launch, window and title bar, updates, logging |
| [docs/domain.md](docs/domain.md)             | Imports, transactions, tags, payees, attachments, reconciliation, prices, investments, reports, backups                                        |
| [docs/frontend.md](docs/frontend.md)         | Navigation, page layout, notices, read-only books, Settings, Overview, transaction form, register entry, catalog                               |
| [docs/testing.md](docs/testing.md)           | Playwright and smoke suites, screenshots, rule checks, CI                                                                                      |
| [docs/releasing.md](docs/releasing.md)       | Cutting a release                                                                                                                              |

## Commands

| Action          | Command                                                              |
| --------------- | -------------------------------------------------------------------- |
| Tauri dev       | `bun run tauri:dev` (generates icons first)                          |
| Dev server      | `bun run dev` (no backend, so `invoke()` calls reject)               |
| Build           | `bun run build`                                                      |
| Tauri build     | `bun run tauri:build` (generates icons first)                        |
| Type-check      | `bun run check` (app, `e2e/` mocks, `scripts/`)                      |
| Lint            | `bun run lint` (Prettier, ESLint, `scripts/check-rules.ts`)          |
| Format          | `bun run format`                                                     |
| IPC bindings    | `bun run bindings` (regenerates `src/lib/bindings.ts`)               |
| Test (frontend) | `bun run test` (vitest; colocated `*.test.ts` in `src/`, `scripts/`) |
| Test (Rust)     | `cargo test` in `src-tauri/`                                         |
| Test (UI)       | `bun run test:e2e` (Playwright; `e2e/*.spec.ts`)                     |
| Test (real app) | `bun run test:smoke` (Linux; `e2e/smoke/*.smoke.ts`)                 |
| Screenshots     | `bun run screenshots` (writes `docs/screenshots/`)                   |
| Landing page    | `cd site && bun run dev` (own package, see below)                    |

Frontend work is done when `bun run check`, `bun run lint` and `bun run test` pass. Rust work is done when `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass in `src-tauri/`. CI runs these plus the WebKit specs and the smoke suite.

Clippy, ESLint and `scripts/check-rules.ts` enforce the mechanical rules below, tests included ([the full list](docs/testing.md#rule-checks)). A deliberate exception is rare and says why where it is:

- Rust: `#[expect(clippy::…, reason = "…")]`, never `#[allow]`, so a stale one fails.
- TypeScript and Svelte: `// eslint-disable-next-line <rule> -- <reason>`.
- `check-rules.ts`: `// lint-allow(<rule>): <reason>` on or above the line where the string literal starts.

CI job ids are required by name on `main`, and the Bun version is pinned in three workflows: see [CI](docs/testing.md#ci) before changing a workflow.

## Code style

- Svelte 5 runes: `$props()`, `$derived()`, `$state()`; events as `onclick`; children via `{@render children()}`.
- Prettier: 2-space indent, single quotes, no trailing commas, print width 100, Tailwind class sorting.
- Tailwind v4 via the Vite plugin (`@import 'tailwindcss'` in `src/app.css`, no PostCSS).
- TypeScript strict; top-level `await` is allowed in components (`experimental.async`).
- Icons: Lucide, deep imports from `@lucide/svelte/icons/<kebab-name>`, never the barrel.
- `index.ts` barrels use named exports only.
- Rust: `serde` with `#[serde(rename_all = "camelCase")]` on all serialized response structs, plus `specta::Type` on every IPC input/response type and `#[specta::specta]` on every command. `Option` input fields carry `#[serde(default)]` so their TS field is optional. A `String` holding a closed set of values gets a binding-only enum via `#[specta(type = …)]` (with a test that each variant passes the Rust validation), or becomes a real serde enum (`TxSortKey`, `SortDir`, `ConflictField`).

## Architecture

### Code layout

- All backend calls go through `$lib/tauri.ts`; there is no `+server.ts` or `+page.server.ts`. `tauri-specta` generates its payload types and command functions into `src/lib/bindings.ts` (never edit; `lib.rs::specta_builder` lists the commands, `bun run bindings` rewrites the file, and the `bindings_are_current` cargo test fails when it is stale). `tauri.ts` re-exports those types, wraps every command for the `bookChanged` hook, and only hand-writes wrappers that add optional or default arguments or flatten an `input` struct. `CommandResults` maps each snake_case command to its result type.
- Routes contain only route files; page components and types live in `$lib/features/<domain>/`, domain utilities in `$lib/utils/`.
- Base components live in `$lib/components/ui/`: styled bits-ui wrappers and plain markup that pass unknown props on to their element. They started as shadcn-svelte copies, but no CLI manages them: edit them like any other code, and adapt a new one by hand. Composed components go in `$lib/components/layout/` and `$lib/components/shared/`. `cn()` comes from `$lib/utils.ts`.
- Stores are `.svelte.ts` modules using `$state()` wrapped in `{ value }`: every store, including scalar flags.
- Larger Rust domains live in split module directories: `transactions/`, `portfolio/`, `prices/`, `schedules/` and `csv_import/`. The current schema DDL lives in `schema.rs` (`schema::SCHEMA`).

### App-level features

Details in [docs/architecture.md](docs/architecture.md).

- **Open book** (`db.rs`, `book_file.rs`): one writer plus pooled read-only readers on a book opened in place. Never switch books to WAL. Connection swaps go through `run_swap_blocking`, which bumps `book_generation`; long-running network writes capture the generation before fetching and abort if it changed. In-place rewrites through a swap call `book_file::ensure_unchanged` themselves.
- **Refresh after writes**: writes emit `book-mutated` and every mounted `useAsyncData` refetches, so never call `refreshSession()` after a mutation, call `reload()` after your own writes, or pass revision props around. A page that seeds editable state from fetched data must keep what the user changed. A command a page reads through must never write; a new one joins `visibility_tests::read_commands_write_nothing` or `NOT_BOOK_READS`.
- **Schema versions** (`migrations.rs`): a schema change means a new migration with its `Breaks`, the same change in `schema::SCHEMA` and a frozen fixture of the old version in `src-tauri/src/migrations/fixtures/`. Never edit a released migration. `Breaks::Nothing` may only add tables, or columns that are nullable or have a default, with no constraint older writers don't know to keep.
- **Undo** (`undo.rs`): a new undoable command wraps its `_inner` in `undo::record` and returns the entry.
- **Device presence** (`presence.rs`): one marker file per device, never shared between devices. Marker I/O never fails an open.
- **Sync conflict copies** (`sync_conflicts.rs`) and the **journal ignore check** (`sync_ignore.rs`): never write, merge or delete a copy, and never write the `.stignore`.
- **Single instance** (`launch.rs`): any launch path that carries a book calls `launch::request_open`.
- **Window state and title bar** (`title_bar.rs`): stored per device, never in the book. Never toggle `set_decorations` live.
- **Updates** (`updates.rs`): never offer `installUpdate` to anything but `selfUpdate`.

## Data and imports

Details in [docs/domain.md](docs/domain.md).

- **Exports**: any export or download target goes through `AppState::ensure_not_active_book`; writing an export onto the live `.spendo` file would truncate it.
- **Prices**: every read that values or lists security prices goes through `prices::DAY_PRICES`, never `FROM prices` directly. Write prices per commodity GUID, never resolved by mnemonic. A refresh replaces only rows whose source is in `PriceOrigin::FETCHED` or NULL, so manual prices survive.
- **Reconciliation**: nothing is written until Finish. Editing a transaction keeps each split's state by `SplitInput.guid`; removing a cleared or reconciled split, or changing its account or amounts, needs `unreconcile`.
- **Backups**: bulk changes call `backups::before_change` and abort if it fails. A snapshot's book comes from `Connection::path()` under the lock, never `db_path`. Retention never prunes manual backups.
- **Bulk edits** are refused when the matching count changed, and actions that rewrite splits skip cleared and reconciled ones.
- **Reports** share their cores so totals match to the unit: reuse `portfolio::realized_gains_inner`, the cash flow monthly buckets and `fetch_tax_summary_inner` (CSV exports too) instead of recomputing. Expense accounts with a tax role are taxes, not spending (`tax::tax_accounts`): spending figures read `total_spending`, while `total_expenses` and net income keep including taxes. Lots are replayed on every request, never stored.
- **Optional inputs**: `None` in `TxInput.tags`, `TxInput.payee` or `TxInput.notes` leaves the stored value alone. Keep the payee out of `notes` and split memos.
- **Account deletion** is guarded by import rules, dividend links and tax roles.
- **Attachments**: `attachments.rs` owns the extension and count rules; `attachment-utils.ts` mirrors them.

## Backend conventions

### Commands and locking

- Every DB-touching command runs through `db::run_read_blocking` (read-only commands, using the pooled readers) or `db::run_blocking` (writes); never lock a connection directly inside an `async fn`. Book switching uses the mutable counterpart `db::run_swap_blocking`.
- Non-DB file I/O goes through `db::run_io(…)`. Read import and CSV files before `run_blocking` so the DB lock is never held during disk I/O.
- Private cores follow `<command>_inner(conn, …)`; both they and the thin command wrappers return `Result<T, AppError>` (`NotFound`/`Validation`/`Io`/`Db`/`Internal`/`BookChanged`/`ReadOnly`). `AppError` crosses IPC as `{ kind, message }` (`BackendError` in `tauri.ts`).
- Use `db::with_tx_err(conn, || …)` instead of manual `BEGIN`/`COMMIT`/`ROLLBACK` (RAII rollback on drop).
- Lock `AppState` mutexes with `db::lock` (recovers a poisoned lock), never `.lock()?`. Release builds unwind: `run_blocking`/`run_swap_blocking` catch a closure's panic, roll back a transaction it left open, log it with the command name and return `Internal`, so later commands keep working.

### Errors and logging

- Never match SQLite errors by message text: `DbError` carries the extended code (`is_foreign_key()`).
- Read helpers tolerate only `QueryReturnedNoRows` (`.optional()`); never swallow DB failures with `.ok()` or `unwrap_or_default()`.
- Diagnostics go through the `log` macros, never `eprintln!`. Never log amounts, payees, descriptions, notes or file contents: a book path at most.

### Queries

- **Visibility window**: future-dated transactions are excluded from every "current state" query, details included, via `utils::VISIBLE_TX_FILTER` (`WhereBuilder::visible()` in dynamic queries, or `utils::VISIBLE_NOW_EXPR` when the bound is an expression). Never hand-write the predicate or net worth, cash flow and budgets diverge. The window is local-timezone (`date('now','localtime','+1 day')`), matching `todayStr()` and `chrono::Local`; timestamps stay UTC.
- `visibility_tests.rs` runs every current-state command with probe transactions dated tomorrow (must change nothing) and today (must change every snapshot). A new command fails `every_command_is_classified` until it joins `COVERED` (with a snapshot) or one of the other lists.
- Validate `YYYY-MM-DD` inputs with `utils::validate_iso_date` before SQL `date()` math: malformed values return NULL and silently zero comparisons.
- Recursive account-tree CTEs use `UNION` (not `UNION ALL`) so a corrupt `parent_guid` cycle terminates.
- Reuse `utils::RAW_AMOUNT`/`QUANTITY_AMOUNT`/`signed_amount_expr`, `sql::push_tx_date_search` and `sql::WhereBuilder` (auto-numbered `?N`, `param_offset` reserves leading indices) for dynamic WHERE clauses. Chunk `IN (…)` GUID lists with `sql::MAX_IN_PARAMS`, batch per-row lookups, and escape search input with `utils::escape_like` + `ESCAPE '\'`.
- Clamp client pagination at the boundary (`utils::clamp_page_size`/`clamp_page`) and compute totals with `utils::total_pages`.

### Amounts

Amounts are exact integers, never floats: `units::Units` (1/10000, `splits.value_units`) and `units::Quantity` (1/10^8, `splits.quantity_units`). Details and conversions: [Amounts and units](docs/architecture.md#amounts-and-units).

- Sum splits with `units::VALUE_UNITS`/`QUANTITY_UNITS` in SQL and compare with `is_zero()`, never an epsilon.
- `utils::RAW_AMOUNT`/`QUANTITY_AMOUNT` are the same columns as `f64`, for estimates only. `from_fraction` is only for pre-v4 fractions.
- Prorate and split amounts in integers (`Units::mul_div_round`); only percentages stay `f64`.
- Over IPC they are branded `number`s: convert with `$lib/utils/units.ts` and `$lib/utils/quantity.ts` (`fromUnits`, `addUnits`/`sumUnits`, `decimalToUnits`/`unitsToDecimal`). Formatters and `<Amount value>` refuse a branded number, so pass `units=` or convert first.

### Security and HTTP

- Keep permissions in `src-tauri/capabilities/default.json` explicit and minimal, and the CSP in `src-tauri/tauri.conf.json` strict.
- Link one TLS stack: `reqwest` uses `rustls-no-provider` with the `ring` provider that `lib.rs::run` installs, shared with `tauri-plugin-updater`.

## Frontend conventions

Details of the shared layout and the larger screens in [docs/frontend.md](docs/frontend.md).

### Data and state

- Command failures reject with `BackendError` (`{ kind, message }`): show text via `errMsg(e, fallback)` and branch on `errKind(e)`/`useAsyncData().errorKind` (e.g. `'notFound'` → `EmptyState`), never on message text.
- Every book switch (open, new, save as, close, copy path) goes through `$lib/features/book/book-actions.ts`, and book-scoped transfers (CSV wizard link, full-book CSV exports) through `$lib/features/book/import-export-actions.ts`; never re-implement these dialogs or session updates.
- Metadata-only pickers and dialogs read through `$lib/stores/catalog.svelte.ts` (`loadAccountList`, `loadTags`, `loadPayees`). Keep full-balance `fetch_accounts` to balance-displaying screens.
- URL state composes factories from `use-url-params.svelte.ts` (`pageParam`, `debouncedSearchParam`, `dateParam`, `guidParam`, `yearParam`); free-form specs only when none fits. Search inputs debounce through `useDebouncedSearch`, and table sort state uses `useTableSort<K>(defaults, descFirst)` from `$lib/hooks/`.
- localStorage keys are stable and unversioned (e.g. `spendo-settings`, `cols:budgets`): no `:v2` suffixes or legacy branches; drop unknown or invalid stored values instead. A stored selection always wins: new default columns appear only with no stored state or after "Reset to default".
- Dates parse through `parseLocalDate` (date-only strings are local, not UTC); counts use `plural(n, 'word')`; ranges use `formatDateRange`.

### Pages and navigation

- Add pages by extending `NAV_GROUPS` (`$lib/features/nav/nav-items.ts`), not the sidebar template, and resolve a nav entry's `href` with `navHref`. Titles and descriptions live once in `PAGE_META` (`page-meta.ts`).
- Copy is sentence case, plain and short (warmth only in empty states); descriptions carry no trailing period.
- Page roots use `page-stack` (`page-form` on create and edit pages). Page grids use container-query variants (`@xl:`, `@3xl:`…), not viewport breakpoints; dialogs keep viewport variants.
- Detail and form pages show `PageHeader` `breadcrumbs` instead of back buttons. Keep one primary action visible; secondary header actions go in `OverflowMenu`.
- Row-click navigation goes through `$lib/utils/navigation.ts` (`handleRowClick(e, go)` + `openTransaction`/`openAccount`/`openHolding`/`openBudget`); keep real `<a>` elements for keyboard and middle-click.
- Settings holds preferences only. Book data people edit as lists gets its own page in the sidebar's Manage group, never a Settings card.
- Reports link to each other instead of repeating content.
- A new layout notice joins the layout's `notices` list (`LayoutNotices`) rather than stacking another banner.
- Read-only books offer no button that only leads to a refused write: check `bookWritable()`/`readOnlyReason()`. A page's primary write action is a `WriteButton`, secondary ones are hidden, book-setting controls are disabled, and create and edit routes pass `writes` to `BookGate`.

### Tables, lists and forms

- A table keeps its amounts in sight: its name or description column shrinks and truncates, and low-priority columns hide below a container width. Row actions beyond the main one go in a row `OverflowMenu`. KPI rows use `KPI_GRID`.
- Lists that filter by more than a search use `FilterToolbar`; a new filter kind is one more `ToolbarFilter`, not a toolbar change.
- Unsaved-edit prompts go through `useUnsavedGuard` (`$lib/hooks/use-unsaved-guard.svelte.ts`, `'discard'` and `'save-or-discard'` modes) paired with `DiscardChangesDialog` (`$lib/components/shared/discard-changes-dialog.svelte`), as in `TransactionForm`, `ScheduleForm` and Reconcile.
- Dialog form reset uses `useDialogReset(() => open, sync)` (bits-ui never fires `onOpenChange` for programmatic `bind:open`). Create and edit footers use `<SaveFooter>`, inline two-step deletes use `InlineDeleteConfirm` (`$lib/components/shared/inline-delete-confirm.svelte`), and selects display their chosen label with `Select.Value` (`$lib/components/ui/select/index.ts`) rather than importing `bits-ui` directly.
- In the transaction form `splits` is the record in simple and split mode alike. Anything that replaces `splits` goes through `adoptSplits`, which falls back to split mode rather than drop a split.
- Hints use the delegated `tooltip` attachment (`$lib/attachments/tooltip.ts`: one document-level listener + `WeakMap`, `{@attach tooltip('…')}`; `{ truncated: true }` for cut-off text), never native `title`.

### Amounts and colour

- Money values render through `<Amount>` (`$lib/components/shared/amount.svelte`: tabular digits, no wrap, -0 clamped, optional `tone`; pass `units` for a `Units` value, `value` for a decimal); amount table cells are just `text-right` around it.
- Colour only results: net income, gains and losses, variances, over or under budget (`<Amount tone>`, `KpiCard tone="result"`, `resultColor`). Balances, totals, income, spending and transaction amounts stay neutral, whatever their sign. `KpiCard` takes no colour class.
- A coloured amount always carries its sign (`tone` and `tone="result"` add the `+`; elsewhere `withSign`/`formatSigned…`), zero stays uncoloured, and no amount prints negative without its minus: a column or label that carries the direction (transaction splits' From/To, "Return refund") shows the magnitude instead.
- Something to look at that isn't a loss uses `text-warning-text` (spending ahead of a budget's pace, an unreconciled difference: `tone="status"`), never `--warning`, which is for icons, fills and charts.
- Spending chart colours are the fixed `--series-N` hues; never add generated ones.

## Testing

Details in [docs/testing.md](docs/testing.md); read it before adding or fixing a spec.

- Specs stub IPC with `mockBackend(page, { command: result })` from `e2e/fixtures.ts`; unmocked commands reject.
- CI runs the specs in WebKit only. Where Playwright's WebKit doesn't start (Arch), run `bun run test:e2e --project=chromium`. Fix a WebKit failure in the app; only an engine or Playwright build difference gets `test.skip`/`test.fixme` on `browserName`, with the reason.
- A new route joins `ROUTES` (`e2e/routes.ts`), or `EXCLUDED` with a reason; a new dialog worth checking joins its page's `views`. Every page must fit the 900×600 minimum window without scrolling sideways and keep CLS ≤ 0.02.
- Text needs 4.5:1 contrast on every surface it sits on (aim for 4.6).
- Never point the smoke suite at a real book: it would migrate it. Test-only hooks go in `src-tauri/src/smoke.rs` and nowhere else. Wait on conditions, never sleep.
- A new command needs a demo answer in `DEMO_BOOK` (`e2e/screenshots/demo-book.ts`) or a place in `OffScreen`, or `bun run check` fails. Regenerate screenshots before a release, not after every UI change.

## Landing page

`site/` is a separate SvelteKit package for the GitHub Pages site (`lewisflames.github.io/spendo`): prerendered, no client JS (`csr = false`), its own `package.json`/`bun.lock` and `bun run check`, ignored by the root ESLint. The download links are resolved from the latest GitHub release at build time (`site/src/lib/release.ts`), falling back to the releases page. `.github/workflows/pages.yml` deploys on pushes to `main` touching `site/**`, `docs/screenshots/**` or the logo, and after every successful release workflow; the logo comes from `src-tauri/icons/app-icon.svg` via the `$icon` alias.

## Naming glossary (do not invent synonyms)

- `guid: string` = stable entity id (accounts, transactions, commodities). `id: number` is only the autoincrement config row key (`import_rules.id`).
- `commodity` = DB row (security/currency), `holding` = aggregated position for one commodity, `symbol` = Yahoo ticker override, `mnemonic` = display code. Route `portfolio/[holding]` holds a `commodityGuid`.
- IPC args are single `camelCase` keys in TS mapping to `snake_case` in Rust via `#[tauri::command]`; prefer one `Input` struct with `rename_all = "camelCase"` for new commands.
- Account types reach the UI only through `accountTypeLabel()` (`$lib/features/accounts/account-types.ts`): Asset, Bank, Cash, Stock, Mutual fund, Fund, Currency, Receivable, Liability, Credit card, Payable, Income, Expense, Equity, Trading. The raw enum (`BANK`) stays in data, IPC and CSV files.
- The income and expense report is "Cash flow" in every piece of copy (never "P&L"); code, routes and settings keep `pnl`. Its current-minus-previous amount is "Difference", its percentage "Change". "Expenses" include taxes, "Spending" doesn't; "Take-home" is income less taxes.
