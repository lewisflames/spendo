import { describe, expect, it } from 'vitest';
import type { PortfolioHolding } from '$lib/tauri';
import type { RebalanceRow } from './rebalance';
import { filterHoldings, sortHoldings, sumHoldingTotals } from './holdings-columns';

function holding(overrides: Partial<PortfolioHolding> = {}): PortfolioHolding {
  return {
    commodityGuid: 'c-1',
    mnemonic: 'AAA',
    fullName: 'Alpha Fund',
    namespace: 'ETF',
    shares: 10,
    costBasis: 1000,
    openCostBasis: 1000,
    marketValue: 1200,
    avgCostPerShare: 100,
    gainLoss: 200,
    unrealizedGain: 200,
    realizedGain: 0,
    dividends: 25,
    totalReturn: 225,
    basisWarning: null,
    xirr: 10,
    allocationPct: 50,
    price: 120,
    prevPrice: 118,
    priceDate: '2024-06-01',
    accounts: [],
    ...overrides
  };
}

function rebalanceRow(overrides: Partial<RebalanceRow> = {}): RebalanceRow {
  return {
    commodityGuid: 'c-1',
    mnemonic: 'AAA',
    fullName: 'Alpha Fund',
    price: 120,
    currentValue: 1200,
    targetPct: 50,
    targetValue: 1500,
    buyAmount: 300,
    buyShares: 2.5,
    ...overrides
  };
}

describe('filterHoldings', () => {
  const list = [
    holding({ commodityGuid: 'c-1', mnemonic: 'VWCE', fullName: 'Vanguard All-World' }),
    holding({ commodityGuid: 'c-2', mnemonic: 'AAPL', fullName: null })
  ];

  it('matches by full name or mnemonic case-insensitively', () => {
    expect(filterHoldings(list, 'vanguard').map((h) => h.commodityGuid)).toEqual(['c-1']);
    expect(filterHoldings(list, '  aapl ').map((h) => h.commodityGuid)).toEqual(['c-2']);
  });

  it('returns a copy of all holdings for a blank query', () => {
    const out = filterHoldings(list, '   ');
    expect(out).toEqual(list);
    expect(out).not.toBe(list);
  });
});

describe('sortHoldings', () => {
  const unpriced = holding({
    commodityGuid: 'c-null',
    mnemonic: 'NONE',
    fullName: 'No Price',
    price: null,
    unrealizedGain: null,
    totalReturn: null,
    xirr: null
  });
  const low = holding({
    commodityGuid: 'c-low',
    mnemonic: 'LOW',
    fullName: 'Beta Low',
    price: 50,
    unrealizedGain: -100,
    totalReturn: -50,
    xirr: -2.5
  });
  const high = holding({
    commodityGuid: 'c-high',
    mnemonic: 'HIGH',
    fullName: 'Gamma High',
    price: 250,
    unrealizedGain: 400,
    totalReturn: 450,
    xirr: 18.2
  });
  const items = [unpriced, low, high];

  const rebalanceMap = new Map<string, RebalanceRow>([
    ['c-low', rebalanceRow({ commodityGuid: 'c-low', targetPct: 20, buyAmount: 100 })],
    ['c-high', rebalanceRow({ commodityGuid: 'c-high', targetPct: 80, buyAmount: 500 })]
  ]);

  it.each(['price', 'unrealized', 'totalReturn', 'xirr', 'target', 'buy'] as const)(
    'sorts nulls to the bottom in both asc and desc for %s',
    (col) => {
      const desc = sortHoldings(items, col, 'desc', rebalanceMap).map((h) => h.commodityGuid);
      const asc = sortHoldings(items, col, 'asc', rebalanceMap).map((h) => h.commodityGuid);
      expect(desc).toEqual(['c-high', 'c-low', 'c-null']);
      expect(asc).toEqual(['c-low', 'c-high', 'c-null']);
    }
  );

  it('sorts by name in both directions', () => {
    const asc = sortHoldings(items, 'name', 'asc', rebalanceMap).map((h) => h.commodityGuid);
    const desc = sortHoldings(items, 'name', 'desc', rebalanceMap).map((h) => h.commodityGuid);
    expect(asc).toEqual(['c-low', 'c-high', 'c-null']);
    expect(desc).toEqual(['c-null', 'c-high', 'c-low']);
  });
});

describe('sumHoldingTotals', () => {
  it('sums holding metrics and rebalance targets/buys', () => {
    const a = holding({
      commodityGuid: 'c-1',
      marketValue: 1000,
      costBasis: 800,
      openCostBasis: 750,
      unrealizedGain: 250,
      realizedGain: 50,
      dividends: 20,
      totalReturn: 320,
      gainLoss: 200,
      allocationPct: 60
    });
    const b = holding({
      commodityGuid: 'c-2',
      marketValue: 500,
      costBasis: 600,
      openCostBasis: 600,
      unrealizedGain: null,
      realizedGain: -10,
      dividends: 5,
      totalReturn: null,
      gainLoss: -100,
      allocationPct: 40
    });
    const rebalance = new Map<string, RebalanceRow>([
      ['c-1', rebalanceRow({ commodityGuid: 'c-1', targetPct: 70, buyAmount: 400 })]
    ]);
    expect(sumHoldingTotals([a, b], rebalance)).toEqual({
      marketValue: 1500,
      costBasis: 1400,
      openBasis: 1350,
      unrealized: 250,
      realized: 40,
      dividends: 25,
      totalReturn: 320,
      gainLoss: 100,
      alloc: 100,
      targetPct: 70,
      buyAmount: 400
    });
  });
});
