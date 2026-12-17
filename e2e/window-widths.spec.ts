import type { Page } from '@playwright/test';
import { expect, test } from './fixtures';
import { openVisit, OTHER, ROUTES, type Visit } from './routes';

/**
 * Every route at the window's minimum size (`tauri.conf.json`: 900 px wide),
 * and the widest tables at 1280 px: nothing scrolls sideways, neither the page
 * nor a table in it.
 */

test.describe.configure({ timeout: 60_000 });

/** Slack for engines that round sub-pixel widths up. */
const SLACK = 1;

/** What scrolls sideways: the page's own column, then each table. */
async function horizontalOverflow(page: Page): Promise<string[]> {
  return page.evaluate((slack) => {
    const over = (el: Element) => el.scrollWidth - el.clientWidth > slack;
    const found: string[] = [];
    const main = document.getElementById('main-content');
    if (main && over(main)) found.push(`the page by ${main.scrollWidth - main.clientWidth}px`);
    const root = document.documentElement;
    if (over(root)) found.push(`the window by ${root.scrollWidth - root.clientWidth}px`);
    for (const table of document.querySelectorAll('[data-slot="table-container"]')) {
      if (!over(table)) continue;
      const head = [...table.querySelectorAll('th')].map((th) => th.textContent?.trim());
      found.push(
        `a table by ${table.scrollWidth - table.clientWidth}px (${head.filter(Boolean).join(', ')})`
      );
    }
    return found;
  }, SLACK);
}

async function expectFits(page: Page, visit: Visit) {
  await openVisit(page, visit);
  const found = await horizontalOverflow(page);
  expect(found, `${visit.name} scrolls sideways: ${found.join('; ')}`).toEqual([]);
}

test.describe('at the minimum window size', () => {
  test.use({ viewport: { width: 900, height: 600 } });

  for (const visit of [...Object.values(ROUTES).flat(), ...OTHER]) {
    test(`${visit.name} fits`, async ({ page }) => {
      await expectFits(page, visit);
    });
  }

  test('the sidebar collapses to icons unless a choice is stored', async ({ page }) => {
    await openVisit(page, ROUTES['/accounts'][0]);
    await expect(page.locator('[data-slot="sidebar"]')).toHaveAttribute('data-state', 'collapsed');
  });

  test('a stored expanded sidebar stays expanded', async ({ page }) => {
    await openVisit(page, {
      ...ROUTES['/accounts'][0],
      localStorage: { 'spendo-settings': { sidebarCollapsed: false } }
    });
    await expect(page.locator('[data-slot="sidebar"]')).toHaveAttribute('data-state', 'expanded');
  });
});

/** The pages named in the issue, with the sidebar someone kept open at 900 px. */
test.describe('at the minimum window size with the sidebar kept open', () => {
  test.use({ viewport: { width: 900, height: 600 } });

  for (const key of ['/transactions', '/accounts/[guid]', '/scheduled', '/portfolio']) {
    const visit = ROUTES[key][0];
    test(`${visit.name} fits`, async ({ page }) => {
      await expectFits(page, {
        ...visit,
        localStorage: { 'spendo-settings': { sidebarCollapsed: false } }
      });
    });
  }
});

test.describe('at the default window size', () => {
  test.use({ viewport: { width: 1200, height: 800 } });

  for (const key of ['/scheduled', '/portfolio', '/budgets']) {
    const visit = ROUTES[key][0];
    test(`${visit.name} fits`, async ({ page }) => {
      await expectFits(page, visit);
    });
  }

  test('portfolio keeps its rebalancing columns', async ({ page }) => {
    await openVisit(page, ROUTES['/portfolio'][0]);
    for (const name of ['Alloc', 'Target', 'Buy']) {
      await expect(page.getByRole('columnheader', { name })).toBeVisible();
    }
  });
});

test.describe('at 1280 px', () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  for (const visit of [...ROUTES['/scheduled'], ...ROUTES['/portfolio']]) {
    test(`${visit.name} fits`, async ({ page }) => {
      await expectFits(page, visit);
    });
  }

  test('the expanded sidebar shows every entry without scrolling', async ({ page }) => {
    await openVisit(page, ROUTES['/accounts'][0]);
    const sidebar = page.locator('[data-slot="sidebar"]');
    await expect(sidebar).toHaveAttribute('data-state', 'expanded');
    const content = page.locator('[data-sidebar="content"]');
    const cut = await content.evaluate((el) => el.scrollHeight - el.clientHeight);
    expect(cut, 'the sidebar scrolls').toBeLessThanOrEqual(0);
  });
});
