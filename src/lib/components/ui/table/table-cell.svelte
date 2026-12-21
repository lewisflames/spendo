<script lang="ts">
  import { cn, type WithElementRef } from '$lib/utils.js';
  import type { HTMLTdAttributes } from 'svelte/elements';

  const BASE_CLASS =
    'px-2 py-(--row-py) align-middle whitespace-nowrap [&:has([role=checkbox])]:pr-0';

  let {
    ref = $bindable(null),
    class: className,
    children,
    ...restProps
  }: WithElementRef<HTMLTdAttributes> = $props();
</script>

<td
  bind:this={ref}
  data-slot="table-cell"
  class={className ? cn(BASE_CLASS, className) : BASE_CLASS}
  {...restProps}
>
  {@render children?.()}
</td>
