import { describe, expect, it } from 'vitest';
import type { AccountNode, AccountsResult } from '$lib/tauri';
import { toUnits, ZERO_UNITS } from '$lib/utils/units';
import { balanceSections } from './overview-utils';

function node(
  guid: string,
  accountType: string,
  balance: number,
  extra: Partial<AccountNode> = {}
): AccountNode {
  return {
    guid,
    name: guid,
    accountType,
    code: null,
    description: null,
    placeholder: false,
    commodity: 'EUR',
    commodityGuid: null,
    balance: toUnits(balance),
    txCount: 1,
    children: [],
    ...extra
  };
}

const result = (trees: AccountNode[]): AccountsResult => ({
  trees,
  byType: {},
  totalAccounts: 0,
  reportCurrency: 'EUR',
  retainedEarnings: ZERO_UNITS,
  unrealizedGains: ZERO_UNITS,
  balanceCheck: ZERO_UNITS,
  missingFx: [],
  missingPrices: []
});

describe('balanceSections', () => {
  const trees = [
    node('Assets', 'ASSET', 1600, {
      placeholder: true,
      children: [
        node('Current', 'BANK', 600, {
          placeholder: true,
          children: [node('Checking', 'BANK', 100), node('Savings', 'BANK', 500)]
        }),
        // A non-placeholder parent stands for its subtree.
        node('House', 'ASSET', 900, { children: [node('Garden', 'ASSET', 100)] }),
        node('Empty', 'BANK', 0)
      ]
    }),
    node('Card', 'CREDIT', 40),
    node('Income', 'INCOME', 5000)
  ];

  it('lists the largest money-holding accounts per section, with the section total', () => {
    const [assets, liabilities, ...rest] = balanceSections(result(trees), 2);
    expect(rest).toEqual([]);
    expect(assets.label).toBe('Assets');
    expect(assets.total).toBe(toUnits(1600));
    expect(assets.rows.map((r) => [r.node.name, r.total])).toEqual([
      ['House', toUnits(1000)],
      ['Savings', toUnits(500)]
    ]);
    expect(assets.more).toBe(1);
    expect(liabilities.label).toBe('Liabilities');
    expect(liabilities.rows.map((r) => r.node.name)).toEqual(['Card']);
    expect(liabilities.more).toBe(0);
  });

  it('leaves out sections without accounts', () => {
    expect(balanceSections(result([node('Income', 'INCOME', 5)]), 5)).toEqual([]);
  });
});
