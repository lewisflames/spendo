<script lang="ts">
  import { cn, type WithElementRef } from '$lib/utils.js';
  import type { HTMLAttributes } from 'svelte/elements';

  let {
    ref = $bindable(null),
    class: className,
    children,
    ...restProps
  }: WithElementRef<HTMLAttributes<HTMLTableSectionElement>> = $props();
</script>

<thead
  bind:this={ref}
  data-slot="table-header"
  class={cn(
    'sticky top-0 z-10 bg-muted/65 [&_tr]:border-b [&_tr]:border-border [&_tr]:hover:bg-transparent',
    className
  )}
  {...restProps}
>
  {@render children?.()}
</thead>
