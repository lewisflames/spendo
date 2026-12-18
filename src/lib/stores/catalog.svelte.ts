import {
  fetchAccountList,
  fetchPayees,
  fetchTags,
  type AccountListResult,
  type PayeeSummary,
  type TagSummary
} from '$lib/tauri';
import { bookRevision, dataRevision } from './db.svelte';

interface CatalogEntry<T> {
  store: { value: T | null };
  load: () => Promise<T>;
  reset: () => void;
}

/**
 * Book- and write-revision-scoped reference cache: deduplicates concurrent
 * reads (e.g. parallel mounts on `/transactions/new` + `TransactionForm`) and
 * reuses resolved payloads across remounts until `bookRevision` or
 * `dataRevision` advances. Failures are never cached so retries always hit the
 * backend, and stale in-flight responses from an older revision are dropped.
 */
function createCatalogEntry<T>(fetcher: () => Promise<T>): CatalogEntry<T> {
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
    return `${bookRevision.value}:${dataRevision.value}:${resetSeq}`;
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

const accountsEntry = createCatalogEntry<AccountListResult>(fetchAccountList);
const tagsEntry = createCatalogEntry<TagSummary[]>(fetchTags);
const payeesEntry = createCatalogEntry<PayeeSummary[]>(fetchPayees);

/** Latest cached lightweight account list for the current `(bookRevision, dataRevision)`. */
export const accountListCache = accountsEntry.store;
/** Latest cached tag list for the current `(bookRevision, dataRevision)`. */
export const tagsCache = tagsEntry.store;
/** Latest cached payee list for the current `(bookRevision, dataRevision)`. */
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
