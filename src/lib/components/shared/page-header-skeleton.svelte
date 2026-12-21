<script lang="ts">
  import { getContext } from 'svelte';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import { PAGE_HEADER_HOST_KEY } from '$lib/components/layout/page-header.svelte';
  import { cn } from '$lib/utils';

  let { actions = true }: { actions?: boolean } = $props();

  const getHost = getContext<(() => HTMLElement | null) | undefined>(PAGE_HEADER_HOST_KEY);
  let headerEl = $state<HTMLDivElement | null>(null);

  $effect.pre(() => {
    const host = getHost?.();
    const el = headerEl;
    if (!host || !el) return;
    host.appendChild(el);
    return () => {
      el.remove();
    };
  });
</script>

<div
  bind:this={headerEl}
  data-slot="page-header"
  class={cn(
    !getHost &&
      'sticky top-0 z-20 shrink-0 border-b border-border bg-card/95 backdrop-blur-xs print:static print:border-b-0 print:bg-transparent print:backdrop-blur-none'
  )}
>
  <div
    class="@container mx-auto flex min-h-12 w-full max-w-7xl flex-wrap items-center justify-between gap-x-4 gap-y-1.5 px-(--page-padding) py-2"
  >
    <div class="flex min-w-0 flex-1 flex-col gap-0.5 @2xl:flex-row @2xl:items-center @2xl:gap-2.5">
      <Skeleton class="h-5 w-40" />
      <span aria-hidden="true" class="hidden h-3.5 w-px shrink-0 bg-border @2xl:block"></span>
      <Skeleton class="h-4 w-56" />
    </div>
    {#if actions}
      <div class="ml-auto flex shrink-0 items-center gap-2">
        <Skeleton class="h-8 w-24" />
      </div>
    {/if}
  </div>
</div>
