<script lang="ts">
  import { KPI_GRID } from '$lib/components/shared/kpi-grid';
  import KpiCard from '$lib/components/shared/kpi-card.svelte';
  import {
    formatSessionCurrency as fmt,
    formatCurrency,
    clampZero
  } from '$lib/utils/format.svelte';
  import type { BudgetYearSummary } from '$lib/tauri';
  import { fromUnits, type Units } from '$lib/utils/units';

  let {
    summary,
    annualTarget,
    currency
  }: {
    summary: BudgetYearSummary;
    annualTarget: Units;
    currency: string;
  } = $props();

  let carry = $derived(fromUnits(summary.rolloverBalance));
  let remaining = $derived(fromUnits(summary.remaining));
</script>

<!-- Yearly summary -->
<div class={KPI_GRID[4]}>
  <KpiCard title="Annual target" value={fmt(clampZero(fromUnits(annualTarget)))} />
  <KpiCard
    title="Carry-in (Jan 1)"
    tone="result"
    result={carry}
    format={(n) => formatCurrency(n, currency)}
  />
  <KpiCard title="Spent (YTD)" value={fmt(clampZero(fromUnits(summary.actualAmount)))} />
  <KpiCard
    title="Remaining"
    tone="result"
    result={remaining}
    format={(n) => formatCurrency(n, currency)}
  />
</div>
