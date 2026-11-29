import { checkJournalIgnore, type JournalIgnoreWarning } from '$lib/tauri';

/** Set while Syncthing's `.stignore` lets the open book's journal sync. */
export const journalIgnoreWarning = $state<{ value: JournalIgnoreWarning | null }>({
  value: null
});

/** Book path whose warning the user dismissed. It returns on the next
 * launch: a synced journal can corrupt the book, so it isn't silenced for
 * good. */
export const dismissedJournalWarning = $state<{ value: string | null }>({ value: null });

let seq = 0;

/**
 * Check the `.stignore` around `path` (the open book), or clear the warning
 * without one. It's a hint, so failures just hide it; only the latest call's
 * answer is kept.
 */
export async function refreshJournalIgnore(path: string | null): Promise<void> {
  const mine = ++seq;
  if (!path) {
    journalIgnoreWarning.value = null;
    return;
  }
  try {
    const warning = await checkJournalIgnore();
    if (mine === seq) journalIgnoreWarning.value = warning;
  } catch {
    if (mine === seq) journalIgnoreWarning.value = null;
  }
}

export function dismissJournalWarning(path: string) {
  dismissedJournalWarning.value = path;
}
