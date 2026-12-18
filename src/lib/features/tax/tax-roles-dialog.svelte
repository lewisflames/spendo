<script lang="ts">
  import { SvelteMap } from 'svelte/reactivity';
  import * as Dialog from '$lib/components/ui/dialog';
  import * as Select from '$lib/components/ui/select';
  import SaveFooter from '$lib/components/shared/save-footer.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import AccountLabel from '$lib/features/accounts/account-label.svelte';
  import { useDialogReset } from '$lib/hooks/use-dialog-reset.svelte';
  import { bookRevision } from '$lib/stores/db.svelte';
  import { loadAccountList } from '$lib/stores/catalog.svelte';
  import { fetchTaxRoles, saveTaxRoles, type TaxRole } from '$lib/tauri';
  import { errMsg } from '$lib/utils/error';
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

  /** Select value for "no role of its own" (bits-ui items need a non-empty value). */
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
  });

  // Cancel any in-flight load when the dialog closes.
  $effect(() => {
    if (!open) loadSeq += 1;
  });

  useDialogReset(
    () => open,
    () => {
      saving = false;
      error = '';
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
        follow their parent unless they have a role of their own.
      </Dialog.Description>
    </Dialog.Header>

    {#if loadError}
      <ErrorCard message={loadError} onRetry={() => void load()} />
    {:else if loading && rows.length === 0}
      <p class="py-2 text-sm text-muted-foreground">Loading your accounts…</p>
    {:else}
      {#each ACCOUNT_TYPES as type (type)}
        {@const group = rows.filter((r) => r.accountType === type)}
        {@const items = ROLE_ITEMS[type]}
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
                <li class="flex items-center gap-3 border-b py-1.5 last:border-b-0">
                  <span class="min-w-0 flex-1 text-sm" style:padding-left="{row.depth * 1}rem">
                    <AccountLabel name={row.name} code={row.code} />
                  </span>
                  <Select.Root
                    type="single"
                    value={own ?? NONE}
                    onValueChange={(v) => setRole(row.guid, v)}
                    {items}
                  >
                    <Select.Trigger
                      class="w-56 shrink-0"
                      aria-label="Tax role for {row.name}: {roleText}"
                    >
                      {#if own}
                        <Select.Value />
                      {:else}
                        <span class="truncate text-muted-foreground">{roleText}</span>
                      {/if}
                    </Select.Trigger>
                    <Select.Content>
                      {#each items as item (item.value)}
                        <Select.Item value={item.value} label={item.label}>
                          <span class="flex flex-col">
                            <span>{item.label}</span>
                            {#if item.value !== NONE}
                              <span class="text-xs text-muted-foreground">
                                {TAX_ROLES[item.value as TaxRole].hint}
                              </span>
                            {/if}
                          </span>
                        </Select.Item>
                      {/each}
                    </Select.Content>
                  </Select.Root>
                </li>
              {/each}
            </ul>
          </section>
        {/if}
      {/each}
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
