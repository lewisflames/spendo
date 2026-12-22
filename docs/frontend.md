# Frontend

How the shared layout and the larger screens work. The rules that apply most often are summarised in [AGENTS.md](../AGENTS.md); keep both in step.

- [Navigation](#navigation)
- [Window width and page layout](#window-width-and-page-layout)
- [Layout notices](#layout-notices)
- [Read-only books](#read-only-books)
- [Settings and the Manage pages](#settings-and-the-manage-pages)
- [Overview](#overview)
- [Transaction form](#transaction-form)
- [Account register entry](#account-register-entry)
- [Filter toolbar](#filter-toolbar)
- [Catalog reads](#catalog-reads)
- [Recent books and the logo](#recent-books-and-the-logo)

## Navigation

Sidebar groups, labels, icons, chords and palette `Go to` commands come from `$lib/features/nav/nav-items.ts`. Add pages by extending `NAV_GROUPS`, not the sidebar template. Badges come from `$lib/stores/nav.svelte.ts` (`refreshNav` runs from the layout effect, on navigation and after every write or book switch).

Resolve a nav entry's `href` with `navHref`: past 25 pathnames TypeScript can't spread a `Pathname` union over `resolve()`'s per-route arguments.

Page titles and descriptions live once in `$lib/features/nav/page-meta.ts` (`PAGE_META`) and feed `PageHeader`, `BookGate`, `<title>`, breadcrumbs and the sidebar.

`/` is home: the Overview with a book open, the welcome screen without one. Detail and form pages show `PageHeader` `breadcrumbs` instead of back buttons; secondary header actions go in `OverflowMenu`, keeping one primary action visible.

## Window width and page layout

The window is at least 900 px wide. Below 1100 px the sidebar shows icons only unless a choice is stored (`sidebarCollapsed`: `null` follows the width, `$lib/stores/sidebar.svelte.ts`); toggles go through `toggleSidebar()`.

- **Page roots** use the `page-stack` utility (`page-form` narrows create and edit pages). Density swaps `--page-padding`/`--page-gap`/`--kpi-py`/`--kpi-px`/`--row-py`/`--nav-py`.
- **Page grids** use container-query variants (`@xl:`, `@3xl:`…) against the `@container` main column, not viewport breakpoints; dialogs keep viewport variants.
- **KPI rows** use `KPI_GRID` (`$lib/components/shared/kpi-grid.ts`), a unified hairline-divided strip wrapping two-up in a narrow column.
- **Tables** keep their amounts in sight. The name or description column shrinks (`w-full max-w-0` plus `truncate` and `tooltip(…, { truncated: true })`), and low-priority columns hide below a container width (`hidden @4xl:table-cell` on the head, cells and footer). Row actions beyond the main one go in a row `OverflowMenu` (`variant="ghost"`).

## Layout notices

The layout's notices (read-only or book holder, sync conflict copy, journal ignore, in that order of severity) share one area, `LayoutNotices` (`$lib/components/layout/layout-notices.svelte`). The first shows in full and the rest wait behind a "+N more" toggle in its row, so the page title stays within the first 150 px.

Each banner keeps its own actions and dismissal and takes the toggle as its `extra` snippet. A new notice joins the layout's `notices` list rather than stacking another banner.

## Read-only books

Read-only books (`DataSummary.readOnly`, which a book another device holds has too) offer no button that only leads to a refused write: check `bookWritable()`/`readOnlyReason()` (`$lib/features/book/read-only.ts`).

- **A page's primary write action** stays visible as `WriteButton` (`$lib/components/shared/write-button.svelte`: `aria-disabled` with the reason as its `tooltip`).
- **Secondary ones** (overflow items, row actions, palette commands) are hidden.
- **Book-setting controls** are disabled.
- **Create and edit routes** pass `writes` to `BookGate`, which shows a read-only note instead of the form. Its `readOnlyContent` snippet keeps what such a page can still show, like the reconcile page's Finished statements, open only.
- `openAccountDialog()` does nothing in a read-only book.

## Settings and the Manage pages

Settings holds preferences only, one section at a time in a side rail. `SETTINGS_SECTIONS` (`$lib/features/settings/settings-sections.ts`) lists them; `/settings` opens the first and `/settings/<section>` the rest (matcher `src/params/settingsSection.ts`, so other segments 404).

Book data people edit as lists (payees, tags, import rules) gets its own page in the sidebar's Manage group, with search, pagination and a link to the matching transactions; never a Settings card.

## Overview

The Overview (`$lib/features/overview/`) reads existing commands only. Each card loads, fails and empties on its own. In order:

1. **KPI cards** show their change against the same days of last month (`KpiCard` `change`, `kpiChange`, `previousMonthToDate`; net worth against last month's end from the net worth trend).
2. **The net worth chart** beside **Accounts** (`balanceSections`: placeholders opened up, largest balances first).
3. **Budgets at risk** (`budgetsAtRisk`, ahead of pace in `text-warning-text`) beside **Upcoming** (`upcomingSchedules`: every due schedule, then the next ones; no Post or edit links in read-only books).
4. **Recent transactions**.

Reports link to each other instead of repeating content: Overview KPI cards open their report for the same period (`KpiCard` `href`), and Portfolio's Dividends card opens Realized gains.

## Transaction form

The form has a simple mode (Expense / Income / Transfer: an unsigned amount, the account and a category or a transfer's other account) and a split mode (the split editor), switched by its type tabs.

**`splits` stays the record in both.** Simple mode is a view over the two drafts (`simple-entry.ts`), writing signed amounts through with `registerSplitValue`, so guids, memos and the unreconcile check carry over.

**Which mode opens.** `readSimple` decides whether splits fit (two splits in one currency, no share count, accounts it can offer, a direction its type takes) and nothing that doesn't fit opens simple.

- New blank transactions start simple.
- Edits, duplicates and prefills resolve synchronously from `SplitDetail.accountType`, falling back to loaded account types for placeholder or incomplete drafts.
- `startMode="split"` keeps forms whose point is the split shape (dividends) in split mode.

**Replacing splits.** Anything that replaces `splits` (payee fill, a remembered description) goes through `adoptSplits`, which falls back to split mode rather than drop a split.

Attachments picked before the first save are described in [domain.md](domain.md#attachments).

## Account register entry

The account page adds transactions two ways (`$lib/features/accounts/register-entry.ts`):

- **Add transaction** opens `/transactions/new?account=<guid>` (plus `date`/`payee`/`category`/`amount` from the entry row's More…), which saves back to the account.
- **`RegisterEntryRow`**, above the register, creates two-split transactions in the account's commodity, signed like the register's Amount column (`CREDIT_NORMAL_TYPES` mirrors `utils::CREDIT_NORMAL`). Enter adds and keeps the date, Esc clears. It is hidden for placeholders, investment accounts and read-only books.

Layout shortcuts skip keys a control already handled (`defaultPrevented`), so typing into a closed account picker opens its search instead of a `g` chord.

## Filter toolbar

Lists that filter by more than a search use `FilterToolbar` (`$lib/components/shared/filter-toolbar/`): search, one date range control (bound `from`/`to`, presets in `$lib/utils/date-range-presets.ts`), then filters as `ToolbarFilter` chips (offered from one Filter menu while off), with Columns in `extra`. No floating labels; a new filter kind is one more `ToolbarFilter`, not a toolbar change.

## Catalog reads

Metadata-only pickers and dialogs read through `$lib/stores/catalog.svelte.ts`: `loadAccountList` (via the lightweight `fetch_account_list`), `loadTags` and `loadPayees`. It deduplicates in-flight reads, caches in `$state.raw` per `(bookRevision, domain revision)` (`accountsRevision`/`tagsRevision`/`payeesRevision`) and clears via `resetCatalog()` in `closeActiveBook()`.

Keep full-balance `fetch_accounts` to balance-displaying screens (`/accounts`, Overview `AccountsCard`, `/reconcile`).

## Recent books and the logo

The welcome screen's recent books live in `$lib/stores/recent-books.svelte.ts` (localStorage `spendo-recent-books`), recorded by `book-actions.ts::activateBook` and the startup `loadActiveBook`; `book_files_exist` marks missing files.

The logo source is `src-tauri/icons/app-icon.svg` (`static/favicon.svg` is the same drawing); `bun run generate-icons` rebuilds the platform icons.
