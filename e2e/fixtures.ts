import type { Page } from '@playwright/test';
import type { CommandResults } from '../src/lib/tauri';
import { ZERO_UNITS } from '../src/lib/utils/units';

/**
 * Canned command results keyed by command name, typed against the generated
 * bindings so a renamed Rust field breaks `bun run check`. Values must be
 * JSON-serializable.
 */
export type BackendMocks = { [K in keyof CommandResults]?: CommandResults[K] };

const DEFAULT_TITLE_BAR: CommandResults['fetch_title_bar'] = {
  configurable: true,
  style: 'native',
  current: 'native'
};

/** Answers every session needs: the layout checks the book file on focus,
 * looks for sync conflict copies next to it, reads its `.stignore` and, in
 * the desktop shell, takes a book another launch handed over and asks how
 * this install updates and which title bar the window has. */
const DEFAULT_MOCKS: BackendMocks = {
  reload_changed_book: null,
  list_sync_conflicts: [],
  check_journal_ignore: null,
  fetch_book_holder: null,
  take_pending_book_open: null,
  fetch_install_kind: 'selfUpdate',
  fetch_title_bar: DEFAULT_TITLE_BAR
};

/**
 * Derive a coherent `bootstrap_session` answer from the existing per-command
 * mocks whenever a spec doesn't supply `bootstrap_session` explicitly.
 */
function synthesizeBootstrapSession(merged: BackendMocks): CommandResults['bootstrap_session'] {
  const home = merged.fetch_home_data;
  const summary = home?.summary ?? null;
  const activeBookPath = merged.fetch_active_book
    ? merged.fetch_active_book.path
    : summary
      ? '/tmp/test.spendo'
      : null;
  const hasBook = summary !== null && activeBookPath !== null;
  return {
    hasData: hasBook ? (home?.hasData ?? false) : false,
    bookGeneration: home?.bookGeneration ?? 0,
    summary: hasBook ? summary : null,
    activeBookPath: hasBook ? activeBookPath : null,
    bookSettings: hasBook ? (merged.get_book_settings ?? bookSettings()) : null,
    navBadges: hasBook
      ? (merged.fetch_nav_badges ?? { dueSchedules: 0, unclearedTransactions: 0 })
      : null,
    bookHolder: hasBook ? (merged.fetch_book_holder ?? null) : null,
    titleBar: merged.fetch_title_bar ?? DEFAULT_TITLE_BAR,
    pendingBookOpen: merged.take_pending_book_open ?? null
  };
}

export type BackendDelays = Partial<Record<keyof CommandResults, number>> & {
  /** Fallback delay (ms) applied to non-plugin commands not listed explicitly. */
  defaultMs?: number;
};

export interface MockBackendOptions {
  /** Artificial IPC delays (ms) to simulate staggered real-world backend resolution. */
  delays?: BackendDelays;
}

/**
 * Stub the Tauri IPC bridge before the app boots. Mocked commands resolve with
 * their value; anything else rejects with a `BackendError` naming the command,
 * so a spec fails loudly instead of hanging on a missing backend. Some callers
 * swallow that rejection, so the names are also kept for `unmockedCommands`.
 * `plugins` answers Tauri plugin commands, which have no generated types.
 */
export async function mockBackend(
  page: Page,
  mocks: BackendMocks,
  plugins: Record<string, unknown> = {},
  options: MockBackendOptions = {}
): Promise<void> {
  const mergedMocks: BackendMocks = { ...DEFAULT_MOCKS, ...mocks };
  if (mergedMocks.bootstrap_session === undefined) {
    mergedMocks.bootstrap_session = synthesizeBootstrapSession(mergedMocks);
  }
  await page.addInitScript(
    ({
      mocks,
      plugins,
      delays
    }: {
      mocks: BackendMocks;
      plugins: Record<string, unknown>;
      delays?: BackendDelays;
    }) => {
      const unmocked: string[] = [];
      const callbacks = new Map<number, (data: unknown) => void>();
      let nextId = 1;
      Object.assign(window, {
        __unmocked: unmocked,
        __TAURI_INTERNALS__: {
          metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
          invoke: async (cmd: string) => {
            if (delays) {
              const delayMs = Object.hasOwn(delays, cmd)
                ? delays[cmd as keyof CommandResults]
                : !cmd.startsWith('plugin:')
                  ? delays.defaultMs
                  : 0;
              if (typeof delayMs === 'number' && delayMs > 0) {
                await new Promise((resolve) => setTimeout(resolve, delayMs));
              }
            }
            if (Object.hasOwn(mocks, cmd)) return structuredClone(mocks[cmd as keyof BackendMocks]);
            if (Object.hasOwn(plugins, cmd)) return structuredClone(plugins[cmd]);
            if (!cmd.startsWith('plugin:')) unmocked.push(cmd);
            throw { kind: 'internal', message: `unmocked command: ${cmd}` };
          },
          transformCallback: (cb: (data: unknown) => void) => {
            const id = nextId++;
            callbacks.set(id, cb);
            return id;
          },
          unregisterCallback: (id: number) => callbacks.delete(id),
          runCallback: (id: number, data: unknown) => callbacks.get(id)?.(data)
        },
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} }
      });
    },
    { mocks: mergedMocks, plugins, delays: options.delays }
  );
}

/** Commands the page called since it loaded that `mockBackend` had no answer for
 * (Tauri plugin commands aside, which a plain browser never answers). */
export function unmockedCommands(page: Page): Promise<string[]> {
  return page.evaluate(() => (window as unknown as { __unmocked: string[] }).__unmocked);
}

/** Mocks for a session with no book open (the welcome screen). */
export const NO_BOOK: BackendMocks = {
  fetch_home_data: { hasData: false, bookGeneration: 0, summary: null },
  fetch_active_book: { path: null }
};

export { expect, test } from '@playwright/test';

type AccountsResult = NonNullable<BackendMocks['fetch_accounts']>;

/** `fetch_accounts` result: the given fields over an empty, balanced book. */
export const accountsResult = (fields: Partial<AccountsResult>): AccountsResult => ({
  trees: [],
  byType: {},
  totalAccounts: 0,
  reportCurrency: 'EUR',
  retainedEarnings: ZERO_UNITS,
  unrealizedGains: ZERO_UNITS,
  balanceCheck: ZERO_UNITS,
  missingFx: [],
  missingPrices: [],
  ...fields
});

type AccountListResult = NonNullable<BackendMocks['fetch_account_list']>;

/** `fetch_account_list` result: the given fields over an empty account list. */
export const accountListResult = (fields: Partial<AccountListResult> = {}): AccountListResult => ({
  trees: [],
  totalAccounts: 0,
  ...fields
});

type ProfitLossReport = NonNullable<BackendMocks['fetch_pnl_report']>;

/** `fetch_pnl_report` result: the given fields over an empty report. */
export const pnlReport = (fields: Partial<ProfitLossReport> = {}): ProfitLossReport => ({
  dateFrom: '2024-01-01',
  dateTo: '2024-01-31',
  prevDateFrom: '2023-12-01',
  prevDateTo: '2023-12-31',
  reportCurrency: 'EUR',
  incomeRows: [],
  incomeRootGuid: null,
  totalIncome: ZERO_UNITS,
  totalIncomePrev: ZERO_UNITS,
  expenseRows: [],
  expenseRootGuid: null,
  totalExpenses: ZERO_UNITS,
  totalExpensesPrev: ZERO_UNITS,
  totalTaxes: ZERO_UNITS,
  totalTaxesPrev: ZERO_UNITS,
  totalSpending: ZERO_UNITS,
  totalSpendingPrev: ZERO_UNITS,
  taxSplit: null,
  netIncome: ZERO_UNITS,
  netIncomePrev: ZERO_UNITS,
  netIncomeChangePct: null,
  missingFx: [],
  ...fields
});

type BookSettings = NonNullable<BackendMocks['get_book_settings']>;

/** `get_book_settings` result: the given fields over the backend defaults. */
export const bookSettings = (fields: Partial<BookSettings> = {}): BookSettings => ({
  fiscalYearStartMonth: 1,
  defaultPnlPeriod: 'last_12_months',
  priceAutoRefresh: 'off',
  exportCsvDelimiter: ',',
  exportDateFormat: 'iso',
  autoBackup: 'daily',
  transitAccount: '',
  costBasisMethod: 'fifo',
  taxDeductibleTag: '',
  devicePresence: 'on',
  ...fields
});
