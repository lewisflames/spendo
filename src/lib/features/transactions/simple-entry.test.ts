import { describe, expect, it } from 'vitest';
import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
import { makeSplitDraft, type SplitDraft } from '$lib/components/shared/split-editor/split-draft';
import type { Units } from '$lib/utils/units';
import {
  readSimple,
  simpleAccountOptions,
  simpleDraftAmounts,
  simpleErrors,
  simpleOtherOptions,
  simpleSplitValues,
  type SimpleView
} from './simple-entry';

const u = (n: number) => n as Units;

function option(guid: string, accountType: string, fields: Partial<PickerAccount> = {}) {
  return {
    guid,
    label: guid,
    display: guid,
    description: null,
    code: null,
    parentPath: null,
    accountType,
    placeholder: false,
    commodity: 'EUR',
    ...fields
  } satisfies PickerAccount;
}

const ACCOUNTS = [
  option('bank', 'BANK'),
  option('card', 'CREDIT'),
  option('savings', 'BANK'),
  option('usd', 'BANK', { commodity: 'USD' }),
  option('food', 'EXPENSE'),
  option('salary', 'INCOME'),
  option('broker', 'STOCK', { commodity: 'AAPL' }),
  option('parent', 'EXPENSE', { placeholder: true })
];
const byGuid = new Map(ACCOUNTS.map((a) => [a.guid, a]));
const lookup = (guid: string) => byGuid.get(guid);

let key = 0;
function draft(accountGuid: string, amount = '', fields: Partial<SplitDraft> = {}): SplitDraft {
  key += 1;
  return { ...makeSplitDraft(key), accountGuid, amount, ...fields };
}

describe('simpleSplitValues', () => {
  it('takes an expense out of the account and into its category', () => {
    expect(simpleSplitValues('expense', u(125_000))).toEqual({ account: -125_000, other: 125_000 });
  });

  it('puts an income into the account and credits its category', () => {
    expect(simpleSplitValues('income', u(125_000))).toEqual({ account: 125_000, other: -125_000 });
  });

  it('moves a transfer from the first account to the second', () => {
    expect(simpleSplitValues('transfer', u(125_000))).toEqual({
      account: -125_000,
      other: 125_000
    });
  });
});

describe('readSimple', () => {
  it('reads a bank expense', () => {
    expect(readSimple([draft('food', '12.5'), draft('bank', '-12.5')], lookup)).toEqual({
      kind: 'expense',
      accountIndex: 1,
      amount: '12.5'
    });
  });

  it('reads a card purchase as an expense paid from the card', () => {
    expect(readSimple([draft('card', '-30'), draft('food', '30')], lookup)).toEqual({
      kind: 'expense',
      accountIndex: 0,
      amount: '30'
    });
  });

  it('reads a salary as income', () => {
    expect(readSimple([draft('bank', '2000'), draft('salary', '-2000')], lookup)).toEqual({
      kind: 'income',
      accountIndex: 0,
      amount: '2000'
    });
  });

  it('reads a card payment as a transfer from the bank', () => {
    expect(readSimple([draft('card', '100'), draft('bank', '-100')], lookup)).toEqual({
      kind: 'transfer',
      accountIndex: 1,
      amount: '100'
    });
  });

  it('reads blank drafts as a blank expense', () => {
    expect(readSimple([draft(''), draft('')], lookup)).toEqual({
      kind: 'expense',
      accountIndex: 0,
      amount: ''
    });
  });

  it('takes the kind from a category with no amount yet', () => {
    expect(readSimple([draft('salary'), draft('bank')], lookup)).toMatchObject({
      kind: 'income',
      accountIndex: 1
    });
  });

  it('reads a register prefill without a category by its direction', () => {
    expect(readSimple([draft('bank', '-4.25'), draft('', '4.25')], lookup)).toEqual({
      kind: 'expense',
      accountIndex: 0,
      amount: '4.25'
    });
    expect(readSimple([draft('bank', '50'), draft('', '-50')], lookup)).toMatchObject({
      kind: 'income',
      accountIndex: 0
    });
  });

  it('fills in a blank side from the other', () => {
    expect(readSimple([draft('food', '8'), draft('bank')], lookup)).toEqual({
      kind: 'expense',
      accountIndex: 1,
      amount: '8'
    });
  });

  it.each([
    ['three splits', [draft('food', '5'), draft('food', '5'), draft('bank', '-10')]],
    ['one split', [draft('bank')]],
    [
      'a share quantity',
      [draft('bank', '-5'), draft('food', '5', { showQuantity: true, quantity: '2' })]
    ],
    ['an investment account', [draft('broker', '-5'), draft('salary', '5')]],
    ['a placeholder', [draft('parent', '5'), draft('bank', '-5')]],
    ['an unknown account', [draft('gone', '5'), draft('bank', '-5')]],
    ['two currencies', [draft('usd', '5'), draft('bank', '-5')]],
    ['two categories', [draft('food', '5'), draft('salary', '-5')]],
    ['a refund', [draft('food', '-5'), draft('bank', '5')]],
    ['unbalanced amounts', [draft('food', '5'), draft('bank', '-4')]],
    ['a zero amount', [draft('food', '0'), draft('bank', '0')]],
    ['an unparsed amount', [draft('food', 'abc'), draft('bank', '')]]
  ])('refuses %s', (_name, drafts) => {
    expect(readSimple(drafts, lookup)).toBeNull();
  });

  it('round-trips the amounts it reads', () => {
    for (const drafts of [
      [draft('food', '12.5'), draft('bank', '-12.5')],
      [draft('bank', '2000'), draft('salary', '-2000')],
      [draft('card', '100'), draft('bank', '-100')]
    ]) {
      const view = readSimple(drafts, lookup);
      expect(view).not.toBeNull();
      if (!view) continue;
      const written = simpleDraftAmounts(view);
      expect(drafts[view.accountIndex].amount).toBe(written.account);
      expect(drafts[1 - view.accountIndex].amount).toBe(written.other);
    }
  });
});

describe('simpleDraftAmounts', () => {
  const view = (amount: string, kind: SimpleView['kind'] = 'expense'): SimpleView => ({
    kind,
    accountIndex: 0,
    amount
  });

  it('signs a typed amount, arithmetic included', () => {
    expect(simpleDraftAmounts(view('10+2.5'))).toEqual({ account: '-12.5', other: '12.5' });
    expect(simpleDraftAmounts(view('12.5', 'income'))).toEqual({ account: '12.5', other: '-12.5' });
  });

  it('keeps text it cannot sign on the other side', () => {
    expect(simpleDraftAmounts(view(''))).toEqual({ account: '', other: '' });
    expect(simpleDraftAmounts(view('-5'))).toEqual({ account: '', other: '-5' });
    expect(simpleDraftAmounts(view('12,3,4'))).toEqual({ account: '', other: '12,3,4' });
  });
});

describe('options', () => {
  it('offers money accounts on the account side', () => {
    expect(simpleAccountOptions(ACCOUNTS).map((a) => a.guid)).toEqual([
      'bank',
      'card',
      'savings',
      'usd'
    ]);
  });

  it('offers the kind’s categories in the account’s currency', () => {
    const bank = byGuid.get('bank');
    expect(simpleOtherOptions(ACCOUNTS, 'expense', bank).map((a) => a.guid)).toEqual(['food']);
    expect(simpleOtherOptions(ACCOUNTS, 'income', bank).map((a) => a.guid)).toEqual(['salary']);
    expect(simpleOtherOptions(ACCOUNTS, 'transfer', bank).map((a) => a.guid)).toEqual([
      'card',
      'savings'
    ]);
    expect(simpleOtherOptions(ACCOUNTS, 'transfer', undefined).map((a) => a.guid)).toEqual([
      'bank',
      'card',
      'savings',
      'usd'
    ]);
  });
});

describe('simpleErrors', () => {
  const view = (amount: string, kind: SimpleView['kind'] = 'expense'): SimpleView => ({
    kind,
    accountIndex: 0,
    amount
  });

  it('passes a complete entry', () => {
    expect(simpleErrors(view('5'), 'bank', 'food', lookup)).toEqual({
      amount: '',
      account: '',
      other: ''
    });
  });

  it('asks for each missing field by kind', () => {
    expect(simpleErrors(view(''), '', '', lookup)).toEqual({
      amount: 'Enter an amount',
      account: 'Pick the account it was paid from',
      other: 'Pick an expense category'
    });
    expect(simpleErrors(view('', 'transfer'), '', '', lookup)).toMatchObject({
      account: 'Pick the account it comes from',
      other: 'Pick the account it goes to'
    });
  });

  it('refuses signed, zero and unparsed amounts', () => {
    expect(simpleErrors(view('-5'), 'bank', 'food', lookup).amount).toMatch(/minus/);
    expect(simpleErrors(view('0'), 'bank', 'food', lookup).amount).toMatch(/other than zero/);
    expect(simpleErrors(view('ten'), 'bank', 'food', lookup).amount).toMatch(/number/);
  });

  it('refuses a category of the other kind, the same account and another currency', () => {
    expect(simpleErrors(view('5', 'income'), 'bank', 'food', lookup).other).toBe(
      'Pick an income category'
    );
    expect(simpleErrors(view('5', 'transfer'), 'bank', 'bank', lookup).other).toBe(
      'Pick two different accounts'
    );
    expect(simpleErrors(view('5', 'transfer'), 'bank', 'usd', lookup).other).toMatch(/EUR/);
  });
});
