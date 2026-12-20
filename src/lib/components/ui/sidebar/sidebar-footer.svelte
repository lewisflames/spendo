<script lang="ts">
  import type { HTMLAttributes } from 'svelte/elements';
  import { cn, type WithElementRef } from '$lib/utils.js';

  let {
    ref = $bindable(null),
    class: className,
    children,
    ...restProps
  }: WithElementRef<HTMLAttributes<HTMLElement>> = $props();
</script>

<div
  bind:this={ref}
  data-slot="sidebar-footer"
  data-sidebar="footer"
  class={cn(
    'flex shrink-0 flex-col gap-1 border-t border-border-subtle px-2 pt-1.5 pb-2',
    className
  )}
  {...restProps}
>
  {@render children?.()}
</div>
