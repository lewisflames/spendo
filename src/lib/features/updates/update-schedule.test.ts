import { describe, expect, it } from 'vitest';
import {
  CHECK_INTERVAL_MS,
  MAX_WAIT_MS,
  RETRY_DELAY_MS,
  STARTUP_DELAY_MS,
  nextCheckAt,
  waitBeforeNextLook
} from './update-schedule';

const START = 1_700_000_000_000;

describe('nextCheckAt', () => {
  it('checks a short while after startup', () => {
    expect(nextCheckAt(START, null)).toBe(START + STARTUP_DELAY_MS);
  });

  it('checks once a day after an answer', () => {
    const at = START + 5 * 60_000;
    expect(nextCheckAt(START, { at, ok: true })).toBe(at + CHECK_INTERVAL_MS);
  });

  it('retries sooner after a failed check', () => {
    const at = START + STARTUP_DELAY_MS;
    expect(nextCheckAt(START, { at, ok: false })).toBe(at + RETRY_DELAY_MS);
    expect(RETRY_DELAY_MS).toBeLessThan(CHECK_INTERVAL_MS);
  });

  it('counts a check from the About page', () => {
    // A manual check a minute after startup moves the first automatic one a day on.
    const at = START + 60_000;
    expect(nextCheckAt(START, { at, ok: true })).toBeGreaterThan(START + STARTUP_DELAY_MS);
  });
});

describe('waitBeforeNextLook', () => {
  it('waits until the check is due', () => {
    expect(waitBeforeNextLook(START, START + 5_000)).toBe(5_000);
  });

  it('looks again at least every MAX_WAIT_MS, so sleep cannot stretch a day-long timer', () => {
    expect(waitBeforeNextLook(START, START + CHECK_INTERVAL_MS)).toBe(MAX_WAIT_MS);
  });

  it('never waits a negative time when the check is overdue', () => {
    expect(waitBeforeNextLook(START + CHECK_INTERVAL_MS, START)).toBe(0);
  });
});
