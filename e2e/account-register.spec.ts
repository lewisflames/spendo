import type { Page } from '@playwright/test';
import { DEMO, DEMO_PAGES } from './demo-pages';
import { expect, mockBackend, test } from './fixtures';

/**
 * The account page leads with the register: the charts start collapsed, the
 * running balance and reconcile marks show without a stored column choice,
 * the KPI cards say where the account stands now and this month, and an open
 * transfer leg is a one-line callout rather than a table above everything.
 */

async function openAccount(page: Page) {
  await mockBackend(page, {
    ...DEMO_PAGES,
    get_book_settings: { ...DEMO_PAGES.get_book_settings, transitAccount: DEMO.account }
  });
  await page.goto(`/accounts/${DEMO.account}`);
  await expect(page.getByRole('link', { name: 'Home and car insurance' })).toBeVisible();
}

test('a fresh install shows the running balance and reconcile marks', async ({ page }) => {
  await openAccount(page);
  const table = page.getByRole('table').last();
  await expect(table.getByRole('columnheader', { name: 'Balance' })).toBeVisible();
  await expect(table.getByRole('columnheader', { name: 'Status' })).toBeAttached();

  const rent = table.getByRole('row').filter({ hasText: 'Rent' });
  await expect(rent).toContainText('Reconciled');
  const investment = table.getByRole('row').filter({ hasText: 'Monthly investment' });
  await expect(investment).toContainText('Cleared');
  // New rows stay unmarked.
  const card = table.getByRole('row').filter({ hasText: 'Pay credit card' });
  await expect(card).not.toContainText(/Cleared|Reconciled|New/);
});

test('the KPI cards show now and this month, not all-time totals', async ({ page }) => {
  await openAccount(page);
  const main = page.locator('#main-content');
  await expect(main.getByText('Balance', { exact: true }).first()).toBeVisible();
  await expect(main.getByText('Cleared balance')).toBeVisible();
  await expect(main.getByText(/^Reconciled through 30 Sept?\.? 2026$/)).toBeVisible();
  await expect(main.getByText('In this month')).toBeVisible();
  await expect(main.getByText('Out this month')).toBeVisible();
  await expect(main.getByText(/^Income$|^Expenses$/)).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'Cleared balance, open reconcile' })).toHaveAttribute(
    'href',
    `/reconcile/${DEMO.account}`
  );
});

test('the charts start collapsed and remember being opened', async ({ page }) => {
  await openAccount(page);
  const show = page.getByRole('button', { name: 'Show charts' });
  await expect(show).toHaveAttribute('aria-expanded', 'false');
  await expect(page.getByText('How the balance moved, transaction by transaction')).toHaveCount(0);

  await show.click();
  await expect(page.getByText('How the balance moved, transaction by transaction')).toBeVisible();
  await page.reload();
  await expect(page.getByRole('button', { name: 'Hide charts' })).toHaveAttribute(
    'aria-expanded',
    'true'
  );
});

test('an open transfer leg is one line until asked for', async ({ page }) => {
  await openAccount(page);
  await expect(page.getByText('1 open leg')).toBeVisible();
  await expect(page.getByRole('cell', { name: 'Transfer to savings' })).toBeHidden();

  const show = page.getByRole('button', { name: 'Show open legs' });
  await expect(show).toHaveAttribute('aria-expanded', 'false');
  await show.click();
  await expect(page.getByRole('cell', { name: 'Transfer to savings' })).toBeVisible();
  await page.getByRole('button', { name: 'Hide open legs' }).click();
  await expect(page.getByRole('cell', { name: 'Transfer to savings' })).toBeHidden();
});

test('the register starts above the fold at 1200×800', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 800 });
  await openAccount(page);
  await expect(page.getByText('1 open leg')).toBeVisible();
  const firstRow = page.getByRole('table').last().getByRole('row').nth(1);
  const box = await firstRow.boundingBox();
  expect(box).not.toBeNull();
  expect(box!.y + box!.height).toBeLessThanOrEqual(800);
});
