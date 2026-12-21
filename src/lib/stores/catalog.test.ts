import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { AccountListResult, PayeeSummary, TagSummary } from '$lib/tauri';

const mocks = vi.hoisted(() => ({
  fetchAccountList: vi.fn<() => Promise<AccountListResult>>(),
  fetchTags: vi.fn<() => Promise<TagSummary[]>>(),
  fetchPayees: vi.fn<() => Promise<PayeeSummary[]>>()
}));

vi.mock('$lib/tauri', () => ({
  fetchAccountList: mocks.fetchAccountList,
  fetchTags: mocks.fetchTags,
  fetchPayees: mocks.fetchPayees
}));

import {
  accountsRevision,
  bookRevision,
  dataRevision,
  payeesRevision,
  reconcileRevision,
  settingsRevision,
  tagsRevision
} from './db.svelte';
import {
  accountListCache,
  loadAccountList,
  loadPayees,
  loadTags,
  payeesCache,
  pickerAccountsCache,
  resetCatalog,
  tagsCache
} from './catalog.svelte';

const emptyAccounts = (totalAccounts: number): AccountListResult => ({
  trees: [],
  totalAccounts
});

describe('catalog cache', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    bookRevision.value = 0;
    dataRevision.value = 0;
    accountsRevision.value = 0;
    tagsRevision.value = 0;
    payeesRevision.value = 0;
    reconcileRevision.value = 0;
    settingsRevision.value = 0;
    resetCatalog();
  });

  it('deduplicates concurrent calls and serves cached results within the same revision', async () => {
    let resolveFetch!: (value: AccountListResult) => void;
    mocks.fetchAccountList.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveFetch = resolve;
        })
    );

    const p1 = loadAccountList();
    const p2 = loadAccountList();
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(1);

    const payload = emptyAccounts(12);
    resolveFetch(payload);
    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1).toBe(payload);
    expect(r2).toBe(payload);
    expect(accountListCache.value).toBe(payload);

    // Subsequent call within the same revision hits the cache with zero IPC.
    const r3 = await loadAccountList();
    expect(r3).toBe(payload);
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(1);
  });

  it('invalidates on accountsRevision and bookRevision bumps and ignores stale responses', async () => {
    let resolveStale!: (value: AccountListResult) => void;
    mocks.fetchAccountList
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveStale = resolve;
          })
      )
      .mockResolvedValueOnce(emptyAccounts(5))
      .mockResolvedValueOnce(emptyAccounts(9));

    const stalePromise = loadAccountList();
    // An account write lands before the stale fetch settles.
    accountsRevision.value += 1;
    const freshAfterWrite = await loadAccountList();
    expect(freshAfterWrite.totalAccounts).toBe(5);
    expect(accountListCache.value).toBe(freshAfterWrite);

    // Stale fetch settles afterwards; must not overwrite the newer cache entry.
    resolveStale(emptyAccounts(1));
    await stalePromise;
    expect(accountListCache.value?.totalAccounts).toBe(5);
    expect((await loadAccountList()).totalAccounts).toBe(5);
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(2);

    // Book switch invalidates too.
    bookRevision.value += 1;
    const afterSwitch = await loadAccountList();
    expect(afterSwitch.totalAccounts).toBe(9);
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(3);
  });

  it('keeps unaffected catalog caches hot across unrelated domain writes', async () => {
    const tag: TagSummary = { guid: 't1', name: 'trip', transactionCount: 2, lastUsed: null };
    const payee: PayeeSummary = { guid: 'p1', name: 'Acme', transactionCount: 3, lastUsed: null };
    mocks.fetchAccountList.mockResolvedValueOnce(emptyAccounts(6));
    mocks.fetchTags.mockResolvedValueOnce([tag]).mockResolvedValueOnce([]);
    mocks.fetchPayees.mockResolvedValueOnce([payee]).mockResolvedValueOnce([]);

    await Promise.all([loadAccountList(), loadTags(), loadPayees()]);
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(1);
    expect(mocks.fetchTags).toHaveBeenCalledTimes(1);
    expect(mocks.fetchPayees).toHaveBeenCalledTimes(1);

    // Transaction/reconcile/settings writes bump dataRevision + non-account domains.
    dataRevision.value += 1;
    reconcileRevision.value += 1;
    settingsRevision.value += 1;
    expect((await loadAccountList()).totalAccounts).toBe(6);
    expect(await loadTags()).toEqual([tag]);
    expect(await loadPayees()).toEqual([payee]);
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(1);
    expect(mocks.fetchTags).toHaveBeenCalledTimes(1);
    expect(mocks.fetchPayees).toHaveBeenCalledTimes(1);

    // A transaction edit that touches tags + payees leaves accountListCache hot.
    dataRevision.value += 1;
    tagsRevision.value += 1;
    payeesRevision.value += 1;
    expect((await loadAccountList()).totalAccounts).toBe(6);
    expect(await loadTags()).toEqual([]);
    expect(await loadPayees()).toEqual([]);
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(1);
    expect(mocks.fetchTags).toHaveBeenCalledTimes(2);
    expect(mocks.fetchPayees).toHaveBeenCalledTimes(2);
  });

  it('does not cache failures so retries refetch', async () => {
    const tag: TagSummary = { guid: 't1', name: 'trip', transactionCount: 2, lastUsed: null };
    mocks.fetchTags.mockRejectedValueOnce(new Error('temporary')).mockResolvedValueOnce([tag]);

    await expect(loadTags()).rejects.toThrow('temporary');
    expect(tagsCache.value).toBeNull();

    const recovered = await loadTags();
    expect(recovered).toEqual([tag]);
    expect(tagsCache.value).toEqual([tag]);
    expect(mocks.fetchTags).toHaveBeenCalledTimes(2);
  });

  it('caches payees independently of accounts and tags', async () => {
    const payee: PayeeSummary = { guid: 'p1', name: 'Acme', transactionCount: 3, lastUsed: null };
    mocks.fetchPayees.mockResolvedValueOnce([payee]);

    expect(await loadPayees()).toEqual([payee]);
    expect(payeesCache.value).toEqual([payee]);
    expect(await loadPayees()).toEqual([payee]);
    expect(mocks.fetchPayees).toHaveBeenCalledTimes(1);
  });

  it('resetCatalog clears cached entries, drops in-flight responses, and forces refetch', async () => {
    const tag: TagSummary = { guid: 't1', name: 'trip', transactionCount: 1, lastUsed: null };
    const payee: PayeeSummary = { guid: 'p1', name: 'Acme', transactionCount: 1, lastUsed: null };
    let resolveInflight!: (value: AccountListResult) => void;
    mocks.fetchAccountList
      .mockResolvedValueOnce(emptyAccounts(4))
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveInflight = resolve;
          })
      )
      .mockResolvedValueOnce(emptyAccounts(7));
    mocks.fetchTags.mockResolvedValueOnce([tag]).mockResolvedValueOnce([]);
    mocks.fetchPayees.mockResolvedValueOnce([payee]).mockResolvedValueOnce([]);

    await Promise.all([loadAccountList(), loadTags(), loadPayees()]);
    expect(accountListCache.value?.totalAccounts).toBe(4);
    expect(tagsCache.value).toEqual([tag]);
    expect(payeesCache.value).toEqual([payee]);

    resetCatalog();
    expect(accountListCache.value).toBeNull();
    expect(tagsCache.value).toBeNull();
    expect(payeesCache.value).toBeNull();

    // Start a fetch, then reset before it settles (e.g. closing the book mid-load).
    const stale = loadAccountList();
    resetCatalog();
    resolveInflight(emptyAccounts(99));
    await stale;
    expect(accountListCache.value).toBeNull();

    // Subsequent loads hit the backend again.
    expect((await loadAccountList()).totalAccounts).toBe(7);
    expect(await loadTags()).toEqual([]);
    expect(await loadPayees()).toEqual([]);
    expect(mocks.fetchAccountList).toHaveBeenCalledTimes(3);
    expect(mocks.fetchTags).toHaveBeenCalledTimes(2);
    expect(mocks.fetchPayees).toHaveBeenCalledTimes(2);
  });

  it('derives and caches flattened pickerAccountsCache from accountListCache', async () => {
    expect(pickerAccountsCache.value).toEqual([]);
    mocks.fetchAccountList.mockResolvedValueOnce({
      trees: [
        {
          guid: 'a-exp',
          name: 'Expenses',
          accountType: 'EXPENSE',
          code: null,
          description: null,
          placeholder: true,
          commodity: 'EUR',
          commodityGuid: 'eur',
          children: [
            {
              guid: 'a-food',
              name: 'Food',
              accountType: 'EXPENSE',
              code: '5000',
              description: null,
              placeholder: false,
              commodity: 'EUR',
              commodityGuid: 'eur',
              children: []
            }
          ]
        }
      ],
      totalAccounts: 2
    });

    await loadAccountList();
    expect(pickerAccountsCache.value.map((a) => a.guid)).toEqual(['a-exp', 'a-food']);
    // Same derived reference when accountListCache has not changed.
    const ref = pickerAccountsCache.value;
    expect(pickerAccountsCache.value).toBe(ref);

    resetCatalog();
    expect(pickerAccountsCache.value).toEqual([]);
  });
});
