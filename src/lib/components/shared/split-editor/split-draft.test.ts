import { describe, expect, it } from 'vitest';
import {
  autoFillIndex,
  draftFromSplit,
  formatDraftAmount,
  isBalanced,
  isInvestmentAccountType,
  makeSplitDraft,
  parseAmount,
  parseQuantity,
  remainderFor,
  sameSplitDrafts,
  splitBalance,
  splitErrorField,
  splitErrors,
  splitQuantityInvalid,
  splitToInput
} from './split-draft';
import { toUnits, type Units } from '$lib/utils/units';
import type { Quantity } from '$lib/utils/quantity';

const u = (amount: number): Units => toUnits(amount);
const q = (count: number) => count as Quantity;

describe('parseAmount', () => {
  it('evaluates arithmetic exactly and rounds to the nearest unit', () => {
    expect(parseAmount('0.1+0.2')).toBe(3_000);
    expect(parseAmount('100/3')).toBe(333_333);
    expect(parseAmount('-200/3')).toBe(-666_667);
    expect(parseAmount('0.00005')).toBe(1);
    expect(parseAmount('-0.00005')).toBe(-1);
    expect(Object.is(parseAmount('-0.00001'), -0)).toBe(false);
    expect(parseAmount('123456789.1234')).toBe(1_234_567_891_234);
    expect(parseAmount('9'.repeat(20))).toBeNull();
  });

  it('parses finite decimals and trims whitespace', () => {
    expect(parseAmount(' 12.5 ')).toBe(u(12.5));
    expect(parseAmount('-3')).toBe(u(-3));
    expect(parseAmount('+0.25')).toBe(u(0.25));
  });

  it('treats a comma as the decimal separator', () => {
    expect(parseAmount('1,50')).toBe(u(1.5));
    expect(parseAmount('-2,25')).toBe(u(-2.25));
  });

  it('accepts thousands separators and currency symbols', () => {
    expect(parseAmount('1,000')).toBe(u(1000));
    expect(parseAmount('1,000.50')).toBe(u(1000.5));
    expect(parseAmount('1 000.50')).toBe(u(1000.5));
    expect(parseAmount("1'000.50")).toBe(u(1000.5));
    expect(parseAmount('$12.50')).toBe(u(12.5));
    expect(parseAmount('1.000,50')).toBe(u(1000.5));
  });

  it('evaluates simple arithmetic', () => {
    expect(parseAmount('10+5')).toBe(u(15));
    expect(parseAmount('100/4')).toBe(u(25));
    expect(parseAmount('(10+2)*3')).toBe(u(36));
    expect(parseAmount('-(10+2)')).toBe(u(-12));
    expect(parseAmount('10 - 4 - 1')).toBe(u(5));
  });

  it('rejects hex, scientific notation and malformed separators', () => {
    expect(parseAmount('0x10')).toBeNull();
    expect(parseAmount('1e3')).toBeNull();
    expect(parseAmount('1.2.3')).toBeNull();
    expect(parseAmount('1,')).toBeNull();
    expect(parseAmount(',5')).toBeNull();
    expect(parseAmount('Infinity')).toBeNull();
    expect(parseAmount('NaN')).toBeNull();
    expect(parseAmount('10/0')).toBeNull();
    expect(parseAmount('(10+')).toBeNull();
  });

  it('returns null for empty or non-numeric input', () => {
    expect(parseAmount('')).toBeNull();
    expect(parseAmount('   ')).toBeNull();
    expect(parseAmount('abc')).toBeNull();
  });
});

describe('makeSplitDraft', () => {
  it('creates an empty draft with the given key', () => {
    expect(makeSplitDraft(7)).toEqual({
      key: 7,
      accountGuid: '',
      amount: '',
      quantity: '',
      showQuantity: false,
      memo: ''
    });
  });
});

describe('parseQuantity', () => {
  it('keeps eight decimals exactly', () => {
    expect(parseQuantity('12.34567891')).toBe(1_234_567_891);
    expect(parseQuantity('0.00000001')).toBe(1);
    expect(parseQuantity('90000000')).toBe(9_000_000_000_000_000);
    expect(parseQuantity('1/3')).toBe(33_333_333);
  });
});

describe('draftFromSplit', () => {
  it('hides quantity when it equals the amount', () => {
    const draft = draftFromSplit(
      { accountGuid: 'a', amount: u(10), quantity: q(1_000_000_000) },
      1
    );
    expect(draft.amount).toBe('10');
    expect(draft.showQuantity).toBe(false);
    expect(draft.quantity).toBe('');
  });

  it('shows quantity when it differs from the amount', () => {
    const draft = draftFromSplit(
      { accountGuid: 'a', amount: u(100), quantity: q(1_000_000_000), memo: 'buy' },
      2
    );
    expect(draft.showQuantity).toBe(true);
    expect(draft.quantity).toBe('10');
    expect(draft.memo).toBe('buy');
  });

  it('shows a zero quantity next to a nonzero amount', () => {
    const draft = draftFromSplit({ accountGuid: 'a', amount: u(25), quantity: q(0) }, 5);
    expect(draft.showQuantity).toBe(true);
    expect(draft.quantity).toBe('0');
  });

  it('turns exact amounts and quantities back into the same text', () => {
    const draft = draftFromSplit(
      { accountGuid: 'a', amount: u(-1234.5678), quantity: q(-1_234_567_891) },
      6
    );
    expect(draft.amount).toBe('-1234.5678');
    expect(draft.quantity).toBe('-12.34567891');
    const input = splitToInput({ ...draft, accountGuid: 'a' });
    expect(input.amount).toBe(-12_345_678);
    expect(input.quantity).toBe(-1_234_567_891);
  });

  it('handles null and missing quantity', () => {
    expect(draftFromSplit({ accountGuid: 'a', amount: u(5), quantity: null }, 3).showQuantity).toBe(
      false
    );
    expect(draftFromSplit({ accountGuid: 'a', amount: u(5) }, 4).showQuantity).toBe(false);
  });
});

describe('splitBalance / isBalanced', () => {
  it('sums parsed amounts', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '10' },
      { ...makeSplitDraft(2), amount: '-10' }
    ];
    expect(splitBalance(splits)).toBe(0);
    expect(isBalanced(splitBalance(splits))).toBe(true);
  });

  it('returns null when any amount is missing or invalid', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '10' },
      { ...makeSplitDraft(2), amount: '' }
    ];
    expect(splitBalance(splits)).toBeNull();
    expect(isBalanced(null)).toBe(false);
  });

  it('balances decimal sums exactly', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '0.1' },
      { ...makeSplitDraft(2), amount: '0.2' },
      { ...makeSplitDraft(3), amount: '-0.3' }
    ];
    expect(splitBalance(splits)).toBe(0);
    expect(isBalanced(splitBalance(splits))).toBe(true);
  });

  it('is off by a single unit', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '10' },
      { ...makeSplitDraft(2), amount: '-9.9999' }
    ];
    expect(splitBalance(splits)).toBe(1);
    expect(isBalanced(splitBalance(splits))).toBe(false);
  });
});

describe('remainderFor', () => {
  it('computes the balancing remainder for a row', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '100' },
      { ...makeSplitDraft(2), amount: '' }
    ];
    expect(remainderFor(1, splits)).toBe(u(-100));
    expect(remainderFor(0, [{ ...makeSplitDraft(1), amount: '' }, splits[1]])).toBeNull();
  });

  it('balances thirds to the unit', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '100/3' },
      { ...makeSplitDraft(2), amount: '100/3' },
      { ...makeSplitDraft(3), amount: '' }
    ];
    const remainder = remainderFor(2, splits);
    expect(remainder).toBe(-666_666);
    expect(
      isBalanced(
        splitBalance([
          ...splits.slice(0, 2),
          { ...splits[2], amount: formatDraftAmount(remainder!) }
        ])
      )
    ).toBe(true);
  });

  it('formats computed amounts exactly', () => {
    expect(formatDraftAmount(u(0))).toBe('0');
    expect(formatDraftAmount(u(-100))).toBe('-100');
    expect(formatDraftAmount(u(-0.3))).toBe('-0.3');
    expect(formatDraftAmount(u(0.0001))).toBe('0.0001');
  });

  it('detects investment account types', () => {
    expect(isInvestmentAccountType('STOCK')).toBe(true);
    expect(isInvestmentAccountType('mutual')).toBe(true);
    expect(isInvestmentAccountType('BANK')).toBe(false);
    expect(isInvestmentAccountType(null)).toBe(false);
  });
});

describe('autoFillIndex', () => {
  it('finds the only empty row once the others carry amounts', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '100' },
      { ...makeSplitDraft(2), amount: '-40' },
      { ...makeSplitDraft(3), amount: '' }
    ];
    expect(autoFillIndex(splits)).toBe(2);
  });

  it('returns -1 when several rows are empty or none carry an amount', () => {
    const twoEmpty = [
      { ...makeSplitDraft(1), amount: '100' },
      { ...makeSplitDraft(2), amount: '' },
      { ...makeSplitDraft(3), amount: '' }
    ];
    expect(autoFillIndex(twoEmpty)).toBe(-1);
    expect(autoFillIndex([makeSplitDraft(1), makeSplitDraft(2)])).toBe(-1);
  });

  it('treats unparseable amounts as empty', () => {
    const splits = [
      { ...makeSplitDraft(1), amount: '10+5' },
      { ...makeSplitDraft(2), amount: 'oops' }
    ];
    expect(autoFillIndex(splits)).toBe(1);
  });
});

describe('splitErrors', () => {
  it('flags missing accounts and amounts per split', () => {
    const splits = [
      { ...makeSplitDraft(1), accountGuid: '', amount: '10' },
      { ...makeSplitDraft(2), accountGuid: 'a', amount: '' },
      { ...makeSplitDraft(3), accountGuid: 'a', amount: '1' }
    ];
    expect(splitErrors(splits)).toEqual([
      'Split 1: choose an account',
      'Split 2: enter an amount',
      ''
    ]);
  });

  it('flags invalid quantity only when shown', () => {
    const shown = {
      ...makeSplitDraft(1),
      accountGuid: 'a',
      amount: '1',
      showQuantity: true,
      quantity: 'x'
    };
    const hidden = { ...shown, showQuantity: false };
    expect(splitErrors([shown])[0]).toBe('Split 1: enter the share count as a number');
    expect(splitErrors([hidden])[0]).toBe('');
    expect(splitErrors([{ ...shown, quantity: '90000000.5' }])[0]).toBe(
      'Split 1: keep the quantity under 90,000,000'
    );
  });
});

describe('splitToInput', () => {
  it('maps a draft to the backend input shape', () => {
    const draft = {
      ...makeSplitDraft(1),
      accountGuid: 'a',
      amount: '12.50',
      showQuantity: true,
      quantity: '2',
      memo: ' note '
    };
    expect(splitToInput(draft)).toEqual({
      accountGuid: 'a',
      amount: 125_000,
      quantity: 200_000_000,
      memo: 'note'
    });
  });

  it('omits quantity and memo when unset', () => {
    const draft = { ...makeSplitDraft(1), accountGuid: 'a', amount: '5' };
    expect(splitToInput(draft)).toEqual({
      accountGuid: 'a',
      amount: 50_000,
      quantity: null,
      memo: null
    });
  });
});

describe('sameSplitDrafts', () => {
  it('compares editable fields while ignoring row keys', () => {
    const a = [{ ...makeSplitDraft(1), accountGuid: 'a', amount: '10', memo: 'm' }];
    const b = [{ ...makeSplitDraft(99), accountGuid: 'a', amount: '10', memo: 'm' }];
    expect(sameSplitDrafts(a, b)).toBe(true);
    expect(sameSplitDrafts(a, [{ ...b[0], memo: 'other' }])).toBe(false);
    expect(sameSplitDrafts(a, [...b, makeSplitDraft(2)])).toBe(false);
  });
});

describe('splitErrorField / splitQuantityInvalid', () => {
  it('identifies account, amount, and qty errors in priority order', () => {
    expect(splitErrorField(makeSplitDraft(1))).toBe('account');
    expect(splitErrorField({ ...makeSplitDraft(1), accountGuid: 'a' })).toBe('amount');
    const badQty = {
      ...makeSplitDraft(1),
      accountGuid: 'a',
      amount: '10',
      showQuantity: true,
      quantity: 'abc'
    };
    expect(splitQuantityInvalid(badQty)).toBe(true);
    expect(splitErrorField(badQty)).toBe('qty');
    expect(splitErrorField({ ...badQty, quantity: '2.5' })).toBeNull();
    expect(splitQuantityInvalid({ ...badQty, showQuantity: false })).toBe(false);
  });
});
