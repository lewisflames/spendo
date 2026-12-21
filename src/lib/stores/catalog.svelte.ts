import {
  fetchAccountList,
  fetchPayees,
  fetchTags,
  type AccountListResult,
  type PayeeSummary,
  type TagSummary
} from '$lib/tauri';
import {
  flattenAccountsForPicker,
  type PickerAccount
} from '$lib/features/accounts/account-picker-utils';
import { accountsRevision, bookRevision, payeesRevision, tagsRevision } from './db.svelte';

interface CatalogEntry<T> {
  store: { value: T | null };
  load: () => Promise<T>;
  reset: () => void;
}

/**
 * Book- and domain-revision-scoped reference cache: deduplicates concurrent
 * reads (e.g. parallel mounts on `/transactions/new` + `TransactionForm`) and
 * reuses resolved payloads across remounts until `bookRevision` or the entry's
 * own domain revision advances. Failures are never cached so retries always
 * hit the backend, and stale in-flight responses from an older revision are
 * dropped.
 */
function createCatalogEntry<T>(
  fetcher: () => Promise<T>,
  domainRevision: { value: number }
): CatalogEntry<T> {
  let rawValue = $state.raw<T | null>(null);
  let resetSeq = 0;
  let cachedKey: string | null = null;
  let cachedValue: T | null = null;
  let inflightKey: string | null = null;
  let inflight: Promise<T> | null = null;

  const store: { value: T | null } = {
    get value() {
      return rawValue;
    },
    set value(v) {
      rawValue = v;
    }
  };

  function currentKey(): string {
    return `${bookRevision.value}:${domainRevision.value}:${resetSeq}`;
  }

  function load(): Promise<T> {
    const key = currentKey();
    if (cachedKey === key && cachedValue !== null) {
      return Promise.resolve(cachedValue);
    }
    if (inflight && inflightKey === key) {
      return inflight;
    }
    const promise = fetcher()
      .then((result) => {
        if (currentKey() === key) {
          cachedKey = key;
          cachedValue = result;
          rawValue = result;
        }
        return result;
      })
      .finally(() => {
        if (inflight === promise) {
          inflight = null;
          inflightKey = null;
        }
      });
    inflightKey = key;
    inflight = promise;
    return promise;
  }

  function reset(): void {
    resetSeq += 1;
    cachedKey = null;
    cachedValue = null;
    inflightKey = null;
    inflight = null;
    rawValue = null;
  }

  return { store, load, reset };
}

const accountsEntry = createCatalogEntry<AccountListResult>(fetchAccountList, accountsRevision);
const tagsEntry = createCatalogEntry<TagSummary[]>(fetchTags, tagsRevision);
const payeesEntry = createCatalogEntry<PayeeSummary[]>(fetchPayees, payeesRevision);

/** Latest cached lightweight account list for the current `(bookRevision, accountsRevision)`. */
export const accountListCache = accountsEntry.store;
let lastPickerTrees: AccountListResult['trees'] | undefined = undefined;
let lastPickerList: PickerAccount[] = [];
const flattenedPickerAccounts = $derived.by((): PickerAccount[] => {
  const trees = accountListCache.value?.trees;
  if (trees === lastPickerTrees) return lastPickerList;
  lastPickerTrees = trees;
  lastPickerList = flattenAccountsForPicker(trees);
  return lastPickerList;
});
/** Cached flattened picker options derived from `accountListCache` (all accounts, placeholders included). */
export const pickerAccountsCache: { readonly value: PickerAccount[] } = {
  get value() {
    return flattenedPickerAccounts;
  }
};
/** Latest cached tag list for the current `(bookRevision, tagsRevision)`. */
export const tagsCache = tagsEntry.store;
/** Latest cached payee list for the current `(bookRevision, payeesRevision)`. */
export const payeesCache = payeesEntry.store;

/** Deduplicated, revision-cached lightweight account tree (`fetch_account_list`). */
export const loadAccountList = accountsEntry.load;
/** Deduplicated, revision-cached tag list (`fetch_tags`). */
export const loadTags = tagsEntry.load;
/** Deduplicated, revision-cached payee list (`fetch_payees`). */
export const loadPayees = payeesEntry.load;

/** Clear every cached reference catalog entry (book close, tests, and explicit resets). */
export function resetCatalog(): void {
  accountsEntry.reset();
  tagsEntry.reset();
  payeesEntry.reset();
}
