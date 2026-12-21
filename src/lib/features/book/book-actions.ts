import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { open, save } from '@tauri-apps/plugin-dialog';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { toast } from '$lib/components/ui/sonner';
import { resetReadCache } from '$lib/hooks/use-async-data.svelte';
import { setBookHolder } from '$lib/stores/book-holder.svelte';
import {
  activeBookPath,
  bookRevision,
  bookSwitching,
  dbSession,
  setActiveBookPath,
  setDbSession
} from '$lib/stores/db.svelte';
import { resetCatalog } from '$lib/stores/catalog.svelte';
import { resetNav } from '$lib/stores/nav.svelte';
import { rememberBook } from '$lib/stores/recent-books.svelte';
import { resetBookSettings, setBookSettings } from '$lib/stores/book-settings.svelte';
import { appSettings } from '$lib/stores/settings.svelte';
import { confirmDiscardIfDirty, clearDiscardWaiver } from '$lib/stores/unsaved-changes.svelte';
import {
  closeBook,
  createBookAt,
  openBook,
  reloadChangedBook,
  restoreBackup,
  saveBookAs,
  takeOverBook,
  takePendingBookOpen,
  type OpenedBook
} from '$lib/tauri';
import { bookDisplayName, ensureSpendoExtension } from '$lib/utils/book';
import { defaultCurrencyForLocale } from '$lib/utils/currency';
import { errMsg } from '$lib/utils/error';

const BOOK_FILTER = { name: 'Spendo book', extensions: ['spendo', 'db', 'sqlite'] };
const SAVE_FILTER = { name: 'Spendo book', extensions: ['spendo'] };

/**
 * Single frontend path for every book switch (sidebar menu, Settings, palette).
 * A module-level flag serializes the native dialogs and backend swaps; menu
 * items don’t render disabled state, so re-entry simply no-ops.
 */
let switching = false;

/** Shared success tail of every book switch: adopt the new book’s settings,
 * holder, and session synchronously from `OpenedBook`, drop stale read cache,
 * bump `bookRevision` (so layout-mounted components drop cached book data),
 * navigate home when requested while pausing `useAsyncData` so the outgoing
 * route fires no doomed queries, and announce. The `switching` guard is the
 * caller’s job. */
async function activateBook(
  path: string,
  book: OpenedBook,
  message: string,
  { goHome = false }: { goHome?: boolean } = {}
): Promise<void> {
  const home = resolve('/');
  bookSwitching.value = true;
  try {
    setBookSettings(book.settings);
    setBookHolder(book.bookHolder);
    resetNav();
    resetReadCache();
    setDbSession(book);
    setActiveBookPath(path);
    bookRevision.value += 1;
    rememberBook(path);
    if (goHome && (page.url.pathname !== home || page.url.search)) {
      await goto(home, { replaceState: true });
    }
  } finally {
    bookSwitching.value = false;
  }
  toast.success(message);
}

/** Ask about in-flight form edits, then run the switch. A switch that fails
 * (or is cancelled) re-arms the guard so edits stay protected. */
async function withDiscardCheck(run: () => Promise<boolean>): Promise<boolean> {
  if (!(await confirmDiscardIfDirty())) return false;
  try {
    return await run();
  } finally {
    clearDiscardWaiver();
  }
}

/** Open a book at a known path (welcome drag-and-drop). Confirms before
 * abandoning in-flight form edits; failures toast and return false so callers
 * can keep the user on the welcome screen. */
export async function openBookAt(path: string): Promise<boolean> {
  return withDiscardCheck(() => openBookAtPath(path));
}

/**
 * Swap in a book whose file has already been chosen. Content changes, so
 * in-flight pages return home rather than holding on to stale accounts.
 */
async function openBookAtPath(path: string): Promise<boolean> {
  if (switching) return false;
  switching = true;
  try {
    const result = await openBook(path);
    await activateBook(path, result, `Opened ${bookDisplayName(path)}`, { goHome: true });
    return true;
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t open that book'));
    return false;
  } finally {
    switching = false;
  }
}

/** Sent by `launch.rs` when another launch handed over a book to open. */
const BOOK_OPEN_REQUESTED = 'book-open-requested';

/**
 * Open the book another launch asked for (`spendo <file>` while Spendo is
 * already running hands its arguments to this window), unless it is the open
 * one already. Goes through `openBookAt`, so unsaved edits are asked about.
 */
export async function openRequestedBook(): Promise<boolean> {
  let path: string | null;
  try {
    path = await takePendingBookOpen();
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t open that book'));
    return false;
  }
  if (!path || path === activeBookPath.value) return false;
  return openBookAt(path);
}

/** Open each book another launch hands over (see `openRequestedBook`). */
export function listenForOpenRequests(): Promise<UnlistenFn> {
  return listen(BOOK_OPEN_REQUESTED, () => void openRequestedBook());
}

export async function openBookViaDialog(): Promise<boolean> {
  if (switching) return false;
  let selected: string | string[] | null;
  try {
    selected = await open({ multiple: false, filters: [BOOK_FILTER] });
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t open the file picker'));
    return false;
  }
  if (!selected || Array.isArray(selected)) return false;
  // Ask only after a file is chosen, so canceling the picker doesn’t waive edits.
  return withDiscardCheck(() => openBookAtPath(selected));
}

/** Create a book at a user-chosen path. `currency` defaults to the locale’s
 * when the caller (welcome screen) doesn’t offer a picker. */
export async function createBookViaDialog(currency?: string): Promise<boolean> {
  if (switching) return false;
  let target: string | null;
  try {
    target = await save({ defaultPath: 'book.spendo', filters: [SAVE_FILTER] });
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t open the save dialog'));
    return false;
  }
  if (!target) return false;
  // Ask only after a path is chosen, so canceling the picker doesn’t waive edits.
  const file = ensureSpendoExtension(target);
  const base = currency ?? defaultCurrencyForLocale(appSettings.value.locale);
  return withDiscardCheck(async () => {
    switching = true;
    try {
      const result = await createBookAt(file, base);
      await activateBook(file, result, `Book created (${base})`, { goHome: true });
      return true;
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t create that book'));
      return false;
    } finally {
      switching = false;
    }
  });
}

export async function saveBookAsViaDialog(): Promise<boolean> {
  if (switching || !dbSession.value) return false;
  let target: string | null;
  try {
    target = await save({ defaultPath: 'book.spendo', filters: [SAVE_FILTER] });
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t open the save dialog'));
    return false;
  }
  if (!target) return false;
  const file = ensureSpendoExtension(target);
  switching = true;
  try {
    const result = await saveBookAs(file);
    await activateBook(file, result, `Book saved as ${bookDisplayName(file)}`);
    return true;
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t save that book'));
    return false;
  } finally {
    switching = false;
  }
}

/** Writes are persisted live, but an open form may hold unsubmitted edits, so
 * confirm those first. The layout’s empty-session guard would redirect anyway;
 * `goto` makes it immediate. */
export async function closeActiveBook(): Promise<boolean> {
  if (switching) return false;
  if (!activeBookPath.value) {
    toast.error('No book open');
    return false;
  }
  return withDiscardCheck(async () => {
    switching = true;
    try {
      await closeBook();
      resetNav();
      resetCatalog();
      resetReadCache();
      setBookHolder(null);
      setDbSession(null);
      setActiveBookPath(null);
      resetBookSettings();
      toast.success('Book closed');
      await goto(resolve('/'));
      return true;
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t close the book'));
      return false;
    } finally {
      switching = false;
    }
  });
}

/** Restore a snapshot into the open book. The file stays the same but every
 * row may change, so it is handled like a switch: discard check, fresh
 * session, back home. */
export async function restoreBackupFile(fileName: string): Promise<boolean> {
  const path = activeBookPath.value;
  if (switching || !path) return false;
  return withDiscardCheck(async () => {
    switching = true;
    try {
      const result = await restoreBackup(fileName);
      await activateBook(path, result, 'Backup restored', { goHome: true });
      return true;
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t restore that backup'));
      return false;
    } finally {
      switching = false;
    }
  });
}

let reloading: Promise<boolean> | null = null;

/**
 * Reopen the book when another device replaced its file (sync tools rename a
 * fresh copy over it). Runs on window focus and whenever a command failed with
 * `bookChanged`; concurrent callers share one attempt. Unlike a switch it
 * stays on the current page and keeps form edits: the old file is gone, so
 * there is nothing to discard, and mounted pages refetch via `bookRevision`.
 * Returns `true` when the book was reloaded.
 */
export function reloadBookIfChanged(): Promise<boolean> {
  if (switching || !activeBookPath.value) return Promise.resolve(false);
  reloading ??= (async () => {
    try {
      const wasReadOnly = dbSession.value?.summary.readOnly ?? false;
      const result = await reloadChangedBook();
      if (!result) return false;
      setBookSettings(result.settings);
      setBookHolder(result.bookHolder);
      resetNav();
      resetReadCache();
      setDbSession(result);
      bookRevision.value += 1;
      // A reload also follows who holds the book (device presence).
      if (result.summary.readOnly && !wasReadOnly) {
        toast.info('This book is now open on another device, so it’s read-only here');
      } else if (!result.summary.readOnly && wasReadOnly) {
        toast.success('No other device has this book open now. You can edit it again');
      } else {
        toast.success('This book was updated on another device. Reloaded.');
      }
      return true;
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t reload the book'));
      return false;
    } finally {
      reloading = null;
    }
  })();
  return reloading;
}

/**
 * Make the open book writable here although another device holds it (device
 * presence). The file stays the same, so like a reload it keeps the page and
 * refetches through `bookRevision`; the other device turns read-only when it
 * next gets focus.
 */
export async function takeOverActiveBook(): Promise<boolean> {
  if (switching || !activeBookPath.value) return false;
  switching = true;
  try {
    const result = await takeOverBook();
    setBookSettings(result.settings);
    setBookHolder(result.bookHolder);
    resetNav();
    resetReadCache();
    setDbSession(result);
    bookRevision.value += 1;
    toast.success('You can edit this book here now');
    return true;
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t take over this book'));
    return false;
  } finally {
    switching = false;
  }
}

export async function copyActiveBookPath(): Promise<boolean> {
  const path = activeBookPath.value;
  if (!path) return false;
  try {
    await navigator.clipboard.writeText(path);
    toast.success('Book path copied');
    return true;
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t copy that path'));
    return false;
  }
}

/** Reveal the active book file in the OS file manager. */
export async function revealActiveBook(): Promise<boolean> {
  const path = activeBookPath.value;
  if (!path) return false;
  try {
    await revealItemInDir(path);
    return true;
  } catch (e: unknown) {
    toast.error(errMsg(e, 'We couldn’t open that folder'));
    return false;
  }
}
