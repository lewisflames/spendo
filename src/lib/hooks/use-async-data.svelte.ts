import type { BackendErrorKind } from '$lib/tauri';
import { untrack } from 'svelte';
import { bookRevision, bookSwitching, dataRevision } from '$lib/stores/db.svelte';
import { errKind, errMsg } from '$lib/utils/error';

interface AsyncDataConfig<T> {
  /** Whether fetching should happen (e.g. a DB session exists). */
  enabled: () => boolean;
  /**
   * The backend invocation. Called inside an effect, so reactive reads here
   * are tracked and re-trigger the fetch. Must return a fresh promise.
   */
  fetch: () => Promise<T>;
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

/**
 * Effect-scoped async fetch with cancellation, replacing the repeated
 * `let cancelled = false; …; return () => { cancelled = true }` boilerplate.
 * Re-runs whenever the reactive state read by `enabled`/`fetch` changes, after
 * the open book was swapped or reloaded in place (`bookRevision`) and after
 * any write to it (`dataRevision`); stale results are dropped. Previous data is
 * kept while refetching.
 *
 * A refetch after a write happens in the background: the user didn't ask for
 * it and may be typing or ticking rows, so with data on screen it leaves
 * `loading` alone (which dims the page and drops focus).
 */
export function useAsyncData<T>({ enabled, fetch, onSuccess, onError, label }: AsyncDataConfig<T>) {
  let data = $state.raw<T | null>(null);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let errorKind = $state<BackendErrorKind | null>(null);
  let reloadSeq = $state(0);
  // A boolean of its own, so a fresh session summary (after every write, with
  // `enabled` reading `dbSession.value`) doesn't refetch a second time.
  const active = $derived(enabled());
  let seenRevision = untrack(() => dataRevision.value);

  $effect(() => {
    if (!active) {
      data = null;
      loading = false;
      error = null;
      errorKind = null;
      return;
    }
    if (bookSwitching.value) return;

    let cancelled = false;
    void reloadSeq;
    void bookRevision.value;
    const afterWrite = dataRevision.value !== seenRevision;
    seenRevision = dataRevision.value;
    if (!afterWrite || untrack(() => data) === null) {
      loading = true;
      error = null;
      errorKind = null;
    }

    void (async () => {
      let result: T;
      try {
        result = await fetch();
      } catch (e) {
        if (cancelled) return;
        error = errMsg(e, label);
        errorKind = errKind(e);
        loading = false;
        onError?.(error);
        return;
      }
      if (cancelled) return;
      data = result;
      loading = false;
      error = null;
      errorKind = null;
      onSuccess?.(result);
    })();

    return () => {
      cancelled = true;
    };
  });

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
