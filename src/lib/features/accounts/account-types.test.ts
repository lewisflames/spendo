import { describe, expect, it } from 'vitest';
import { ACCOUNT_TYPES, accountTypeLabel } from './account-types';

describe('accountTypeLabel', () => {
  it('names every creatable type in sentence case', () => {
    for (const t of ACCOUNT_TYPES) {
      const label = accountTypeLabel(t);
      expect(label).not.toBe(t);
      expect(label.charAt(0)).toBe(label.charAt(0).toUpperCase());
      expect(label.slice(1)).toBe(label.slice(1).toLowerCase());
    }
    expect(accountTypeLabel('CREDIT')).toBe('Credit card');
    expect(accountTypeLabel('MUTUAL')).toBe('Mutual fund');
  });

  it('never shows an unknown type raw', () => {
    expect(accountTypeLabel('ROOT')).toBe('Root');
    expect(accountTypeLabel('SOME_NEW')).toBe('Some new');
  });
});
