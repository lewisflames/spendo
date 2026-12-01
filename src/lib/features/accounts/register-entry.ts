import { resolve } from '$app/paths';
import { parseDate } from '@internationalized/date';
import { CREDIT_NORMAL_TYPES, INVESTMENT_ACCOUNT_TYPES } from './account-types';
import type { PickerAccount } from './account-picker-utils';
import { decimalToUnits, negUnits, unitsToDecimal, type Units } from '$lib/utils/units';
import { isIsoDate } from '$lib/utils/date-utils.svelte';

/** The account a register entry row adds to. */
export interface RegisterAccount {
  guid: string;
  accountType: string;
  placeholder: boolean;
  commodity: string | null;
}

/** Placeholders take no splits and investment accounts need a share count,
 * so only the full form handles them. */
export function canEnterInline(account: RegisterAccount): boolean {
  return !account.placeholder && !INVESTMENT_ACCOUNT_TYPES.has(account.accountType);
}

/** The value of the register account's split for an amount typed with the
 * sign the register shows (credit-normal accounts read negated). */
export function registerSplitValue(accountType: string, amount: Units): Units {
  return CREDIT_NORMAL_TYPES.has(accountType) ? negUnits(amount) : amount;
}

/** The two splits of an inline entry: the register account and its category. */
export function registerSplits(
  account: Pick<RegisterAccount, 'guid' | 'accountType'>,
  categoryGuid: string,
  amount: Units
): { accountGuid: string; amount: Units }[] {
  const value = registerSplitValue(account.accountType, amount);
  return [
    { accountGuid: account.guid, amount: value },
    { accountGuid: categoryGuid, amount: negUnits(value) }
  ];
}

/** Category choices for an inline entry: postable accounts in the register
 * account's commodity (a value-only split can't cross currencies), other
 * than the account itself. */
export function categoryOptions(
  options: readonly PickerAccount[],
  account: RegisterAccount
): PickerAccount[] {
  return options.filter(
    (o) =>
      o.guid !== account.guid &&
      !o.placeholder &&
      !INVESTMENT_ACCOUNT_TYPES.has(o.accountType) &&
      o.commodity === account.commodity
  );
}

/** What a register entry carries into the full form. */
export interface RegisterPrefill {
  accountGuid: string;
  postDate?: string;
  payee?: string;
  categoryGuid?: string;
  /** Value of the register account's split. */
  amount?: Units;
}

/** `/transactions/new` with the register account (and anything typed) set. */
export function newTransactionHref(prefill: RegisterPrefill): string {
  const params = new URLSearchParams({ account: prefill.accountGuid });
  if (prefill.postDate) params.set('date', prefill.postDate);
  if (prefill.payee) params.set('payee', prefill.payee);
  if (prefill.categoryGuid) params.set('category', prefill.categoryGuid);
  if (prefill.amount !== undefined) params.set('amount', unitsToDecimal(prefill.amount));
  return `${resolve('/transactions/new')}?${params}`;
}

/** Read `newTransactionHref`'s parameters back; invalid ones are dropped. */
export function parseRegisterPrefill(params: URLSearchParams): RegisterPrefill | null {
  const accountGuid = params.get('account');
  if (!accountGuid) return null;
  const date = params.get('date');
  const payee = params.get('payee')?.trim();
  const categoryGuid = params.get('category');
  const amountText = params.get('amount');
  const amount = amountText ? decimalToUnits(amountText) : null;
  return {
    accountGuid,
    ...(date && isIsoDate(date) ? { postDate: date } : {}),
    ...(payee ? { payee } : {}),
    ...(categoryGuid && categoryGuid !== accountGuid ? { categoryGuid } : {}),
    ...(amount !== null ? { amount } : {})
  };
}

/** The full form's splits for a register prefill: the account first, then
 * the category (or a blank split), each side's amount when one was typed. */
export function prefillSplits(prefill: RegisterPrefill): { accountGuid: string; amount?: Units }[] {
  const has = prefill.amount !== undefined;
  return [
    { accountGuid: prefill.accountGuid, ...(has ? { amount: prefill.amount } : {}) },
    {
      accountGuid: prefill.categoryGuid ?? '',
      ...(has && prefill.amount !== undefined ? { amount: negUnits(prefill.amount) } : {})
    }
  ];
}

/** `YYYY-MM-DD` moved by `days`, never past `max`; invalid input stays. */
export function shiftDate(iso: string, days: number, max?: string): string {
  if (!isIsoDate(iso)) return iso;
  const next = parseDate(iso).add({ days }).toString();
  return max && next > max ? max : next;
}
