import {
  bootstrapSession,
  fetchActiveBook,
  fetchHomeData,
  fetchNavBadges,
  type BootstrapSession,
  type DataSummary,
  type OpenedBook
} from '$lib/tauri';
import { setBookHolder } from './book-holder.svelte';
import { setBookSettings } from './book-settings.svelte';
import { setNavBadges } from './nav.svelte';
import { rememberBook } from './recent-books.svelte';
import { setTitleBar } from './title-bar.svelte';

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

/** Per-domain write revisions bumped by `book-mutations.ts` so reference caches stay hot across unrelated writes. */
export const accountsRevision = $state<{ value: number }>({ value: 0 });
export const tagsRevision = $state<{ value: number }>({ value: 0 });
export const payeesRevision = $state<{ value: number }>({ value: 0 });
export const reconcileRevision = $state<{ value: number }>({ value: 0 });
export const settingsRevision = $state<{ value: number }>({ value: 0 });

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
let bootstrapInflight: Promise<BootstrapOutcome> | null = null;
/** Bumped by every `setDbSession`; stale async results compare against it. */
let sessionSeq = 0;
/** Bumped by every `setActiveBookPath`; keeps `loadActiveBook` independent of session loads. */
let pathSeq = 0;

export interface BootstrapOutcome {
  pendingBookOpen: string | null;
}

export interface BootstrapOptions {
  /** Whether running in the Tauri desktop shell (plain browsers keep `titleBar = null`). */
  isDesktop?: boolean;
  /**
   * Optional hook run after `bootstrap_session` resolves and before adopting
   * `dbSession` (e.g. auto-posting due schedules so Overview doesn't fetch
   * twice on launch). Returning `true` refreshes summary & nav badges first.
   */
  onBeforeAdopt?: (result: BootstrapSession) => Promise<boolean>;
}

/**
 * Single-IPC cold boot: fetches summary, active book path, settings, nav
 * badges, presence holder, title bar, and any pending launch book in one call
 * and adopts every store atomically before ending `dbBootstrapping`.
 */
export function bootstrapAppSession(options: BootstrapOptions = {}): Promise<BootstrapOutcome> {
  if (bootstrapInflight) return bootstrapInflight;
  if (bootstrapped) return Promise.resolve({ pendingBookOpen: null });

  bootstrapped = true;
  dbBootstrapping.value = true;
  const seq = sessionSeq;
  const pSeq = pathSeq;

  const p = bootstrapSession()
    .then(async (result): Promise<BootstrapOutcome> => {
      if (options.isDesktop) setTitleBar(result.titleBar);
      // A book switch or close landed while bootstrap was in flight; its
      // snapshot belongs to the previous state and must not overwrite it.
      if (seq !== sessionSeq) return { pendingBookOpen: result.pendingBookOpen };

      let { summary, bookGeneration, navBadges } = result;
      const { activeBookPath: path, bookSettings, bookHolder } = result;

      if (options.onBeforeAdopt) {
        const mutated = await options.onBeforeAdopt(result);
        if (seq !== sessionSeq) return { pendingBookOpen: result.pendingBookOpen };
        if (mutated && summary) {
          try {
            const [freshHome, freshBadges] = await Promise.all([fetchHomeData(), fetchNavBadges()]);
            if (seq !== sessionSeq) return { pendingBookOpen: result.pendingBookOpen };
            summary = freshHome.summary;
            bookGeneration = freshHome.bookGeneration;
            navBadges = freshBadges;
          } catch {
            // keep bootstrap snapshot; mounted views still read live data
          }
        }
      }

      if (pSeq === pathSeq) {
        setActiveBookPath(path);
        // The last book reopens on startup without a switch; list it too.
        if (path) rememberBook(path);
      }
      setBookSettings(summary ? bookSettings : null);
      setBookHolder(summary ? bookHolder : null);
      setNavBadges(summary ? navBadges : null, Boolean(summary && navBadges));
      setDbSession(summary ? { summary, bookGeneration } : null);

      return { pendingBookOpen: result.pendingBookOpen };
    })
    .catch((e) => {
      // A failed bootstrap must not stick: allow a later call to retry so a
      // transient startup error doesn’t leave the session null forever.
      bootstrapped = false;
      if (options.isDesktop) {
        setTitleBar({ configurable: false, style: 'custom', current: 'custom' });
      }
      throw e;
    });

  const q = p.finally(() => {
    if (bootstrapInflight === q) bootstrapInflight = null;
    if (inflight === voidQ) inflight = null;
    dbBootstrapping.value = false;
  });
  const voidQ = q.then(
    () => undefined,
    () => undefined
  );
  bootstrapInflight = q;
  inflight = voidQ;
  return q;
}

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
