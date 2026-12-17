<script lang="ts">
  import KpiCard from './kpi-card.svelte';
  import { KPI_GRID, type KpiGridCount } from './kpi-grid';

  let { count = 3 }: { count?: KpiGridCount } = $props();
</script>

<div class={KPI_GRID[count]}>
  {#each Array(count) as _, i (i)}
    <KpiCard loading />
  {/each}
</div>
