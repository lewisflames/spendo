<script lang="ts">
  import { tick, untrack } from 'svelte';
  import * as Select from '$lib/components/ui/select';
  import { Input } from '$lib/components/ui/input';
  import { Button } from '$lib/components/ui/button';
  import { Switch } from '$lib/components/ui/switch';
  import * as Card from '$lib/components/ui/card';
  import * as Dialog from '$lib/components/ui/dialog';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import DiscardChangesDialog from '$lib/components/shared/discard-changes-dialog.svelte';
  import Info from '@lucide/svelte/icons/info';
  import Repeat from '@lucide/svelte/icons/repeat';
  import Trash2 from '@lucide/svelte/icons/trash';
  import { DatePicker } from '$lib/components/shared/date-picker';
  import PageHeader, { type Breadcrumb } from '$lib/components/layout/page-header.svelte';
  import OverflowMenu from '$lib/components/shared/overflow-menu.svelte';
  import {
    SplitEditor,
    draftFromSplit,
    isBalanced,
    makeSplitDraft,
    sameSplitDrafts,
    splitBalance,
    splitErrors,
    splitToInput,
    type SplitDraft
  } from '$lib/components/shared/split-editor';
  import {
    createSchedule,
    deleteSchedule,
    updateSchedule,
    type Schedule,
    type ScheduleFrequency,
    type ScheduleInput
  } from '$lib/tauri';
  import { loadAccountList, loadPayees } from '$lib/stores/catalog.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { errMsg } from '$lib/utils/error';
  import { tooltip } from '$lib/attachments/tooltip';
  import { modKeyLabel } from '$lib/utils/platform';
  import { todayStr } from '$lib/utils/date-utils.svelte';
  import { flattenAccountsForPicker } from '$lib/features/accounts/account-picker-utils';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useUnsavedGuard } from '$lib/hooks/use-unsaved-guard.svelte';
  import { FREQUENCY_OPTIONS } from './schedule-utils';
  import {
    scheduleIntervalUnit,
    scheduleOccurrenceUnit,
    validateScheduleForm
  } from './schedule-validation';
  import DescriptionCombobox from '$lib/features/transactions/description-combobox.svelte';
  import {
    MAX_PAYEE_LEN,
    normalizePayeeName,
    payeeOptions
  } from '$lib/features/payees/payee-utils';

  let {
    mode = 'create',
    guid = null,
    initial = null,
    title,
    breadcrumbs = [],
    headerDescription,
    onSaved,
    onDeleted,
    onCancel
  }: {
    mode?: 'create' | 'edit';
    guid?: string | null;
    initial?: Schedule | null;
    title: string;
    breadcrumbs?: Breadcrumb[];
    headerDescription: string;
    onSaved?: (schedule: Schedule) => void;
    onDeleted?: () => void;
    onCancel: () => void;
  } = $props();

  let keySeq = 0;

  function nextKey(): number {
    keySeq += 1;
    return keySeq;
  }

  // The edit page mounts this form only after the payload resolves, so the
  // initial prop is captured once; {#key} remounts when the schedule changes.
  const snapshot = untrack(() => {
    const drafts = initial
      ? initial.splits.map((s) => draftFromSplit(s, nextKey()))
      : [makeSplitDraft(nextKey()), makeSplitDraft(nextKey())];
    while (drafts.length < 2) drafts.push(makeSplitDraft(nextKey()));
    return {
      name: initial?.name ?? '',
      frequency: initial?.frequency ?? 'monthly',
      intervalMult: initial ? String(initial.intervalMult) : '1',
      startDate: initial ? initial.startDate : todayStr(),
      endDate: initial?.endDate ?? '',
      maxOccurrences: initial?.maxOccurrences != null ? String(initial.maxOccurrences) : '',
      // A description equal to the name is the default; show it as the
      // placeholder so editing the name carries it along.
      description:
        initial?.description && initial.description !== initial.name ? initial.description : '',
      num: initial?.num ?? '',
      payee: initial?.payee ?? '',
      autoPost: initial?.autoPost ?? false,
      spreadTotal: initial?.spreadTotal ?? false,
      splits: drafts
    };
  });

  let name = $state(snapshot.name);
  let frequency = $state<ScheduleFrequency>(snapshot.frequency);
  let intervalMult = $state(snapshot.intervalMult);
  let startDate = $state(snapshot.startDate);
  let endDate = $state(snapshot.endDate);
  let maxOccurrences = $state(snapshot.maxOccurrences);
  let description = $state(snapshot.description);
  let num = $state(snapshot.num);
  let payee = $state(snapshot.payee);
  let autoPost = $state(snapshot.autoPost);
  let spreadTotal = $state(snapshot.spreadTotal);
  let splits = $state<SplitDraft[]>(snapshot.splits);

  let saving = $state(false);
  let deleting = $state(false);
  let deleteDialogOpen = $state(false);
  let formError = $state('');
  let showErrors = $state(false);
  let busy = $derived(saving || deleting);

  const modKey = modKeyLabel();
  let saveLabel = $derived(mode === 'edit' ? 'Save changes' : 'Create schedule');

  let intervalUnit = $derived(scheduleIntervalUnit(frequency, intervalMult));
  let occurrenceUnit = $derived(scheduleOccurrenceUnit(maxOccurrences));
  // Dirty baseline is the initial snapshot; {#key} remounts on schedule change.
  let baseline = $state(snapshot);

  const accountsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: loadAccountList,
    label: 'We couldn’t load your accounts'
  });

  let pickerOptions = $derived(
    flattenAccountsForPicker(accountsRes.data?.trees, { hidePlaceholders: true })
  );

  const payeesRes = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: loadPayees,
    label: 'We couldn’t load your payees'
  });
  let payeeSuggestions = $derived(payeeOptions(payeesRes.data ?? []));

  let validation = $derived(
    validateScheduleForm({
      name,
      intervalMult,
      startDate,
      endDate,
      maxOccurrences,
      payee,
      spreadTotal,
      splits
    })
  );

  let errors = $derived(splitErrors(splits));
  let balance = $derived(splitBalance(splits));
  let balanced = $derived(isBalanced(balance));

  let canSave = $derived(
    !busy && validation.valid && splits.length >= 2 && errors.every((e) => !e) && balanced
  );

  let dirty = $derived(
    name !== baseline.name ||
      frequency !== baseline.frequency ||
      intervalMult !== baseline.intervalMult ||
      startDate !== baseline.startDate ||
      endDate !== baseline.endDate ||
      maxOccurrences !== baseline.maxOccurrences ||
      description !== baseline.description ||
      num !== baseline.num ||
      payee !== baseline.payee ||
      autoPost !== baseline.autoPost ||
      spreadTotal !== baseline.spreadTotal ||
      !sameSplitDrafts(splits, baseline.splits)
  );

  const guard = useUnsavedGuard({
    mode: 'discard',
    dirty: () => dirty,
    busy: () => busy
  });

  // Show inline split errors live once the user has touched the form; the save
  // button stays honestly disabled until the form can actually save.
  let effectiveShowErrors = $derived(showErrors || dirty);

  function buildInput(): ScheduleInput {
    return {
      name: name.trim(),
      frequency,
      intervalMult: Number(intervalMult),
      startDate,
      endDate: endDate ? endDate : null,
      maxOccurrences: maxOccurrences.trim() ? Number(maxOccurrences) : null,
      // Blank posts under the schedule's name.
      description: description.trim() || name.trim() || null,
      num: num.trim() ? num.trim() : null,
      payee: normalizePayeeName(payee) || null,
      splits: splits.map(splitToInput),
      autoPost,
      spreadTotal
    };
  }

  function focusFormError() {
    void tick().then(() => {
      document.getElementById('sched-form-error')?.focus();
    });
  }

  async function handleSave() {
    if (busy) return;
    if (!canSave) {
      showErrors = true;
      return;
    }
    saving = true;
    formError = '';
    try {
      const input = buildInput();
      const saved =
        mode === 'edit' && guid ? await updateSchedule(guid, input) : await createSchedule(input);
      guard.bypass();
      onSaved?.(saved);
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t save this schedule');
      focusFormError();
    } finally {
      saving = false;
    }
  }

  function handleKeydown(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (!mod || e.key.toLowerCase() !== 's') return;
    // Never save behind the delete/discard confirmations or any open dialog.
    if (
      e.defaultPrevented ||
      deleteDialogOpen ||
      guard.open ||
      document.querySelector('[role="dialog"]')
    ) {
      return;
    }
    e.preventDefault();
    void handleSave();
  }

  function requestCancel() {
    if (busy) return;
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
      await deleteSchedule(guid);
      deleteDialogOpen = false;
      guard.bypass();
      onDeleted?.();
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t delete this schedule');
      deleteDialogOpen = false;
      focusFormError();
    } finally {
      deleting = false;
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<div class="page-stack w-full">
  <PageHeader {title} description={headerDescription} {breadcrumbs}>
    <Button type="button" variant="outline" onclick={requestCancel} disabled={busy}>Cancel</Button>
    <Button
      type="button"
      onclick={() => void handleSave()}
      disabled={busy || !canSave}
      {@attach tooltip(`${saveLabel} (${modKey}+S)`)}
    >
      {saving ? 'Saving…' : saveLabel}
    </Button>
    {#if mode === 'edit'}
      <OverflowMenu
        actions={[
          {
            label: 'Delete',
            icon: Trash2,
            destructive: true,
            disabled: busy,
            onSelect: () => (deleteDialogOpen = true)
          }
        ]}
      />
    {/if}
  </PageHeader>

  <Card.Root>
    <IconCardHeader
      title="Details"
      description="What this is for: the name and details used when it posts."
    >
      {#snippet icon()}
        <Info aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
    </IconCardHeader>
    <Card.Content class="flex flex-col gap-4">
      <div class="flex flex-col gap-1.5">
        <label for="sched-name" class="text-xs font-medium text-muted-foreground">Name</label>
        <Input
          id="sched-name"
          bind:value={name}
          placeholder="e.g. Monthly rent"
          maxlength={200}
          autofocus
          aria-invalid={effectiveShowErrors && !!validation.nameError}
        />
        {#if effectiveShowErrors && validation.nameError}
          <p role="alert" class="text-xs text-destructive">{validation.nameError}</p>
        {/if}
      </div>
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-2">
        <div class="flex flex-col gap-1.5">
          <label for="sched-desc" class="text-xs font-medium text-muted-foreground"
            >Description (optional)</label
          >
          <Input
            id="sched-desc"
            bind:value={description}
            placeholder={name.trim() || 'Same as the name'}
            maxlength={500}
          />
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="sched-num" class="text-xs font-medium text-muted-foreground"
            >Number (optional)</label
          >
          <Input id="sched-num" bind:value={num} placeholder="e.g. 2024-001" maxlength={100} />
        </div>
      </div>
      <div class="flex flex-col gap-1.5">
        <label for="sched-payee" class="text-xs font-medium text-muted-foreground"
          >Payee (optional)</label
        >
        <DescriptionCombobox
          id="sched-payee"
          bind:value={payee}
          options={payeeSuggestions}
          placeholder="e.g. your landlord"
          maxlength={MAX_PAYEE_LEN + 20}
          invalid={!!validation.payeeError}
          describedBy={validation.payeeError ? 'sched-payee-error' : undefined}
        />
        {#if validation.payeeError}
          <p id="sched-payee-error" role="alert" class="text-xs text-destructive">
            {validation.payeeError}
          </p>
        {/if}
      </div>
    </Card.Content>
  </Card.Root>

  <Card.Root>
    <IconCardHeader
      title="Recurrence"
      description={autoPost
        ? 'Due occurrences post on their own when you open the book.'
        : 'Nothing posts on its own. When one is due you’ll get a reminder to post or skip it.'}
    >
      {#snippet icon()}
        <Repeat aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
    </IconCardHeader>
    <Card.Content class="flex flex-col gap-4">
      <div class="grid grid-cols-1 gap-4 @xl:grid-cols-2 @3xl:grid-cols-3">
        <div class="flex flex-col gap-1.5">
          <label for="sched-freq" class="text-xs font-medium text-muted-foreground">Repeats</label>
          <Select.Root
            type="single"
            value={frequency}
            items={FREQUENCY_OPTIONS}
            onValueChange={(v) => {
              if (FREQUENCY_OPTIONS.some((o) => o.value === v)) frequency = v as ScheduleFrequency;
            }}
          >
            <Select.Trigger id="sched-freq" class="w-full">
              <Select.Value placeholder="Select frequency" />
            </Select.Trigger>
            <Select.Content>
              {#each FREQUENCY_OPTIONS as o (o.value)}
                <Select.Item value={o.value} label={o.label}>{o.label}</Select.Item>
              {/each}
            </Select.Content>
          </Select.Root>
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="sched-mult" class="text-xs font-medium text-muted-foreground">Every</label>
          <div class="flex items-center gap-2">
            <Input
              id="sched-mult"
              type="text"
              inputmode="numeric"
              bind:value={intervalMult}
              class="w-24"
            />
            <span class="text-sm text-muted-foreground">{intervalUnit}</span>
          </div>
          {#if validation.multError}
            <p role="alert" class="text-xs text-destructive">{validation.multError}</p>
          {/if}
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="sched-start" class="text-xs font-medium text-muted-foreground"
            >First due date</label
          >
          <DatePicker
            id="sched-start"
            bind:value={startDate}
            placeholder="Pick a date"
            invalid={!!validation.startError}
            describedBy={validation.startError ? 'sched-start-error' : undefined}
          />
          {#if validation.startError}
            <p id="sched-start-error" role="alert" class="text-xs text-destructive">
              {validation.startError}
            </p>
          {/if}
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="sched-end" class="text-xs font-medium text-muted-foreground"
            >End date (optional)</label
          >
          <DatePicker
            id="sched-end"
            bind:value={endDate}
            placeholder="No end date"
            invalid={!!validation.endError}
            describedBy={validation.endError ? 'sched-end-error' : undefined}
            clearable
          />
          {#if validation.endError}
            <p id="sched-end-error" role="alert" class="text-xs text-destructive">
              {validation.endError}
            </p>
          {/if}
        </div>
        <div class="flex flex-col gap-1.5">
          <label for="sched-count" class="text-xs font-medium text-muted-foreground"
            >Stop after (optional)</label
          >
          <div class="flex items-center gap-2">
            <Input
              id="sched-count"
              type="text"
              inputmode="numeric"
              bind:value={maxOccurrences}
              placeholder="No limit"
              class="w-32"
            />
            <span class="text-sm text-muted-foreground">{occurrenceUnit}</span>
          </div>
          {#if validation.countError}
            <p role="alert" class="text-xs text-destructive">{validation.countError}</p>
          {/if}
        </div>
      </div>
      <div class="flex flex-col gap-3">
        <div class="flex items-start justify-between gap-4">
          <div class="flex flex-col gap-0.5">
            <label for="sched-auto" class="text-sm font-medium">Post automatically</label>
            <p class="text-xs text-muted-foreground">
              Catch up on what’s due each time you open the book, instead of reminding you
            </p>
          </div>
          <Switch id="sched-auto" bind:checked={autoPost} />
        </div>
        <div class="flex items-start justify-between gap-4">
          <div class="flex flex-col gap-0.5">
            <label for="sched-spread" class="text-sm font-medium">Spread a total</label>
            <p class="text-xs text-muted-foreground">
              Treat the split amounts as a total and post an equal share each time, e.g. to
              depreciate a device. The shares add up exactly
            </p>
          </div>
          <Switch id="sched-spread" bind:checked={spreadTotal} />
        </div>
        {#if validation.spreadError}
          <p role="alert" class="text-xs text-destructive">{validation.spreadError}</p>
        {/if}
      </div>
      {#if mode === 'edit' && initial && initial.occurrencesPosted + initial.skippedCount > 0}
        <p class="text-xs text-muted-foreground">
          {initial.occurrencesPosted > 0
            ? `Already posted ${initial.occurrencesPosted === 1 ? 'once' : `${initial.occurrencesPosted} times`}.`
            : 'No occurrences have been posted yet.'}
          {#if initial.skippedCount > 0}
            {initial.skippedCount}
            {initial.skippedCount === 1 ? 'occurrence was skipped' : 'occurrences were skipped'}.
          {/if}
          Changing the start date won’t move what’s due next.
        </p>
      {/if}
    </Card.Content>
  </Card.Root>

  <SplitEditor
    bind:splits
    options={pickerOptions}
    loading={accountsRes.loading}
    loadError={accountsRes.error ?? ''}
    showErrors={effectiveShowErrors}
    title="Template splits"
    idPrefix="sched-split"
    makeKey={nextKey}
  />

  {#if formError}
    <p
      id="sched-form-error"
      role="alert"
      tabindex="-1"
      class="text-sm text-destructive outline-none"
    >
      {formError}
    </p>
  {/if}

  <Dialog.Root bind:open={deleteDialogOpen}>
    <Dialog.Content class="max-h-[90vh] overflow-y-auto sm:max-w-lg">
      <Dialog.Header>
        <Dialog.Title>Delete this schedule?</Dialog.Title>
        <Dialog.Description>
          You won’t be reminded again. Anything already posted stays in your ledger.
        </Dialog.Description>
      </Dialog.Header>
      <Dialog.Footer>
        <Button variant="outline" onclick={() => (deleteDialogOpen = false)} disabled={deleting}>
          Cancel
        </Button>
        <Button variant="destructive" onclick={handleDeleteConfirm} disabled={deleting}>
          {deleting ? 'Deleting…' : 'Yes, delete'}
        </Button>
      </Dialog.Footer>
    </Dialog.Content>
  </Dialog.Root>

  <DiscardChangesDialog
    bind:open={guard.open}
    closeRequested={guard.closeRequested}
    onResolve={guard.resolve}
  />
</div>
