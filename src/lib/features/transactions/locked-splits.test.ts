import { describe, expect, it } from 'vitest';
import type { SplitDetail, SplitInput } from '$lib/tauri';
import type { Quantity } from '$lib/utils/quantity';
import { decimalToUnits, type Units } from '$lib/utils/units';
import { unreconciledBySave } from './locked-splits';

const u = (text: string) => decimalToUnits(text) as Units;

const stored = (guid: string, accountGuid: string, amount: Units, state: string): SplitDetail => ({
  guid,
  accountGuid,
  accountName: accountGuid,
  accountType: accountGuid === 'bank' ? 'BANK' : 'EXPENSE',
  amount,
  // The backend sends no quantity when it equals the amount.
  quantity: null,
  commodity: 'EUR',
  memo: null,
  reconcileState: state,
  accountDescription: null,
  accountCode: null
});

const STORED = [
  stored('s-bank', 'bank', u('-42.1'), 'y'),
  stored('s-food', 'food', u('42.1'), 'n')
];

const unchanged = (): SplitInput[] => [
  { guid: 's-bank', accountGuid: 'bank', amount: u('-42.1'), quantity: null, memo: null },
  { guid: 's-food', accountGuid: 'food', amount: u('42.1'), quantity: null, memo: null }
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
    resized[0].amount = u('-40');
    expect(guids(unreconciledBySave(STORED, resized))).toEqual(['s-bank']);

    const shares = unchanged();
    shares[0].quantity = -300_000_000 as Quantity;
    expect(guids(unreconciledBySave(STORED, shares))).toEqual(['s-bank']);

    const oneUnit = unchanged();
    oneUnit[0].amount = u('-42.1001');
    expect(guids(unreconciledBySave(STORED, oneUnit))).toEqual(['s-bank']);
  });

  it('treats a quantity equal to the amount as no change', () => {
    const inputs = unchanged();
    inputs[0].quantity = -4_210_000_000 as Quantity;
    expect(unreconciledBySave(STORED, inputs)).toEqual([]);
  });

  it('flags a removed locked split, including one sent without its guid', () => {
    expect(guids(unreconciledBySave(STORED, unchanged().slice(1)))).toEqual(['s-bank']);
    const inputs = unchanged();
    delete inputs[0].guid;
    expect(guids(unreconciledBySave(STORED, inputs))).toEqual(['s-bank']);
  });
});
