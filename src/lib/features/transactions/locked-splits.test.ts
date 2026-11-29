import { describe, expect, it } from 'vitest';
import type { SplitDetail, SplitInput } from '$lib/tauri';
import { unreconciledBySave } from './locked-splits';

const stored = (guid: string, accountGuid: string, amount: number, state: string): SplitDetail => ({
  guid,
  accountGuid,
  accountName: accountGuid,
  amount,
  quantity: amount,
  commodity: 'EUR',
  memo: null,
  reconciled: state === 'y',
  reconcileState: state,
  accountDescription: null,
  accountCode: null
});

const STORED = [stored('s-bank', 'bank', -42.1, 'y'), stored('s-food', 'food', 42.1, 'n')];

const unchanged = (): SplitInput[] => [
  { guid: 's-bank', accountGuid: 'bank', amount: -42.1, quantity: null, memo: null },
  { guid: 's-food', accountGuid: 'food', amount: 42.1, quantity: null, memo: null }
];

const guids = (splits: SplitDetail[]) => splits.map((s) => s.guid);

describe('unreconciledBySave', () => {
  it('ignores header and memo edits', () => {
    const inputs = unchanged();
    inputs[0].memo = 'statement line';
    expect(unreconciledBySave(STORED, inputs)).toEqual([]);
  });

  it('ignores changes to unlocked splits', () => {
    const inputs = unchanged();
    inputs[1].accountGuid = 'household';
    expect(unreconciledBySave(STORED, inputs)).toEqual([]);
  });

  it('flags a locked split whose account, amount or share count changed', () => {
    const moved = unchanged();
    moved[0].accountGuid = 'cash';
    expect(guids(unreconciledBySave(STORED, moved))).toEqual(['s-bank']);

    const resized = unchanged();
    resized[0].amount = -40;
    expect(guids(unreconciledBySave(STORED, resized))).toEqual(['s-bank']);

    const shares = unchanged();
    shares[0].quantity = -3;
    expect(guids(unreconciledBySave(STORED, shares))).toEqual(['s-bank']);
  });

  it('flags a removed locked split, including one sent without its guid', () => {
    expect(guids(unreconciledBySave(STORED, unchanged().slice(1)))).toEqual(['s-bank']);
    const inputs = unchanged();
    delete inputs[0].guid;
    expect(guids(unreconciledBySave(STORED, inputs))).toEqual(['s-bank']);
  });

  it('tolerates float noise below the stored precision', () => {
    const inputs = unchanged();
    inputs[0].amount = -42.1 + 1e-9;
    expect(unreconciledBySave(STORED, inputs)).toEqual([]);
  });
});
