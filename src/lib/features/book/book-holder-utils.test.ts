import { describe, expect, it } from 'vitest';
import { formatHolderSince } from './book-holder-utils';

describe('formatHolderSince', () => {
  const now = new Date(2026, 10, 29, 15, 0);

  it('shows only the time for a claim today', () => {
    const since = new Date(2026, 10, 29, 10, 42).toISOString();
    expect(formatHolderSince(since, now)).toMatch(/^10:42/);
  });

  it('adds the date for an older claim', () => {
    const since = new Date(2026, 10, 28, 9, 5).toISOString();
    const text = formatHolderSince(since, now);
    expect(text).toContain('28');
    expect(text).toContain('09:05');
  });

  it('passes an unreadable value through', () => {
    expect(formatHolderSince('soon', now)).toBe('soon');
  });
});
