import type { Locator, Page } from '@playwright/test';
import { DEMO, DEMO_PAGES, DEMO_READ_ONLY } from './demo-pages';
import { type BackendMocks, expect, mockBackend, NO_BOOK, unmockedCommands } from './fixtures';
import { TODAY, transactionsFor } from './screenshots/demo-book';

/**
 * Every route with the pages that stand for it, shared by the specs that visit
 * them all (accessibility, window widths).
 */

/** A dialog, menu or wizard step, checked on its own once it's open. */
export interface View {
  name: string;
  /** Opens it from the page and returns the element to check. */
  open: (page: Page) => Promise<Locator>;
  /** How to leave it again; Escape unless given. `false` keeps it open. */
  close?: false;
}

export interface Visit {
  name: string;
  url: string;
  /** Only there once the page shows its data. */
  ready: (page: Page) => Locator;
  mocks?: BackendMocks;
  /** Answers for Tauri plugin commands, which aren't in `CommandResults`. */
  plugins?: Record<string, unknown>;
  localStorage?: Record<string, unknown>;
  views?: View[];
}

export const heading = (name: string | RegExp) => (page: Page) =>
  page.getByRole('heading', { name, level: 1 });

export const dialog = (name: string | RegExp, trigger: (page: Page) => Promise<void>): View => ({
  name: `dialog ${String(name)}`,
  open: async (page) => {
    await trigger(page);
    return page.getByRole('dialog', { name });
  }
});

export const button = (name: string | RegExp) => (page: Page) =>
  page.getByRole('button', { name }).first().click();

export const menuItem = (name: string) => async (page: Page) => {
  await page.getByRole('button', { name: 'More actions' }).first().click();
  await page.getByRole('menuitem', { name }).click();
};

/** A settings section's card, by its title. */
export const cardTitle = (title: string) => (page: Page) =>
  page.locator('[data-slot="card-title"]', { hasText: title }).first();

export const openPalette = async (page: Page) => {
  await page.keyboard.press('ControlOrMeta+k');
  await page.getByPlaceholder('Search or jump to…').fill('groceries');
  await expect(page.getByRole('option', { name: /Weekly groceries/ })).toBeVisible();
  return page.locator('[data-command-root]');
};

/** Each route's id, as in `src/routes`, with the pages that stand for it. */
export const ROUTES: Record<string, Visit[]> = {
  '/': [
    {
      name: 'overview',
      url: '/',
      ready: (page) => page.getByRole('link', { name: 'Weekly groceries' }).first(),
      mocks: { fetch_transactions: transactionsFor(8) },
      views: [
        dialog('Keyboard shortcuts', (page) => page.keyboard.press('?')),
        { name: 'command palette', open: openPalette, close: false }
      ]
    },
    {
      name: 'welcome',
      url: '/',
      ready: (page) => page.getByText('Household'),
      mocks: { ...NO_BOOK, book_files_exist: [true, false] },
      localStorage: {
        'spendo-recent-books': [
          { path: '/home/alex/Documents/Household.spendo', openedAt: 1792000000 },
          { path: '/home/alex/Documents/Old flat.spendo', openedAt: 1760000000 }
        ]
      }
    },
    {
      name: 'overview, read-only with a collapsed sidebar',
      url: '/',
      ready: (page) => page.getByText(/A newer Spendo saved this book/),
      mocks: { ...DEMO_READ_ONLY, fetch_transactions: transactionsFor(8) },
      localStorage: { 'spendo-settings': { sidebarCollapsed: true } },
      views: [
        {
          name: 'every notice',
          open: async (page) => {
            await page.getByRole('button', { name: '+2 more' }).click();
            await expect(page.getByText(/A conflicting copy from/)).toBeVisible();
            return page.locator('#layout-notices');
          },
          close: false
        }
      ]
    }
  ],
  '/about': [{ name: 'about', url: '/about', ready: heading('About') }],
  '/accounts': [
    {
      name: 'accounts',
      url: '/accounts',
      ready: (page) => page.getByRole('cell', { name: 'Assets' }),
      views: [dialog('New account', button('New account'))]
    }
  ],
  '/accounts/[guid]': [
    {
      name: 'account',
      url: `/accounts/${DEMO.account}`,
      ready: (page) => page.getByRole('link', { name: 'Home and car insurance' }),
      mocks: {
        get_book_settings: { ...DEMO_PAGES.get_book_settings, transitAccount: DEMO.account }
      },
      views: [
        dialog('Edit account', button('Edit')),
        {
          name: 'charts',
          open: async (page) => {
            await page.getByRole('button', { name: 'Show charts' }).click();
            await expect(page.getByText('Balance over time')).toBeVisible();
            return page.locator('#main-content');
          },
          close: false
        },
        {
          name: 'unmatched transfers',
          open: async (page) => {
            await page.getByRole('button', { name: 'Show open legs' }).click();
            await expect(page.getByRole('cell', { name: 'Transfer to savings' })).toBeVisible();
            return page.locator('#main-content');
          },
          close: false
        }
      ]
    }
  ],
  '/budgets': [
    {
      name: 'budgets',
      url: '/budgets',
      ready: (page) => page.getByRole('link', { name: 'Groceries' }),
      views: [dialog('New budget', button('New budget'))]
    }
  ],
  '/budgets/[accountGuid]': [
    {
      name: 'budget',
      url: `/budgets/${DEMO.budgetAccount}`,
      ready: (page) => page.getByRole('cell', { name: 'October' }),
      views: [dialog('Edit budget', button('Edit budget'))]
    }
  ],
  '/import-rules': [
    {
      name: 'import rules',
      url: '/import-rules',
      ready: (page) => page.getByText('GREENS'),
      views: [dialog('New import rule', button('Add rule'))]
    }
  ],
  '/import/csv': [
    {
      name: 'CSV import',
      url: '/import/csv',
      ready: (page) => page.getByText('Bring in a bank file'),
      plugins: {
        'plugin:dialog|open': '/home/alex/Downloads/october.csv',
        'plugin:path|basename': 'october.csv'
      },
      views: [
        {
          name: 'mapping step',
          open: async (page) => {
            await page.getByRole('button', { name: 'Choose CSV file' }).click();
            await expect(page.getByLabel('Date column')).toBeVisible();
            return page.locator('#main-content');
          },
          close: false
        },
        {
          name: 'preview step',
          open: async (page) => {
            await page.getByRole('button', { name: 'Preview' }).click();
            await expect(page.getByText('Check it before it counts')).toBeVisible();
            return page.locator('#main-content');
          },
          close: false
        }
      ]
    }
  ],
  '/payees': [
    {
      name: 'payees',
      url: '/payees',
      ready: (page) => page.getByRole('link', { name: 'Northwind Studio' })
    }
  ],
  '/portfolio': [
    {
      name: 'portfolio',
      url: '/portfolio',
      ready: (page) => page.getByRole('link', { name: /VWRL/ }).first(),
      views: [dialog('Allocation targets', button('Edit targets'))]
    }
  ],
  '/portfolio/[holding]': [
    {
      name: 'holding',
      url: `/portfolio/${DEMO.holding}`,
      ready: (page) => page.getByRole('cell', { name: 'Monthly investment' }),
      views: [
        dialog(/Which Yahoo symbol/, menuItem('Edit Yahoo symbol')),
        dialog(/Dividend accounts for/, menuItem('Dividend accounts')),
        ...['Lots', 'Dividends', 'Prices'].map((name): View => ({
          name: `${name} tab`,
          open: async (page) => {
            await page.getByRole('tab', { name }).click();
            return page.getByRole('tabpanel', { name });
          },
          close: false
        })),
        dialog('Add price', button('Add price')),
        dialog('Edit price', button(/^Edit price for/))
      ]
    }
  ],
  '/portfolio/gains': [
    {
      name: 'realized gains',
      url: '/portfolio/gains',
      ready: (page) => page.getByRole('link', { name: /AGGH|Aggregate/ })
    }
  ],
  '/reconcile': [
    {
      name: 'reconcile accounts',
      url: '/reconcile',
      ready: (page) => page.getByRole('link', { name: 'Checking' })
    }
  ],
  '/reconcile/[guid]': [
    {
      name: 'reconcile',
      url: `/reconcile/${DEMO.account}`,
      ready: (page) => page.getByRole('checkbox', { name: 'Mark Salary cleared' }),
      plugins: { 'plugin:dialog|open': '/home/alex/Downloads/october.csv' },
      views: [
        dialog(/Undo last reconciliation/, menuItem('Undo last statement')),
        {
          name: 'statement match',
          open: async (page) => {
            await page.getByRole('button', { name: 'Match a statement CSV' }).click();
            return page.getByRole('region', { name: 'Statement match' });
          },
          close: false
        },
        dialog('Statement columns', button('Columns')),
        dialog('Create from the statement', button('Create CORNER BAKERY'))
      ]
    }
  ],
  '/reports/balance-sheet': [
    {
      name: 'balance sheet',
      url: '/reports/balance-sheet?compare=month',
      ready: (page) => page.getByRole('link', { name: 'Checking' })
    }
  ],
  '/reports/pnl': [
    {
      name: 'profit and loss',
      url: '/reports/pnl',
      ready: (page) => page.getByRole('row', { name: /Salary/ }),
      views: [
        {
          name: 'taxes tab',
          open: async (page) => {
            await page.getByRole('tab', { name: 'Taxes' }).click();
            await expect(page.getByRole('row', { name: /Take-home/ })).toBeVisible();
            return page.locator('#main-content');
          },
          close: false
        },
        {
          name: 'spending tab',
          open: async (page) => {
            await page.getByRole('tab', { name: 'Spending' }).click();
            await expect(page.getByRole('row', { name: /Groceries/ })).toBeVisible();
            return page.locator('#main-content');
          },
          close: false
        }
      ]
    }
  ],
  '/reports/spending': [
    {
      name: 'spending',
      url: '/reports/spending',
      ready: (page) => page.getByRole('link', { name: /Groceries/ }).first()
    }
  ],
  '/reports/tax': [
    {
      name: 'tax summary',
      url: '/reports/tax',
      ready: (page) => page.getByRole('link', { name: 'Income tax' }),
      views: [dialog('Tax roles', button('Tax roles'))]
    }
  ],
  '/scheduled': [
    {
      name: 'schedules',
      url: '/scheduled',
      ready: (page) => page.getByText('Sofa instalments'),
      views: [
        {
          name: 'row menu',
          open: async (page) => {
            await page.getByRole('button', { name: 'Actions for Rent' }).click();
            return page.getByRole('menu');
          }
        }
      ]
    }
  ],
  '/scheduled/new': [
    { name: 'new schedule', url: '/scheduled/new', ready: heading('New schedule') }
  ],
  '/scheduled/[guid]/edit': [
    {
      name: 'edit schedule',
      url: `/scheduled/${DEMO.schedule}/edit`,
      ready: heading('Edit schedule'),
      views: [dialog('Delete this schedule?', menuItem('Delete'))]
    }
  ],
  '/settings': [{ name: 'settings, appearance', url: '/settings', ready: cardTitle('Appearance') }],
  '/settings/[section=settingsSection]': [
    { name: 'settings, display', url: '/settings/display', ready: cardTitle('Display') },
    { name: 'settings, book', url: '/settings/book', ready: cardTitle('Book') },
    { name: 'settings, reporting', url: '/settings/reporting', ready: cardTitle('Reporting') },
    {
      name: 'settings, import and export',
      url: '/settings/import-export',
      ready: cardTitle('Import and export')
    },
    {
      name: 'settings, backups',
      url: '/settings/backups',
      ready: (page) => page.getByRole('button', { name: 'Restore' }).first(),
      views: [dialog('Restore this backup?', button('Restore'))]
    },
    {
      name: 'settings, danger zone',
      url: '/settings/danger-zone',
      ready: cardTitle('Danger zone'),
      views: [
        dialog('Clear all data?', button('Clear all data')),
        dialog('Reset preferences?', button('Reset to defaults'))
      ]
    }
  ],
  '/sync-conflict': [
    {
      name: 'sync conflict',
      url: `/sync-conflict?file=${DEMO.conflictCopy}`,
      ready: (page) => page.getByText('Farmers market')
    }
  ],
  '/tags': [
    {
      name: 'tags',
      url: '/tags',
      ready: (page) => page.getByRole('link', { name: 'household' })
    }
  ],
  '/transactions': [
    {
      name: 'transactions',
      url: '/transactions',
      ready: (page) => page.getByRole('link', { name: 'Weekly groceries' }).first(),
      mocks: { fetch_transactions: transactionsFor(25) },
      views: [
        {
          name: 'date range',
          open: async (page) => {
            await page.locator('#txn-dates').click();
            return page.locator('[data-slot="popover-content"]');
          }
        },
        {
          name: 'custom date picker',
          open: async (page) => {
            await page.locator('#txn-dates').click();
            await page.locator('#txn-from').click();
            // The calendar's own popover, portalled beside the range's.
            return page.locator('[data-slot="popover-content"]:has([data-bits-day])');
          }
        },
        {
          name: 'tag filter',
          open: async (page) => {
            // Escape closed only the custom date picker, not the range around it.
            await page.keyboard.press('Escape');
            await expect(page.locator('[data-slot="popover-content"]')).toHaveCount(0);
            await page.getByRole('button', { name: 'Filter', exact: true }).click();
            await page.getByRole('button', { name: 'Tag' }).click();
            return page.locator('[data-slot="popover-content"]');
          }
        },
        {
          name: 'bulk actions',
          open: async (page) => {
            await page.getByRole('checkbox', { name: 'Select Weekly groceries' }).first().click();
            return page.locator('#main-content');
          },
          close: false
        },
        dialog(/Move/, button(/^Move/)),
        dialog(/Delete/, button(/^Delete/))
      ]
    }
  ],
  '/transactions/new': [
    {
      name: 'new transaction',
      url: '/transactions/new',
      ready: heading('New transaction'),
      views: [
        {
          name: 'category picker',
          open: async (page) => {
            await page.getByRole('combobox', { name: 'Category' }).click();
            await expect(page.getByRole('option', { name: /Groceries/ })).toBeVisible();
            // The whole popover: its search field is what scrolls the list.
            return page.locator('[data-slot="popover-content"]');
          }
        },
        {
          name: 'split mode',
          open: async (page) => {
            await page.getByRole('tab', { name: 'Split' }).click();
            await expect(page.getByRole('button', { name: /Add split/ })).toBeVisible();
            return page.locator('#main-content');
          },
          close: false
        },
        {
          name: 'account picker',
          open: async (page) => {
            await page
              .getByRole('combobox')
              .filter({ hasText: 'Select an account' })
              .first()
              .click();
            await expect(page.getByRole('option', { name: /Groceries/ })).toBeVisible();
            return page.locator('[data-slot="popover-content"]');
          }
        }
      ]
    }
  ],
  '/transactions/[guid]': [
    {
      name: 'transaction',
      url: `/transactions/${DEMO.transaction}`,
      ready: (page) => page.getByText('receipt.pdf'),
      views: [
        {
          name: 'actions menu',
          open: async (page) => {
            await page.getByRole('button', { name: 'More actions' }).click();
            return page.getByRole('menu');
          }
        }
      ]
    }
  ],
  '/transactions/[guid]/edit': [
    {
      name: 'edit transaction',
      url: `/transactions/${DEMO.transaction}/edit`,
      ready: (page) => page.getByText('receipt.pdf'),
      views: [dialog('Delete this one?', menuItem('Delete'))]
    }
  ]
};

/** Pages that aren't a route of their own. */
export const OTHER: Visit[] = [{ name: 'not found', url: '/nowhere', ready: heading('404') }];

/** Routes that can't be checked, with the reason. */
export const EXCLUDED: Record<string, string> = {};

/** The page has its data, nothing is loading or failing, nothing still fades. */
export async function expectSettled(page: Page, ready: Locator) {
  // The dev server compiles a page the first time it's asked for.
  await expect(ready).toBeVisible({ timeout: 20_000 });
  await expect(page.locator('[data-slot="skeleton"], [aria-busy="true"]')).toHaveCount(0);
  await expect(page.locator('[role="alert"], [data-sonner-toast]')).toHaveCount(0);
  await expect(page.getByText(/unmocked command/)).toHaveCount(0);
  expect(await unmockedCommands(page)).toEqual([]);
  await expectStill(page);
}

/** Two frames for a change to reach the screen, then no transition left running. */
export async function expectStill(page: Page) {
  await page.evaluate(async () => {
    const frame = () => new Promise(requestAnimationFrame);
    await frame();
    await frame();
    while (document.getAnimations().some((a) => a.playState === 'running')) await frame();
  });
}

export async function openVisit(page: Page, visit: Visit) {
  await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
  // Skips the view transitions between pages.
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await mockBackend(page, { ...DEMO_PAGES, ...visit.mocks }, visit.plugins);
  await page.addInitScript(
    (entries) => {
      for (const [key, value] of entries) localStorage.setItem(key, JSON.stringify(value));
    },
    Object.entries(visit.localStorage ?? {})
  );
  await page.goto(visit.url);
  // No fades at all, so axe never measures half-switched colours. Reduced motion
  // alone still runs a very short transition on every element, level by level.
  await page.addStyleTag({
    content: '*, *::before, *::after { transition: none !important; animation: none !important; }'
  });
  await expectSettled(page, visit.ready(page));
}
