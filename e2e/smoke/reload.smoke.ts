import { copyFile } from 'node:fs/promises';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { test } from './fixtures';

test('reloads the book when another device replaced it', async ({ launch }) => {
  const app = await launch();
  await app.waitForBook();
  await app.goto('/accounts');
  await app.waitForText('Wallet');

  // Another device's version: the same (migrated) book with a renamed
  // account. The app is idle, so the copy is consistent.
  const theirs = join(app.root, 'theirs.spendo');
  await copyFile(app.book, theirs);
  const db = new DatabaseSync(theirs);
  db.exec("UPDATE accounts SET name = 'Wallet from the laptop' WHERE guid = 'a-cash'");
  db.close();
  await app.replaceBookWith(theirs);

  // A real focus change needs a window manager, which xvfb doesn't have; the
  // event runs the same handler (`reload_changed_book`).
  await app.session.execute("window.dispatchEvent(new Event('focus'));");
  await app.waitForText('This book was updated on another device. Reloaded.');
  await app.waitForText('Wallet from the laptop');
});
