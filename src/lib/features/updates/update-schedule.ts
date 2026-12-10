/** First automatic check, counted from startup: the window settles first. */
export const STARTUP_DELAY_MS = 15_000;

/** Between automatic checks once one got an answer. */
export const CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;

/** After a check that failed (offline, GitHub down): try again sooner. */
export const RETRY_DELAY_MS = 60 * 60 * 1000;

/** Longest single wait. A timer set for a day can fire late after the machine
 * sleeps, so the schedule wakes at least this often to look again. */
export const MAX_WAIT_MS = 15 * 60 * 1000;

/** The latest check, automatic or from the About page. */
export interface LastCheck {
  at: number;
  ok: boolean;
}

/** When the next automatic check is due. */
export function nextCheckAt(startedAt: number, last: LastCheck | null): number {
  if (!last) return startedAt + STARTUP_DELAY_MS;
  return last.at + (last.ok ? CHECK_INTERVAL_MS : RETRY_DELAY_MS);
}

/** How long to wait before looking again: until the check is due, at most
 * `MAX_WAIT_MS`, never negative. */
export function waitBeforeNextLook(now: number, dueAt: number): number {
  return Math.min(Math.max(dueAt - now, 0), MAX_WAIT_MS);
}
