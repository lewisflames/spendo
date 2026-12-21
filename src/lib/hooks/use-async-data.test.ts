import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { bookRevision, bookSwitching, dataRevision } from '$lib/stores/db.svelte';
import { today, todayStr } from '$lib/utils/date-strings.svelte';
import {
  createAsyncDataController,
  resetReadCache,
  useAsyncData,
  type AsyncDataConfig,
  type AsyncDataStateBox
} from './use-async-data.svelte';

async function flushMicrotasks(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

function makeHarness<T>(config: AsyncDataConfig<T>) {
  const state: AsyncDataStateBox<T> = {
    data: null,
    loading: false,
    error: null,
    errorKind: null
  };
  const controller = createAsyncDataController(config, state);
  const initial = controller.lookupInitial();
  if (initial.hit) state.data = initial.value;
  let reloadSeq = 0;
  let cleanup: (() => void) | undefined;

  return {
    state,
    run() {
      cleanup?.();
      cleanup = controller.run(config.enabled(), reloadSeq);
    },
    reload() {
      reloadSeq += 1;
      this.run();
    },
    dispose() {
      cleanup?.();
      cleanup = undefined;
    }
  };
}

describe('useAsyncData revision-keyed LRU read cache', () => {
  beforeEach(() => {
    bookRevision.value = 1;
    dataRevision.value = 1;
    bookSwitching.value = false;
    today.value = todayStr();
    resetReadCache();
  });

  afterEach(() => {
    resetReadCache();
    today.value = todayStr();
    bookSwitching.value = false;
  });

  it('populates cache on miss and initializes synchronously with zero IPC on remount hit', async () => {
    const payload = { items: [1, 2, 3] };
    const fetcher = vi.fn(async () => payload);
    const onSuccess1 = vi.fn();

    const first = makeHarness({
      enabled: () => true,
      cacheKey: () => 'tx:page=1',
      fetch: fetcher,
      onSuccess: onSuccess1,
      label: 'load'
    });
    expect(first.state.data).toBeNull();
    first.run();
    expect(first.state.loading).toBe(true);
    await flushMicrotasks();

    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(first.state.data).toBe(payload);
    expect(first.state.loading).toBe(false);
    expect(onSuccess1).toHaveBeenCalledWith(payload);

    // Second instance initializes synchronously from cache (0ms, no skeleton, no IPC).
    const onSuccess2 = vi.fn();
    const second = makeHarness({
      enabled: () => true,
      cacheKey: () => 'tx:page=1',
      fetch: fetcher,
      onSuccess: onSuccess2,
      label: 'load'
    });
    expect(second.state.data).toBe(payload);
    expect(second.state.loading).toBe(false);
    second.run();
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(onSuccess2).toHaveBeenCalledWith(payload);

    // Direct `useAsyncData()` also populates `.data` synchronously on mount hit.
    const hook = useAsyncData({
      enabled: () => true,
      cacheKey: () => 'tx:page=1',
      fetch: fetcher,
      label: 'load'
    });
    expect(hook.data).toBe(payload);
    expect(hook.loading).toBe(false);
  });

  it('serves cached entries on key switches while still supporting explicit reload()', async () => {
    let call = 0;
    const fetcher = vi.fn(async (id: string) => ({ id, version: ++call }));
    let currentId = 'a';

    const h = makeHarness({
      enabled: () => true,
      cacheKey: () => `detail:${currentId}`,
      fetch: () => fetcher(currentId),
      label: 'load'
    });
    h.run();
    await flushMicrotasks();
    expect(h.state.data).toEqual({ id: 'a', version: 1 });

    // Switch to 'b' (miss -> fetches).
    currentId = 'b';
    h.run();
    await flushMicrotasks();
    expect(h.state.data).toEqual({ id: 'b', version: 2 });
    expect(fetcher).toHaveBeenCalledTimes(2);

    // Switch back to 'a' (cache hit -> no IPC).
    currentId = 'a';
    h.run();
    expect(h.state.data).toEqual({ id: 'a', version: 1 });
    expect(h.state.loading).toBe(false);
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(2);

    // Explicit reload() bypasses cache read and overwrites cache with fresh result.
    h.reload();
    expect(h.state.loading).toBe(true);
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(3);
    expect(h.state.data).toEqual({ id: 'a', version: 3 });

    const remount = makeHarness({
      enabled: () => true,
      cacheKey: () => 'detail:a',
      fetch: () => fetcher('a'),
      label: 'load'
    });
    expect(remount.state.data).toEqual({ id: 'a', version: 3 });
    remount.run();
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(3);
  });

  it('invalidates on dataRevision, bookRevision, today rollover, and resetReadCache', async () => {
    let n = 0;
    const fetcher = vi.fn(async () => ++n);

    const h = makeHarness({
      enabled: () => true,
      cacheKey: () => 'budgets:2026',
      fetch: fetcher,
      label: 'load'
    });
    h.run();
    await flushMicrotasks();
    expect(h.state.data).toBe(1);

    // Write invalidates via dataRevision (refetches in background with loading=false).
    dataRevision.value += 1;
    h.run();
    expect(h.state.loading).toBe(false);
    await flushMicrotasks();
    expect(h.state.data).toBe(2);

    // Midnight rollover invalidates via today.value.
    today.value = '2099-01-01';
    h.run();
    await flushMicrotasks();
    expect(h.state.data).toBe(3);

    // Book switch invalidates and purges previous book entries.
    bookRevision.value += 1;
    h.run();
    await flushMicrotasks();
    expect(h.state.data).toBe(4);

    // resetReadCache forces next mount to miss.
    resetReadCache();
    const fresh = makeHarness({
      enabled: () => true,
      cacheKey: () => 'budgets:2026',
      fetch: fetcher,
      label: 'load'
    });
    expect(fresh.state.data).toBeNull();
    fresh.run();
    await flushMicrotasks();
    expect(fresh.state.data).toBe(5);
  });

  it('evicts the least-recently-used entry past 24 entries and never caches errors or null keys', async () => {
    const fetcher = vi.fn(async (k: string) => `val:${k}`);
    let key = 'k0';

    const h = makeHarness({
      enabled: () => true,
      cacheKey: () => key,
      fetch: () => fetcher(key),
      label: 'load'
    });
    h.run();
    await flushMicrotasks();

    // Fill cache to capacity (k0..k23 = 24 entries).
    for (let i = 1; i < 24; i++) {
      key = `k${i}`;
      h.run();
      await flushMicrotasks();
    }
    expect(fetcher).toHaveBeenCalledTimes(24);

    // Touch k0 so k1 becomes the oldest entry.
    key = 'k0';
    h.run();
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(24);

    // Insert k24 -> evicts k1, keeping k0.
    key = 'k24';
    h.run();
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(25);

    // k0 is still cached (0 extra fetches).
    key = 'k0';
    h.run();
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(25);
    expect(h.state.data).toBe('val:k0');

    // k1 was evicted -> fetches again.
    key = 'k1';
    h.run();
    await flushMicrotasks();
    expect(fetcher).toHaveBeenCalledTimes(26);

    // Failures are never cached.
    const failing = vi
      .fn<() => Promise<string>>()
      .mockRejectedValueOnce(new Error('boom'))
      .mockResolvedValueOnce('ok');
    const errH = makeHarness({
      enabled: () => true,
      cacheKey: () => 'flaky',
      fetch: failing,
      label: 'load'
    });
    errH.run();
    await flushMicrotasks();
    expect(errH.state.error).toBeTruthy();

    const retry = makeHarness({
      enabled: () => true,
      cacheKey: () => 'flaky',
      fetch: failing,
      label: 'load'
    });
    expect(retry.state.data).toBeNull();
    retry.run();
    await flushMicrotasks();
    expect(retry.state.data).toBe('ok');
    expect(failing).toHaveBeenCalledTimes(2);

    // cacheKey returning null bypasses cache.
    const uncached = vi.fn(async () => 'live');
    const u1 = makeHarness({
      enabled: () => true,
      cacheKey: () => null,
      fetch: uncached,
      label: 'load'
    });
    u1.run();
    await flushMicrotasks();
    const u2 = makeHarness({
      enabled: () => true,
      cacheKey: () => null,
      fetch: uncached,
      label: 'load'
    });
    u2.run();
    await flushMicrotasks();
    expect(uncached).toHaveBeenCalledTimes(2);
  });

  it('drops stale in-flight writes when revision moves before resolution', async () => {
    let resolveStale!: (value: string) => void;
    const fetcher = vi
      .fn<() => Promise<string>>()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveStale = resolve;
          })
      )
      .mockResolvedValueOnce('fresh');

    const h = makeHarness({
      enabled: () => true,
      cacheKey: () => 'race',
      fetch: fetcher,
      label: 'load'
    });
    h.run();
    // Write lands before first fetch settles.
    dataRevision.value += 1;
    h.run();
    await flushMicrotasks();
    expect(h.state.data).toBe('fresh');

    // Stale fetch settles later; must neither overwrite state nor poison cache.
    resolveStale('stale');
    await flushMicrotasks();
    expect(h.state.data).toBe('fresh');

    const next = makeHarness({
      enabled: () => true,
      cacheKey: () => 'race',
      fetch: fetcher,
      label: 'load'
    });
    expect(next.state.data).toBe('fresh');
  });
});
