import { untrack } from 'svelte';
import {
  draftFromSplit,
  sameSplitDrafts,
  type SplitDraft
} from '$lib/components/shared/split-editor';
import { normalizePayeeName } from '$lib/features/payees/payee-utils';
import { appSettings } from '$lib/stores/settings.svelte';
import { fetchPayeeTemplate, type TransactionDetail } from '$lib/tauri';
import {
  readLastAccounts,
  readRecipes,
  writeLastAccounts,
  writeRecipes,
  type TxRecipe
} from './entry-memory';
import { readSimple, type SimpleView } from './simple-entry';
import type { EntryMode, TransactionDraft, TransactionPrefill } from './transaction-draft.svelte';

interface FormView {
  splits: SplitDraft[];
  mode: EntryMode | null;
  simple: SimpleView;
}

export interface EntryAssistOptions {
  mode: 'create' | 'edit';
  initial: TransactionDetail | null;
  prefill: TransactionPrefill | null;
  draft: TransactionDraft;
  accountsLoaded: () => boolean;
  getKnownGuids: () => Set<string>;
  getLabelByGuid: () => Map<string, string>;
  getPayeeGuidByName: () => Map<string, string>;
}

/**
 * Batch-entry assistance for `TransactionForm`: remembers last-used accounts
 * and description recipes in localStorage, and auto-fills splits from a picked
 * payee's latest transaction while the splits are still untouched.
 */
export function useEntryAssist({
  mode,
  initial,
  prefill,
  draft,
  accountsLoaded,
  getKnownGuids,
  getLabelByGuid,
  getPayeeGuidByName
}: EntryAssistOptions) {
  let didPrefillAccounts = $state(false);
  let recipes = $state<TxRecipe[]>(untrack(() => readRecipes()));

  /** Splits filled from a picked payee's last transaction, and what they
   * replaced so Clear can put it back. */
  let payeeFill = $state<{ date: string; before: FormView; filled: SplitDraft[] } | null>(null);
  // Bumped per pick, so a slow answer for an earlier payee is dropped.
  let payeeFillSeq = 0;

  const descriptionOptions = $derived.by(() => {
    const labelByGuid = getLabelByGuid();
    return recipes.map((r) => ({
      description: r.description,
      hint: r.splits
        .map((s) => labelByGuid.get(s.accountGuid))
        .filter((name): name is string => !!name)
        .slice(0, 3)
        .join(' → ')
    }));
  });

  // Batch entry: prefill blank splits with the accounts used last time.
  $effect(() => {
    if (mode !== 'create' || initial || didPrefillAccounts || !accountsLoaded()) return;
    const pristine = draft.splits.every((s) => !s.accountGuid && !s.amount.trim());
    if (!pristine) {
      didPrefillAccounts = true;
      return;
    }
    const knownGuids = getKnownGuids();
    const last = untrack(() => readLastAccounts()).filter((g) => knownGuids.has(g));
    if (last.length > 0) {
      if (draft.entryMode === 'simple') {
        // Only a remembered pair simple mode can show; otherwise stay blank.
        const candidate = draft.splits.map((s, i) => ({ ...s, accountGuid: last[i] ?? '' }));
        const view = readSimple(candidate, draft.lookup);
        if (view) {
          draft.splits = candidate;
          draft.simple = view;
        }
      } else {
        for (let i = 0; i < draft.splits.length && i < last.length; i += 1) {
          draft.splits[i].accountGuid = last[i];
        }
      }
      draft.syncBaseline();
    }
    didPrefillAccounts = true;
  });

  // The note (and Clear) stays only while the filled splits are unedited.
  const payeeFillActive = $derived(
    payeeFill !== null && sameSplitDrafts(draft.splits, payeeFill.filled)
  );

  /** Payee picked on a new transaction: copy the splits of its latest
   * transaction while the splits are still as the form set them (blank, the
   * last-used accounts or an earlier payee's fill). Typed values always win. */
  async function fillFromPayee(name: string) {
    if (mode !== 'create' || initial || prefill || !appSettings.value.fillFromPayee) return;
    const payeeGuid = getPayeeGuidByName().get(name.toLowerCase());
    if (!payeeGuid) return;
    const replaceable = () =>
      payeeFillActive || sameSplitDrafts(draft.splits, draft.baseline.splits);
    if (!replaceable()) return;
    payeeFillSeq += 1;
    const seq = payeeFillSeq;
    let template;
    try {
      template = await fetchPayeeTemplate(payeeGuid);
    } catch {
      // Only a shortcut: the form works the same without it.
      return;
    }
    const knownGuids = getKnownGuids();
    if (seq !== payeeFillSeq || !template || draft.payee !== name || !replaceable()) return;
    if (template.splits.length < 2 || template.splits.some((s) => !knownGuids.has(s.accountGuid)))
      return;
    const before =
      payeeFill && payeeFillActive
        ? payeeFill.before
        : {
            splits: draft.splits.map((s) => ({ ...s })),
            mode: draft.entryMode,
            simple: { ...draft.simple }
          };
    draft.adoptSplits(template.splits.map((s) => draftFromSplit(s, draft.nextKey())));
    payeeFill = { date: template.postDate, before, filled: draft.splits.map((s) => ({ ...s })) };
  }

  function clearPayeeFill() {
    if (!payeeFill) return;
    const { before } = payeeFill;
    draft.splits = before.splits.map((s) => ({ ...s, key: draft.nextKey() }));
    draft.entryMode = before.mode;
    draft.simple = { ...before.simple };
    payeeFill = null;
  }

  function resetPayeeFill() {
    payeeFill = null;
  }

  function rememberForNextTime(usedSplits: SplitDraft[], desc: string, payeeNameRaw: string) {
    const knownGuids = getKnownGuids();
    const valid = usedSplits.map((s) => s.accountGuid).filter((g) => knownGuids.has(g));
    if (valid.length > 0) writeLastAccounts(valid);
    const trimmed = desc.trim();
    if (!trimmed) return;
    const payeeName = normalizePayeeName(payeeNameRaw);
    const recipe: TxRecipe = {
      description: trimmed,
      ...(payeeName ? { payee: payeeName } : {}),
      splits: usedSplits.map((s) => ({
        accountGuid: s.accountGuid,
        amount: s.amount,
        quantity: s.quantity,
        showQuantity: s.showQuantity,
        memo: s.memo
      }))
    };
    const next = [recipe, ...recipes.filter((r) => r.description !== trimmed)];
    recipes = next;
    writeRecipes(next);
  }

  /** Description picked a remembered transaction: restore its payee (unless
   * one is typed) and its splits while no values have been typed, so
   * recurring entries take one click. Prefilled accounts don’t block it — an
   * explicit pick beats the last-used guess. */
  function applyRecipe(desc: string) {
    const recipe = recipes.find((r) => r.description === desc);
    if (!recipe) return;
    if (!draft.payee.trim() && typeof recipe.payee === 'string') draft.payee = recipe.payee;
    const untouched = draft.splits.every(
      (s) => !s.amount.trim() && !s.quantity.trim() && !s.memo.trim()
    );
    if (!untouched) return;
    const knownGuids = getKnownGuids();
    const restored: SplitDraft[] = [];
    for (const s of recipe.splits) {
      if (typeof s.accountGuid !== 'string' || !knownGuids.has(s.accountGuid)) continue;
      restored.push({
        key: draft.nextKey(),
        accountGuid: s.accountGuid,
        amount: typeof s.amount === 'string' ? s.amount : '',
        quantity: typeof s.quantity === 'string' ? s.quantity : '',
        showQuantity: s.showQuantity === true,
        memo: typeof s.memo === 'string' ? s.memo : ''
      });
    }
    if (restored.length >= 2) draft.adoptSplits(restored);
  }

  return {
    get descriptionOptions() {
      return descriptionOptions;
    },
    get payeeFill() {
      return payeeFill;
    },
    get payeeFillActive() {
      return payeeFillActive;
    },
    fillFromPayee,
    clearPayeeFill,
    resetPayeeFill,
    rememberForNextTime,
    applyRecipe
  };
}
