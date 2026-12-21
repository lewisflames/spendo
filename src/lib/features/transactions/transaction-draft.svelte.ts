import { untrack } from 'svelte';
import {
  isBalanced,
  makeSplitDraft,
  draftFromSplit,
  sameSplitDrafts,
  splitBalance,
  splitErrors,
  splitToInput,
  type SplitDraft
} from '$lib/components/shared/split-editor';
import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
import { normalizePayeeName, payeeNameError } from '$lib/features/payees/payee-utils';
import { sameTags } from '$lib/features/tags/tag-utils';
import type { TransactionDetail, TxInput } from '$lib/tauri';
import { isIsoDate, today as sharedToday, todayStr } from '$lib/utils/date-utils.svelte';
import { unitsToDecimal, type Units } from '$lib/utils/units';
import { isLockedSplit, unreconciledBySave } from './locked-splits';
import {
  SIMPLE_KINDS,
  fitsOtherSide,
  readSimple,
  simpleAccountOptions,
  simpleDraftAmounts,
  simpleErrors,
  simpleOtherOptions,
  type SimpleKind,
  type SimpleView
} from './simple-entry';

/** Simple mode edits two splits through a type, an unsigned amount and two
 * accounts; split mode is the full split editor. */
export type EntryMode = 'simple' | 'split';

export interface TransactionPrefill {
  postDate?: string;
  description?: string;
  payee?: string;
  splits: { accountGuid: string; amount?: Units; memo?: string }[];
}

export interface TransactionSnapshot {
  postDate: string;
  description: string;
  num: string;
  payee: string;
  tags: string[];
  splits: SplitDraft[];
}

export interface TransactionDraftOptions {
  mode: 'create' | 'edit';
  initial: TransactionDetail | null;
  prefill: TransactionPrefill | null;
  startMode?: EntryMode;
  getPickerOptions: () => PickerAccount[];
  getOptionByGuid: () => Map<string, PickerAccount>;
  getKnownGuids: () => Set<string>;
  accountsLoaded: () => boolean;
  accountsError: () => string | null;
  isBusy: () => boolean;
}

/**
 * Reactive form model for `TransactionForm`: owns header fields, split drafts,
 * simple-vs-split mode switching, dirty tracking, and validation.
 */
export function createTransactionDraft({
  mode,
  initial,
  prefill,
  startMode,
  getPickerOptions,
  getOptionByGuid,
  getKnownGuids,
  accountsLoaded,
  accountsError,
  isBusy
}: TransactionDraftOptions) {
  let keySeq = 0;

  function nextKey(): number {
    keySeq += 1;
    return keySeq;
  }

  // `SplitDetail` carries `accountType` and `commodity`, so edits and
  // duplicates can resolve simple-vs-split mode synchronously on frame 1
  // before `loadAccountList` finishes.
  const initialAccountByGuid: Readonly<Record<string, PickerAccount>> = Object.fromEntries(
    (initial?.splits ?? []).map((s) => [
      s.accountGuid,
      {
        guid: s.accountGuid,
        name: s.accountName,
        display: s.accountName,
        label: s.accountName,
        parentPath: '',
        searchText: '',
        accountType: s.accountType,
        code: s.accountCode,
        description: s.accountDescription,
        commodity: s.commodity,
        placeholder: false
      }
    ])
  );

  const lookup = (g: string) =>
    getOptionByGuid().get(g) ??
    (!accountsLoaded() && Object.hasOwn(initialAccountByGuid, g)
      ? initialAccountByGuid[g]
      : undefined);

  // The edit page mounts this form only after the payload resolves, so the
  // initial prop is captured once; {#key} remounts when the transaction changes.
  const snapshot: TransactionSnapshot = untrack(() => {
    if (!initial && prefill) {
      const drafts = prefill.splits.map((s) => ({
        ...makeSplitDraft(nextKey()),
        accountGuid: s.accountGuid,
        amount: s.amount === undefined ? '' : unitsToDecimal(s.amount),
        memo: s.memo ?? ''
      }));
      while (drafts.length < 2) drafts.push(makeSplitDraft(nextKey()));
      return {
        postDate: prefill.postDate ?? todayStr(),
        description: prefill.description ?? '',
        num: '',
        payee: prefill.payee ?? '',
        tags: [] as string[],
        splits: drafts
      };
    }
    if (!initial) {
      return {
        postDate: todayStr(),
        description: '',
        num: '',
        payee: '',
        tags: [] as string[],
        splits: [makeSplitDraft(nextKey()), makeSplitDraft(nextKey())]
      };
    }
    // Only an edit updates the stored splits; a duplicate creates new ones.
    const drafts = initial.splits.map((s) =>
      draftFromSplit(mode === 'edit' ? s : { ...s, guid: undefined }, nextKey())
    );
    while (drafts.length < 2) drafts.push(makeSplitDraft(nextKey()));
    return {
      postDate: initial.postDate.slice(0, 10),
      description: initial.description ?? '',
      num: initial.num ?? '',
      payee: initial.payee?.name ?? '',
      tags: initial.tags.map((t) => t.name),
      splits: drafts
    };
  });

  let postDate = $state(snapshot.postDate);
  let description = $state(snapshot.description);
  let num = $state(snapshot.num);
  let payee = $state(snapshot.payee);
  let tags = $state<string[]>(snapshot.tags);
  let splits = $state<SplitDraft[]>(snapshot.splits);
  // Resolve initial entry mode synchronously when possible:
  // - new blank transactions start simple;
  // - edits and duplicates carry `SplitDetail.accountType`/`commodity`;
  // - prefills resolve immediately when the account catalog is already warm.
  const initialModeAndView = untrack((): { mode: EntryMode | null; view: SimpleView } => {
    const defaultView: SimpleView = { kind: 'expense', accountIndex: 0, amount: '' };
    if (startMode === 'split') return { mode: 'split', view: defaultView };
    if (!initial && !prefill) return { mode: 'simple', view: defaultView };
    const two = snapshot.splits.length === 2;
    if (!two || snapshot.splits.some((s) => s.showQuantity)) {
      return { mode: 'split', view: defaultView };
    }
    if (initial || accountsLoaded()) {
      const view = readSimple(snapshot.splits, lookup);
      return view ? { mode: 'simple', view } : { mode: 'split', view: defaultView };
    }
    return { mode: null, view: defaultView };
  });

  let entryMode = $state<EntryMode | null>(initialModeAndView.mode);
  // Simple mode's reading of the two splits; the splits stay the record.
  let simple = $state<SimpleView>(initialModeAndView.view);
  // Files picked before the transaction exists; attached right after save.
  let pendingAttachments = $state<string[]>([]);
  // Dirty baseline moves after "Save & add another" resets the form.
  let baseline = $state<TransactionSnapshot>(snapshot);

  // Cold-start prefills resolve once the account catalog arrives; legacy edits
  // whose split sits on a placeholder account also fall back to split mode once
  // the full account tree is known. Nothing is written, so the form stays clean.
  $effect(() => {
    if (entryMode === null) {
      if (accountsLoaded()) {
        const view = readSimple(
          untrack(() => splits),
          lookup
        );
        if (view) simple = view;
        entryMode = view ? 'simple' : 'split';
      } else if (accountsError()) {
        entryMode = 'split';
      }
      return;
    }
    if (
      initial &&
      entryMode === 'simple' &&
      accountsLoaded() &&
      !untrack(() => dirty) &&
      readSimple(
        untrack(() => splits),
        lookup
      ) === null
    ) {
      entryMode = 'split';
    }
  });

  /** Write simple mode's amount to both splits, signed by its type. */
  function writeSimpleAmounts() {
    const amounts = simpleDraftAmounts(simple);
    splits[simple.accountIndex].amount = amounts.account;
    splits[1 - simple.accountIndex].amount = amounts.other;
  }

  const simpleAccountGuid = $derived(
    entryMode === 'simple' ? (splits[simple.accountIndex]?.accountGuid ?? '') : ''
  );
  const simpleOtherGuid = $derived(
    entryMode === 'simple' ? (splits[1 - simple.accountIndex]?.accountGuid ?? '') : ''
  );

  function setSimpleAmount(value: string) {
    simple.amount = value;
    writeSimpleAmounts();
  }

  function setSimpleAccountGuid(g: string) {
    splits[simple.accountIndex].accountGuid = g;
  }

  function setSimpleOtherGuid(g: string) {
    splits[1 - simple.accountIndex].accountGuid = g;
  }

  /** A new type re-signs the amount and drops a category it can't take. On
   * a new transaction still as the form set it (the last-used accounts),
   * that isn't an edit: the baseline follows, so a payee can still fill it. */
  function setSimpleKind(kind: SimpleKind) {
    const formSet =
      mode === 'create' && !initial && !prefill && sameSplitDrafts(splits, baseline.splits);
    simple.kind = kind;
    const other = splits[1 - simple.accountIndex];
    if (other.accountGuid && !fitsOtherSide(kind, lookup(other.accountGuid))) {
      other.accountGuid = '';
    }
    writeSimpleAmounts();
    if (formSet) baseline = { ...baseline, splits: splits.map((s) => ({ ...s })) };
  }

  // The type switch: a type returns to simple mode while the splits fit it.
  const simpleFits = $derived(
    entryMode === 'simple' ||
      (entryMode === 'split' && accountsLoaded() && readSimple(splits, lookup) !== null)
  );
  const entryTab = $derived(entryMode === 'split' ? 'split' : entryMode ? simple.kind : '');

  function selectEntry(value: string) {
    if (value === 'split') {
      entryMode = 'split';
      return;
    }
    const kind = SIMPLE_KINDS.find((k) => k.value === value)?.value;
    if (!kind) return;
    if (entryMode !== 'simple') {
      const view = readSimple(splits, lookup);
      if (!view) return;
      simple = view;
      entryMode = 'simple';
    }
    if (kind !== simple.kind) setSimpleKind(kind);
    else writeSimpleAmounts();
  }

  /** Splits replaced from outside (a payee or a remembered description): simple
   * mode reads them when they fit, else the split editor shows them all. */
  function adoptSplits(next: SplitDraft[]) {
    splits = next;
    if (entryMode !== 'simple') return;
    const view = readSimple(next, lookup);
    if (view) {
      simple = view;
      writeSimpleAmounts();
    } else {
      entryMode = 'split';
    }
  }

  const simpleAccount = $derived(lookup(simpleAccountGuid));
  const simpleAccountChoices = $derived(simpleAccountOptions(getPickerOptions()));
  const simpleOtherChoices = $derived(
    simpleOtherOptions(getPickerOptions(), simple.kind, simpleAccount)
  );
  const simpleCommodity = $derived(
    simpleAccount?.commodity ?? lookup(simpleOtherGuid)?.commodity ?? null
  );
  const simpleIssues = $derived(
    entryMode === 'simple' ? simpleErrors(simple, simpleAccountGuid, simpleOtherGuid, lookup) : null
  );

  // Shared local date; the guard re-evaluates after midnight (same comparison
  // as `isFutureDate`, but against the reactive clock).
  const today = $derived(sharedToday.value);
  // Imported future-dated rows are editable only by moving them into range.
  const futureDate = $derived(mode === 'edit' && isIsoDate(postDate) && postDate > today);
  const dateError = $derived.by(() => {
    if (!postDate) return 'Pick a date for this transaction';
    if (!isIsoDate(postDate)) return 'Pick a valid date';
    if (postDate > today)
      return 'This date is in the future. Balances only include today or earlier';
    return '';
  });
  const payeeError = $derived(payeeNameError(normalizePayeeName(payee)));

  const errors = $derived(splitErrors(splits));
  const balance = $derived(splitBalance(splits));
  const balanced = $derived(isBalanced(balance));

  // Deleting a cleared or reconciled transaction needs the user's confirmation.
  const lockedSplitCount = $derived(initial?.splits.filter(isLockedSplit).length ?? 0);
  const hasLockedSplits = $derived(lockedSplitCount > 0);
  // Saving keeps every split whose account and amounts stay, so only removing
  // or changing a cleared or reconciled one asks first.
  const unreconcileCount = $derived(
    mode === 'edit' && initial
      ? unreconciledBySave(initial.splits, splits.map(splitToInput)).length
      : 0
  );

  // Receipts are deleted permanently with their transaction.
  const attachmentCount = $derived(initial?.attachmentCount ?? 0);

  const splitsDirty = $derived(!sameSplitDrafts(splits, baseline.splits));

  const dirty = $derived(
    pendingAttachments.length > 0 ||
      postDate !== baseline.postDate ||
      description !== baseline.description ||
      num !== baseline.num ||
      payee !== baseline.payee ||
      !sameTags(tags, baseline.tags) ||
      splitsDirty
  );

  const issues = $derived.by(() => {
    const list: string[] = [];
    if (dateError) list.push(dateError);
    if (payeeError) list.push(payeeError);
    if (simpleIssues) {
      for (const e of [simpleIssues.amount, simpleIssues.account, simpleIssues.other]) {
        if (e) list.push(e);
      }
      return list;
    }
    if (splits.length < 2) list.push('Add at least two splits so both sides balance');
    for (const e of errors) {
      if (e) {
        list.push(e);
        if (list.length >= 4) break;
      }
    }
    if (list.length === 0 && balance !== null && !balanced) {
      list.push('Splits need to net to zero. Debits should equal credits');
    }
    return list;
  });

  const canSave = $derived(
    !isBusy() &&
      !dateError &&
      !payeeError &&
      entryMode !== null &&
      !(simpleIssues && (simpleIssues.amount || simpleIssues.account || simpleIssues.other)) &&
      splits.length >= 2 &&
      errors.every((e) => !e) &&
      balanced
  );

  function syncBaseline() {
    baseline = {
      postDate,
      description,
      num,
      payee,
      tags: [...tags],
      splits: splits.map((s) => ({ ...s }))
    };
  }

  function buildInput(): TxInput {
    return {
      postDate,
      description: description.trim() ? description.trim() : null,
      num: num.trim() ? num.trim() : null,
      // Always sent: a blank name clears the payee.
      payee: normalizePayeeName(payee),
      tags,
      splits: splits.map(splitToInput)
    };
  }

  /** Reset after "Save & add another": keep date, accounts and tags for fast batch entry. */
  function resetForAnother() {
    const known = getKnownGuids();
    description = '';
    num = '';
    payee = '';
    simple.amount = '';
    splits = splits.map((s) => ({
      ...makeSplitDraft(nextKey()),
      accountGuid: known.has(s.accountGuid) ? s.accountGuid : '',
      showQuantity: s.showQuantity
    }));
    while (splits.length < 2) splits.push(makeSplitDraft(nextKey()));
    syncBaseline();
  }

  return {
    nextKey,
    lookup,
    get postDate() {
      return postDate;
    },
    set postDate(v: string) {
      postDate = v;
    },
    get description() {
      return description;
    },
    set description(v: string) {
      description = v;
    },
    get num() {
      return num;
    },
    set num(v: string) {
      num = v;
    },
    get payee() {
      return payee;
    },
    set payee(v: string) {
      payee = v;
    },
    get tags() {
      return tags;
    },
    set tags(v: string[]) {
      tags = v;
    },
    get splits() {
      return splits;
    },
    set splits(v: SplitDraft[]) {
      splits = v;
    },
    get entryMode() {
      return entryMode;
    },
    set entryMode(v: EntryMode | null) {
      entryMode = v;
    },
    get simple() {
      return simple;
    },
    set simple(v: SimpleView) {
      simple = v;
    },
    get pendingAttachments() {
      return pendingAttachments;
    },
    set pendingAttachments(v: string[]) {
      pendingAttachments = v;
    },
    get baseline() {
      return baseline;
    },
    get simpleAccountGuid() {
      return simpleAccountGuid;
    },
    get simpleOtherGuid() {
      return simpleOtherGuid;
    },
    get simpleFits() {
      return simpleFits;
    },
    get entryTab() {
      return entryTab;
    },
    get simpleAccountChoices() {
      return simpleAccountChoices;
    },
    get simpleOtherChoices() {
      return simpleOtherChoices;
    },
    get simpleCommodity() {
      return simpleCommodity;
    },
    get simpleIssues() {
      return simpleIssues;
    },
    get today() {
      return today;
    },
    get futureDate() {
      return futureDate;
    },
    get dateError() {
      return dateError;
    },
    get payeeError() {
      return payeeError;
    },
    get errors() {
      return errors;
    },
    get balanced() {
      return balanced;
    },
    get lockedSplitCount() {
      return lockedSplitCount;
    },
    get hasLockedSplits() {
      return hasLockedSplits;
    },
    get unreconcileCount() {
      return unreconcileCount;
    },
    get attachmentCount() {
      return attachmentCount;
    },
    get splitsDirty() {
      return splitsDirty;
    },
    get dirty() {
      return dirty;
    },
    get issues() {
      return issues;
    },
    get canSave() {
      return canSave;
    },
    setSimpleAmount,
    setSimpleAccountGuid,
    setSimpleOtherGuid,
    selectEntry,
    adoptSplits,
    syncBaseline,
    buildInput,
    resetForAnother
  };
}

export type TransactionDraft = ReturnType<typeof createTransactionDraft>;
