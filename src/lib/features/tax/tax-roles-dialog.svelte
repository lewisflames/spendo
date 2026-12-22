<script lang="ts">
  import { SvelteMap } from 'svelte/reactivity';
  import * as Dialog from '$lib/components/ui/dialog';
  import * as Popover from '$lib/components/ui/popover';
  import SaveFooter from '$lib/components/shared/save-footer.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import AccountLabel from '$lib/features/accounts/account-label.svelte';
  import { useDialogReset } from '$lib/hooks/use-dialog-reset.svelte';
  import { bookRevision } from '$lib/stores/db.svelte';
  import { loadAccountList } from '$lib/stores/catalog.svelte';
  import { fetchTaxRoles, saveTaxRoles, type TaxRole } from '$lib/tauri';
  import { errMsg } from '$lib/utils/error';
  import { cn } from '$lib/utils';
  import Check from '@lucide/svelte/icons/check';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import {
    inheritedRole,
    roleRows,
    rolesFor,
    TAX_ROLES,
    toAssignments,
    type RoleRow
  } from './tax-utils';

  let {
    open = $bindable(false),
    onSaved
  }: {
    open: boolean;
    onSaved?: () => void;
  } = $props();

  const listboxId = $props.id();

  /** Value sentinel for "no role of its own". */
  const NONE = '__none';

  const ACCOUNT_TYPES = ['INCOME', 'EXPENSE'] as const;
  const ROLE_ITEMS: Record<RoleRow['accountType'], { value: string; label: string }[]> = {
    INCOME: [
      { value: NONE, label: 'No role' },
      ...rolesFor('INCOME').map((r) => ({ value: r, label: TAX_ROLES[r].label }))
    ],
    EXPENSE: [
      { value: NONE, label: 'No role' },
      ...rolesFor('EXPENSE').map((r) => ({ value: r, label: TAX_ROLES[r].label }))
    ]
  };

  let rows = $state.raw<RoleRow[]>([]);
  let rowsByGuid = $derived(new Map(rows.map((r) => [r.guid, r])));
  const roles = new SvelteMap<string, TaxRole>();
  let loading = $state(false);
  let loadError = $state('');
  let saving = $state(false);
  let error = $state('');
  let loadSeq = 0;

  // Single shared Popover listbox anchored to whichever row trigger is open,
  // avoiding mounting 50-200 simultaneous `bits-ui` Select roots.
  let activeRow = $state.raw<RoleRow | null>(null);
  let activeTrigger = $state<HTMLButtonElement | null>(null);
  let listboxRef = $state<HTMLUListElement | null>(null);
  let pickerOpen = $state(false);
  let highlight = $state(0);

  let activeItems = $derived(activeRow ? ROLE_ITEMS[activeRow.accountType] : []);

  function closePicker() {
    pickerOpen = false;
  }

  function openPicker(row: RoleRow, trigger: HTMLButtonElement) {
    if (pickerOpen && activeRow?.guid === row.guid) {
      closePicker();
      return;
    }
    const items = ROLE_ITEMS[row.accountType];
    const current = roles.get(row.guid) ?? NONE;
    const idx = items.findIndex((i) => i.value === current);
    activeRow = row;
    activeTrigger = trigger;
    highlight = idx >= 0 ? idx : 0;
    pickerOpen = true;
  }

  function handleTriggerKeydown(row: RoleRow, e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      openPicker(row, e.currentTarget as HTMLButtonElement);
    }
  }

  function handleListboxKeydown(e: KeyboardEvent) {
    const count = activeItems.length;
    if (count === 0) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const dir = e.key === 'ArrowDown' ? 1 : -1;
      highlight = (highlight + dir + count) % count;
      return;
    }
    if (e.key === 'Home') {
      e.preventDefault();
      highlight = 0;
      return;
    }
    if (e.key === 'End') {
      e.preventDefault();
      highlight = count - 1;
      return;
    }
    if ((e.key === 'Enter' || e.key === ' ') && activeRow) {
      e.preventDefault();
      const item = activeItems[highlight];
      if (item) pickRole(activeRow.guid, item.value);
    }
  }

  function pickRole(guid: string, value: string) {
    setRole(guid, value);
    closePicker();
  }

  async function load() {
    const seq = ++loadSeq;
    loading = true;
    loadError = '';
    try {
      const [accounts, assigned] = await Promise.all([loadAccountList(), fetchTaxRoles()]);
      if (seq !== loadSeq || !open) return;
      rows = roleRows(accounts.trees);
      roles.clear();
      for (const r of assigned) roles.set(r.accountGuid, r.role);
    } catch (e: unknown) {
      if (seq !== loadSeq || !open) return;
      loadError = errMsg(e, 'We couldn’t load your accounts');
    } finally {
      if (seq === loadSeq) loading = false;
    }
  }

  // Clear cached rows and cancel any in-flight load on book switch.
  $effect(() => {
    void bookRevision.value;
    loadSeq += 1;
    rows = [];
    roles.clear();
    loadError = '';
    loading = false;
    closePicker();
    activeRow = null;
    activeTrigger = null;
  });

  // Cancel any in-flight load and close the shared picker when the dialog closes.
  $effect(() => {
    if (!open) {
      loadSeq += 1;
      closePicker();
      activeRow = null;
    }
  });

  useDialogReset(
    () => open,
    () => {
      saving = false;
      error = '';
      closePicker();
      void load();
    }
  );

  function setRole(guid: string, value: string) {
    if (value === NONE) roles.delete(guid);
    else roles.set(guid, value as TaxRole);
  }

  async function save() {
    if (saving) return;
    saving = true;
    error = '';
    try {
      await saveTaxRoles(toAssignments(roles, rows));
      open = false;
      onSaved?.();
    } catch (e: unknown) {
      error = errMsg(e, 'We couldn’t save the tax roles');
    } finally {
      saving = false;
    }
  }
</script>

<Dialog.Root bind:open>
  <Dialog.Content class="sm:max-w-2xl">
    <Dialog.Header>
      <Dialog.Title>Tax roles</Dialog.Title>
      <Dialog.Description>
        Tell Spendo which accounts hold taxable income and the tax taken from it. Sub-accounts
        follow their parent unless they have a role of their own. Expense accounts with a role count
        as taxes instead of spending in Cash flow, Spending and the Overview.
      </Dialog.Description>
    </Dialog.Header>

    {#if loadError}
      <ErrorCard message={loadError} onRetry={() => void load()} />
    {:else if loading && rows.length === 0}
      <p class="py-2 text-sm text-muted-foreground">Loading your accounts…</p>
    {:else}
      {#each ACCOUNT_TYPES as type (type)}
        {@const group = rows.filter((r) => r.accountType === type)}
        {#if group.length > 0}
          <section class="flex flex-col gap-1">
            <h3 class="text-xs font-medium text-muted-foreground">
              {type === 'INCOME' ? 'Income accounts' : 'Expense accounts'}
            </h3>
            <ul class="flex flex-col">
              {#each group as row (row.guid)}
                {@const own = roles.get(row.guid) ?? null}
                {@const inherited = own ? null : inheritedRole(row.guid, rowsByGuid, roles)}
                {@const roleText = own
                  ? TAX_ROLES[own].label
                  : inherited
                    ? `${TAX_ROLES[inherited].label} (from parent)`
                    : 'No role'}
                {@const isOpen = pickerOpen && activeRow?.guid === row.guid}
                <li class="flex items-center gap-3 border-b py-1.5 last:border-b-0">
                  <span class="min-w-0 flex-1 text-sm" style:padding-left="{row.depth * 1}rem">
                    <AccountLabel name={row.name} code={row.code} />
                  </span>
                  <button
                    type="button"
                    aria-haspopup="listbox"
                    aria-expanded={isOpen}
                    aria-controls={isOpen ? listboxId : undefined}
                    aria-label="Tax role for {row.name}: {roleText}"
                    class="flex h-8 w-56 shrink-0 items-center justify-between gap-2 rounded-lg border border-input bg-transparent px-2.5 text-left text-sm whitespace-nowrap transition-colors outline-none select-none hover:bg-muted/40 focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30 dark:hover:bg-input/50"
                    onclick={(e) => openPicker(row, e.currentTarget)}
                    onkeydown={(e) => handleTriggerKeydown(row, e)}
                  >
                    <span class={cn('truncate', !own && 'text-muted-foreground')}>{roleText}</span>
                    <ChevronDown aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
                  </button>
                </li>
              {/each}
            </ul>
          </section>
        {/if}
      {/each}

      <Popover.Root
        open={pickerOpen}
        onOpenChange={(next) => {
          if (!next) closePicker();
        }}
      >
        <Popover.Content
          class="w-64 p-1"
          align="end"
          customAnchor={activeTrigger}
          onOpenAutoFocus={(e) => {
            e.preventDefault();
            listboxRef?.focus();
          }}
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            activeTrigger?.focus();
          }}
        >
          {#if activeRow}
            {@const row = activeRow}
            {@const currentVal = roles.get(row.guid) ?? NONE}
            <ul
              bind:this={listboxRef}
              id={listboxId}
              role="listbox"
              tabindex="-1"
              aria-label="Tax role for {row.name}"
              aria-activedescendant={highlight >= 0 ? `${listboxId}-${highlight}` : undefined}
              class="flex max-h-72 flex-col overflow-y-auto outline-none"
              onkeydown={handleListboxKeydown}
            >
              {#each activeItems as item, i (item.value)}
                {@const selected = item.value === currentVal}
                <li role="none">
                  <button
                    id="{listboxId}-{i}"
                    type="button"
                    role="option"
                    aria-selected={selected}
                    tabindex="-1"
                    class={cn(
                      'relative flex w-full cursor-default items-start gap-2 rounded-md py-1.5 pr-8 pl-2 text-left text-sm outline-hidden select-none',
                      highlight === i && 'bg-accent text-accent-foreground'
                    )}
                    onclick={() => pickRole(row.guid, item.value)}
                    onpointermove={() => (highlight = i)}
                  >
                    <span class="flex flex-col">
                      <span>{item.label}</span>
                      {#if item.value !== NONE}
                        <span
                          class="text-xs {highlight === i
                            ? 'text-accent-foreground/80'
                            : 'text-muted-foreground'}"
                        >
                          {TAX_ROLES[item.value as TaxRole].hint}
                        </span>
                      {/if}
                    </span>
                    {#if selected}
                      <span
                        class="pointer-events-none absolute top-2 right-2 flex size-4 items-center justify-center"
                      >
                        <Check aria-hidden="true" class="size-4" />
                      </span>
                    {/if}
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
        </Popover.Content>
      </Popover.Root>
    {/if}

    {#if error}
      <p
        role="alert"
        class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive"
      >
        {error}
      </p>
    {/if}

    <SaveFooter
      {saving}
      deleting={false}
      confirmDelete={false}
      saveLabel="Save roles"
      saveDisabled={saving || loading || !!loadError}
      onSave={save}
      onCancel={() => (open = false)}
    />
  </Dialog.Content>
</Dialog.Root>
