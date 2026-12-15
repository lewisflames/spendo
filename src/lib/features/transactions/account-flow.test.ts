import { describe, expect, it } from 'vitest';
import { accountFlow, accountFlowText } from './account-flow';
import type { Units } from '$lib/utils/units';

const split = (accountGuid: string, accountName: string, amount: number) => ({
  accountGuid,
  accountName,
  amount: amount as Units
});

describe('accountFlow', () => {
  it('reads two accounts as from → to, whatever their order', () => {
    const flow = accountFlow([split('g', 'Groceries', 4210), split('c', 'Credit card', -4210)]);
    expect(flow).toEqual({ kind: 'flow', from: 'Credit card', to: 'Groceries' });
    expect(accountFlowText(flow)).toBe('Credit card → Groceries');
  });

  it('nets repeated splits of one account', () => {
    expect(
      accountFlow([
        split('c', 'Checking', -1000),
        split('c', 'Checking', -500),
        split('r', 'Rent', 1500)
      ])
    ).toEqual({ kind: 'flow', from: 'Checking', to: 'Rent' });
  });

  it('calls three or more accounts a split', () => {
    const flow = accountFlow([
      split('s', 'Salary', -3000),
      split('c', 'Checking', 2500),
      split('t', 'Tax', 500)
    ]);
    expect(flow).toEqual({ kind: 'split', accounts: ['Salary', 'Checking', 'Tax'] });
    expect(accountFlowText(flow)).toBe('Split: Salary, Checking, Tax');
  });

  it('calls two accounts without a direction a split', () => {
    expect(accountFlow([split('b', 'Brokerage', 0), split('d', 'Dividends', 0)])).toEqual({
      kind: 'split',
      accounts: ['Brokerage', 'Dividends']
    });
  });

  it('names a lone account, and nothing when there are no splits', () => {
    expect(accountFlow([split('c', 'Checking', 0)])).toEqual({
      kind: 'single',
      account: 'Checking'
    });
    expect(accountFlow([])).toEqual({ kind: 'none' });
    expect(accountFlowText({ kind: 'none' })).toBe('');
  });
});
