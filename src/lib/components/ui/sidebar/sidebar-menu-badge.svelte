<script lang="ts">
  import type { HTMLAttributes } from 'svelte/elements';
  import { cn, type WithElementRef } from '$lib/utils.js';

  let {
    ref = $bindable(null),
    class: className,
    children,
    ...restProps
  }: WithElementRef<HTMLAttributes<HTMLSpanElement>> = $props();
</script>

<span
  bind:this={ref}
  data-slot="sidebar-menu-badge"
  data-sidebar="menu-badge"
  class={cn(
    'pointer-events-none absolute top-1/2 right-1.5 flex h-4.5 min-w-5 -translate-y-1/2 items-center justify-center rounded-md border border-border-subtle bg-muted px-1.5 font-mono text-[11px] leading-none font-medium text-sidebar-foreground tabular-nums select-none group-data-[collapsible=icon]:hidden peer-data-[active=true]/menu-button:border-border-subtle peer-data-[active=true]/menu-button:bg-card peer-data-[active=true]/menu-button:text-primary-text',
    className
  )}
  {...restProps}
>
  {@render children?.()}
</span>
