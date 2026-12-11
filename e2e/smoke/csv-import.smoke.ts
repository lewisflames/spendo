import { join } from 'node:path';
import { BOOK_TRANSACTIONS } from './app';
import { test } from './fixtures';

const STATEMENT = join(import.meta.dirname, 'files/statement.csv');

// WebDriver can't drive the native file chooser: the smoke build's dialog
// plugin picks the statement instead (`src-tauri/src/smoke.rs`). The book
// opens from the command line here, as a double-click in a file manager does.
test('imports a bank statement', async ({ launch }) => {
  const app = await launch({ start: 'argument', pickedFile: STATEMENT });
  await app.waitForBook();

  await app.goto('/import/csv');
  await app.click(app.button('Choose CSV file'));
  await app.waitForText('statement.csv');
  await app.pickAccount('Which account is this statement for?', 'Bank');
  await app.pickAccount('Fallback category', 'Groceries');
  await app.click(app.button('Preview'));
  await app.click(app.button('Import 3 rows'));
  await app.waitForText('Import complete');
  await app.waitForText(`EUR · ${BOOK_TRANSACTIONS + 3} transactions`);

  await app.goto('/transactions');
  await app.waitForText('Refund from the shop');
});
