<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import Landmark from '@lucide/svelte/icons/landmark';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import Amount from '$lib/components/shared/amount.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { fetchAccounts } from '$lib/tauri';
  import { plural } from '$lib/utils/format.svelte';
  import { balanceSections } from './overview-utils';

  /** Accounts listed per section; the rest are counted. */
  const ROWS = 5;

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: fetchAccounts,
    label: 'We couldn’t load your accounts'
  });

  let sections = $derived(res.data ? balanceSections(res.data, ROWS) : []);
</script>

{#if res.error && !res.data}
  <ErrorCard message={res.error} onRetry={() => res.reload()} />
{:else}
  <Card.Root>
    <IconCardHeader title="Accounts">
      {#snippet icon()}
        <Landmark aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
      {#snippet action()}
        <Button
          variant="ghost"
          size="sm"
          class="text-muted-foreground hover:text-foreground"
          href={resolve('/accounts')}
        >
          All accounts
          <ArrowRight aria-hidden="true" class="size-3.5" />
        </Button>
      {/snippet}
    </IconCardHeader>
    <Card.Content class="flex flex-col gap-3 text-sm">
      {#if !res.data}
        {#each [0, 1] as section (section)}
          <div class="flex flex-col gap-2" aria-hidden="true">
            <Skeleton class="h-4 w-24" />
            {#each [0, 1, 2] as row (row)}
              <Skeleton class="h-4 w-full" />
            {/each}
          </div>
        {/each}
      {:else if sections.length === 0}
        <p class="text-muted-foreground">
          No asset or liability accounts yet. Add your bank accounts and cards under Accounts.
        </p>
      {:else}
        {#each sections as section (section.category)}
          <section
            class="flex flex-col gap-2 border-t border-border/60 pt-3 first:border-t-0 first:pt-0"
            aria-label={section.label}
          >
            <div class="flex items-baseline justify-between gap-3 font-medium">
              <span>{section.label}</span>
              <Amount units={section.total} weight="semibold" />
            </div>
            {#if section.rows.length === 0}
              <p class="text-muted-foreground">Nothing held here.</p>
            {:else}
              <ul class="flex flex-col gap-1.5 border-l border-border/70 pl-2.5">
                {#each section.rows as row (row.node.guid)}
                  <li class="flex items-baseline justify-between gap-3">
                    <a
                      href={resolve('/accounts/[guid]', { guid: row.node.guid })}
                      class="min-w-0 truncate underline-offset-2 hover:underline focus-visible:underline"
                      >{row.node.name}</a
                    >
                    <Amount units={row.total} />
                  </li>
                {/each}
              </ul>
            {/if}
            {#if section.more > 0}
              <p class="text-xs text-muted-foreground">
                And {plural(section.more, 'more account')}
              </p>
            {/if}
          </section>
        {/each}
      {/if}
    </Card.Content>
  </Card.Root>
{/if}
