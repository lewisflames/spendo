import { BOOK_TRANSACTIONS } from './app';
import { expect, test } from './fixtures';
import { KEYS } from './webdriver';

test('creates an account, adds a transaction and shows the balance', async ({ launch }) => {
  const app = await launch();
  await app.waitForBook();

  await app.goto('/accounts');
  await app.click(app.button('New account'));
  await app.fill(app.field('Name'), 'Travel fund');
  await app.click(app.button('Create account'));
  await app.waitForText('Account created');

  // The dialog lives in the layout and doesn't reload the page: the list
  // shows the account because the write refreshed it.
  await app.click(app.button('Travel fund'));
  await app.waitForText('Total balance');
  await app.pickAccount('Category', 'Salary');
  await app.fill(app.field('Amount'), '250');
  await app.type(app.field('Amount'), KEYS.enter);
  await app.waitForText('Added 1 transaction');
  await expect.poll(() => app.text()).toMatch(/Total balance\s+€250\.00/);
});

test('a write refreshes the sidebar and the page without navigating', async ({ launch }) => {
  const app = await launch();
  await app.waitForBook();
  await app.goto('/accounts/a-cash');
  await app.waitForText('Total balance');
  const url = await app.session.url();
  const before = await app.text();
  expect(before).not.toContain('Corner café');
  const badge = 'a[href="/reconcile"] ~ [aria-label$="uncleared transactions"]';
  const uncleared = await app.attribute(badge, 'aria-label');
  const count = Number(uncleared?.match(/^\d+/)?.[0]);
  expect(count).toBeGreaterThan(0);

  // Written from outside the page's code, so only the backend's
  // `book-mutated` event can tell the page and the sidebar about it.
  await app.invoke('create_transaction', {
    input: {
      postDate: '2024-06-01',
      payee: 'Corner café',
      tags: [],
      splits: [
        { accountGuid: 'a-cash', amount: -45_000 },
        { accountGuid: 'a-food', amount: 45_000 }
      ]
    }
  });

  await app.waitForText('Corner café');
  await app.waitForText(`EUR · ${BOOK_TRANSACTIONS + 1} transactions`);
  await expect
    .poll(() => app.attribute(badge, 'aria-label'))
    .toBe(`${count + 1} uncleared transactions`);
  expect(await app.session.url()).toBe(url);
});
