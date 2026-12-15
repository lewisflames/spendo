<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { tick, untrack } from 'svelte';
  import { beforeNavigate, goto } from '$app/navigation';
  import { Input } from '$lib/components/ui/input';
  import { Button } from '$lib/components/ui/button';
  import * as Card from '$lib/components/ui/card';
  import * as Tabs from '$lib/components/ui/tabs';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import { ChevronLeft, CopyPlus, Info, Trash2 } from '@lucide/svelte';
  import { DatePicker } from '$lib/components/shared/date-picker';
  import PageHeader, { type Breadcrumb } from '$lib/components/layout/page-header.svelte';
  import OverflowMenu, { type OverflowAction } from '$lib/components/shared/overflow-menu.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import DescriptionCombobox from '$lib/features/transactions/description-combobox.svelte';
  import TransactionAttachments from '$lib/features/transactions/transaction-attachments.svelte';
  import UnreconcileConfirmDialog from '$lib/features/transactions/unreconcile-confirm-dialog.svelte';
  import DeleteTransactionDialog from '$lib/features/transactions/delete-transaction-dialog.svelte';
  import DiscardChangesDialog from '$lib/features/transactions/discard-changes-dialog.svelte';
  import SimpleEntryFields from '$lib/features/transactions/simple-entry-fields.svelte';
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
  } from '$lib/features/transactions/simple-entry';
  import { isLockedSplit, unreconciledBySave } from '$lib/features/transactions/locked-splits';
  import TagInput from '$lib/features/tags/tag-input.svelte';
  import { sameTags } from '$lib/features/tags/tag-utils';
  import {
    MAX_PAYEE_LEN,
    normalizePayeeName,
    payeeNameError,
    payeeOptions
  } from '$lib/features/payees/payee-utils';
  import {
    readLastAccounts,
    readRecipes,
    writeLastAccounts,
    writeRecipes,
    type TxRecipe
  } from '$lib/features/transactions/entry-memory';
  import {
    SplitEditor,
    autoFillIndex,
    draftFromSplit,
    isBalanced,
    makeSplitDraft,
    splitBalance,
    splitErrors,
    splitToInput,
    type SplitDraft
  } from '$lib/components/shared/split-editor';
  import {
    addAttachments,
    createTransaction,
    deleteTransaction,
    fetchAccounts,
    fetchPayeeTemplate,
    fetchPayees,
    fetchTags,
    updateTransaction,
    type TransactionDetail,
    type TxInput,
    type UndoEntry
  } from '$lib/tauri';
  import { errMsg } from '$lib/utils/error';
  import { modKeyLabel } from '$lib/utils/platform';
  import { isIsoDate, today as sharedToday, todayStr } from '$lib/utils/date-utils.svelte';
  import { formatDate, plural } from '$lib/utils/format.svelte';
  import { unitsToDecimal, type Units } from '$lib/utils/units';
  import { flattenAccountsForPicker } from '$lib/features/accounts/account-picker-utils';
  import { unsavedChanges } from '$lib/stores/unsaved-changes.svelte';
  import { appSettings } from '$lib/stores/settings.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';

  const SPLIT_ID_PREFIX = 'tx-split';

  /** Simple mode edits two splits through a type, an unsigned amount and two
   * accounts; split mode is the full split editor. */
  type EntryMode = 'simple' | 'split';

  let {
    mode = 'create',
    guid = null,
    initial = null,
    prefill = null,
    title,
    headerDescription,
    breadcrumbs = [],
    saveLabel,
    prevGuid = null,
    nextGuid = null,
    onSaved,
    onSavedAndNew,
    onSavedAndNext,
    onDeleted,
    onCancel,
    onNavigateTo,
    onDuplicate,
    startMode
  }: {
    mode?: 'create' | 'edit';
    guid?: string | null;
    initial?: TransactionDetail | null;
    /** Create mode without `initial`: starting values and splits; a missing
     * date is today and a missing amount leaves that split blank. */
    prefill?: {
      postDate?: string;
      description?: string;
      payee?: string;
      splits: { accountGuid: string; amount?: Units; memo?: string }[];
    } | null;
    title: string;
    headerDescription: string;
    breadcrumbs?: Breadcrumb[];
    /** Overrides the primary action label in create mode (e.g. "Create duplicate"). */
    saveLabel?: string;
    /** Edit mode: adjacent transactions for Previous / Save & next. */
    prevGuid?: string | null;
    nextGuid?: string | null;
    /** `undo` is the edit's undo entry (edit mode, when something changed). */
    onSaved?: (guid: string, undo?: UndoEntry | null) => void;
    onSavedAndNew?: (guid: string) => void;
    /** Edit mode: save then move to the given transaction. */
    onSavedAndNext?: (guid: string, undo?: UndoEntry | null) => void;
    onDeleted?: (undo: UndoEntry | null) => void;
    onCancel: () => void;
    /** Edit mode: open another transaction (Previous). */
    onNavigateTo?: (guid: string) => void;
    onDuplicate?: () => void;
    /** `split` opens the split editor even when simple mode would fit (a
     * dividend's zero split is the point of the form). */
    startMode?: EntryMode;
  } = $props();

  let keySeq = $state(0);

  function nextKey(): number {
    keySeq += 1;
    return keySeq;
  }

  // The edit page mounts this form only after the payload resolves, so the
  // initial prop is captured once; {#key} remounts when the transaction changes.
  const snapshot = untrack(() => {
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
  // A new blank transaction starts simple; anything else waits for the
  // accounts, whose types decide whether its splits fit simple mode.
  let entryMode = $state<EntryMode | null>(
    untrack(() => {
      if (startMode === 'split') return 'split';
      if (!initial && !prefill) return 'simple';
      const two = snapshot.splits.length === 2;
      return two && snapshot.splits.every((s) => !s.showQuantity) ? null : 'split';
    })
  );
  // Simple mode's reading of the two splits; the splits stay the record.
  let simple = $state<SimpleView>({ kind: 'expense', accountIndex: 0, amount: '' });
  // Files picked before the transaction exists; attached right after save.
  let pendingAttachments = $state<string[]>([]);
  // Dirty baseline moves after "Save & add another" resets the form.
  let baseline = $state(snapshot);

  let saving = $state(false);
  let savingAndNew = $state(false);
  let deleting = $state(false);
  let deleteDialogOpen = $state(false);
  let confirmUnreconcileOpen = $state(false);
  let discardDialogOpen = $state(false);

  // Tooltips show the key this platform actually presses, not a hardcoded Ctrl.
  const modKey = modKeyLabel();

  // Edit-only secondary actions live in the header’s overflow menu.
  let moreActions = $derived.by((): OverflowAction[] => {
    if (mode !== 'edit') return [];
    return [
      ...(onNavigateTo
        ? [
            {
              label: 'Previous transaction',
              icon: ChevronLeft,
              disabled: !prevGuid || busy,
              onSelect: () => {
                if (prevGuid) onNavigateTo(prevGuid);
              }
            }
          ]
        : []),
      ...(onDuplicate
        ? [{ label: 'Duplicate', icon: CopyPlus, disabled: busy, onSelect: onDuplicate }]
        : []),
      {
        label: 'Delete',
        icon: Trash2,
        disabled: busy,
        destructive: true,
        onSelect: () => (deleteDialogOpen = true)
      }
    ];
  });

  let primaryLabel = $derived(
    saveLabel ?? (mode === 'edit' ? 'Save changes' : 'Create transaction')
  );
  let saveHint = $derived(`${primaryLabel} (${modKey}+S)`);
  let formError = $state('');
  let showErrors = $state(false);
  let didPrefillAccounts = $state(false);
  let recipes = $state<TxRecipe[]>(untrack(() => readRecipes()));
  let pendingSaveMode = $state<'save' | 'next'>('save');
  // Set while a successful save/delete/discard navigates, so the
  // beforeNavigate guard doesn’t ask a second time.
  let suppressGuard = false;
  // Pending answer while the discard dialog is open.
  let discardResolve: ((leave: boolean) => void) | null = null;
  let busy = $derived(saving || savingAndNew || deleting);

  const accountsRes = useAsyncData({
    enabled: () => true,
    fetch: fetchAccounts,
    label: 'We couldn’t load your accounts'
  });

  const tagsRes = useAsyncData({
    enabled: () => true,
    fetch: fetchTags,
    label: 'We couldn’t load your tags'
  });
  let knownTags = $derived((tagsRes.data ?? []).map((t) => t.name));

  const payeesRes = useAsyncData({
    enabled: () => true,
    fetch: fetchPayees,
    label: 'We couldn’t load your payees'
  });
  let payeeSuggestions = $derived(payeeOptions(payeesRes.data ?? []));
  let payeeGuidByName = $derived(
    new Map((payeesRes.data ?? []).map((p) => [p.name.toLowerCase(), p.guid]))
  );
  let payeeError = $derived(payeeNameError(normalizePayeeName(payee)));

  let pickerOptions = $derived(
    flattenAccountsForPicker(accountsRes.data?.trees, { hidePlaceholders: true })
  );
  let knownGuids = $derived(new Set(pickerOptions.map((o) => o.guid)));
  let optionByGuid = $derived(new Map(pickerOptions.map((o) => [o.guid, o])));
  const lookup = (g: string) => optionByGuid.get(g);
  let labelByGuid = $derived(new Map(pickerOptions.map((o) => [o.guid, o.display])));
  let descriptionOptions = $derived(
    recipes.map((r) => ({
      description: r.description,
      hint: r.splits
        .map((s) => labelByGuid.get(s.accountGuid))
        .filter((name): name is string => !!name)
        .slice(0, 3)
        .join(' → ')
    }))
  );

  // Batch entry: prefill blank splits with the accounts used last time.
  $effect(() => {
    if (mode !== 'create' || initial || didPrefillAccounts || !accountsRes.data) return;
    const pristine = splits.every((s) => !s.accountGuid && !s.amount.trim());
    if (!pristine) {
      didPrefillAccounts = true;
      return;
    }
    const last = untrack(() => readLastAccounts()).filter((g) => knownGuids.has(g));
    if (last.length > 0) {
      if (entryMode === 'simple') {
        // Only a remembered pair simple mode can show; otherwise stay blank.
        const candidate = splits.map((s, i) => ({ ...s, accountGuid: last[i] ?? '' }));
        const view = readSimple(candidate, lookup);
        if (view) {
          splits = candidate;
          simple = view;
        }
      } else {
        for (let i = 0; i < splits.length && i < last.length; i += 1) {
          splits[i].accountGuid = last[i];
        }
      }
      baseline = {
        postDate,
        description,
        num,
        payee,
        tags: [...tags],
        splits: splits.map((s) => ({ ...s }))
      };
    }
    didPrefillAccounts = true;
  });

  // Edits, duplicates and prefills open simple when their splits fit, once
  // the account types are known. Nothing is written, so the form stays clean.
  $effect(() => {
    if (entryMode !== null) return;
    if (accountsRes.data) {
      const view = readSimple(
        untrack(() => splits),
        lookup
      );
      if (view) simple = view;
      entryMode = view ? 'simple' : 'split';
    } else if (accountsRes.error) {
      entryMode = 'split';
    }
  });

  /** Write simple mode's amount to both splits, signed by its type. */
  function writeSimpleAmounts() {
    const amounts = simpleDraftAmounts(simple);
    splits[simple.accountIndex].amount = amounts.account;
    splits[1 - simple.accountIndex].amount = amounts.other;
  }

  let simpleAccountGuid = $derived(
    entryMode === 'simple' ? (splits[simple.accountIndex]?.accountGuid ?? '') : ''
  );
  let simpleOtherGuid = $derived(
    entryMode === 'simple' ? (splits[1 - simple.accountIndex]?.accountGuid ?? '') : ''
  );

  function setSimpleAmount(value: string) {
    simple.amount = value;
    writeSimpleAmounts();
  }

  /** A new type re-signs the amount and drops a category it can't take. On
   * a new transaction still as the form set it (the last-used accounts),
   * that isn't an edit: the baseline follows, so a payee can still fill it. */
  function setSimpleKind(kind: SimpleKind) {
    const formSet =
      mode === 'create' && !initial && !prefill && sameSplits(splits, baseline.splits);
    simple.kind = kind;
    const other = splits[1 - simple.accountIndex];
    if (other.accountGuid && !fitsOtherSide(kind, lookup(other.accountGuid))) {
      other.accountGuid = '';
    }
    writeSimpleAmounts();
    if (formSet) baseline = { ...baseline, splits: splits.map((s) => ({ ...s })) };
  }

  // The type switch: a type returns to simple mode while the splits fit it.
  let simpleFits = $derived(
    entryMode === 'simple' ||
      (entryMode === 'split' && !!accountsRes.data && readSimple(splits, lookup) !== null)
  );
  let entryTab = $derived(entryMode === 'split' ? 'split' : entryMode ? simple.kind : '');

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

  let simpleAccount = $derived(lookup(simpleAccountGuid));
  let simpleAccountChoices = $derived(simpleAccountOptions(pickerOptions));
  let simpleOtherChoices = $derived(simpleOtherOptions(pickerOptions, simple.kind, simpleAccount));
  let simpleCommodity = $derived(
    simpleAccount?.commodity ?? lookup(simpleOtherGuid)?.commodity ?? null
  );
  let simpleIssues = $derived(
    entryMode === 'simple' ? simpleErrors(simple, simpleAccountGuid, simpleOtherGuid, lookup) : null
  );

  interface FormView {
    splits: SplitDraft[];
    mode: EntryMode | null;
    simple: SimpleView;
  }

  /** Splits filled from a picked payee's last transaction, and what they
   * replaced so Clear can put it back. */
  let payeeFill = $state<{ date: string; before: FormView; filled: SplitDraft[] } | null>(null);
  // Bumped per pick, so a slow answer for an earlier payee is dropped.
  let payeeFillSeq = 0;

  function sameSplits(a: SplitDraft[], b: SplitDraft[]): boolean {
    return (
      a.length === b.length &&
      a.every(
        (s, i) =>
          s.accountGuid === b[i].accountGuid &&
          s.amount === b[i].amount &&
          s.quantity === b[i].quantity &&
          s.showQuantity === b[i].showQuantity &&
          s.memo === b[i].memo
      )
    );
  }

  // The note (and Clear) stays only while the filled splits are unedited.
  let payeeFillActive = $derived(payeeFill !== null && sameSplits(splits, payeeFill.filled));

  /** Payee picked on a new transaction: copy the splits of its latest
   * transaction while the splits are still as the form set them (blank, the
   * last-used accounts or an earlier payee's fill). Typed values always win. */
  async function fillFromPayee(name: string) {
    if (mode !== 'create' || initial || prefill || !appSettings.value.fillFromPayee) return;
    const payeeGuid = payeeGuidByName.get(name.toLowerCase());
    if (!payeeGuid) return;
    const replaceable = () => payeeFillActive || sameSplits(splits, baseline.splits);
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
    if (seq !== payeeFillSeq || !template || payee !== name || !replaceable()) return;
    if (template.splits.length < 2 || template.splits.some((s) => !knownGuids.has(s.accountGuid)))
      return;
    const before =
      payeeFill && payeeFillActive
        ? payeeFill.before
        : { splits: splits.map((s) => ({ ...s })), mode: entryMode, simple: { ...simple } };
    adoptSplits(template.splits.map((s) => draftFromSplit(s, nextKey())));
    payeeFill = { date: template.postDate, before, filled: splits.map((s) => ({ ...s })) };
  }

  function clearPayeeFill() {
    if (!payeeFill) return;
    const { before } = payeeFill;
    splits = before.splits.map((s) => ({ ...s, key: nextKey() }));
    entryMode = before.mode;
    simple = { ...before.simple };
    payeeFill = null;
  }

  // Shared local date; the guard re-evaluates after midnight (same comparison
  // as `isFutureDate`, but against the reactive clock).
  let today = $derived(sharedToday.value);
  // Imported future-dated rows are editable only by moving them into range.
  let futureDate = $derived(mode === 'edit' && isIsoDate(postDate) && postDate > today);
  let dateError = $derived.by(() => {
    if (!postDate) return 'Pick a date for this transaction';
    if (!isIsoDate(postDate)) return 'Pick a valid date';
    if (postDate > today)
      return 'This date is in the future. Balances only include today or earlier';
    return '';
  });

  let errors = $derived(splitErrors(splits));
  let balance = $derived(splitBalance(splits));
  let balanced = $derived(isBalanced(balance));

  // Deleting a cleared or reconciled transaction needs the user's confirmation.
  let lockedSplitCount = $derived(initial?.splits.filter(isLockedSplit).length ?? 0);
  let hasLockedSplits = $derived(lockedSplitCount > 0);
  // Saving keeps every split whose account and amounts stay, so only removing
  // or changing a cleared or reconciled one asks first.
  let unreconcileCount = $derived(
    mode === 'edit' && initial
      ? unreconciledBySave(initial.splits, splits.map(splitToInput)).length
      : 0
  );

  // Receipts are deleted permanently with their transaction.
  let attachmentCount = $derived(initial?.attachmentCount ?? 0);

  let splitsDirty = $derived.by(() => {
    if (splits.length !== baseline.splits.length) return true;
    return splits.some((s, i) => {
      const b = baseline.splits[i];
      return (
        s.accountGuid !== b.accountGuid ||
        s.amount !== b.amount ||
        s.quantity !== b.quantity ||
        s.showQuantity !== b.showQuantity ||
        s.memo !== b.memo
      );
    });
  });

  let dirty = $derived(
    pendingAttachments.length > 0 ||
      postDate !== baseline.postDate ||
      description !== baseline.description ||
      num !== baseline.num ||
      payee !== baseline.payee ||
      !sameTags(tags, baseline.tags) ||
      splitsDirty
  );

  // Show inline split errors live once the user has edited a split (typing a
  // description alone doesn't count) or tried to save; the save buttons stay
  // honestly disabled until the form can actually save.
  let effectiveShowErrors = $derived(showErrors || splitsDirty);

  let issues = $derived.by(() => {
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

  let canSave = $derived(
    !saving &&
      !savingAndNew &&
      !deleting &&
      !dateError &&
      !payeeError &&
      entryMode !== null &&
      !(simpleIssues && (simpleIssues.amount || simpleIssues.account || simpleIssues.other)) &&
      splits.length >= 2 &&
      errors.every((e) => !e) &&
      balanced
  );

  function rememberForNextTime(usedSplits: SplitDraft[], desc: string) {
    const valid = usedSplits.map((s) => s.accountGuid).filter((g) => knownGuids.has(g));
    if (valid.length > 0) writeLastAccounts(valid);
    const trimmed = desc.trim();
    if (!trimmed) return;
    const payeeName = normalizePayeeName(payee);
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
    if (!payee.trim() && typeof recipe.payee === 'string') payee = recipe.payee;
    const untouched = splits.every((s) => !s.amount.trim() && !s.quantity.trim() && !s.memo.trim());
    if (!untouched) return;
    const restored: SplitDraft[] = [];
    for (const s of recipe.splits) {
      if (typeof s.accountGuid !== 'string' || !knownGuids.has(s.accountGuid)) continue;
      restored.push({
        key: nextKey(),
        accountGuid: s.accountGuid,
        amount: typeof s.amount === 'string' ? s.amount : '',
        quantity: typeof s.quantity === 'string' ? s.quantity : '',
        showQuantity: s.showQuantity === true,
        memo: typeof s.memo === 'string' ? s.memo : ''
      });
    }
    if (restored.length >= 2) adoptSplits(restored);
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

  /**
   * Attach files the user picked before the transaction existed. Paths clear
   * first so a later save can't re-attach them; if attaching fails the
   * transaction is already saved, so the files can be added from its page.
   */
  async function attachPending(txGuid: string) {
    if (pendingAttachments.length === 0) return;
    const paths = pendingAttachments;
    pendingAttachments = [];
    try {
      await addAttachments({ txGuid, paths });
    } catch (e: unknown) {
      toast.error(
        `Saved, but couldn’t attach the files: ${errMsg(e, 'add them from the transaction page')}`
      );
    }
  }

  function focusPayee() {
    void tick().then(() => {
      document.getElementById('tx-payee')?.focus();
    });
  }

  function focusFormError() {
    void tick().then(() => {
      document.getElementById('tx-form-error')?.focus();
    });
  }

  /** Move focus to the first field blocking the save, so the error summary
   * always points at something actionable. */
  function focusFirstIssue() {
    void tick().then(() => {
      if (dateError) {
        document.getElementById('tx-date')?.focus();
        return;
      }
      if (payeeError) {
        document.getElementById('tx-payee')?.focus();
        return;
      }
      if (simpleIssues) {
        const field = simpleIssues.amount
          ? 'tx-amount'
          : simpleIssues.account
            ? 'tx-account'
            : 'tx-other';
        document.getElementById(field)?.focus();
        return;
      }
      const badRow = errors.findIndex((e) => !!e);
      if (badRow >= 0) {
        const row = splits[badRow];
        const id = row.accountGuid
          ? `${SPLIT_ID_PREFIX}-${row.key}-amount`
          : `${SPLIT_ID_PREFIX}-${row.key}-account`;
        document.getElementById(id)?.focus();
        return;
      }
      if (!balanced) {
        const index = autoFillIndex(splits);
        const key = index >= 0 ? splits[index].key : splits[0]?.key;
        if (key !== undefined) {
          document.getElementById(`${SPLIT_ID_PREFIX}-${key}-amount`)?.focus();
        }
      }
    });
  }

  function askDiscard(): Promise<boolean> {
    if (!dirty) return Promise.resolve(true);
    discardDialogOpen = true;
    return new Promise((resolve) => {
      discardResolve = resolve;
    });
  }

  function resolveDiscard(leave: boolean) {
    const resolve = discardResolve;
    discardResolve = null;
    discardDialogOpen = false;
    resolve?.(leave);
  }

  // Register with the shared guard so book switches can ask before dropping
  // edits, not just the Cancel button.
  $effect(() => {
    unsavedChanges.value.dirty = dirty;
    unsavedChanges.value.waived = false;
    unsavedChanges.value.confirmLeave = askDiscard;
    return () => {
      unsavedChanges.value.dirty = false;
      unsavedChanges.value.waived = false;
      unsavedChanges.value.confirmLeave = null;
    };
  });

  // Sidebar links, the palette and browser back all route through here.
  beforeNavigate((navigation) => {
    if (suppressGuard || unsavedChanges.value.waived || !dirty) return;
    navigation.cancel();
    const target = navigation.to?.url ?? null;
    void askDiscard().then((leave) => {
      if (!leave || !target) return;
      suppressGuard = true;
      // `target` is the resolved URL of the canceled navigation.
      // eslint-disable-next-line svelte/no-navigation-without-resolve
      void goto(target).finally(() => {
        suppressGuard = false;
      });
    });
  });

  async function handleSave() {
    if (busy) return;
    // The button stays clickable so this click can reveal why it can’t save
    // yet, and jump to the first thing that needs attention.
    if (!canSave) {
      showErrors = true;
      focusFirstIssue();
      return;
    }
    // Changed cleared or reconciled splits go back to 'n'; confirm that
    // consequence before writing anything.
    if (unreconcileCount > 0) {
      pendingSaveMode = 'save';
      confirmUnreconcileOpen = true;
      return;
    }
    await saveNow(false, 'save');
  }

  async function handleSaveAndNext() {
    if (mode !== 'edit' || !nextGuid || !onSavedAndNext || busy) return;
    if (!canSave) {
      showErrors = true;
      focusFirstIssue();
      return;
    }
    if (unreconcileCount > 0) {
      pendingSaveMode = 'next';
      confirmUnreconcileOpen = true;
      return;
    }
    await saveNow(false, 'next');
  }

  async function saveNow(unreconcile: boolean, saveMode: 'save' | 'next' = 'save') {
    if (busy) return;
    saving = true;
    formError = '';
    try {
      const input = { ...buildInput(), unreconcile };
      if (mode === 'edit' && guid) {
        const undo = await updateTransaction(guid, input);
        rememberForNextTime(splits, description);
        suppressGuard = true;
        if (saveMode === 'next' && nextGuid && onSavedAndNext) onSavedAndNext(nextGuid, undo);
        else onSaved?.(guid, undo);
      } else {
        const newGuid = await createTransaction(input);
        rememberForNextTime(splits, description);
        await attachPending(newGuid);
        suppressGuard = true;
        onSaved?.(newGuid);
      }
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t save this transaction');
      focusFormError();
    } finally {
      saving = false;
    }
  }

  async function handleSaveAndNew() {
    if (mode !== 'create' || busy) return;
    if (!canSave) {
      showErrors = true;
      focusFirstIssue();
      return;
    }
    savingAndNew = true;
    formError = '';
    try {
      const newGuid = await createTransaction(buildInput());
      rememberForNextTime(splits, description);
      await attachPending(newGuid);
      onSavedAndNew?.(newGuid);
      // Keep the date, accounts and tags for fast batch entry (a trip's
      // expenses share a tag); clear the rest.
      description = '';
      num = '';
      payee = '';
      payeeFill = null;
      simple.amount = '';
      splits = splits.map((s) => ({
        ...makeSplitDraft(nextKey()),
        accountGuid: knownGuids.has(s.accountGuid) ? s.accountGuid : '',
        showQuantity: s.showQuantity
      }));
      while (splits.length < 2) splits.push(makeSplitDraft(nextKey()));
      baseline = {
        postDate,
        description,
        num,
        payee,
        tags: [...tags],
        splits: splits.map((s) => ({ ...s }))
      };
      showErrors = false;
      focusPayee();
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t save this transaction');
      focusFormError();
    } finally {
      savingAndNew = false;
    }
  }

  function requestCancel() {
    if (busy) return;
    void askDiscard().then((leave) => {
      if (!leave) return;
      suppressGuard = true;
      onCancel();
    });
  }

  async function handleDeleteConfirm() {
    if (mode !== 'edit' || !guid || deleting) return;
    deleting = true;
    formError = '';
    try {
      const undo = await deleteTransaction(guid, hasLockedSplits);
      deleteDialogOpen = false;
      suppressGuard = true;
      onDeleted?.(undo);
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t delete this transaction');
      deleteDialogOpen = false;
      focusFormError();
    } finally {
      deleting = false;
    }
  }

  function handleKeydown(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (!mod || e.key.toLowerCase() !== 's') return;
    // Don’t hijack the browser save dialog when a native dialog has focus,
    // and never save behind the delete/unreconcile/discard confirmations.
    if (e.defaultPrevented || deleteDialogOpen || confirmUnreconcileOpen || discardDialogOpen)
      return;
    e.preventDefault();
    if (e.shiftKey && mode === 'edit' && nextGuid && onSavedAndNext) {
      void handleSaveAndNext();
    } else if (e.shiftKey && mode === 'create' && onSavedAndNew) {
      void handleSaveAndNew();
    } else {
      void handleSave();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<div class="page-stack w-full">
  <PageHeader {title} description={headerDescription} {breadcrumbs}>
    <Button type="button" variant="outline" onclick={requestCancel} disabled={busy}>Cancel</Button>
    {#if mode === 'create' && onSavedAndNew}
      <Button
        type="button"
        variant="outline"
        onclick={() => void handleSaveAndNew()}
        disabled={busy}
        {@attach tooltip(`Save & add another (${modKey}+Shift+S)`)}
      >
        {savingAndNew ? 'Saving…' : 'Save & add another'}
      </Button>
    {/if}
    {#if mode === 'edit' && nextGuid && onSavedAndNext}
      <Button
        type="button"
        variant="outline"
        onclick={() => void handleSaveAndNext()}
        disabled={busy}
        {@attach tooltip(`Save & next (${modKey}+Shift+S)`)}
      >
        Save & next
      </Button>
    {/if}
    <Button
      type="button"
      onclick={() => void handleSave()}
      disabled={busy}
      {@attach tooltip(canSave ? saveHint : 'Check the highlighted fields')}
    >
      {saving ? 'Saving…' : primaryLabel}
    </Button>
    <OverflowMenu actions={moreActions} />
  </PageHeader>

  {#if futureDate}
    <p
      role="note"
      class="rounded-lg border border-warning/40 bg-warning/10 px-3 py-2 text-sm text-foreground"
    >
      This transaction is dated {formatDate(postDate)}, in the future. It stays out of balances,
      budgets and net worth.
      <button
        type="button"
        class="font-medium underline underline-offset-2"
        onclick={() => (postDate = today)}
      >
        Move it to today
      </button>
      to save changes.
    </p>
  {/if}

  <div class="flex flex-col gap-1.5">
    <Tabs.Root bind:value={() => entryTab, selectEntry}>
      <Tabs.List aria-label="Transaction type">
        {#each SIMPLE_KINDS as k (k.value)}
          <Tabs.Trigger value={k.value} disabled={!simpleFits}>{k.label}</Tabs.Trigger>
        {/each}
        <Tabs.Trigger value="split" disabled={entryMode === null}>Split</Tabs.Trigger>
      </Tabs.List>
    </Tabs.Root>
    {#if entryMode === 'split' && !simpleFits && accountsRes.data}
      <p class="text-xs text-muted-foreground">
        Expense, Income and Transfer take two splits in one currency, without share counts
      </p>
    {/if}
  </div>

  <Card.Root>
    <IconCardHeader title="Details">
      {#snippet icon()}
        <Info aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
    </IconCardHeader>
    <Card.Content class="flex flex-col gap-4">
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-[minmax(0,1fr)_11rem]">
        <div class="flex flex-col gap-1.5">
          <label for="tx-payee" class="text-sm font-medium">Payee</label>
          <DescriptionCombobox
            id="tx-payee"
            bind:value={payee}
            options={payeeSuggestions}
            onPick={(name) => void fillFromPayee(name)}
            placeholder="A shop, a person, an employer"
            maxlength={MAX_PAYEE_LEN + 20}
            autofocus
          />
          {#if payeeError}
            <p role="alert" class="text-xs text-destructive">{payeeError}</p>
          {:else if payeeFill && payeeFillActive}
            <p role="status" class="text-xs text-muted-foreground">
              {entryMode === 'simple' ? 'Filled' : 'Splits filled'} from {formatDate(
                payeeFill.date
              )} ·
              <button
                type="button"
                class="font-medium text-foreground underline underline-offset-2"
                onclick={clearPayeeFill}
              >
                Clear
              </button>
            </p>
          {/if}
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="tx-date" class="text-sm font-medium">Date</label>
          <DatePicker
            id="tx-date"
            bind:value={postDate}
            placeholder="Pick a date"
            invalid={!!dateError}
            max={today}
            describedBy={dateError ? 'tx-date-error' : undefined}
          />
          {#if dateError}
            <p id="tx-date-error" role="alert" class="text-xs text-destructive">
              {dateError}
            </p>
          {/if}
        </div>
      </div>
      {#if entryMode === 'simple'}
        <SimpleEntryFields
          kind={simple.kind}
          bind:amount={() => simple.amount, setSimpleAmount}
          bind:accountGuid={
            () => simpleAccountGuid, (g) => (splits[simple.accountIndex].accountGuid = g)
          }
          bind:otherGuid={
            () => simpleOtherGuid, (g) => (splits[1 - simple.accountIndex].accountGuid = g)
          }
          accountOptions={simpleAccountChoices}
          otherOptions={simpleOtherChoices}
          commodity={simpleCommodity}
          loading={accountsRes.loading && !accountsRes.data}
          errors={simpleIssues ?? { amount: '', account: '', other: '' }}
          {showErrors}
        />
        {#if accountsRes.error && !accountsRes.data}
          <p role="alert" class="text-xs text-destructive">{accountsRes.error}</p>
        {/if}
      {:else if entryMode === null}
        <Skeleton class="h-16 w-full" />
      {/if}
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-[minmax(0,1fr)_11rem]">
        <div class="flex flex-col gap-1.5">
          <label for="tx-desc" class="text-sm font-medium">Description</label>
          <DescriptionCombobox
            id="tx-desc"
            bind:value={description}
            options={descriptionOptions}
            onPick={applyRecipe}
            placeholder="What was this for?"
            maxlength={500}
          />
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="tx-num" class="text-sm font-medium">Number</label>
          <Input
            id="tx-num"
            bind:value={num}
            placeholder="Optional"
            maxlength={100}
            {@attach tooltip('A check or reference number')}
          />
        </div>
      </div>
      <div class="flex flex-col gap-1.5">
        <label for="tx-tags" class="text-sm font-medium">Tags</label>
        <TagInput
          id="tx-tags"
          bind:value={tags}
          known={knownTags}
          placeholder="A trip, a project… Enter or comma adds one"
        />
      </div>
    </Card.Content>
  </Card.Root>

  {#if entryMode === 'split'}
    <SplitEditor
      bind:splits
      options={pickerOptions}
      loading={accountsRes.loading}
      loadError={accountsRes.error ?? ''}
      showErrors={effectiveShowErrors}
      makeKey={nextKey}
      idPrefix={SPLIT_ID_PREFIX}
    />
  {/if}

  {#if !canSave && showErrors}
    <div
      role="alert"
      class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive"
    >
      <p class="font-medium">Sort out {plural(issues.length, 'thing')} before saving:</p>
      <ul class="mt-1 list-inside list-disc">
        {#each issues as issue (issue)}
          <li>{issue}</li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if formError}
    <p id="tx-form-error" role="alert" tabindex="-1" class="text-sm text-destructive outline-none">
      {formError}
    </p>
  {/if}

  <TransactionAttachments
    txGuid={mode === 'edit' ? guid : null}
    bind:pendingPaths={pendingAttachments}
  />

  <UnreconcileConfirmDialog
    bind:open={confirmUnreconcileOpen}
    count={unreconcileCount}
    {saving}
    onConfirm={() => void saveNow(true, pendingSaveMode)}
  />

  <DeleteTransactionDialog
    bind:open={deleteDialogOpen}
    {attachmentCount}
    {lockedSplitCount}
    {deleting}
    onConfirm={handleDeleteConfirm}
  />

  <DiscardChangesDialog bind:open={discardDialogOpen} onResolve={resolveDiscard} />
</div>
