import { fetchHomeData, fetchActiveBook, type DataSummary, type OpenedBook } from '$lib/tauri';
import { rememberBook } from './recent-books.svelte';

interface DbSession {
  summary: DataSummary;
  /** Backend `book_generation` of the summary; moves with every book swap. */
  bookGeneration: number;
}

let sessionValue = $state.raw<DbSession | null>(null);
export const dbSession: { value: DbSession | null } = {
  get value() {
    return sessionValue;
  },
  set value(v) {
    sessionValue = v;
  }
};

/** Active `.spendo` file, or `null` while book-less (fresh install). */
export const activeBookPath = $state<{ value: string | null }>({ value: null });

/**
 * Bumped when the open book was swapped (opened, restored, or reloaded in
 * place because another device replaced its file). `useAsyncData` reads it,
 * so every mounted page refetches.
 */
export const bookRevision = $state<{ value: number }>({ value: 0 });

/**
 * Bumped shortly after the backend wrote to the open book
 * (`book-mutations.ts`). `useAsyncData` and the nav badges read it, so no
 * mutation has to name what to refresh.
 */
export const dataRevision = $state<{ value: number }>({ value: 0 });

/**
 * True only during the first bootstrap fetch. Stays false for later
 * refreshes, so shell/redirect logic can tell a cold start apart from a
 * refresh without flapping.
 */
export const dbBootstrapping = $state<{ value: boolean }>({ value: true });

/**
 * True while `book-actions.ts` is adopting a swapped book and navigating home.
 * `useAsyncData` skips firing while set so outgoing routes don’t launch doomed
 * queries before unmounting, while `bookRevision` still bumps for layout-level
 * components (e.g. `AccountDialog`) that stay mounted across the switch.
 */
export const bookSwitching = $state<{ value: boolean }>({ value: false });

/**
 * Single write path for the session so every flow (bootstrap, refresh,
 * open/new/save, reload) goes through one place. Pass `null` to return to the empty
 * state. Bumps the sequence so in-flight refreshes from the previous book are
 * discarded instead of overwriting this state when they resolve.
 */
export function setDbSession(book: Pick<OpenedBook, 'summary' | 'bookGeneration'> | null) {
  sessionSeq += 1;
  dbSession.value = book ? { summary: book.summary, bookGeneration: book.bookGeneration } : null;
}

let bootstrapped = false;
let inflight: Promise<void> | null = null;
/** Bumped by every `setDbSession`; stale async results compare against it. */
let sessionSeq = 0;
/** Bumped by every `setActiveBookPath`; keeps `loadActiveBook` independent of session loads. */
let pathSeq = 0;

/**
 * Populate `dbSession` from the backend. Called by the layout once at startup
 * so deep-linked pages (e.g. Settings) see real state, and with `force` by
 * `refreshSession`.
 *
 * Concurrent callers share one in-flight fetch; refreshes never touch
 * `dbBootstrapping`.
 */
export function ensureDbSessionLoaded(force = false): Promise<void> {
  if (inflight) {
    return inflight;
  }
  if (!force && bootstrapped) {
    return Promise.resolve();
  }
  const isBootstrap = !bootstrapped;
  bootstrapped = true;
  if (isBootstrap) {
    dbBootstrapping.value = true;
  }
  const seq = sessionSeq;
  const p = fetchHomeData()
    .then((result) => {
      // A book switch or close landed while this fetch was in flight; its
      // summary belongs to the previous book and must not overwrite the new
      // session (or revive a closed one).
      if (seq !== sessionSeq) return;
      // A summary exists whenever a book is open, even an empty one — the
      // shell must stay so pages can show their empty states.
      const { summary, bookGeneration } = result;
      setDbSession(summary && { summary, bookGeneration });
    })
    .catch((e) => {
      // A failed bootstrap must not stick: allow a later call to retry so a
      // transient startup error doesn’t leave the session null forever.
      bootstrapped = false;
      throw e;
    });
  const q = p.finally(() => {
    if (inflight === q) {
      inflight = null;
    }
    if (isBootstrap) {
      dbBootstrapping.value = false;
    }
  });
  inflight = q;
  return q;
}

/**
 * Fire-and-forget summary refresh after a write (`book-mutations.ts` calls it
 * for every one; mutations don't). A fetch already in flight may have read the
 * book before the write, so this waits for it and fetches again. A failure is
 * ignored: the next write retries.
 */
export function refreshSession() {
  void (inflight ?? Promise.resolve())
    .catch(() => {})
    .then(() => ensureDbSessionLoaded(true))
    .catch(() => {});
}

/** Refresh `activeBookPath` from the backend. Failures keep the previous
 * value; pages that need the path surface their own errors. */
export async function loadActiveBook(): Promise<void> {
  const seq = pathSeq;
  try {
    const path = (await fetchActiveBook()).path;
    if (seq !== pathSeq) return;
    activeBookPath.value = path;
    // The last book reopens on startup without a switch; list it too.
    if (path) rememberBook(path);
  } catch {
    // ignore — a later navigation retries
  }
}

export function setActiveBookPath(path: string | null) {
  pathSeq += 1;
  activeBookPath.value = path;
}
