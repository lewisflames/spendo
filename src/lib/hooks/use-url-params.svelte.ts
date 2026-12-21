import { untrack } from 'svelte';
import { page } from '$app/state';
import { goto } from '$app/navigation';

interface UrlParamSpec {
  key: string;
  get: () => string | null;
  apply: (value: string | null) => void;
  /** Whether changes to this param should replace history instead of pushing. */
  replace?: boolean;
}

/** Spec factory: a 1-based page number that stays valid when absent. */
export function pageParam(
  key: string,
  getPage: () => number,
  setPage: (p: number) => void
): UrlParamSpec {
  return {
    key,
    get: () => {
      const p = getPage();
      return p === 1 ? null : String(p);
    },
    apply: (v) => {
      const n = Number(v);
      setPage(Number.isInteger(n) && n >= 1 ? n : 1);
    }
  };
}

/**
 * Spec factory: debounced search. The caller applies the value to both the
 * raw input (what’s in the field) and the committed search (what’s fetched).
 */
export function debouncedSearchParam(
  key: string,
  getCommitted: () => string | null,
  applyValue: (v: string) => void
): UrlParamSpec {
  return {
    key,
    get: getCommitted,
    apply: (v) => applyValue(v ?? ''),
    replace: true
  };
}

/** Spec factory for an optional `YYYY-MM-DD` date bound to a picker. */
export function dateParam(
  key: string,
  get: () => string | null,
  set: (v: string | null) => void
): UrlParamSpec {
  // Replace rather than push: date tweaks are view refinements, like search,
  // so the back button shouldn’t walk through every pick.
  return { key, get, apply: (v) => set(v || null), replace: true };
}

/**
 * Spec factory for an entity filter held as a guid ('' = off), e.g. `?tag=`.
 * Replaces like the other filters, so Back leaves the page instead of
 * stepping through every pick.
 */
export function guidParam(key: string, get: () => string, set: (v: string) => void): UrlParamSpec {
  return { key, get: () => get() || null, apply: (v) => set(v ?? ''), replace: true };
}

/** Spec factory for a budget year (`1900-2200`) stored as string state. */
export function yearParam(
  key: string,
  get: () => string,
  set: (v: string) => void,
  min = 1900,
  max = 2200,
  defaultValue?: string | (() => string)
): UrlParamSpec {
  const resolveDefault = () => (typeof defaultValue === 'function' ? defaultValue() : defaultValue);
  return {
    key,
    get: () => {
      const value = get();
      const def = resolveDefault();
      return def !== undefined && value === def ? null : value;
    },
    apply: (v) => {
      if (v === null) {
        const def = resolveDefault();
        if (def !== undefined) set(def);
        return;
      }
      const y = Number(v);
      if (Number.isInteger(y) && y >= min && y <= max) set(String(y));
    },
    replace: true
  };
}

/**
 * Two-way sync between component state and the URL query string, following the
 * pattern used by the Budgets page. Call from a component (before data-loading
 * effects) with one spec per param:
 *
 * - The read effect applies URL params to state whenever the URL changes,
 *   so initial loads and back/forward navigation restore the view.
 * - The write effect pushes (or replaces) the URL when state changes,
 *   guarded against loops by comparing serialized queries. Untouched initial
 *   defaults absent from the mount URL are skipped until modified so default
 *   route visits never fire an extra mount-time `goto`.
 */
export function useUrlParams(specs: UrlParamSpec[]) {
  let initialized = false;
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- non-reactive bookkeeping across effect runs
  const untouchedAbsent = new Map<string, string>();

  // Apply URL params to state (runs before data-loading effects)
  $effect(() => {
    const sp = page.url.searchParams;
    // untrack: apply callbacks may read reactive state (e.g. to keep the
    // untouched side of a range); without this, the effect would depend on
    // the very state it writes and loop forever.
    untrack(() => {
      for (const spec of specs) {
        spec.apply(sp.get(spec.key));
      }
    });
  });

  // Push state changes to the URL
  $effect(() => {
    const sp = page.url.searchParams;
    if (!initialized) {
      initialized = true;
      for (const s of specs) {
        const current = s.get() ?? '';
        if (sp.get(s.key) === null && current !== '') {
          untouchedAbsent.set(s.key, current);
        }
      }
    }

    const changedSpecs: UrlParamSpec[] = [];
    for (const s of specs) {
      const urlVal = sp.get(s.key);
      const current = s.get() ?? '';
      if (urlVal !== null) {
        untouchedAbsent.delete(s.key);
        if (current !== urlVal) changedSpecs.push(s);
        continue;
      }
      if (untouchedAbsent.has(s.key)) {
        if (untouchedAbsent.get(s.key) === current) continue;
        untouchedAbsent.delete(s.key);
      }
      if (current !== '') changedSpecs.push(s);
    }
    if (changedSpecs.length === 0) return;

    // Rebuild the query from plain strings. Deliberately NOT a (Svelte)URLSearchParams:
    // mutating a reactive params object inside this effect would re-trigger it
    // before the async goto lands, looping forever.
    const parts: string[] = [];
    for (const [k, v] of sp.entries()) {
      if (specs.some((s) => s.key === k)) continue;
      parts.push(`${encodeURIComponent(k)}=${encodeURIComponent(v)}`);
    }
    for (const s of specs) {
      const value = s.get() ?? '';
      if (value === '') continue;
      if (sp.get(s.key) === null && untouchedAbsent.get(s.key) === value) continue;
      parts.push(`${encodeURIComponent(s.key)}=${encodeURIComponent(value)}`);
    }
    const query = parts.join('&');
    const url = query ? `${page.url.pathname}?${query}` : page.url.pathname;
    // Reconstructs the current route’s URL (query-only sync), so resolve()
    // doesn’t apply.
    // eslint-disable-next-line svelte/no-navigation-without-resolve
    void goto(url, {
      replaceState: changedSpecs.every((s) => s.replace === true),
      noScroll: true,
      keepFocus: true
    });
  });
}
