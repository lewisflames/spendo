import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
  navigating: { to: null as unknown },
  dataRevision: { value: 0 },
  dbSession: { value: null as { bookGeneration: number } | null },
  refreshSession: vi.fn(),
  handlers: {} as Record<string, (event: { payload: unknown }) => void>
}));

vi.mock('$app/state', () => ({ navigating: state.navigating }));
vi.mock('$lib/stores/db.svelte', () => ({
  dataRevision: state.dataRevision,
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

describe('bookMutated', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    state.navigating.to = null;
    state.dataRevision.value = 0;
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
    bookMutated(1);
    vi.runAllTimers();
    expect(refreshes()).toEqual([0, 0]);

    // Swapped while the write waited: the swap refetched everything already.
    bookMutated(2);
    state.dbSession.value = { bookGeneration: 3 };
    vi.runAllTimers();
    expect(refreshes()).toEqual([0, 0]);

    bookMutated(3);
    state.dbSession.value = null;
    vi.runAllTimers();
    expect(refreshes()).toEqual([0, 0]);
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

  it('listens for the backend event', async () => {
    await listenForBookMutations();
    state.handlers['book-mutated']({ payload: { bookGeneration: 2 } });
    vi.runAllTimers();
    expect(refreshes()).toEqual([1, 1]);
  });
});
