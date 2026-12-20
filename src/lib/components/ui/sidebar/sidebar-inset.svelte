<script lang="ts">
  import { cn, type WithElementRef } from '$lib/utils.js';
  import type { HTMLAttributes } from 'svelte/elements';

  let {
    ref = $bindable(null),
    class: className,
    children,
    ...restProps
  }: WithElementRef<HTMLAttributes<HTMLElement>> = $props();
</script>

<div
  bind:this={ref}
  data-slot="sidebar-inset"
  class={cn(
    'relative flex min-h-0 w-full flex-1 flex-col overflow-hidden bg-background peer-data-[variant=inset]:mr-2 peer-data-[variant=inset]:mb-2 peer-data-[variant=inset]:rounded-xl peer-data-[variant=inset]:border peer-data-[variant=inset]:border-border peer-data-[variant=inset]:shadow-[0_1px_2px_oklch(0.18_0.02_260/0.06),0_6px_20px_oklch(0.18_0.02_260/0.04)] dark:peer-data-[variant=inset]:shadow-[inset_0_1px_0_oklch(1_0_0/0.06),0_10px_28px_oklch(0_0_0/0.42)] print:m-0 print:overflow-visible print:rounded-none print:border-0 print:shadow-none',
    className
  )}
  {...restProps}
>
  {@render children?.()}
</div>
