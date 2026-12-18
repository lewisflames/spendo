import { DEMO_PAGES } from './demo-pages';
import { expect, mockBackend, test } from './fixtures';

test.beforeEach(async ({ page }) => {
  await mockBackend(page, DEMO_PAGES);
});

test('settings show one section at a time, named in the URL', async ({ page }) => {
  await page.goto('/settings');
  const rail = page.getByRole('navigation', { name: 'Settings sections' });
  await expect(rail.getByRole('link', { name: 'Appearance' })).toHaveAttribute(
    'aria-current',
    'page'
  );
  await expect(page.getByText('Theme', { exact: true })).toBeVisible();

  await rail.getByRole('link', { name: 'Backups' }).click();
  await expect(page).toHaveURL(/\/settings\/backups$/);
  await expect(page.getByRole('button', { name: 'Back up now' })).toBeVisible();
  await expect(page.getByText('Theme', { exact: true })).toHaveCount(0);

  await page.goBack();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByText('Theme', { exact: true })).toBeVisible();
});

test('backups show the space they use and what attachments add', async ({ page }) => {
  await page.goto('/settings/backups');
  await expect(page.getByText('Backups use 8 MB')).toBeVisible();
  await expect(page.getByText('Attachments make up 1.8 MB of each snapshot')).toBeVisible();
});

test('backups without attachments leave the attachments line out', async ({ page }) => {
  await mockBackend(page, {
    ...DEMO_PAGES,
    fetch_backups: { ...DEMO_PAGES.fetch_backups, attachmentBytes: 0 }
  });
  await page.goto('/settings/backups');
  await expect(page.getByText('Backups use 8 MB')).toBeVisible();
  await expect(page.getByText(/Attachments make up/)).toHaveCount(0);
});

test('an unknown settings section is not found', async ({ page }) => {
  await page.goto('/settings/payees');
  await expect(page.getByRole('heading', { name: '404', level: 1 })).toBeVisible();
});

test('payees search and link to their transactions', async ({ page }) => {
  await page.goto('/payees');
  await expect(page.getByRole('link', { name: 'Northwind Studio' })).toBeVisible();

  await page.getByLabel('Search payees').fill('corner');
  await expect(page).toHaveURL(/[?&]q=corner/);
  await expect(page.getByRole('link', { name: 'Northwind Studio' })).toHaveCount(0);
  const bakery = page.getByRole('link', { name: 'Corner Bakery' });
  await expect(bakery).toHaveAttribute('href', /\/transactions\?payee=/);
});

test('the palette goes to the Manage pages', async ({ page }) => {
  await page.goto('/');
  await page.keyboard.press('ControlOrMeta+k');
  await page.getByPlaceholder('Search or jump to…').fill('import rules');
  await page.getByRole('option', { name: 'Go to Import rules' }).click();
  await expect(page).toHaveURL(/\/import-rules$/);
  await expect(page.getByRole('heading', { name: 'Import rules', level: 1 })).toBeVisible();
});

test('a payee renames in place, and Escape cancels', async ({ page }) => {
  await mockBackend(page, { ...DEMO_PAGES, rename_payee: 'payee-bakery' });
  await page.goto('/payees');
  await page.getByRole('button', { name: 'Rename payee Corner Bakery' }).click();
  const name = page.getByRole('textbox', { name: 'Payee name' });
  await expect(name).toBeFocused();
  await name.press('Escape');
  await expect(name).toHaveCount(0);

  await page.getByRole('button', { name: 'Rename payee Corner Bakery' }).click();
  await name.fill('Corner Bakehouse');
  await page.getByRole('button', { name: 'Save payee name' }).click();
  await expect(page.getByText('Payee renamed')).toBeVisible();
  await expect(name).toHaveCount(0);

  await page.getByRole('button', { name: 'Rename payee Corner Bakery' }).click();
  await name.fill('daily greens market');
  await expect(page.getByText('Saving merges this payee into Daily Greens Market.')).toBeVisible();
});
