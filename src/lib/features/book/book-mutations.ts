import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { navigating } from '$app/state';
import {
  accountsRevision,
  dataRevision,
  dbSession,
  payeesRevision,
  reconcileRevision,
  refreshSession,
  settingsRevision,
  tagsRevision
} from '$lib/stores/db.svelte';

/** Emitted by `db::with_conn` after a command that wrote to the book. */
const BOOK_MUTATED = 'book-mutated';

/** Writes this close together (a save and its attachments) refetch once. */
const SETTLE_MS = 50;

/** Domains that never change `DataSummary` totals, dates, or net worth. */
const NON_SUMMARY_DOMAINS: ReadonlySet<string> = new Set([
  'settings',
  'reconcile',
  'tags',
  'payees'
]);

export interface BookMutatedPayload {
  bookGeneration: number;
  domains?: string[];
}

let timer: ReturnType<typeof setTimeout> | null = null;
/** Generation of the newest write waiting for the timer. */
let pending = 0;
/** Union of mutation domains accumulated across the current debounce burst. */
const pendingDomains = new Set<string>();

/** A write to a book that isn't open anymore. A newer generation than the
 * session's is fine: Clear all data bumps it without reopening the book. */
function isStale(generation: number): boolean {
  return !dbSession.value || generation < dbSession.value.bookGeneration;
}

function needsSessionRefresh(domains: ReadonlySet<string>): boolean {
  if (domains.size === 0) return true;
  for (const domain of domains) {
    if (!NON_SUMMARY_DOMAINS.has(domain)) return true;
  }
  return false;
}

function settle(): void {
  // A page about to be left (the one a deleted row was open on) shouldn't
  // refetch what's gone; the rest catches up once the navigation is over.
  if (navigating.to) {
    timer = setTimeout(settle, SETTLE_MS);
    return;
  }
  timer = null;
  const domains = new Set(pendingDomains);
  pendingDomains.clear();
  // The book may have been swapped while the write waited.
  if (isStale(pending)) return;

  const isAll = domains.size === 0 || domains.has('all');
  dataRevision.value += 1;
  if (isAll || domains.has('accounts')) accountsRevision.value += 1;
  if (isAll || domains.has('tags')) tagsRevision.value += 1;
  if (isAll || domains.has('payees')) payeesRevision.value += 1;
  if (isAll || domains.has('reconcile')) reconcileRevision.value += 1;
  if (isAll || domains.has('settings')) settingsRevision.value += 1;

  if (needsSessionRefresh(domains)) {
    refreshSession();
  }
}

/**
 * The backend wrote to the book in `generation`: bump `dataRevision` and the
 * affected domain revisions (keeping unaffected catalog caches hot) and
 * refresh the session summary when a summary-affecting domain changed. The
 * first write of a burst starts the timer, so a steady stream still refreshes.
 */
export function bookMutated(generation: number, domains?: readonly string[]): void {
  if (isStale(generation)) return;
  pending = Math.max(pending, generation);
  if (!domains || domains.length === 0) {
    pendingDomains.add('all');
  } else {
    for (const domain of domains) pendingDomains.add(domain);
  }
  timer ??= setTimeout(settle, SETTLE_MS);
}

/** Refresh after every write, whichever command or background task made it. */
export function listenForBookMutations(): Promise<UnlistenFn> {
  return listen<BookMutatedPayload>(BOOK_MUTATED, (event) =>
    bookMutated(event.payload.bookGeneration, event.payload.domains)
  );
}
