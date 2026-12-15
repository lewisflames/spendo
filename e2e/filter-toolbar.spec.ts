import type { Locator, Page } from '@playwright/test';
import { DEMO, DEMO_PAGES } from './demo-pages';
import { expect, mockBackend, test } from './fixtures';
import { TODAY } from './screenshots/demo-book';

/**
 * The shared filter toolbar: one date range control whose presets and custom
 * range round-trip through `from`/`to`, filters as chips, and a row that fits
 * the 900 px minimum window.
 */

async function open(page: Page, url: string) {
  await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
  await mockBackend(page, DEMO_PAGES);
  await page.goto(url);
  const toolbar = page.getByRole('search', { name: 'Filter transactions' });
  await expect(toolbar).toBeVisible();
  return toolbar;
}

test('a date preset writes from and to, and the URL names it back', async ({ page }) => {
  const toolbar = await open(page, '/transactions');
  const dates = toolbar.getByRole('button', { name: 'Dates: Any date' });
  await dates.click();
  await page.getByRole('button', { name: 'Last month' }).click();
  await expect(page).toHaveURL(/from=2026-09-01&to=2026-09-30/);
  await expect(toolbar.getByRole('button', { name: 'Dates: Last month' })).toBeVisible();

  await page.goto('/transactions?from=2026-02-03&to=2026-04-05');
  await expect(toolbar.getByRole('button', { name: /Dates: .*2026/ })).toContainText('2026');
  await expect(toolbar.locator('#txn-dates')).not.toContainText('Any date');

  await toolbar.getByRole('button', { name: 'Clear filters' }).click();
  await expect(page).not.toHaveURL(/from=|to=/);
  await expect(toolbar.getByRole('button', { name: 'Dates: Any date' })).toBeVisible();
});

test('a custom start date keeps the range open around its calendar', async ({ page }) => {
  const toolbar = await open(page, '/transactions');
  await toolbar.locator('#txn-dates').click();
  const range = page.locator('[data-slot="popover-content"]').first();
  await page.locator('#txn-from').click();
  const calendar = page.locator('[data-slot="popover-content"]').last();
  await calendar.locator('[data-bits-day]:not([data-outside-month])', { hasText: /^5$/ }).click();

  await expect(page).toHaveURL(/from=2026-10-05/);
  await expect(page).not.toHaveURL(/to=/);
  // Only the calendar closed; the range stays open for the end date.
  await expect(range.getByText('Custom range')).toBeVisible();
  await expect(page.locator('#txn-to')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(range).toBeHidden();
  await expect(toolbar.locator('#txn-dates')).toContainText('From');
});

test('picking from the Filter menu by keyboard hands focus to the new chip', async ({ page }) => {
  const toolbar = await open(page, '/transactions');
  await toolbar.getByRole('button', { name: 'Filter', exact: true }).click();
  await page.getByRole('button', { name: 'Tag' }).click();
  await expect(page.getByRole('combobox', { name: 'Search tags' })).toBeFocused();
  await page.keyboard.type('comm');
  await expect(page.getByRole('option', { name: 'household' })).toBeHidden();
  await page.keyboard.press('Enter');

  await expect(page).toHaveURL(/tag=tag-commute/);
  // Tag was the last filter on offer, so the Filter button is gone with it.
  await expect(toolbar.getByRole('button', { name: 'Tag: commute' })).toBeFocused();
});

test('the tag filter becomes a chip that changes and clears', async ({ page }) => {
  const toolbar = await open(page, '/transactions?tag=tag-commute');
  const chip = toolbar.getByRole('group', { name: 'Tag filter' });
  await expect(chip.getByRole('button', { name: 'Tag: commute' })).toBeVisible();
  // A set filter is changed from its chip, not offered again.
  await expect(toolbar.getByRole('button', { name: 'Filter', exact: true })).toHaveCount(0);

  await chip.getByRole('button', { name: 'Tag: commute' }).click();
  await page.getByRole('option', { name: 'household' }).click();
  await expect(page).toHaveURL(/tag=tag-household/);

  await chip.getByRole('button', { name: 'Stop filtering by household' }).click();
  await expect(page).not.toHaveURL(/tag=/);
  await expect(toolbar.getByRole('button', { name: 'Filter', exact: true })).toBeVisible();
});

test('Reconcile shows its amount filter as a chip in the same toolbar', async ({ page }) => {
  await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
  await mockBackend(page, DEMO_PAGES);
  await page.goto(`/reconcile/${DEMO.account}`);
  const toolbar = page.getByRole('search', { name: 'Filter transactions' });
  await expect(toolbar).toBeVisible();
  // Reconcile has no date range: the statement date bounds it.
  await expect(toolbar.locator('#reconcile-dates')).toHaveCount(0);

  await page.getByLabel('Ending balance').fill('100');
  // The Difference card's amount narrows the list to candidates of that amount.
  await page.getByRole('button', { name: /^[+−-]?€[\d,.]+$/ }).click();
  const chip = toolbar.getByRole('group', { name: 'Amount filter' });
  await expect(chip).toContainText('Amount:');
  await toolbar.getByRole('button', { name: 'Clear filters' }).click();
  await expect(chip).toHaveCount(0);
});

async function boxes(locators: Locator[]) {
  const out = [];
  for (const l of locators) {
    const box = await l.boundingBox();
    if (!box) throw new Error('not visible');
    out.push(box);
  }
  return out;
}

test.describe('at the 900 px minimum window', () => {
  test.use({ viewport: { width: 900, height: 720 } });

  test('Transactions fits on one row', async ({ page }) => {
    const toolbar = await open(page, '/transactions');
    const controls = await boxes([
      toolbar.locator('#txn-search'),
      toolbar.locator('#txn-dates'),
      toolbar.getByRole('button', { name: 'Filter', exact: true }),
      toolbar.getByRole('button', { name: 'Columns' })
    ]);
    for (const box of controls) {
      expect(box.height).toBe(32);
      expect(box.y).toBe(controls[0].y);
    }
  });

  test('every filter on wraps into evenly spaced rows', async ({ page }) => {
    const toolbar = await open(
      page,
      '/transactions?q=bakery&from=2025-11-02&to=2026-03-04&tag=tag-commute&payee=' +
        DEMO_PAGES.fetch_payees[0].guid
    );
    const bar = await toolbar.boundingBox();
    const controls = await boxes([
      toolbar.locator('#txn-search'),
      toolbar.locator('#txn-dates'),
      toolbar.getByRole('group', { name: 'Tag filter' }),
      toolbar.getByRole('group', { name: 'Payee filter' }),
      toolbar.getByRole('button', { name: 'Clear filters' }),
      toolbar.getByRole('button', { name: 'Columns' })
    ]);
    // How many rows depends on the names and the font; each row lines up.
    const rowTops = [...new Set(controls.map((b) => b.y))].sort((a, b) => a - b);
    for (const [i, top] of rowTops.entries()) {
      if (i > 0) expect(top - rowTops[i - 1]).toBe(40);
    }
    for (const box of controls) {
      expect(box.height).toBe(32);
      expect(box.x).toBeGreaterThanOrEqual(bar!.x - 0.5);
      expect(box.x + box.width).toBeLessThanOrEqual(bar!.x + bar!.width + 0.5);
    }
    // Columns keeps the first row's right edge; the filters wrap beside it.
    const columns = controls.at(-1)!;
    expect(columns.y).toBe(controls[0].y);
    expect(columns.x + columns.width).toBeCloseTo(bar!.x + bar!.width, 0);
  });

  test('the account register fits on one row', async ({ page }) => {
    const toolbar = await open(page, `/accounts/${DEMO.account}`);
    const controls = await boxes([
      toolbar.locator('#txn-search'),
      toolbar.locator('#txn-dates'),
      toolbar.getByRole('button', { name: 'Columns' })
    ]);
    for (const box of controls) expect(box.y).toBe(controls[0].y);
  });
});
