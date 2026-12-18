import type { PortfolioHolding } from '$lib/tauri';
import type { RebalanceRow } from './rebalance';

export type HoldingSortKey =
  | 'name'
  | 'shares'
  | 'avgCost'
  | 'price'
  | 'marketValue'
  | 'costBasis'
  | 'openBasis'
  | 'unrealized'
  | 'realized'
  | 'dividends'
  | 'totalReturn'
  | 'gainLoss'
  | 'xirr'
  | 'alloc'
  | 'target'
  | 'buy';

export type HoldingColumnId = Exclude<HoldingSortKey, 'name'>;

export const HOLDING_COLUMNS: { id: HoldingColumnId; label: string }[] = [
  { id: 'shares', label: 'Shares' },
  { id: 'avgCost', label: 'Avg cost' },
  { id: 'price', label: 'Price' },
  { id: 'marketValue', label: 'Market value' },
  { id: 'costBasis', label: 'Net invested' },
  { id: 'openBasis', label: 'Cost basis' },
  { id: 'unrealized', label: 'Unrealized' },
  { id: 'realized', label: 'Realized' },
  { id: 'dividends', label: 'Dividends' },
  { id: 'totalReturn', label: 'Total return' },
  { id: 'gainLoss', label: 'Gain / loss' },
  { id: 'xirr', label: 'XIRR' },
  { id: 'alloc', label: 'Alloc' },
  { id: 'target', label: 'Target' },
  { id: 'buy', label: 'Buy' }
];

export const HOLDING_DEFAULT_COLUMNS: HoldingColumnId[] = [
  'shares',
  'price',
  'marketValue',
  'unrealized',
  'realized',
  'alloc',
  'target',
  'buy'
];

export const HOLDING_DESC_FIRST: HoldingSortKey[] = HOLDING_COLUMNS.map((c) => c.id);

// Narrower windows drop the default columns that matter least first, so
// Market value, Unrealized and Alloc never scroll out of sight: Realized
// under the 1280 px window, Target and Buy under the default 1200 px one,
// Price where the 900 px window keeps the sidebar open. Columns someone
// turned on themselves always show.
export const HOLDING_NARROW_HIDDEN: Partial<Record<HoldingColumnId, string>> = {
  price: 'hidden @2xl:table-cell',
  realized: 'hidden @5xl:table-cell',
  target: 'hidden @[52rem]:table-cell',
  buy: 'hidden @[52rem]:table-cell'
};

export interface HoldingTotals {
  marketValue: number;
  costBasis: number;
  openBasis: number;
  unrealized: number;
  realized: number;
  dividends: number;
  totalReturn: number;
  gainLoss: number;
  alloc: number;
  targetPct: number;
  buyAmount: number;
}

/** Filter holdings by display name or ticker mnemonic (case-insensitive substring). */
export function filterHoldings(
  holdings: readonly PortfolioHolding[],
  query: string
): PortfolioHolding[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...holdings];
  return holdings.filter(
    (h) => (h.fullName ?? '').toLowerCase().includes(q) || h.mnemonic.toLowerCase().includes(q)
  );
}

/**
 * Compare two nullable numbers so `null` (missing data) ALWAYS sorts to the
 * bottom, regardless of ascending or descending direction.
 */
function cmpNullable(va: number | null, vb: number | null, dir: 1 | -1): number {
  if (va === null && vb === null) return 0;
  if (va === null) return 1;
  if (vb === null) return -1;
  return (va - vb) * dir;
}

export function sortHoldings(
  holdings: readonly PortfolioHolding[],
  sortBy: HoldingSortKey,
  sortDir: 'asc' | 'desc',
  rebalanceByGuid: ReadonlyMap<string, RebalanceRow>
): PortfolioHolding[] {
  const dir: 1 | -1 = sortDir === 'asc' ? 1 : -1;
  return [...holdings].sort((a, b) => {
    switch (sortBy) {
      case 'name':
        return (a.fullName ?? a.mnemonic).localeCompare(b.fullName ?? b.mnemonic) * dir;
      case 'shares':
        return (a.shares - b.shares) * dir;
      case 'avgCost':
        return (a.avgCostPerShare - b.avgCostPerShare) * dir;
      case 'price':
        return cmpNullable(a.price, b.price, dir);
      case 'marketValue':
        return (a.marketValue - b.marketValue) * dir;
      case 'costBasis':
        return (a.costBasis - b.costBasis) * dir;
      case 'openBasis':
        return (a.openCostBasis - b.openCostBasis) * dir;
      case 'unrealized':
        return cmpNullable(a.unrealizedGain, b.unrealizedGain, dir);
      case 'realized':
        return (a.realizedGain - b.realizedGain) * dir;
      case 'dividends':
        return (a.dividends - b.dividends) * dir;
      case 'totalReturn':
        return cmpNullable(a.totalReturn, b.totalReturn, dir);
      case 'gainLoss':
        return (a.gainLoss - b.gainLoss) * dir;
      case 'xirr':
        return cmpNullable(a.xirr, b.xirr, dir);
      case 'alloc':
        return (a.allocationPct - b.allocationPct) * dir;
      case 'target': {
        const ra = rebalanceByGuid.get(a.commodityGuid)?.targetPct ?? null;
        const rb = rebalanceByGuid.get(b.commodityGuid)?.targetPct ?? null;
        return cmpNullable(ra, rb, dir);
      }
      case 'buy': {
        const ra = rebalanceByGuid.get(a.commodityGuid)?.buyAmount ?? null;
        const rb = rebalanceByGuid.get(b.commodityGuid)?.buyAmount ?? null;
        return cmpNullable(ra, rb, dir);
      }
    }
  });
}

export function sumHoldingTotals(
  holdings: readonly PortfolioHolding[],
  rebalanceByGuid: ReadonlyMap<string, RebalanceRow>
): HoldingTotals {
  let marketValue = 0;
  let costBasis = 0;
  let openBasis = 0;
  let unrealized = 0;
  let realized = 0;
  let dividends = 0;
  let totalReturn = 0;
  let gainLoss = 0;
  let alloc = 0;
  let targetPct = 0;
  let buyAmount = 0;
  for (const h of holdings) {
    marketValue += h.marketValue;
    costBasis += h.costBasis;
    openBasis += h.openCostBasis;
    unrealized += h.unrealizedGain ?? 0;
    realized += h.realizedGain;
    dividends += h.dividends;
    totalReturn += h.totalReturn ?? 0;
    gainLoss += h.gainLoss;
    alloc += h.allocationPct;
    const row = rebalanceByGuid.get(h.commodityGuid);
    if (row) {
      targetPct += row.targetPct;
      buyAmount += row.buyAmount;
    }
  }
  return {
    marketValue,
    costBasis,
    openBasis,
    unrealized,
    realized,
    dividends,
    totalReturn,
    gainLoss,
    alloc,
    targetPct,
    buyAmount
  };
}
