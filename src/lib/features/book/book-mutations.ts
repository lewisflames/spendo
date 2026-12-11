import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { navigating } from '$app/state';
import { dataRevision, dbSession, refreshSession } from '$lib/stores/db.svelte';

/** Emitted by `db::with_conn` after a command that wrote to the book. */
const BOOK_MUTATED = 'book-mutated';

/** Writes this close together (a save and its attachments) refetch once. */
const SETTLE_MS = 50;

let timer: ReturnType<typeof setTimeout> | null = null;
/** Generation of the newest write waiting for the timer. */
let pending = 0;

/** A write to a book that isn't open anymore. A newer generation than the
 * session's is fine: Clear all data bumps it without reopening the book. */
function isStale(generation: number): boolean {
  return !dbSession.value || generation < dbSession.value.bookGeneration;
}

function settle(): void {
  // A page about to be left (the one a deleted row was open on) shouldn't
  // refetch what's gone; the rest catches up once the navigation is over.
  if (navigating.to) {
    timer = setTimeout(settle, SETTLE_MS);
    return;
  }
  timer = null;
  // The book may have been swapped while the write waited.
  if (isStale(pending)) return;
  dataRevision.value += 1;
  refreshSession();
}

/**
 * The backend wrote to the book in `generation`: refresh the session summary
 * and, through `dataRevision`, every mounted query and the nav badges. The
 * first write of a burst starts the timer, so a steady stream still refreshes.
 */
export function bookMutated(generation: number): void {
  if (isStale(generation)) return;
  pending = Math.max(pending, generation);
  timer ??= setTimeout(settle, SETTLE_MS);
}

/** Refresh after every write, whichever command or background task made it. */
export function listenForBookMutations(): Promise<UnlistenFn> {
  return listen<{ bookGeneration: number }>(BOOK_MUTATED, (event) =>
    bookMutated(event.payload.bookGeneration)
  );
}
