/* eslint-disable svelte/prefer-svelte-reactivity -- Date instances are ephemeral, not stored in reactive state */

/** Local today as `YYYY-MM-DD` (single source for date defaults/guards). */
export function todayStr(): string {
  const d = new Date();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${d.getFullYear()}-${m}-${day}`;
}

/**
 * Shared reactive local "today". Read `today.value` from components so
 * "today"-dependent UI (due badges, date defaults, future-date guards) rolls
 * over at midnight instead of freezing on the date the page mounted.
 */
export const today = $state({ value: todayStr() });

function refreshToday(): void {
  const next = todayStr();
  if (today.value !== next) today.value = next;
}

// Browser-only wiring; vitest imports this module under Node, where neither
// `window` nor `document` exists.
if (typeof window !== 'undefined') {
  setInterval(refreshToday, 60_000);
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) refreshToday();
    });
  }
}

/** Strict `YYYY-MM-DD` check with round-trip validation (rejects 2024-02-30). */
export function isIsoDate(value: string): boolean {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!m) return false;
  const y = Number(m[1]);
  const mo = Number(m[2]);
  const d = Number(m[3]);
  if (mo < 1 || mo > 12 || d < 1 || d > 31) return false;
  const dt = new Date(y, mo - 1, d);
  return dt.getFullYear() === y && dt.getMonth() === mo - 1 && dt.getDate() === d;
}

/** String-safe future check for `YYYY-MM-DD` (lexicographic = chronological). */
export function isFutureDate(value: string): boolean {
  return value > todayStr();
}
