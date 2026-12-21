import type { BackendErrorKind } from '$lib/tauri';
import { untrack } from 'svelte';
import { bookRevision, bookSwitching, dataRevision } from '$lib/stores/db.svelte';
import { today } from '$lib/utils/date-strings.svelte';
import { errKind, errMsg } from '$lib/utils/error';

const READ_CACHE_MAX = 24;
// eslint-disable-next-line svelte/prefer-svelte-reactivity -- module-level LRU read cache keyed by reactive revisions, not observed directly
const readCache = new Map<string, unknown>();
let cachedBookRevision = -1;

/** Clear the module-level read cache (book switches, closes, and tests). */
export function resetReadCache(): void {
  readCache.clear();
  cachedBookRevision = -1;
}

function syncCacheBook(rev: number): void {
  if (cachedBookRevision !== rev) {
    readCache.clear();
    cachedBookRevision = rev;
  }
}

type CacheLookup<T> = { hit: true; value: T } | { hit: false };

function cacheGet<T>(key: string): CacheLookup<T> {
  if (!readCache.has(key)) return { hit: false };
  const value = readCache.get(key) as T;
  // Refresh insertion order for LRU eviction.
  readCache.delete(key);
  readCache.set(key, value);
  return { hit: true, value };
}

function cacheSet(key: string, value: unknown): void {
  if (readCache.has(key)) readCache.delete(key);
  readCache.set(key, value);
  while (readCache.size > READ_CACHE_MAX) {
    const oldest = readCache.keys().next().value;
    if (oldest !== undefined) readCache.delete(oldest);
  }
}

function buildFullKey(
  keyFn: (() => string | null) | undefined,
  bRev: number,
  dRev: number,
  day: string
): string | null {
  if (!keyFn) return null;
  const raw = keyFn();
  if (raw === null) return null;
  return `${bRev}:${dRev}:${day}:${raw}`;
}

export interface AsyncDataConfig<T> {
  /** Whether fetching should happen (e.g. a DB session exists). */
  enabled: () => boolean;
  /**
   * The backend invocation. Called inside an effect, so reactive reads here
   * are tracked and re-trigger the fetch. Must return a fresh promise.
   */
  fetch: () => Promise<T>;
  /**
   * Optional key for the revision-scoped LRU read cache. Must read every
   * reactive parameter that affects `fetch()` so cache hits still track
   * parameter changes. Returning `null` bypasses the cache for that call.
   */
  cacheKey?: () => string | null;
  /**
   * Runs with the resolved value after built-in state is updated (only when
   * the result was not superseded). Use for post-processing such as
   * expanding tree nodes.
   */
  onSuccess?: (data: T) => void;
  /**
   * Extra failure handling (e.g. a toast) for pages that don’t surface the
   * built-in `error` state inline.
   */
  onError?: (message: string) => void;
  /** Fallback message used by errMsg() on failure. */
  label: string;
}

export interface AsyncDataStateBox<T> {
  data: T | null;
  loading: boolean;
  error: string | null;
  errorKind: BackendErrorKind | null;
}

/**
 * Pure controller behind {@link useAsyncData}, separated (like
 * `createUnsavedGuardController`) so every cache hit, LRU eviction, reload,
 * invalidation and cancellation transition can be unit-tested under Node.
 */
export function createAsyncDataController<T>(
  { enabled, fetch, cacheKey, onSuccess, onError, label }: AsyncDataConfig<T>,
  state: AsyncDataStateBox<T>
) {
  let seenRevision = untrack(() => dataRevision.value);
  let seenReloadSeq = 0;

  function lookupInitial(): CacheLookup<T> {
    if (!cacheKey) return { hit: false };
    return untrack(() => {
      if (!enabled() || bookSwitching.value) return { hit: false };
      syncCacheBook(bookRevision.value);
      const key = buildFullKey(cacheKey, bookRevision.value, dataRevision.value, today.value);
      return key !== null ? cacheGet<T>(key) : { hit: false };
    });
  }

  function run(active: boolean, reloadSeq: number): (() => void) | undefined {
    if (!active) {
      state.data = null;
      state.loading = false;
      state.error = null;
      state.errorKind = null;
      return;
    }
    if (bookSwitching.value) return;

    let cancelled = false;
    const forcedReload = reloadSeq !== seenReloadSeq;
    seenReloadSeq = reloadSeq;
    const bRev = bookRevision.value;
    const dRev = dataRevision.value;
    const day = cacheKey ? today.value : '';
    const afterWrite = dRev !== seenRevision;
    seenRevision = dRev;

    syncCacheBook(bRev);
    const fullKey = cacheKey ? buildFullKey(cacheKey, bRev, dRev, day) : null;

    if (!forcedReload && fullKey !== null) {
      const cached = cacheGet<T>(fullKey);
      if (cached.hit) {
        state.data = cached.value;
        state.loading = false;
        state.error = null;
        state.errorKind = null;
        untrack(() => onSuccess?.(cached.value));
        return;
      }
    }

    if (!afterWrite || untrack(() => state.data) === null) {
      state.loading = true;
      state.error = null;
      state.errorKind = null;
    }

    void (async () => {
      let result: T;
      try {
        result = await fetch();
      } catch (e) {
        if (cancelled) return;
        state.error = errMsg(e, label);
        state.errorKind = errKind(e);
        state.loading = false;
        onError?.(state.error);
        return;
      }
      if (cancelled) return;
      if (
        fullKey !== null &&
        bookRevision.value === bRev &&
        dataRevision.value === dRev &&
        today.value === day
      ) {
        syncCacheBook(bRev);
        cacheSet(fullKey, result);
      }
      state.data = result;
      state.loading = false;
      state.error = null;
      state.errorKind = null;
      onSuccess?.(result);
    })();

    return () => {
      cancelled = true;
    };
  }

  return { lookupInitial, run };
}

/**
 * Effect-scoped async fetch with cancellation, replacing the repeated
 * `let cancelled = false; …; return () => { cancelled = true }` boilerplate.
 * Re-runs whenever the reactive state read by `enabled`/`fetch` changes, after
 * the open book was swapped or reloaded in place (`bookRevision`) and after
 * any write to it (`dataRevision`); stale results are dropped. Previous data is
 * kept while refetching.
 *
 * When `cacheKey` is given, resolved payloads are cached in a small LRU keyed
 * by `(bookRevision, dataRevision, today, key)` so back/forward and cross-route
 * navigation paint synchronously with zero skeleton and zero IPC.
 *
 * A refetch after a write happens in the background: the user didn't ask for
 * it and may be typing or ticking rows, so with data on screen it leaves
 * `loading` alone (which dims the page and drops focus).
 */
export function useAsyncData<T>(config: AsyncDataConfig<T>) {
  let data = $state.raw<T | null>(null);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let errorKind = $state<BackendErrorKind | null>(null);
  let reloadSeq = $state(0);

  const controller = createAsyncDataController(config, {
    get data() {
      return data;
    },
    set data(v) {
      data = v;
    },
    get loading() {
      return loading;
    },
    set loading(v) {
      loading = v;
    },
    get error() {
      return error;
    },
    set error(v) {
      error = v;
    },
    get errorKind() {
      return errorKind;
    },
    set errorKind(v) {
      errorKind = v;
    }
  });

  const initialHit = controller.lookupInitial();
  if (initialHit.hit) data = initialHit.value;

  // A boolean of its own, so a fresh session summary (after every write, with
  // `enabled` reading `dbSession.value`) doesn't refetch a second time.
  const active = $derived(config.enabled());

  $effect(() => controller.run(active, reloadSeq));

  return {
    get data(): T | null {
      return data;
    },
    get loading(): boolean {
      return loading;
    },
    get error(): string | null {
      return error;
    },
    /** Backend `AppError` kind of the failure (e.g. `'notFound'`), if any. */
    get errorKind(): BackendErrorKind | null {
      return errorKind;
    },
    reload(): void {
      reloadSeq++;
    }
  };
}
