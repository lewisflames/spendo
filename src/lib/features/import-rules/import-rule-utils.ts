import { resolve } from '$app/paths';

/**
 * The transactions a rule's account holds: a category (income or expense)
 * filters by `?category=`, any other account by `?account=`. Query strings
 * can't go through `resolve()`.
 */
export function ruleListHref(accountGuid: string, accountType: string | undefined): string {
  const key = accountType === 'INCOME' || accountType === 'EXPENSE' ? 'category' : 'account';
  return `${resolve('/transactions')}?${key}=${encodeURIComponent(accountGuid)}`;
}
