import { describe, expect, it } from 'vitest';
import type { PickerAccount } from './account-picker-utils';
import {
  canEnterInline,
  categoryOptions,
  newTransactionHref,
  parseRegisterPrefill,
  prefillSplits,
  registerSplits,
  shiftDate
} from './register-entry';
import type { Units } from '$lib/utils/units';

const u = (n: number) => n as Units;

const bank = { guid: 'bank', accountType: 'BANK', placeholder: false, commodity: 'EUR' };

function option(guid: string, fields: Partial<PickerAccount> = {}): PickerAccount {
  return {
    guid,
    label: guid,
    display: guid,
    description: null,
    code: null,
    parentPath: null,
    accountType: 'EXPENSE',
    placeholder: false,
    commodity: 'EUR',
    ...fields
  };
}

describe('registerSplits', () => {
  it('books a debit-normal amount as typed', () => {
    expect(registerSplits(bank, 'food', u(-125_000))).toEqual([
      { accountGuid: 'bank', amount: -125_000 },
      { accountGuid: 'food', amount: 125_000 }
    ]);
  });

  it('negates the amount on credit-normal accounts, like the register shows it', () => {
    const card = { guid: 'card', accountType: 'CREDIT' };
    expect(registerSplits(card, 'food', u(400_000))).toEqual([
      { accountGuid: 'card', amount: -400_000 },
      { accountGuid: 'food', amount: 400_000 }
    ]);
  });

  it('never produces a negative zero', () => {
    const [a, b] = registerSplits({ guid: 'card', accountType: 'LIABILITY' }, 'x', u(0));
    expect(Object.is(a.amount, 0)).toBe(true);
    expect(Object.is(b.amount, 0)).toBe(true);
  });
});

describe('canEnterInline', () => {
  it('refuses placeholders and investment accounts', () => {
    expect(canEnterInline(bank)).toBe(true);
    expect(canEnterInline({ ...bank, placeholder: true })).toBe(false);
    expect(canEnterInline({ ...bank, accountType: 'STOCK' })).toBe(false);
  });
});

describe('categoryOptions', () => {
  it('keeps postable accounts in the same commodity, without the account itself', () => {
    const options = [
      option('bank', { accountType: 'BANK' }),
      option('food'),
      option('usd', { commodity: 'USD' }),
      option('parent', { placeholder: true }),
      option('fund', { accountType: 'MUTUAL' }),
      option('savings', { accountType: 'BANK' })
    ];
    expect(categoryOptions(options, bank).map((o) => o.guid)).toEqual(['food', 'savings']);
  });
});

describe('register prefill', () => {
  it('round-trips through the URL', () => {
    const href = newTransactionHref({
      accountGuid: 'bank',
      postDate: '2026-11-30',
      payee: 'Café & Co',
      categoryGuid: 'food',
      amount: u(-42_500)
    });
    expect(href).toBe(
      '/transactions/new?account=bank&date=2026-11-30&payee=Caf%C3%A9+%26+Co&category=food&amount=-4.25'
    );
    expect(parseRegisterPrefill(new URL(href, 'http://x').searchParams)).toEqual({
      accountGuid: 'bank',
      postDate: '2026-11-30',
      payee: 'Café & Co',
      categoryGuid: 'food',
      amount: -42_500
    });
  });

  it('links with the account alone', () => {
    expect(newTransactionHref({ accountGuid: 'bank' })).toBe('/transactions/new?account=bank');
  });

  it('drops invalid parameters', () => {
    const params = new URLSearchParams(
      'account=bank&date=2026-02-30&payee=%20&category=bank&amount=1e3'
    );
    expect(parseRegisterPrefill(params)).toEqual({ accountGuid: 'bank' });
    expect(parseRegisterPrefill(new URLSearchParams('date=2026-01-01'))).toBeNull();
  });

  it('balances the prefilled splits', () => {
    expect(
      prefillSplits({ accountGuid: 'bank', categoryGuid: 'food', amount: u(-10_000) })
    ).toEqual([
      { accountGuid: 'bank', amount: -10_000 },
      { accountGuid: 'food', amount: 10_000 }
    ]);
    expect(prefillSplits({ accountGuid: 'bank' })).toEqual([
      { accountGuid: 'bank' },
      { accountGuid: '' }
    ]);
  });
});

describe('shiftDate', () => {
  it('steps across month ends and stops at the maximum', () => {
    expect(shiftDate('2026-03-01', -1)).toBe('2026-02-28');
    expect(shiftDate('2026-11-30', 1, '2026-12-01')).toBe('2026-12-01');
    expect(shiftDate('2026-12-01', 1, '2026-12-01')).toBe('2026-12-01');
    expect(shiftDate('nope', 1)).toBe('nope');
  });
});
