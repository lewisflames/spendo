<script lang="ts">
  import WriteButton from '$lib/components/shared/write-button.svelte';
  import { bookWritable } from '$lib/features/book/read-only';
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
  import { Badge } from '$lib/components/ui/badge';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import ImportRuleDialog from './import-rule-dialog.svelte';
  import {
    deleteImportRule,
    fetchAccounts,
    fetchImportRules,
    moveImportRule,
    type ImportRule
  } from '$lib/tauri';
  import AccountLabel from '$lib/features/accounts/account-label.svelte';
  import { flattenAccountsForPicker } from '$lib/features/accounts/account-picker-utils';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { errMsg } from '$lib/utils/error';
  import { plural } from '$lib/utils/format.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import { ArrowDown, ArrowUp, ListFilter, Pencil, Plus, Trash2 } from '@lucide/svelte';

  const rulesRes = useAsyncData({
    enabled: () => true,
    fetch: fetchImportRules,
    label: 'We couldn’t load your import rules'
  });

  const accountsRes = useAsyncData({
    enabled: () => true,
    fetch: fetchAccounts,
    label: 'We couldn’t load your accounts'
  });

  // Rules live in the book: a read-only one lists them without the edits.
  const writable = $derived(bookWritable());
  const rules = $derived(rulesRes.data ?? []);
  const pickerOptions = $derived(
    flattenAccountsForPicker(accountsRes.data?.trees, { hidePlaceholders: true })
  );

  let dialogOpen = $state(false);
  let editingRule = $state<ImportRule | null>(null);
  let movingId = $state<number | null>(null);
  let deletingId = $state<number | null>(null);
  let confirmDeleteId = $state<number | null>(null);

  function openCreate() {
    editingRule = null;
    dialogOpen = true;
  }

  function openEdit(rule: ImportRule) {
    editingRule = rule;
    dialogOpen = true;
  }

  async function moveRule(index: number, direction: -1 | 1) {
    if (movingId !== null || deletingId !== null) return;
    const current = rules[index];
    const adjacent = rules[index + direction];
    if (!current || !adjacent) return;
    movingId = current.id;
    try {
      // One transactional backend swap: a half-applied pair can no longer
      // leave both rules at the same priority.
      await moveImportRule(current.id, direction);
      rulesRes.reload();
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t reorder your rules'));
    } finally {
      movingId = null;
    }
  }

  async function handleDelete(rule: ImportRule) {
    if (deletingId !== null) return;
    if (confirmDeleteId !== rule.id) {
      confirmDeleteId = rule.id;
      return;
    }
    deletingId = rule.id;
    try {
      await deleteImportRule(rule.id);
      confirmDeleteId = null;
      rulesRes.reload();
      toast.success('Import rule deleted');
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t delete this rule'));
    } finally {
      deletingId = null;
    }
  }
</script>

<Card.Root>
  <IconCardHeader
    title="Import rules"
    description="When a row’s description matches a rule, it goes straight to that category. Otherwise it falls back to the mapping step’s account."
  >
    {#snippet icon()}
      <ListFilter aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </IconCardHeader>
  <Card.Content class="flex flex-col gap-3">
    <div class="flex items-center justify-between gap-3">
      <p class="text-xs text-muted-foreground">
        {#if rules.length > 0}
          {plural(rules.length, 'rule')}
        {:else}
          Nothing yet
        {/if}
      </p>
      <WriteButton variant="outline" size="sm" onclick={openCreate}>
        <Plus aria-hidden="true" class="size-4" />
        Add rule
      </WriteButton>
    </div>

    {#if accountsRes.error}
      <ErrorCard message={accountsRes.error} onRetry={() => accountsRes.reload()} />
    {/if}

    {#if rulesRes.loading && !rulesRes.data}
      <p class="py-2 text-sm text-muted-foreground">Finding your rules…</p>
    {:else if rulesRes.error}
      <ErrorCard message={rulesRes.error} onRetry={() => rulesRes.reload()} />
    {:else if rules.length > 0}
      <ul class="flex flex-col gap-1.5">
        {#each rules as rule, i (rule.id)}
          <li class="flex items-center gap-2 rounded-lg border px-3 py-2">
            <span
              class="min-w-0 flex-1 truncate text-sm font-medium"
              {@attach tooltip(rule.pattern, { truncated: true })}
            >
              {rule.pattern}
            </span>
            <Badge variant="outline" class="shrink-0">
              {rule.matchType === 'equals' ? 'Exact match' : 'Contains'}
            </Badge>
            <span class="max-w-40 min-w-0 text-sm">
              <AccountLabel
                name={rule.accountName}
                description={rule.accountDescription}
                code={rule.accountCode}
              />
            </span>
            {#if writable}
              <div class="flex shrink-0 items-center gap-0.5">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="Move rule up"
                  {@attach tooltip('Move up')}
                  disabled={i === 0 || movingId !== null || deletingId !== null}
                  onclick={() => void moveRule(i, -1)}
                >
                  <ArrowUp aria-hidden="true" class="size-4" />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="Move rule down"
                  {@attach tooltip('Move down')}
                  disabled={i === rules.length - 1 || movingId !== null || deletingId !== null}
                  onclick={() => void moveRule(i, 1)}
                >
                  <ArrowDown aria-hidden="true" class="size-4" />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="Edit import rule"
                  {@attach tooltip('Edit')}
                  disabled={deletingId !== null}
                  onclick={() => openEdit(rule)}
                >
                  <Pencil aria-hidden="true" class="size-4" />
                </Button>
                {#if confirmDeleteId === rule.id}
                  <Button
                    variant="destructive"
                    size="sm"
                    onclick={() => void handleDelete(rule)}
                    disabled={deletingId !== null}
                  >
                    {deletingId === rule.id ? 'Deleting…' : 'Confirm delete'}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onclick={() => (confirmDeleteId = null)}
                    disabled={deletingId !== null}
                  >
                    Cancel
                  </Button>
                {:else}
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    class="text-destructive hover:text-destructive"
                    aria-label="Delete import rule"
                    {@attach tooltip('Delete')}
                    disabled={deletingId !== null}
                    onclick={() => void handleDelete(rule)}
                  >
                    <Trash2 aria-hidden="true" class="size-4" />
                  </Button>
                {/if}
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {:else}
      <EmptyState
        title="No import rules"
        description="Tell Spendo where to file rows whose description matches some text."
      >
        {#snippet icon()}
          <ListFilter aria-hidden="true" class="text-muted-foreground" />
        {/snippet}
      </EmptyState>
    {/if}
  </Card.Content>
</Card.Root>

<ImportRuleDialog
  bind:open={dialogOpen}
  options={pickerOptions}
  rule={editingRule}
  nextPriority={rules.reduce((max, rule) => Math.max(max, rule.priority), 0) + 1}
  onSaved={() => rulesRes.reload()}
/>
