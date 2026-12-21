<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { tick, untrack } from 'svelte';
  import { Input } from '$lib/components/ui/input';
  import { Button } from '$lib/components/ui/button';
  import * as Card from '$lib/components/ui/card';
  import * as Tabs from '$lib/components/ui/tabs';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import CopyPlus from '@lucide/svelte/icons/copy-plus';
  import Info from '@lucide/svelte/icons/info';
  import Trash2 from '@lucide/svelte/icons/trash';
  import { DatePicker } from '$lib/components/shared/date-picker';
  import PageHeader, { type Breadcrumb } from '$lib/components/layout/page-header.svelte';
  import OverflowMenu, { type OverflowAction } from '$lib/components/shared/overflow-menu.svelte';
  import DiscardChangesDialog from '$lib/components/shared/discard-changes-dialog.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import DescriptionCombobox from '$lib/features/transactions/description-combobox.svelte';
  import TransactionAttachments from '$lib/features/transactions/transaction-attachments.svelte';
  import UnreconcileConfirmDialog from '$lib/features/transactions/unreconcile-confirm-dialog.svelte';
  import DeleteTransactionDialog from '$lib/features/transactions/delete-transaction-dialog.svelte';
  import SimpleEntryFields from '$lib/features/transactions/simple-entry-fields.svelte';
  import { SIMPLE_KINDS } from '$lib/features/transactions/simple-entry';
  import {
    createTransactionDraft,
    type EntryMode,
    type TransactionPrefill
  } from '$lib/features/transactions/transaction-draft.svelte';
  import { useEntryAssist } from '$lib/features/transactions/use-entry-assist.svelte';
  import TagInput from '$lib/features/tags/tag-input.svelte';
  import { MAX_PAYEE_LEN, payeeOptions } from '$lib/features/payees/payee-utils';
  import { SplitEditor, autoFillIndex, splitErrorField } from '$lib/components/shared/split-editor';
  import {
    addAttachments,
    createTransaction,
    deleteTransaction,
    updateTransaction,
    type TransactionDetail,
    type UndoEntry
  } from '$lib/tauri';
  import {
    accountListCache,
    loadAccountList,
    loadPayees,
    loadTags
  } from '$lib/stores/catalog.svelte';
  import { errMsg } from '$lib/utils/error';
  import { modKeyLabel } from '$lib/utils/platform';
  import { formatDate, plural } from '$lib/utils/format.svelte';
  import { flattenAccountsForPicker } from '$lib/features/accounts/account-picker-utils';
  import { dbSession } from '$lib/stores/db.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useUnsavedGuard } from '$lib/hooks/use-unsaved-guard.svelte';

  const SPLIT_ID_PREFIX = 'tx-split';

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
    startMode,
    embedded = false
  }: {
    mode?: 'create' | 'edit';
    guid?: string | null;
    initial?: TransactionDetail | null;
    /** Create mode without `initial`: starting values and splits; a missing
     * date is today and a missing amount leaves that split blank. */
    prefill?: TransactionPrefill | null;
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
    /** Mounted inside a modal dialog: omits `<h1>`, global shortcuts and page unsaved guard. */
    embedded?: boolean;
  } = $props();

  let saving = $state(false);
  let savingAndNew = $state(false);
  let deleting = $state(false);
  let deleteDialogOpen = $state(false);
  let confirmUnreconcileOpen = $state(false);
  let formError = $state('');
  let showErrors = $state(false);
  let pendingSaveMode = $state<'save' | 'next'>('save');
  let busy = $derived(saving || savingAndNew || deleting);

  // Tooltips show the key this platform actually presses, not a hardcoded Ctrl.
  const modKey = modKeyLabel();

  const accountsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'catalog:accounts',
    fetch: loadAccountList,
    label: 'We couldn’t load your accounts'
  });

  const tagsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'catalog:tags',
    fetch: loadTags,
    label: 'We couldn’t load your tags'
  });
  let knownTags = $derived((tagsRes.data ?? []).map((t) => t.name));

  const payeesRes = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'catalog:payees',
    fetch: loadPayees,
    label: 'We couldn’t load your payees'
  });
  let payeeSuggestions = $derived(payeeOptions(payeesRes.data ?? []));
  let payeeGuidByName = $derived(
    new Map((payeesRes.data ?? []).map((p) => [p.name.toLowerCase(), p.guid]))
  );

  // Fall back to the domain-scoped account catalog so prefills resolve
  // synchronously on frame 1 even right after a transaction write.
  let accountList = $derived(accountsRes.data ?? accountListCache.value);
  let pickerOptions = $derived(
    flattenAccountsForPicker(accountList?.trees, { hidePlaceholders: true })
  );
  let knownGuids = $derived(new Set(pickerOptions.map((o) => o.guid)));
  let optionByGuid = $derived(new Map(pickerOptions.map((o) => [o.guid, o])));
  let labelByGuid = $derived(new Map(pickerOptions.map((o) => [o.guid, o.display])));

  const init = untrack(() => ({ mode, initial, prefill, startMode }));

  const draft = createTransactionDraft({
    ...init,
    getPickerOptions: () => pickerOptions,
    getOptionByGuid: () => optionByGuid,
    getKnownGuids: () => knownGuids,
    accountsLoaded: () => !!accountList,
    accountsError: () => accountsRes.error,
    isBusy: () => busy
  });

  const assist = useEntryAssist({
    mode: init.mode,
    initial: init.initial,
    prefill: init.prefill,
    draft,
    accountsLoaded: () => !!accountList,
    getKnownGuids: () => knownGuids,
    getLabelByGuid: () => labelByGuid,
    getPayeeGuidByName: () => payeeGuidByName
  });

  const guard = useUnsavedGuard({
    mode: 'discard',
    dirty: () => draft.dirty,
    busy: () => busy,
    enabled: () => !embedded
  });

  // Show inline split errors live once the user has edited a split (typing a
  // description alone doesn't count) or tried to save; the save buttons stay
  // honestly disabled until the form can actually save.
  let effectiveShowErrors = $derived(showErrors || draft.splitsDirty);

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

  /**
   * Attach files the user picked before the transaction existed. Paths clear
   * first so a later save can't re-attach them; if attaching fails the
   * transaction is already saved, so the files can be added from its page.
   */
  async function attachPending(txGuid: string) {
    if (draft.pendingAttachments.length === 0) return;
    const paths = draft.pendingAttachments;
    draft.pendingAttachments = [];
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
      if (draft.dateError) {
        document.getElementById('tx-date')?.focus();
        return;
      }
      if (draft.payeeError) {
        document.getElementById('tx-payee')?.focus();
        return;
      }
      if (draft.simpleIssues) {
        const field = draft.simpleIssues.amount
          ? 'tx-amount'
          : draft.simpleIssues.account
            ? 'tx-account'
            : 'tx-other';
        document.getElementById(field)?.focus();
        return;
      }
      const badRow = draft.errors.findIndex((e) => !!e);
      if (badRow >= 0) {
        const row = draft.splits[badRow];
        const field = splitErrorField(row) ?? 'amount';
        document.getElementById(`${SPLIT_ID_PREFIX}-${row.key}-${field}`)?.focus();
        return;
      }
      if (!draft.balanced) {
        const index = autoFillIndex(draft.splits);
        const key = index >= 0 ? draft.splits[index].key : draft.splits[0]?.key;
        if (key !== undefined) {
          document.getElementById(`${SPLIT_ID_PREFIX}-${key}-amount`)?.focus();
        }
      }
    });
  }

  async function handleSave() {
    if (busy) return;
    // The button stays clickable so this click can reveal why it can’t save
    // yet, and jump to the first thing that needs attention.
    if (!draft.canSave) {
      showErrors = true;
      focusFirstIssue();
      return;
    }
    // Changed cleared or reconciled splits go back to 'n'; confirm that
    // consequence before writing anything.
    if (draft.unreconcileCount > 0) {
      pendingSaveMode = 'save';
      confirmUnreconcileOpen = true;
      return;
    }
    await saveNow(false, 'save');
  }

  async function handleSaveAndNext() {
    if (mode !== 'edit' || !nextGuid || !onSavedAndNext || busy) return;
    if (!draft.canSave) {
      showErrors = true;
      focusFirstIssue();
      return;
    }
    if (draft.unreconcileCount > 0) {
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
      const input = { ...draft.buildInput(), unreconcile };
      if (mode === 'edit' && guid) {
        const undo = await updateTransaction(guid, input);
        assist.rememberForNextTime(draft.splits, draft.description, draft.payee);
        guard.bypass();
        if (saveMode === 'next' && nextGuid && onSavedAndNext) onSavedAndNext(nextGuid, undo);
        else onSaved?.(guid, undo);
      } else {
        const newGuid = await createTransaction(input);
        assist.rememberForNextTime(draft.splits, draft.description, draft.payee);
        await attachPending(newGuid);
        guard.bypass();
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
    if (!draft.canSave) {
      showErrors = true;
      focusFirstIssue();
      return;
    }
    savingAndNew = true;
    formError = '';
    try {
      const newGuid = await createTransaction(draft.buildInput());
      assist.rememberForNextTime(draft.splits, draft.description, draft.payee);
      await attachPending(newGuid);
      onSavedAndNew?.(newGuid);
      assist.resetPayeeFill();
      draft.resetForAnother();
      showErrors = false;
      focusPayee();
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t save this transaction');
      focusFormError();
    } finally {
      savingAndNew = false;
    }
  }

  /** Ask before discarding dirty edits (also called by embedded modal Escape). */
  export function requestCancel() {
    if (busy || deleteDialogOpen || confirmUnreconcileOpen) return;
    void guard.confirmLeave().then((leave) => {
      if (!leave) return;
      guard.bypass();
      onCancel();
    });
  }

  async function handleDeleteConfirm() {
    if (mode !== 'edit' || !guid || deleting) return;
    deleting = true;
    formError = '';
    try {
      const undo = await deleteTransaction(guid, draft.hasLockedSplits);
      deleteDialogOpen = false;
      guard.bypass();
      onDeleted?.(undo);
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t delete this transaction');
      deleteDialogOpen = false;
      focusFormError();
    } finally {
      deleting = false;
    }
  }

  function runSaveShortcut(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (!mod || e.key.toLowerCase() !== 's') return;
    // Don’t hijack the browser save dialog when a native dialog has focus,
    // and never save behind the delete/unreconcile/discard confirmations.
    if (e.defaultPrevented || deleteDialogOpen || confirmUnreconcileOpen || guard.open) return;
    e.preventDefault();
    if (e.shiftKey && mode === 'edit' && nextGuid && onSavedAndNext) {
      void handleSaveAndNext();
    } else if (e.shiftKey && mode === 'create' && onSavedAndNew) {
      void handleSaveAndNew();
    } else {
      void handleSave();
    }
  }

  function handleWindowKeydown(e: KeyboardEvent) {
    if (embedded) return;
    if (document.querySelector('[role="dialog"]')) return;
    runSaveShortcut(e);
  }

  function handleEmbeddedKeydown(e: KeyboardEvent) {
    if (!embedded) return;
    runSaveShortcut(e);
  }
</script>

<svelte:window onkeydown={handleWindowKeydown} />

{#snippet headerActions()}
  <Button type="button" variant="outline" onclick={requestCancel} disabled={busy}>Cancel</Button>
  {#if mode === 'create' && onSavedAndNew}
    <Button
      type="button"
      variant="outline"
      onclick={() => void handleSaveAndNew()}
      disabled={busy}
      {@attach tooltip(`Save & add another (${modKey}+Shift+S)`)}
    >
      <span class="inline-grid [&>*]:col-start-1 [&>*]:row-start-1">
        <span class={savingAndNew ? 'invisible' : undefined} aria-hidden={savingAndNew || undefined}
          >Save &amp; add another</span
        >
        <span
          class={savingAndNew ? undefined : 'invisible'}
          aria-hidden={!savingAndNew || undefined}>Saving…</span
        >
      </span>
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
    {@attach tooltip(draft.canSave ? saveHint : 'Check the highlighted fields')}
  >
    <span class="inline-grid [&>*]:col-start-1 [&>*]:row-start-1">
      <span class={saving ? 'invisible' : undefined} aria-hidden={saving || undefined}
        >{primaryLabel}</span
      >
      <span class={saving ? undefined : 'invisible'} aria-hidden={!saving || undefined}
        >Saving…</span
      >
    </span>
  </Button>
  <OverflowMenu actions={moreActions} />
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="page-stack w-full" onkeydown={handleEmbeddedKeydown}>
  {#if embedded}
    <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
      <div class="flex min-w-0 shrink grow basis-64 flex-col gap-1">
        <h2 class="text-lg font-semibold tracking-tight break-words">{title}</h2>
        <p class="text-sm text-muted-foreground">{headerDescription}</p>
      </div>
      <div class="ml-auto flex shrink-0 flex-wrap items-center gap-2">
        {@render headerActions()}
      </div>
    </div>
  {:else}
    <PageHeader {title} description={headerDescription} {breadcrumbs}>
      {@render headerActions()}
    </PageHeader>
  {/if}

  {#if draft.futureDate}
    <p
      role="note"
      class="rounded-lg border border-warning/40 bg-warning/10 px-3 py-2 text-sm text-foreground"
    >
      This transaction is dated {formatDate(draft.postDate)}, in the future. It stays out of
      balances, budgets and net worth.
      <button
        type="button"
        class="font-medium underline underline-offset-2"
        onclick={() => (draft.postDate = draft.today)}
      >
        Move it to today
      </button>
      to save changes.
    </p>
  {/if}

  <div class="flex flex-wrap items-center justify-between gap-2">
    <Tabs.Root bind:value={() => draft.entryTab, draft.selectEntry}>
      <Tabs.List aria-label="Transaction type">
        {#each SIMPLE_KINDS as k (k.value)}
          <Tabs.Trigger value={k.value} disabled={!draft.simpleFits}>{k.label}</Tabs.Trigger>
        {/each}
        <Tabs.Trigger value="split" disabled={draft.entryMode === null}>Split</Tabs.Trigger>
      </Tabs.List>
    </Tabs.Root>
    {#if draft.entryMode === 'split' && !draft.simpleFits && accountList}
      <p class="text-xs text-muted-foreground">
        Expense, Income and Transfer take two splits in one currency, without share counts
      </p>
    {:else if draft.entryMode === 'simple'}
      <p class="text-xs text-muted-foreground">Double-entry balanced automatically</p>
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
          <label for="tx-payee" class="text-xs font-medium text-muted-foreground">Payee</label>
          <DescriptionCombobox
            id="tx-payee"
            bind:value={draft.payee}
            options={payeeSuggestions}
            onPick={(name) => void assist.fillFromPayee(name)}
            placeholder="A shop, a person, an employer"
            maxlength={MAX_PAYEE_LEN + 20}
            autofocus
            invalid={!!draft.payeeError}
            describedBy={draft.payeeError ? 'tx-payee-error' : undefined}
          />
          {#if draft.payeeError}
            <p id="tx-payee-error" role="alert" class="text-xs text-destructive">
              {draft.payeeError}
            </p>
          {:else if assist.payeeFill && assist.payeeFillActive}
            <p
              role="status"
              class="flex items-center justify-between gap-2 rounded-lg bg-primary-soft px-2.5 py-1.5 text-xs text-primary-text"
            >
              <span>
                {draft.entryMode === 'simple' ? 'Filled' : 'Splits filled'} from {formatDate(
                  assist.payeeFill.date
                )}
              </span>
              <button
                type="button"
                class="shrink-0 font-medium underline underline-offset-2"
                onclick={assist.clearPayeeFill}
              >
                Clear
              </button>
            </p>
          {/if}
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="tx-date" class="text-xs font-medium text-muted-foreground">Date</label>
          <DatePicker
            id="tx-date"
            bind:value={draft.postDate}
            placeholder="Pick a date"
            invalid={!!draft.dateError}
            max={draft.today}
            describedBy={draft.dateError ? 'tx-date-error' : undefined}
          />
          {#if draft.dateError}
            <p id="tx-date-error" role="alert" class="text-xs text-destructive">
              {draft.dateError}
            </p>
          {/if}
        </div>
      </div>
      {#if draft.entryMode === 'simple'}
        <SimpleEntryFields
          kind={draft.simple.kind}
          bind:amount={() => draft.simple.amount, draft.setSimpleAmount}
          bind:accountGuid={() => draft.simpleAccountGuid, draft.setSimpleAccountGuid}
          bind:otherGuid={() => draft.simpleOtherGuid, draft.setSimpleOtherGuid}
          accountOptions={draft.simpleAccountChoices}
          otherOptions={draft.simpleOtherChoices}
          commodity={draft.simpleCommodity}
          loading={accountsRes.loading && !accountList}
          errors={draft.simpleIssues ?? { amount: '', account: '', other: '' }}
          {showErrors}
        />
        {#if accountsRes.error && !accountList}
          <p role="alert" class="text-xs text-destructive">{accountsRes.error}</p>
        {/if}
      {:else if draft.entryMode === null}
        <div
          aria-hidden="true"
          class="grid grid-cols-1 gap-4 @xl:grid-cols-[10rem_minmax(0,1fr)_minmax(0,1fr)]"
        >
          {#each [0, 1, 2] as i (i)}
            <div class="flex flex-col gap-1.5">
              <Skeleton class="h-5 w-20" />
              <Skeleton class="h-8 w-full" />
            </div>
          {/each}
        </div>
      {/if}
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-[minmax(0,1fr)_11rem]">
        <div class="flex flex-col gap-1.5">
          <label for="tx-desc" class="text-xs font-medium text-muted-foreground">Description</label>
          <DescriptionCombobox
            id="tx-desc"
            bind:value={draft.description}
            options={assist.descriptionOptions}
            onPick={assist.applyRecipe}
            placeholder="What was this for?"
            maxlength={500}
          />
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="tx-num" class="text-xs font-medium text-muted-foreground">Number</label>
          <Input
            id="tx-num"
            bind:value={draft.num}
            placeholder="Optional"
            maxlength={100}
            {@attach tooltip('A check or reference number')}
          />
        </div>
      </div>
      <div class="flex flex-col gap-1.5">
        <label for="tx-tags" class="text-xs font-medium text-muted-foreground">Tags</label>
        <TagInput
          id="tx-tags"
          bind:value={draft.tags}
          known={knownTags}
          placeholder="A trip, a project… Enter or comma adds one"
        />
      </div>
    </Card.Content>
  </Card.Root>

  {#if draft.entryMode === 'split'}
    <SplitEditor
      bind:splits={draft.splits}
      options={pickerOptions}
      loading={accountsRes.loading && !accountList}
      loadError={accountsRes.error ?? ''}
      showErrors={effectiveShowErrors}
      makeKey={draft.nextKey}
      idPrefix={SPLIT_ID_PREFIX}
    />
  {/if}

  {#if !draft.canSave && showErrors}
    <div
      role="alert"
      class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive"
    >
      <p class="font-medium">Sort out {plural(draft.issues.length, 'thing')} before saving:</p>
      <ul class="mt-1 list-inside list-disc">
        {#each draft.issues as issue (issue)}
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
    attachmentCount={mode === 'edit' ? draft.attachmentCount : undefined}
    bind:pendingPaths={draft.pendingAttachments}
  />

  <UnreconcileConfirmDialog
    bind:open={confirmUnreconcileOpen}
    count={draft.unreconcileCount}
    {saving}
    onConfirm={() => void saveNow(true, pendingSaveMode)}
  />

  <DeleteTransactionDialog
    bind:open={deleteDialogOpen}
    attachmentCount={draft.attachmentCount}
    lockedSplitCount={draft.lockedSplitCount}
    {deleting}
    onConfirm={handleDeleteConfirm}
  />

  <DiscardChangesDialog
    bind:open={guard.open}
    closeRequested={guard.closeRequested}
    onResolve={guard.resolve}
  />
</div>
