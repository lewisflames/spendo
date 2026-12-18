import { describe, expect, it } from 'vitest';
import { ZERO_UNITS } from '$lib/utils/units';
import type { AccountNode } from '$lib/tauri';
import {
  filterPickerAccounts,
  flattenAccountsForPicker,
  subtreeGuids
} from './account-picker-utils';

function node(partial: Partial<AccountNode> & { guid: string }): AccountNode {
  return {
    name: partial.guid,
    accountType: 'EXPENSE',
    code: null,
    description: null,
    placeholder: false,
    commodity: null,
    commodityGuid: null,
    balance: ZERO_UNITS,
    txCount: 0,
    children: [],
    ...partial
  };
}

const trees = [
  node({
    guid: 'expenses',
    name: 'Expenses',
    placeholder: true,
    children: [
      node({ guid: 'food', name: 'Food', description: 'Groceries' }),
      node({ guid: 'savings', name: 'Savings' })
    ]
  })
];

describe('flattenAccountsForPicker', () => {
  it('exposes leaf account names with full path labels and descriptions', () => {
    const opts = flattenAccountsForPicker(trees);
    expect(opts.map((o) => o.display)).toEqual(['Expenses', 'Food', 'Savings']);
    expect(opts.map((o) => o.label)).toEqual(['Expenses', 'Expenses › Food', 'Expenses › Savings']);
    expect(opts.find((o) => o.guid === 'food')?.description).toBe('Groceries');
    expect(opts.every((o) => o.parentPath === null)).toBe(true);
  });

  it('sets parentPath only for duplicate leaf display names', () => {
    const opts = flattenAccountsForPicker([
      node({
        guid: 'bank-a',
        name: 'Bank A',
        children: [node({ guid: 'checking-a', name: 'Checking' })]
      }),
      node({
        guid: 'bank-b',
        name: 'Bank B',
        children: [node({ guid: 'checking-b', name: 'Checking' })]
      }),
      node({ guid: 'savings', name: 'Savings' })
    ]);
    expect(opts.find((o) => o.guid === 'checking-a')?.parentPath).toBe('Bank A');
    expect(opts.find((o) => o.guid === 'checking-b')?.parentPath).toBe('Bank B');
    expect(opts.find((o) => o.guid === 'savings')?.parentPath).toBeNull();
  });

  it('optionally hides placeholders', () => {
    expect(flattenAccountsForPicker(trees, { hidePlaceholders: true }).map((o) => o.guid)).toEqual([
      'food',
      'savings'
    ]);
  });

  it('excludes given guids but still descends into their children', () => {
    const opts = flattenAccountsForPicker(trees, { excludeGuids: ['expenses'] });
    expect(opts.map((o) => o.guid)).toEqual(['food', 'savings']);
  });

  it('precomputes lowercase searchText including path, description, code, type, and commodity', () => {
    const opts = flattenAccountsForPicker([
      node({
        guid: 'card',
        name: 'Visa',
        accountType: 'CREDIT',
        code: '2100',
        description: 'Everyday card',
        commodity: 'EUR'
      })
    ]);
    expect(opts[0].searchText).toContain('visa');
    expect(opts[0].searchText).toContain('everyday card');
    expect(opts[0].searchText).toContain('2100');
    expect(opts[0].searchText).toContain('credit card');
    expect(opts[0].searchText).toContain('eur');
  });
});

describe('filterPickerAccounts', () => {
  const options = flattenAccountsForPicker([
    node({
      guid: 'expenses',
      name: 'Expenses',
      children: [
        node({ guid: 'food', name: 'Food', description: 'Weekly groceries' }),
        node({ guid: 'fast-food', name: 'Fast Food' }),
        node({ guid: 'food-truck', name: 'Food Truck' }),
        node({ guid: 'dining', name: 'Dining', code: '5100', commodity: 'USD' })
      ]
    }),
    node({ guid: 'card', name: 'Main Card', accountType: 'CREDIT' })
  ]);

  it('ranks exact leaf matches before prefix, substring, and metadata matches', () => {
    const res = filterPickerAccounts(options, 'food');
    expect(res.items.map((o) => o.guid)).toEqual(['food', 'food-truck', 'fast-food']);
    expect(res.totalMatches).toBe(3);
    expect(res.truncatedCount).toBe(0);
  });

  it('matches across multiple space-separated tokens including code, description, type, and commodity', () => {
    expect(filterPickerAccounts(options, '5100 usd').items.map((o) => o.guid)).toEqual(['dining']);
    expect(filterPickerAccounts(options, 'credit card').items.map((o) => o.guid)).toEqual(['card']);
    expect(filterPickerAccounts(options, 'expenses groceries').items.map((o) => o.guid)).toEqual([
      'food'
    ]);
  });

  it('caps rendered results and keeps the selected account visible when unfiltered', () => {
    const many = flattenAccountsForPicker(
      Array.from({ length: 120 }, (_, i) =>
        node({
          guid: `a-${String(i).padStart(3, '0')}`,
          name: `Account ${String(i).padStart(3, '0')}`
        })
      )
    );
    const res = filterPickerAccounts(many, '', { selectedGuid: 'a-115', cap: 20 });
    expect(res.items).toHaveLength(20);
    expect(res.totalMatches).toBe(120);
    expect(res.truncatedCount).toBe(100);
    expect(res.items[0].guid).toBe('a-115');
  });
});

describe('subtreeGuids', () => {
  it('collects a node plus all descendants', () => {
    expect(subtreeGuids(trees, 'expenses')).toEqual(new Set(['expenses', 'food', 'savings']));
    expect(subtreeGuids(trees, 'food')).toEqual(new Set(['food']));
  });

  it('falls back to the guid alone when missing', () => {
    expect(subtreeGuids(trees, 'nope')).toEqual(new Set(['nope']));
  });
});
