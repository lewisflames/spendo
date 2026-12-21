<script lang="ts">
  import * as Card from '$lib/components/ui/card';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import { cn } from '$lib/utils';

  let {
    withFilters = false,
    filterCount = 6,
    withLegend = false,
    class: className = ''
  }: {
    withFilters?: boolean;
    filterCount?: number;
    withLegend?: boolean;
    class?: string;
  } = $props();
</script>

<Card.Root class={cn('flex flex-col justify-between', className)}>
  <Card.Header>
    <div class="flex flex-col gap-3 @xl:flex-row @xl:items-start @xl:justify-between @xl:gap-4">
      <div class="flex min-w-0 flex-col gap-1">
        <Skeleton class="h-5 w-40" />
        <Skeleton class="h-4 w-56" />
      </div>
      {#if withFilters}
        <div class="flex flex-wrap gap-1">
          {#each Array(filterCount) as _, i (i)}
            <Skeleton class="h-6 w-9" />
          {/each}
        </div>
      {/if}
    </div>
  </Card.Header>
  <Card.Content class={withLegend ? 'flex flex-1 flex-col justify-between gap-3' : undefined}>
    <Skeleton class={withLegend ? 'h-52 w-full' : 'h-64 w-full'} />
    {#if withLegend}
      <div class="grid grid-cols-2 gap-x-3 gap-y-1 border-t border-border-subtle pt-2.5">
        {#each [0, 1, 2, 3, 4, 5] as i (i)}
          <div class="flex items-center justify-between gap-1.5">
            <Skeleton class="h-4 w-20" />
            <Skeleton class="h-4 w-9" />
          </div>
        {/each}
      </div>
    {/if}
  </Card.Content>
</Card.Root>
