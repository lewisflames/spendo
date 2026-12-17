import { describe, expect, it } from 'vitest';
import { ruleListHref } from './import-rule-utils';

describe('ruleListHref', () => {
  it('filters categories by category', () => {
    expect(ruleListHref('food', 'EXPENSE')).toBe('/transactions?category=food');
    expect(ruleListHref('pay', 'INCOME')).toBe('/transactions?category=pay');
  });

  it('filters other accounts by account', () => {
    expect(ruleListHref('bank', 'BANK')).toBe('/transactions?account=bank');
    expect(ruleListHref('gone', undefined)).toBe('/transactions?account=gone');
  });
});
