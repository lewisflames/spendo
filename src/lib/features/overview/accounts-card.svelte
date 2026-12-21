<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import Landmark from '@lucide/svelte/icons/landmark';
  import * as Card from '$lib/components/ui/card';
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
    cacheKey: () => 'accounts',
    fetch: fetchAccounts,
    label: 'We couldn’t load your accounts'
  });

  let sections = $derived(res.data ? balanceSections(res.data, ROWS) : []);
</script>

{#if res.error && !res.data}
  <ErrorCard message={res.error} onRetry={() => res.reload()} />
{:else}
  <Card.Root class="flex h-full flex-col gap-0 py-0">
    <IconCardHeader title="Accounts" class="py-3">
      {#snippet icon()}
        <Landmark aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
      {#snippet action()}
        <a
          href={resolve('/accounts')}
          class="inline-flex items-center gap-1 text-xs font-medium text-primary-text underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
        >
          All accounts
          <ArrowRight aria-hidden="true" class="size-3" />
        </a>
      {/snippet}
    </IconCardHeader>
    <Card.Content class="flex flex-1 flex-col justify-between p-3 text-sm">
      {#if !res.data}
        <div class="flex min-h-68 flex-1 flex-col divide-y divide-border-subtle" aria-hidden="true">
          {#each [0, 1] as section (section)}
            <div class="flex flex-col gap-1 py-2.5 first:pt-0 last:pb-0">
              <div class="flex items-baseline justify-between gap-3 px-2 py-0.5">
                <Skeleton class="h-3.5 w-16" />
                <Skeleton class="h-3.5 w-20" />
              </div>
              <div class="flex flex-col gap-0.5">
                {#each [0, 1, 2, 3] as row (row)}
                  <div class="flex items-baseline justify-between gap-3 px-2 py-1">
                    <Skeleton class="h-4 w-28" />
                    <Skeleton class="h-4 w-20" />
                  </div>
                {/each}
              </div>
            </div>
          {/each}
        </div>
      {:else if sections.length === 0}
        <p class="p-1 text-muted-foreground">
          No asset or liability accounts yet. Add your bank accounts and cards under Accounts.
        </p>
      {:else}
        <div class="flex flex-1 flex-col divide-y divide-border-subtle">
          {#each sections as section (section.category)}
            <section
              class="flex flex-col gap-1 py-2.5 first:pt-0 last:pb-0"
              aria-label={section.label}
            >
              <div
                class="flex items-baseline justify-between gap-3 px-2 py-0.5 text-xs font-semibold"
              >
                <span class="text-muted-foreground">{section.label}</span>
                <Amount units={section.total} weight="semibold" />
              </div>
              {#if section.rows.length === 0}
                <p class="px-2 text-xs text-muted-foreground">Nothing held here.</p>
              {:else}
                <ul class="flex flex-col gap-0.5">
                  {#each section.rows as row (row.node.guid)}
                    <li
                      class="flex items-baseline justify-between gap-3 rounded-md px-2 py-1 text-[13px] transition-colors hover:bg-muted/60"
                    >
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
                <p class="px-2 pt-0.5 text-xs text-muted-foreground">
                  And {plural(section.more, 'more account')}
                </p>
              {/if}
            </section>
          {/each}
        </div>
      {/if}
    </Card.Content>
  </Card.Root>
{/if}
