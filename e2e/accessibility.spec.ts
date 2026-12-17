import { readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import AxeBuilder from '@axe-core/playwright';
import type { Locator, Page } from '@playwright/test';
import { DEMO, DEMO_PAGES, DEMO_READ_ONLY } from './demo-pages';
import {
  type BackendMocks,
  expect,
  mockBackend,
  NO_BOOK,
  test,
  unmockedCommands
} from './fixtures';
import { TODAY, transactionsFor } from './screenshots/demo-book';

/**
 * Every route, and the main dialogs and menus on them, checked with axe in
 * light and dark. `serious` and `critical` violations fail.
 */

/** A dialog, menu or wizard step, checked on its own once it's open. */
interface View {
  name: string;
  /** Opens it from the page and returns the element to check. */
  open: (page: Page) => Promise<Locator>;
  /** How to leave it again; Escape unless given. `false` keeps it open. */
  close?: false;
}

interface Visit {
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

const WIDTH = 1280;
const HEIGHT = 720;
test.use({ viewport: { width: WIDTH, height: HEIGHT } });
// A page with several dialogs takes a while on CI's runners.
test.describe.configure({ timeout: 90_000 });
// Recording one takes longer than the checks; a failure is retried on CI.
test.use({ trace: 'on-first-retry' });

const heading = (name: string | RegExp) => (page: Page) =>
  page.getByRole('heading', { name, level: 1 });

const dialog = (name: string | RegExp, trigger: (page: Page) => Promise<void>): View => ({
  name: `dialog ${String(name)}`,
  open: async (page) => {
    await trigger(page);
    return page.getByRole('dialog', { name });
  }
});

const button = (name: string | RegExp) => (page: Page) =>
  page.getByRole('button', { name }).first().click();

const menuItem = (name: string) => async (page: Page) => {
  await page.getByRole('button', { name: 'More actions' }).first().click();
  await page.getByRole('menuitem', { name }).click();
};

/** A settings section's card, by its title. */
const cardTitle = (title: string) => (page: Page) =>
  page.locator('[data-slot="card-title"]', { hasText: title }).first();

const openPalette = async (page: Page) => {
  await page.keyboard.press('ControlOrMeta+k');
  await page.getByPlaceholder('Search or jump to…').fill('groceries');
  await expect(page.getByRole('option', { name: /Weekly groceries/ })).toBeVisible();
  return page.locator('[data-command-root]');
};

/** Each route's id, as in `src/routes`, with the pages that stand for it. */
const ROUTES: Record<string, Visit[]> = {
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
          name: 'expenses tab',
          open: async (page) => {
            await page.getByRole('tab', { name: 'Expenses' }).click();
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
      ready: (page) => page.getByText('Sofa instalments')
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
const OTHER: Visit[] = [{ name: 'not found', url: '/nowhere', ready: heading('404') }];

/** Routes that can't be checked, with the reason. */
const EXCLUDED: Record<string, string> = {};

/**
 * Known violations: one rule on the elements matching one selector (or inside
 * them), with the reason it stays.
 */
const EXCEPTIONS: { rule: string; selector: string; reason: string }[] = [];

/** The page has its data, nothing is loading or failing, nothing still fades. */
async function expectSettled(page: Page, ready: Locator) {
  // The dev server compiles a page the first time it's asked for.
  await expect(ready).toBeVisible({ timeout: 20_000 });
  await expect(page.locator('[data-slot="skeleton"], [aria-busy="true"]')).toHaveCount(0);
  await expect(page.locator('[role="alert"], [data-sonner-toast]')).toHaveCount(0);
  await expect(page.getByText(/unmocked command/)).toHaveCount(0);
  expect(await unmockedCommands(page)).toEqual([]);
  await expectStill(page);
}

/** Two frames for a change to reach the screen, then no transition left running. */
async function expectStill(page: Page) {
  await page.evaluate(async () => {
    const frame = () => new Promise(requestAnimationFrame);
    await frame();
    await frame();
    while (document.getAnimations().some((a) => a.playState === 'running')) await frame();
  });
}

/**
 * Makes the window tall enough to show everything in `root`, and the whole page
 * when `root` is part of it: axe can't measure text that a scroll container cuts
 * off. Not taller than that, because WebKit draws tall windows slowly on CI's
 * runners.
 */
async function fitWindow(page: Page, root: Locator) {
  const hidden = () =>
    root.evaluate((el) => {
      const cut = (e: Element) => e.scrollHeight - e.clientHeight;
      const main = el.closest('#main-content') ?? el.querySelector('#main-content');
      const lists = [el, ...el.querySelectorAll('*')].filter((e) =>
        /auto|scroll/.test(getComputedStyle(e).overflowY)
      );
      return {
        page: main ? cut(main) : 0,
        any: Math.max(0, main ? cut(main) : 0, ...lists.map(cut))
      };
    });
  let missing = await hidden();
  while (missing.any > 0) {
    const height = (page.viewportSize()?.height ?? HEIGHT) + missing.any;
    await page.setViewportSize({ width: WIDTH, height });
    await expectStill(page);
    const left = await hidden();
    // Only lists with a fixed height are left: a taller window shows no more of them.
    if (left.any >= missing.any) break;
    missing = left;
  }
  expect((await hidden()).page, 'part of the page is out of sight').toBeLessThanOrEqual(0);
}

/** The rules a theme can change. Both themes share the markup, so the second
 * theme runs only these. */
const COLOR_RULES = ['color-contrast', 'link-in-text-block'];

/** Switches the theme through the media query the app follows by default. */
async function switchTheme(page: Page, colorScheme: 'light' | 'dark') {
  await page.emulateMedia({ colorScheme });
  await expect(page.locator('html')).toHaveClass(
    colorScheme === 'dark' ? /\bdark\b/ : /^(?!.*\bdark\b)/
  );
}

/** Serious and critical violations in both themes, one readable line each. */
async function violations(page: Page, where: string, root?: Locator): Promise<string[]> {
  const found: string[] = [];
  await fitWindow(page, root ?? page.locator('body'));
  await root?.evaluate((el) => el.setAttribute('data-axe-root', ''));
  // Starts with the theme on screen: switching is the slow part.
  const dark = await page.evaluate(() => document.documentElement.classList.contains('dark'));
  const themes = dark ? (['dark', 'light'] as const) : (['light', 'dark'] as const);
  for (const colorScheme of themes) {
    await switchTheme(page, colorScheme);
    await expectStill(page);
    // No iframes, so axe can run in the page instead of opening a blank one
    // to merge the frames' results.
    // The page keeps axe once it has it, and sending it again takes longer than
    // a contrast check.
    const axeSource = !root && colorScheme === themes[0] ? undefined : ';';
    const axe = new AxeBuilder({ page, axeSource }).setLegacyMode();
    if (root) axe.include('[data-axe-root]');
    if (colorScheme === themes[1]) axe.withRules(COLOR_RULES);
    const results = await axe.analyze();
    // Guards against a pass that measured nothing.
    expect(
      [...results.passes, ...results.violations].map((r) => r.id),
      `${where} (${colorScheme}): no text was checked for contrast`
    ).toContain('color-contrast');
    for (const v of results.violations) {
      if (v.impact !== 'serious' && v.impact !== 'critical') continue;
      for (const node of v.nodes) {
        const target = node.target.join(' ');
        const excepted = await page.evaluate(
          ({ target, selectors }) =>
            selectors.some((s) => document.querySelector(target)?.closest(s)),
          { target, selectors: EXCEPTIONS.filter((e) => e.rule === v.id).map((e) => e.selector) }
        );
        if (excepted) continue;
        const why = [...node.any, ...node.all, ...node.none].map((c) => c.message).join('; ');
        found.push(`${where} (${colorScheme}) ${v.id}: ${target}\n    ${node.html}\n    ${why}`);
      }
    }
  }
  await root?.evaluate((el) => el.removeAttribute('data-axe-root'));
  return found;
}

async function openVisit(page: Page, visit: Visit) {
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

async function check(page: Page, visit: Visit) {
  await openVisit(page, visit);
  const found = await violations(page, visit.name);
  for (const view of visit.views ?? []) {
    await test.step(view.name, async () => {
      await page.setViewportSize({ width: WIDTH, height: HEIGHT });
      const root = await view.open(page);
      await expectSettled(page, root);
      found.push(...(await violations(page, `${visit.name}, ${view.name}`, root)));
      if (view.close === false) return;
      await page.keyboard.press('Escape');
      await expect(root).toBeHidden();
    });
  }
  expect(found, found.join('\n\n')).toEqual([]);
}

for (const visit of [...Object.values(ROUTES).flat(), ...OTHER]) {
  test(`${visit.name} has no serious accessibility violations`, async ({ page }) => {
    await check(page, visit);
  });
}

// The other tests only see the default accent. An accent mostly changes filled
// buttons, so this measures one per fill token instead of every page again.
test('text on filled buttons is readable in every accent', async ({ page }) => {
  const css = readFileSync(fileURLToPath(new URL('../src/app.css', import.meta.url)), 'utf8');
  // Zinc is the base palette and has no block of its own.
  const accents = new Set(['zinc', ...[...css.matchAll(/data-accent='(\w+)'/g)].map((m) => m[1])]);
  expect(accents.size).toBeGreaterThan(1);

  await openVisit(page, ROUTES['/accounts'][0]);
  // The element that holds each button's text, which is what axe reports.
  const labels = {
    '--primary': page.getByRole('button', { name: 'New account' }),
    '--sidebar-primary': page
      .getByRole('link', { name: 'New transaction' })
      .getByText('New transaction')
  };
  for (const [token, label] of Object.entries(labels)) {
    await label.evaluate((el, token) => el.setAttribute('data-axe-token', token), token);
  }

  const found: string[] = [];
  let axeSource: string | undefined;
  for (const colorScheme of ['light', 'dark'] as const) {
    await switchTheme(page, colorScheme);
    for (const accent of accents) {
      await page.evaluate((accent) => (document.documentElement.dataset.accent = accent), accent);
      await expectStill(page);
      const results = await new AxeBuilder({ page, axeSource })
        .setLegacyMode()
        .include('[data-axe-token]')
        .withRules(COLOR_RULES)
        .analyze();
      axeSource = ';';
      const measured = [...results.passes, ...results.violations]
        .filter((r) => r.id === 'color-contrast')
        .flatMap((r) => r.nodes);
      for (const token of Object.keys(labels)) {
        const where = `${accent} ${token} (${colorScheme})`;
        const nodes = measured.filter((n) => n.html.includes(`data-axe-token="${token}"`));
        expect(nodes.length, `${where}: its text was not measured`).toBeGreaterThan(0);
      }
      for (const node of results.violations.flatMap((v) => v.nodes)) {
        const why = node.any.map((c) => c.message).join('; ');
        found.push(`${accent} (${colorScheme}): ${node.html}\n    ${why}`);
      }
    }
  }
  expect(found, found.join('\n\n')).toEqual([]);
});

test('every route is checked or excluded with a reason', () => {
  const root = fileURLToPath(new URL('../src/routes', import.meta.url));
  const routes = readdirSync(root, { recursive: true, encoding: 'utf8' })
    .map((file) => file.replaceAll('\\', '/'))
    .filter((file) => /(^|\/)\+page\.svelte$/.test(file))
    .map((file) => `/${file.replace(/\/?\+page\.svelte$/, '')}`);
  expect([...Object.keys(ROUTES), ...Object.keys(EXCLUDED)].sort()).toEqual(routes.sort());
});
