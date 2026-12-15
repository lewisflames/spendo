import type { SplitInfo } from '$lib/tauri';

/**
 * Where a transaction's money went, for the list's Accounts column: one
 * account paid (its splits sum below zero) into one other (above zero), as
 * "Credit card → Groceries". Anything else (three or more accounts, legs that
 * net to zero such as a reinvested dividend's share split) is a `split`, named
 * by its accounts in a tooltip.
 */
export type AccountFlow =
  | { kind: 'none' }
  | { kind: 'single'; account: string }
  | { kind: 'flow'; from: string; to: string }
  | { kind: 'split'; accounts: string[] };

type FlowSplit = Pick<SplitInfo, 'accountGuid' | 'accountName' | 'amount'>;

export function accountFlow(splits: readonly FlowSplit[]): AccountFlow {
  // Net each account's splits, in first-seen order.
  const net = new Map<string, { name: string; amount: number }>();
  for (const split of splits) {
    const entry = net.get(split.accountGuid);
    if (entry) entry.amount += split.amount;
    else net.set(split.accountGuid, { name: split.accountName, amount: split.amount });
  }
  const accounts = [...net.values()];
  if (accounts.length === 0) return { kind: 'none' };
  if (accounts.length === 1) return { kind: 'single', account: accounts[0].name };
  if (accounts.length === 2) {
    const from = accounts.find((a) => a.amount < 0);
    const to = accounts.find((a) => a.amount > 0);
    if (from && to) return { kind: 'flow', from: from.name, to: to.name };
  }
  return { kind: 'split', accounts: [...new Set(accounts.map((a) => a.name))] };
}

/** The flow as plain text, for tooltips and accessible names. */
export function accountFlowText(flow: AccountFlow): string {
  switch (flow.kind) {
    case 'none':
      return '';
    case 'single':
      return flow.account;
    case 'flow':
      return `${flow.from} → ${flow.to}`;
    case 'split':
      return `Split: ${flow.accounts.join(', ')}`;
  }
}
