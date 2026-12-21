import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
  navigating: { to: null as unknown },
  dataRevision: { value: 0 },
  accountsRevision: { value: 0 },
  tagsRevision: { value: 0 },
  payeesRevision: { value: 0 },
  reconcileRevision: { value: 0 },
  settingsRevision: { value: 0 },
  dbSession: { value: null as { bookGeneration: number } | null },
  refreshSession: vi.fn(),
  handlers: {} as Record<string, (event: { payload: unknown }) => void>
}));

vi.mock('$app/state', () => ({ navigating: state.navigating }));
vi.mock('$lib/stores/db.svelte', () => ({
  dataRevision: state.dataRevision,
  accountsRevision: state.accountsRevision,
  tagsRevision: state.tagsRevision,
  payeesRevision: state.payeesRevision,
  reconcileRevision: state.reconcileRevision,
  settingsRevision: state.settingsRevision,
  dbSession: state.dbSession,
  refreshSession: state.refreshSession
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: (name: string, handler: (event: { payload: unknown }) => void) => {
    state.handlers[name] = handler;
    return Promise.resolve(() => {});
  }
}));

const { bookMutated, listenForBookMutations } = await import('./book-mutations');

const refreshes = () => [state.dataRevision.value, state.refreshSession.mock.calls.length];
const domainRevisions = () => ({
  data: state.dataRevision.value,
  accounts: state.accountsRevision.value,
  tags: state.tagsRevision.value,
  payees: state.payeesRevision.value,
  reconcile: state.reconcileRevision.value,
  settings: state.settingsRevision.value
});

describe('bookMutated', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    state.navigating.to = null;
    state.dataRevision.value = 0;
    state.accountsRevision.value = 0;
    state.tagsRevision.value = 0;
    state.payeesRevision.value = 0;
    state.reconcileRevision.value = 0;
    state.settingsRevision.value = 0;
    state.dbSession.value = { bookGeneration: 2 };
    state.refreshSession.mockClear();
  });

  afterEach(() => {
    vi.runAllTimers();
    vi.useRealTimers();
  });

  it('refreshes once for a burst of writes, and again for a later one', () => {
    bookMutated(2);
    bookMutated(2);
    expect(refreshes()).toEqual([0, 0]);
    vi.runAllTimers();
    expect(refreshes()).toEqual([1, 1]);
    bookMutated(2);
    vi.runAllTimers();
    expect(refreshes()).toEqual([2, 2]);
  });

  it('a steady stream of writes cannot postpone the refresh', () => {
    for (let i = 0; i < 10; i += 1) {
      bookMutated(2);
      vi.advanceTimersByTime(20);
    }
    expect(state.dataRevision.value).toBeGreaterThan(1);
  });

  it('ignores a write to a book that was swapped or closed', () => {
    bookMutated(1, ['accounts']);
    vi.runAllTimers();
    expect(refreshes()).toEqual([0, 0]);
    expect(domainRevisions()).toEqual({
      data: 0,
      accounts: 0,
      tags: 0,
      payees: 0,
      reconcile: 0,
      settings: 0
    });

    // Swapped while the write waited: the swap refetched everything already,
    // and queued domains from the previous book must not leak into the next burst.
    bookMutated(2, ['accounts']);
    state.dbSession.value = { bookGeneration: 3 };
    vi.runAllTimers();
    expect(refreshes()).toEqual([0, 0]);

    bookMutated(3, ['settings']);
    vi.runAllTimers();
    expect(domainRevisions()).toEqual({
      data: 1,
      accounts: 0,
      tags: 0,
      payees: 0,
      reconcile: 0,
      settings: 1
    });
    expect(state.refreshSession).not.toHaveBeenCalled();

    bookMutated(3);
    state.dbSession.value = null;
    vi.runAllTimers();
    expect(state.dataRevision.value).toBe(1);
  });

  it('accepts a newer generation than the session (Clear all data)', () => {
    bookMutated(3);
    vi.runAllTimers();
    expect(refreshes()).toEqual([1, 1]);
  });

  it('waits for a navigation to finish', () => {
    state.navigating.to = {};
    bookMutated(2);
    vi.advanceTimersByTime(500);
    expect(refreshes()).toEqual([0, 0]);
    state.navigating.to = null;
    vi.runAllTimers();
    expect(refreshes()).toEqual([1, 1]);
  });

  it('bumps only affected domain revisions and skips refreshSession for non-summary domains', () => {
    bookMutated(2, ['settings']);
    vi.runAllTimers();
    expect(domainRevisions()).toEqual({
      data: 1,
      accounts: 0,
      tags: 0,
      payees: 0,
      reconcile: 0,
      settings: 1
    });
    expect(state.refreshSession).toHaveBeenCalledTimes(0);

    // Coalesce multiple non-summary writes in one burst: still no session refresh.
    bookMutated(2, ['reconcile']);
    bookMutated(2, ['tags']);
    bookMutated(2, ['payees']);
    vi.runAllTimers();
    expect(domainRevisions()).toEqual({
      data: 2,
      accounts: 0,
      tags: 1,
      payees: 1,
      reconcile: 1,
      settings: 1
    });
    expect(state.refreshSession).toHaveBeenCalledTimes(0);
  });

  it('unions domains across a 50ms burst and refreshes session when any summary domain changes', () => {
    // Transaction create + attachment write within 50ms.
    bookMutated(2, ['transactions', 'tags', 'payees']);
    bookMutated(2, ['transactions']);
    vi.runAllTimers();
    expect(domainRevisions()).toEqual({
      data: 1,
      accounts: 0,
      tags: 1,
      payees: 1,
      reconcile: 0,
      settings: 0
    });
    expect(state.refreshSession).toHaveBeenCalledTimes(1);

    // Mixed non-summary + summary domain in the same burst refreshes session once.
    bookMutated(2, ['settings']);
    bookMutated(2, ['accounts']);
    vi.runAllTimers();
    expect(domainRevisions()).toEqual({
      data: 2,
      accounts: 1,
      tags: 1,
      payees: 1,
      reconcile: 0,
      settings: 1
    });
    expect(state.refreshSession).toHaveBeenCalledTimes(2);
  });

  it('treats missing or "all" domains as bumping every domain and refreshing session', () => {
    bookMutated(2);
    vi.runAllTimers();
    expect(domainRevisions()).toEqual({
      data: 1,
      accounts: 1,
      tags: 1,
      payees: 1,
      reconcile: 1,
      settings: 1
    });
    expect(state.refreshSession).toHaveBeenCalledTimes(1);

    bookMutated(2, ['all']);
    vi.runAllTimers();
    expect(domainRevisions()).toEqual({
      data: 2,
      accounts: 2,
      tags: 2,
      payees: 2,
      reconcile: 2,
      settings: 2
    });
    expect(state.refreshSession).toHaveBeenCalledTimes(2);
  });

  it('refreshes session for prices, budgets, and schedules without bumping catalog domains', () => {
    for (const domain of ['prices', 'budgets', 'schedules']) {
      bookMutated(2, [domain]);
      vi.runAllTimers();
    }
    expect(domainRevisions()).toEqual({
      data: 3,
      accounts: 0,
      tags: 0,
      payees: 0,
      reconcile: 0,
      settings: 0
    });
    expect(state.refreshSession).toHaveBeenCalledTimes(3);
  });

  it('listens for the backend event with and without domains', async () => {
    await listenForBookMutations();
    state.handlers['book-mutated']({ payload: { bookGeneration: 2 } });
    vi.runAllTimers();
    expect(refreshes()).toEqual([1, 1]);

    state.handlers['book-mutated']({ payload: { bookGeneration: 2, domains: ['reconcile'] } });
    vi.runAllTimers();
    expect(refreshes()).toEqual([2, 1]);
    expect(state.reconcileRevision.value).toBe(2);
    expect(state.accountsRevision.value).toBe(1);
  });
});
