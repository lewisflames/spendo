import { INVESTMENT_ACCOUNT_TYPES } from '$lib/features/accounts/account-types';
import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
import { categoryOptions, registerSplitValue } from '$lib/features/accounts/register-entry';
import { parseAmount, type SplitDraft } from '$lib/components/shared/split-editor/split-draft';
import { negUnits, unitsToDecimal, type Units } from '$lib/utils/units';

/** What a simple entry records: money out, money in, or between accounts. */
export type SimpleKind = 'expense' | 'income' | 'transfer';

export const SIMPLE_KINDS: readonly { value: SimpleKind; label: string }[] = [
  { value: 'expense', label: 'Expense' },
  { value: 'income', label: 'Income' },
  { value: 'transfer', label: 'Transfer' }
];

/**
 * Simple mode over a transaction's two splits: which draft is the account
 * the money moves through (paid from, paid into, or a transfer's From) and
 * the unsigned amount as typed. The other draft is the category, or a
 * transfer's To. The drafts stay the record; this only reads and writes them.
 */
export interface SimpleView {
  kind: SimpleKind;
  accountIndex: 0 | 1;
  amount: string;
}

/** Category account types; every other postable type holds money. */
const CATEGORY_TYPES: ReadonlySet<string> = new Set(['EXPENSE', 'INCOME']);

/** The type whose register reads the other side's split as a positive
 * amount: an expense raises its category, an income raises its category
 * (credit-normal), a transfer raises the account it goes to. */
const OTHER_SIDE_TYPE: Record<SimpleKind, string> = {
  expense: 'EXPENSE',
  income: 'INCOME',
  transfer: 'ASSET'
};

/** Split values for an unsigned amount, signed the way the account register
 * entry signs its category (`registerSplitValue`). */
export function simpleSplitValues(
  kind: SimpleKind,
  amount: Units
): { account: Units; other: Units } {
  const other = registerSplitValue(OTHER_SIDE_TYPE[kind], amount);
  return { account: negUnits(other), other };
}

function usable(account: PickerAccount | undefined): account is PickerAccount {
  return !!account && !account.placeholder && !INVESTMENT_ACCOUNT_TYPES.has(account.accountType);
}

/** Income and expense accounts: what the forms and filters call a category. */
export function isCategory(account: PickerAccount): boolean {
  return CATEGORY_TYPES.has(account.accountType);
}

/** Whether an account can sit on the account side (any kind). */
export function isMoneyAccount(account: PickerAccount | undefined): boolean {
  return usable(account) && !isCategory(account);
}

/** Whether an account can sit on the other side of this kind. */
export function fitsOtherSide(kind: SimpleKind, account: PickerAccount | undefined): boolean {
  if (!usable(account)) return false;
  if (kind === 'transfer') return !isCategory(account);
  return account.accountType === OTHER_SIDE_TYPE[kind];
}

/** Choices for the account side: postable accounts that hold money. */
export function simpleAccountOptions(options: readonly PickerAccount[]): PickerAccount[] {
  return options.filter((o) => isMoneyAccount(o));
}

/** Choices for the other side: the kind's categories (or money accounts for
 * a transfer), in the account's commodity once one is picked. */
export function simpleOtherOptions(
  options: readonly PickerAccount[],
  kind: SimpleKind,
  account: PickerAccount | undefined
): PickerAccount[] {
  const pool = account ? categoryOptions(options, account) : options;
  return pool.filter((o) => fitsOtherSide(kind, o));
}

/**
 * Read two drafts as a simple entry, or null when simple mode would hide or
 * change something: not exactly two splits, a share quantity, an account it
 * can't offer (investment, placeholder, unknown), two commodities, amounts
 * that aren't one non-zero value and its negation, or a direction its kind
 * doesn't take (a refund into an expense category stays a split).
 */
export function readSimple(
  drafts: readonly SplitDraft[],
  lookup: (guid: string) => PickerAccount | undefined
): SimpleView | null {
  if (drafts.length !== 2) return null;
  if (drafts.some((d) => d.showQuantity && d.quantity.trim())) return null;
  const accounts = drafts.map((d) => (d.accountGuid ? lookup(d.accountGuid) : undefined));
  for (let i = 0; i < 2; i += 1) {
    if (drafts[i].accountGuid && !usable(accounts[i])) return null;
  }
  const [a0, a1] = accounts;
  if (a0 && a1 && a0.commodity !== a1.commodity) return null;

  // The value of each draft, once at least one side has an amount.
  const texts = drafts.map((d) => d.amount.trim());
  const parsed = texts.map((t) => (t ? parseAmount(t) : null));
  if (texts.some((t, i) => t && parsed[i] === null)) return null;
  let values: [Units, Units] | null = null;
  if (parsed[0] !== null && parsed[1] !== null) {
    if (parsed[0] === 0 || parsed[0] + parsed[1] !== 0) return null;
    values = [parsed[0], parsed[1]];
  } else if (parsed[0] !== null || parsed[1] !== null) {
    const known = (parsed[0] ?? parsed[1]) as Units;
    if (known === 0) return null;
    values = parsed[0] !== null ? [known, negUnits(known)] : [negUnits(known), known];
  }
  const amount = values ? unitsToDecimal(Math.abs(values[0]) as Units) : '';

  const categories = [0, 1].filter((i) => accounts[i] && isCategory(accounts[i]));
  if (categories.length === 2) return null;
  if (categories.length === 1) {
    const other = categories[0] as 0 | 1;
    const kind: SimpleKind = accounts[other]?.accountType === 'INCOME' ? 'income' : 'expense';
    const accountIndex = (1 - other) as 0 | 1;
    if (values) {
      const expected = simpleSplitValues(kind, Math.abs(values[0]) as Units);
      if (values[accountIndex] !== expected.account) return null;
    }
    return { kind, accountIndex, amount };
  }

  // No category: money leaves the account with the negative value.
  if (a0 && a1) {
    const accountIndex = values && values[1] < 0 ? 1 : 0;
    return { kind: 'transfer', accountIndex, amount };
  }
  const set = a0 ? 0 : a1 ? 1 : null;
  if (set === null) {
    // No accounts yet: the negative side is where the money comes from.
    const accountIndex = values && values[1] < 0 ? 1 : 0;
    return { kind: 'expense', accountIndex, amount };
  }
  // One money account and a blank side: out is an expense, in an income.
  const kind: SimpleKind = values && values[set] > 0 ? 'income' : 'expense';
  return { kind, accountIndex: set as 0 | 1, amount };
}

/** Problems with a simple entry, per field ('' when fine). */
export interface SimpleErrors {
  amount: string;
  account: string;
  other: string;
}

export function simpleErrors(
  view: SimpleView,
  accountGuid: string,
  otherGuid: string,
  lookup: (guid: string) => PickerAccount | undefined
): SimpleErrors {
  const units = parseAmount(view.amount);
  const amount = !view.amount.trim()
    ? 'Enter an amount'
    : units === null
      ? 'Enter the amount as a number'
      : units < 0
        ? 'Enter the amount without a minus sign'
        : units === 0
          ? 'Enter an amount other than zero'
          : '';
  const account = lookup(accountGuid);
  const accountError = !accountGuid
    ? view.kind === 'income'
      ? 'Pick the account it was paid into'
      : view.kind === 'expense'
        ? 'Pick the account it was paid from'
        : 'Pick the account it comes from'
    : isMoneyAccount(account)
      ? ''
      : 'Pick an account that holds money';
  const other = lookup(otherGuid);
  let otherError = '';
  if (!otherGuid || !fitsOtherSide(view.kind, other)) {
    otherError =
      view.kind === 'transfer'
        ? 'Pick the account it goes to'
        : `Pick ${view.kind === 'income' ? 'an income' : 'an expense'} category`;
  } else if (otherGuid === accountGuid) {
    otherError = 'Pick two different accounts';
  } else if (account && other && account.commodity !== other.commodity) {
    otherError = `Pick one in ${account.commodity ?? 'the account’s currency'}, like the account`;
  }
  return { amount, account: accountError, other: otherError };
}

/** The amounts to write to the two drafts for a typed amount: signed
 * values when it parses above zero, blanks when empty, and otherwise the
 * text as typed on the other side, so switching to splits keeps it. */
export function simpleDraftAmounts(view: SimpleView): { account: string; other: string } {
  const text = view.amount.trim();
  if (!text) return { account: '', other: '' };
  const units = parseAmount(text);
  if (units === null || units <= 0) return { account: '', other: view.amount };
  const values = simpleSplitValues(view.kind, units);
  return { account: unitsToDecimal(values.account), other: unitsToDecimal(values.other) };
}
