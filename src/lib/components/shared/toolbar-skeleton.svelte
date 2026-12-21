<script lang="ts">
  import { Skeleton } from '$lib/components/ui/skeleton';

  let {
    withAction = true,
    class: className = ''
  }: {
    withAction?: boolean;
    class?: string;
  } = $props();
</script>

<div class="flex flex-wrap items-center justify-between gap-2 {className}">
  <Skeleton class="h-8 w-full max-w-xs" />
  {#if withAction}
    <div class="flex items-center gap-2">
      <Skeleton class="h-8 w-28" />
    </div>
  {/if}
</div>
