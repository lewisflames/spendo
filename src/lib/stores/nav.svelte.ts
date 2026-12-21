import { fetchNavBadges, type NavBadges } from '$lib/tauri';
import { updates } from './updates.svelte';

export const navBadges = $state<{ value: NavBadges }>({
  value: { dueSchedules: 0, unclearedTransactions: 0 }
});

let requestSeq = 0;
let navSeeded = false;

/** Adopt a nav-badges snapshot from the backend (`bootstrap_session`) without an IPC. */
export function setNavBadges(badges: NavBadges | null, markSeeded = false): void {
  requestSeq += 1;
  navBadges.value = badges ?? { dueSchedules: 0, unclearedTransactions: 0 };
  navSeeded = markSeeded;
}

/** Consume the one-shot seeded flag so the layout skips its first redundant badge fetch after bootstrap. */
export function consumeNavSeeded(): boolean {
  if (!navSeeded) return false;
  navSeeded = false;
  return true;
}

/** Refresh the sidebar badges (the layout does after every write and
 * navigation). Failures keep the previous
 * values: the shell must never break on a transient query error. Responses
 * from an older refresh are dropped so a fast book switch cannot overwrite
 * the new book’s nav. */
export async function refreshNav(): Promise<void> {
  navSeeded = false;
  const seq = ++requestSeq;
  try {
    const badges = await fetchNavBadges();
    if (seq !== requestSeq) return;
    navBadges.value = badges;
  } catch {
    // keep previous values — a later navigation retries
  }
}

/**
 * Drop cached badges on book switches so the sidebar can’t briefly show the
 * previous book’s counts. Bumps the request
 * sequence so an in-flight refresh for the old book is discarded.
 */
export function resetNav(): void {
  setNavBadges(null, false);
}

/** The sidebar's "Update available" entry: the newer version a check found,
 * or `null` to hide it. Reactive (reads the updates store). */
export function updateNavEntry(): { version: string } | null {
  const { status, version } = updates.value;
  return status === 'available' && version ? { version } : null;
}
