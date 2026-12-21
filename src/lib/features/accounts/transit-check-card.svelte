<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import { Button } from '$lib/components/ui/button';
  import * as Card from '$lib/components/ui/card';
  import * as Table from '$lib/components/ui/table';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import NavRow from '$lib/components/shared/nav-row.svelte';
  import Amount from '$lib/components/shared/amount.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import { fetchTransitCheck } from '$lib/tauri';
  import { dbSession } from '$lib/stores/db.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { formatDate, plural } from '$lib/utils/format.svelte';
  import { ZERO_UNITS } from '$lib/utils/units';
  import { openTransaction } from '$lib/utils/navigation';

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'transit-check',
    fetch: fetchTransitCheck,
    label: 'We couldn’t check this account’s transfers'
  });

  let legs = $derived(res.data?.openLegs ?? []);

  const TABLE_ID = 'unmatched-transfer-legs';
  let expanded = $state(false);
</script>

<!-- One line until asked: the register below is what this page is for. -->
<Card.Root class="gap-0 py-0">
  <div class="flex min-h-14 flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3 text-sm">
    <ArrowLeftRight aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
    <h2 class="font-medium">Unmatched transfers</h2>
    {#if res.error && !res.data}
      <span class="text-muted-foreground">We couldn’t check them</span>
    {:else if res.loading && !res.data}
      <Skeleton class="h-4 w-48" />
    {:else if legs.length === 0}
      <span class="text-muted-foreground">Every transfer here has both sides. Nice and tidy.</span>
    {:else}
      <span class="text-muted-foreground">
        {plural(legs.length, 'open leg')} ·
        <Amount units={res.data?.openTotal ?? ZERO_UNITS} /> waiting for the other side
      </span>
      <Button
        variant="ghost"
        size="sm"
        class="ml-auto"
        aria-label={expanded ? 'Hide open legs' : 'Show open legs'}
        aria-expanded={expanded}
        aria-controls={TABLE_ID}
        onclick={() => (expanded = !expanded)}
      >
        {expanded ? 'Hide' : 'Show'}
        <ChevronDown
          aria-hidden="true"
          class="size-4 transition-transform {expanded ? 'rotate-180' : ''}"
        />
      </Button>
    {/if}
  </div>
  {#if res.error}
    <div class="px-4 pb-3">
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    </div>
  {/if}
  {#if expanded && legs.length > 0}
    <div id={TABLE_ID} class="border-t border-border-subtle px-4 pb-3">
      <p class="pt-3 text-xs text-muted-foreground">
        Legs with no opposite amount within 14 days, oldest first
      </p>
      <Table.Root>
        <Table.Header>
          <Table.Row>
            <Table.Head>Date</Table.Head>
            <Table.Head>Description</Table.Head>
            <Table.Head>Other side</Table.Head>
            <Table.Head class="text-right">Open for</Table.Head>
            <Table.Head class="text-right">Amount</Table.Head>
          </Table.Row>
        </Table.Header>
        <Table.Body>
          {#each legs as leg (leg.txGuid)}
            <NavRow onNavigate={() => void openTransaction(leg.txGuid)}>
              <Table.Cell class="whitespace-nowrap tabular-nums">
                {formatDate(leg.postDate)}
              </Table.Cell>
              <Table.Cell>
                <a
                  href={resolve('/transactions/[guid]', { guid: leg.txGuid })}
                  class="hover:underline"
                >
                  {leg.description || 'No description'}
                </a>
              </Table.Cell>
              <Table.Cell>
                {#if leg.counterAccount}{leg.counterAccount}{:else}<EmptyValue />{/if}
              </Table.Cell>
              <Table.Cell class="text-right whitespace-nowrap tabular-nums">
                {plural(leg.daysOpen, 'day')}
              </Table.Cell>
              <Table.Cell class="text-right"><Amount units={leg.amount} /></Table.Cell>
            </NavRow>
          {/each}
        </Table.Body>
      </Table.Root>
    </div>
  {/if}
</Card.Root>
