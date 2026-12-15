import type { Page } from '@playwright/test';
import { DEMO_PAGES } from './demo-pages';
import { expect, mockBackend, test, unmockedCommands } from './fixtures';
import { TODAY } from './screenshots/demo-book';

/** The Transactions list on a fresh install: what each row says and how the page opens. */

async function open(page: Page) {
  await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
  await mockBackend(page, DEMO_PAGES);
  await page.goto('/transactions');
  const table = page.getByRole('table');
  await expect(table.getByRole('row').nth(1)).toBeVisible();
  return table;
}

const row = (page: Page, description: string) =>
  page
    .getByRole('row')
    .filter({ has: page.getByRole('link', { name: description }) })
    .first();

test('rows say where the money went, under Amount', async ({ page }) => {
  const table = await open(page);
  const headers = table.getByRole('row').first();
  await expect(headers.getByRole('columnheader', { name: 'Accounts' })).toBeVisible();
  await expect(headers.getByRole('button', { name: 'Amount' })).toBeVisible();
  await expect(headers).not.toContainText('Total');

  await expect(row(page, 'Weekly groceries')).toContainText(/Credit card\s*to\s*Groceries/);
  await expect(row(page, 'Salary')).toContainText(/Salary\s*to\s*Checking/);
  expect(await unmockedCommands(page)).toEqual([]);
});

test('rows with and without tags are the same height', async ({ page }) => {
  await open(page);
  const tagged = row(page, 'Weekly groceries');
  await expect(tagged.getByRole('link', { name: 'household' })).toBeVisible();
  const plain = row(page, 'Bread and pastries');
  await expect(plain.getByRole('link', { name: 'household' })).toHaveCount(0);
  const [a, b] = [await tagged.boundingBox(), await plain.boundingBox()];
  expect(a!.height).toBe(b!.height);
});

test('the activity heatmap starts collapsed and remembers being opened', async ({ page }) => {
  await open(page);
  const show = page.getByRole('button', { name: 'Show activity' });
  await expect(page.getByText('Activity', { exact: true })).toBeVisible();
  await expect(show).toHaveAttribute('aria-expanded', 'false');
  await expect(page.getByText('How busy each day was')).toHaveCount(0);

  await show.click();
  await expect(page.getByText('How busy each day was')).toBeVisible();
  await page.reload();
  await expect(page.getByRole('button', { name: 'Hide activity' })).toHaveAttribute(
    'aria-expanded',
    'true'
  );
});
