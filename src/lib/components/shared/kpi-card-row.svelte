<script lang="ts">
  import type { Snippet } from 'svelte';
  import KpiCard from './kpi-card.svelte';
  import { KPI_GRID, type KpiGridCount } from './kpi-grid';

  let { count = 3, children }: { count?: KpiGridCount; children?: Snippet } = $props();
</script>

<div class={KPI_GRID[count]}>
  {#if children}
    {@render children()}
  {:else}
    {#each Array(count) as _, i (i)}
      <KpiCard loading />
    {/each}
  {/if}
</div>
