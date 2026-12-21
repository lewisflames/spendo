<script lang="ts" module>
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- static locale-keyed cache, never mutated reactively
  const monthShortNamesCache = new Map<string, readonly string[]>();

  function getCachedMonthShortNames(locale: string): readonly string[] {
    let cached = monthShortNamesCache.get(locale);
    if (!cached) {
      const fmt = new Intl.DateTimeFormat(locale, { month: 'short' });
      cached = Array.from({ length: 12 }, (_, i) => fmt.format(new Date(2000, i, 1)));
      monthShortNamesCache.set(locale, cached);
    }
    return cached;
  }
</script>

<script lang="ts">
  import { dbSession } from '$lib/stores/db.svelte';
  import { appSettings } from '$lib/stores/settings.svelte';
  import { fetchTransactionHeatmap } from '$lib/tauri';
  import type { Filters, HeatmapPoint } from '$lib/tauri';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { formatDate, parseLocalDate, plural } from '$lib/utils/format.svelte';
  import * as Card from '$lib/components/ui/card';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import ErrorCard from '$lib/components/shared/error-card.svelte';

  const MAX_WEEKS = 53;
  const MAX_DAYS = MAX_WEEKS * 7;

  let {
    filters,
    id = undefined
  }: {
    filters: Filters;
    id?: string;
  } = $props();

  // Mount the grid only once the browser is idle (or after two frames):
  // this keeps route navigation snappy by letting the ledger table win the
  // initial backend + render race. The card shell + skeleton paint immediately.
  let mounted = $state(false);

  $effect(() => {
    if (!dbSession.value) {
      mounted = false;
      return;
    }
    let cancelled = false;
    const show = () => {
      if (!cancelled) mounted = true;
    };
    const w = window as Window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
      cancelIdleCallback?: (id: number) => void;
    };
    let idleId: number | undefined;
    let raf = 0;
    if (typeof w.requestIdleCallback === 'function') {
      idleId = w.requestIdleCallback(show, { timeout: 800 });
    } else {
      raf = requestAnimationFrame(() => {
        raf = requestAnimationFrame(show);
      });
    }
    return () => {
      cancelled = true;
      if (idleId !== undefined) w.cancelIdleCallback?.(idleId);
      cancelAnimationFrame(raf);
    };
  });

  // Debounce filter commits independently of the ledger table (which uses a
  // shorter debounce): the heatmap is a full-scan GROUP BY, so typing must
  // not remount the grid at table frequency. The first commit is synchronous
  // so the initial fetch is not delayed. `lastKey` is plain (untracked) so
  // the effect only re-runs on filter changes, never on its own commits.
  let debouncedFilters = $state<Filters>({});
  let filtersCommitted = false;
  let lastKey = '';

  $effect(() => {
    const snapshot: Filters = {
      ...(filters.search ? { search: filters.search } : {}),
      ...(filters.dateFrom ? { dateFrom: filters.dateFrom } : {}),
      ...(filters.dateTo ? { dateTo: filters.dateTo } : {}),
      ...(filters.tagGuid ? { tagGuid: filters.tagGuid } : {}),
      ...(filters.payeeGuid ? { payeeGuid: filters.payeeGuid } : {}),
      ...(filters.accountGuid ? { accountGuid: filters.accountGuid } : {}),
      ...(filters.categoryGuid ? { categoryGuid: filters.categoryGuid } : {})
    };
    const key = JSON.stringify(snapshot);
    if (!filtersCommitted) {
      filtersCommitted = true;
      lastKey = key;
      debouncedFilters = snapshot;
      return;
    }
    if (key === lastKey) return;
    const timer = setTimeout(() => {
      lastKey = key;
      debouncedFilters = snapshot;
    }, 500);
    return () => clearTimeout(timer);
  });

  const res = useAsyncData({
    enabled: () => !!dbSession.value && mounted,
    // Reads `debouncedFilters`, so changing a filter refetches (debounced).
    fetch: () => fetchTransactionHeatmap(debouncedFilters),
    label: 'We couldn’t load recent activity'
  });

  // Backend dates are already `YYYY-MM-DD`, matching the grid keys below, so
  // no date parsing is needed for the counts lookup.
  let counts = $derived(new Map((res.data ?? []).map((p: HeatmapPoint) => [p.date, p.count])));

  // Week-grid bounds: the date filters when set, else the current year
  // (Jan 1 → Dec 31, so the grid extends past today). Multi-year filters are
  // capped to the latest 53 weeks so the grid never renders thousands of cells.
  // `end` is exclusive, so the last day keeps its cell.
  let range = $derived.by(() => {
    const year = new Date().getFullYear();
    const rawStart = debouncedFilters.dateFrom
      ? parseLocalDate(debouncedFilters.dateFrom)
      : new Date(year, 0, 1);
    const lastDay = debouncedFilters.dateTo
      ? parseLocalDate(debouncedFilters.dateTo)
      : new Date(year, 11, 31);
    const end = new Date(lastDay.getFullYear(), lastDay.getMonth(), lastDay.getDate() + 1);
    if (rawStart.getTime() > lastDay.getTime()) {
      return { start: rawStart, end, empty: true, capped: false };
    }
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local scratch date
    const earliestAllowed = new Date(lastDay);
    earliestAllowed.setDate(earliestAllowed.getDate() - (MAX_DAYS - 1));
    const capped = rawStart.getTime() < earliestAllowed.getTime();
    if (!capped) {
      return { start: rawStart, end, empty: false, capped: false };
    }
    // Align capped ranges to the Sunday of the (MAX_WEEKS - 1)th week before
    // `lastDay`'s week so the grid renders exactly `MAX_WEEKS` columns with
    // intact first-column month labels, while an uncapped single year (even a
    // 54-week leap year) never silently drops its first week.
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local scratch date
    const earliestWeekStart = new Date(lastDay);
    earliestWeekStart.setDate(
      earliestWeekStart.getDate() - earliestWeekStart.getDay() - (MAX_WEEKS - 1) * 7
    );
    return { start: earliestWeekStart, end, empty: false, capped: true };
  });

  // Intensity ramp from the accent chart color, tinted against the page
  // background so every level stays visibly colored in both themes.
  // Thresholds mirror the previous threshold scale domain [1, 2, 4]: a day
  // with 1 transaction takes the second ramp step, 2–3 the third, 4+ the
  // full color. Days without transactions keep a neutral placeholder cell,
  // so the grid reads as a full calendar.
  const CELL_RAMP = [
    'color-mix(in srgb, var(--color-chart-1) 25%, var(--color-background))',
    'color-mix(in srgb, var(--color-chart-1) 50%, var(--color-background))',
    'color-mix(in srgb, var(--color-chart-1) 75%, var(--color-background))',
    'var(--color-chart-1)'
  ];
  const EMPTY_CELL = 'color-mix(in srgb, var(--color-foreground) 12%, var(--color-background))';

  function toKey(d: Date): string {
    const m = `${d.getMonth() + 1}`.padStart(2, '0');
    const day = `${d.getDate()}`.padStart(2, '0');
    return `${d.getFullYear()}-${m}-${day}`;
  }

  function colorFor(count: number | null): string {
    if (count == null) return EMPTY_CELL;
    if (count >= 4) return CELL_RAMP[3];
    if (count >= 2) return CELL_RAMP[2];
    return CELL_RAMP[1];
  }

  interface DayCell {
    key: string;
    background: string;
    /** Padding days outside the selected range render dimmed. */
    dimmed: boolean;
  }

  interface WeekColumn {
    key: string;
    /** Short month name when the column enters a new month, else blank. */
    label: string;
    days: DayCell[];
  }

  // Sunday-start week columns (matching d3 `timeWeek`), padded to full weeks
  // so every column has 7 cells. Plain date arithmetic — no chart library.
  let columns = $derived.by((): WeekColumn[] => {
    const { start, end, empty } = range;
    if (empty) return [];
    const monthNames = getCachedMonthShortNames(appSettings.value.locale);
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local scratch cursor, not reactive state
    const gridStart = new Date(start);
    gridStart.setDate(gridStart.getDate() - gridStart.getDay());
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local scratch cursor, not reactive state
    const lastDay = new Date(end);
    lastDay.setDate(lastDay.getDate() - 1);
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local scratch cursor, not reactive state
    const gridEnd = new Date(lastDay);
    gridEnd.setDate(gridEnd.getDate() + (6 - gridEnd.getDay()) + 1);

    const weekCols: WeekColumn[] = [];
    let current: DayCell[] = [];
    let prevMonth = -1;
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local scratch cursor, not reactive state
    const cursor = new Date(gridStart);
    while (cursor.getTime() < gridEnd.getTime()) {
      const inRange = cursor.getTime() >= start.getTime() && cursor.getTime() < end.getTime();
      const key = toKey(cursor);
      const count = inRange ? (counts.get(key) ?? null) : null;
      current.push({
        key,
        background: colorFor(count),
        dimmed: !inRange
      });
      if (current.length === 7) {
        const firstInRange = current.find((d) => !d.dimmed);
        const month = firstInRange ? Number(firstInRange.key.slice(5, 7)) : prevMonth;
        const label = firstInRange && month !== prevMonth ? (monthNames[month - 1] ?? '') : '';
        if (firstInRange) prevMonth = month;
        weekCols.push({ key: current[0].key, label, days: current });
        current = [];
      }
      cursor.setDate(cursor.getDate() + 1);
    }
    return weekCols;
  });

  // Strip-width cap (previous chart’s 35px cell cap + 2px gap): fluid columns
  // never grow past this and center instead. Pure column count — no DOM
  // measurement, so nothing re-renders on window resize.
  let stripMaxWidth = $derived(columns.length * 37);

  // Compute day tooltip text lazily on pointer hover instead of formatting
  // 371+ dates and attaching 371+ tooltip bindings up front.
  let hovered = $state<{
    key: string;
    inRange: boolean;
    x: number;
    y: number;
    below: boolean;
  } | null>(null);

  let hoverText = $derived.by(() => {
    if (!hovered) return '';
    if (!hovered.inRange) return formatDate(hovered.key);
    return `${formatDate(hovered.key)}: ${plural(counts.get(hovered.key) ?? 0, 'transaction')}`;
  });

  function handleGridPointerOver(e: PointerEvent) {
    const cell = (e.target as HTMLElement | null)?.closest<HTMLElement>('[data-day]');
    if (!cell?.dataset.day) {
      hovered = null;
      return;
    }
    const key = cell.dataset.day;
    if (hovered?.key === key) return;
    const rect = cell.getBoundingClientRect();
    const below = rect.top < 40;
    hovered = {
      key,
      inRange: cell.hasAttribute('data-in-range'),
      x: Math.min(Math.max(8, rect.left + rect.width / 2), window.innerWidth - 8),
      y: below ? rect.bottom + 6 : rect.top - 6,
      below
    };
  }

  function clearHover() {
    hovered = null;
  }

  $effect(() => {
    if (!hovered) return;
    window.addEventListener('scroll', clearHover, { capture: true, passive: true });
    return () => window.removeEventListener('scroll', clearHover, { capture: true });
  });
</script>

<Card.Root {id} class="gap-0 py-0">
  <div
    class="flex flex-wrap items-baseline justify-between gap-2 border-b border-border-subtle px-4 py-2.5"
  >
    <h2 class="text-xs font-semibold tracking-tight">Daily activity</h2>
    <p class="text-xs text-muted-foreground">
      How busy each day was{#if range.capped}
        · Latest {MAX_WEEKS} weeks{/if}
    </p>
  </div>
  <Card.Content class="p-4">
    {#if !mounted || (res.loading && columns.length === 0 && !res.error)}
      <Skeleton class="h-36 w-full" />
    {:else if res.error && columns.length === 0}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {:else if range.empty}
      <div
        class="flex min-h-36 items-center justify-center py-6 text-center text-sm text-muted-foreground"
      >
        Quiet around here. Nothing in this stretch.
      </div>
    {:else}
      {#if res.error}
        <div class="mb-3">
          <ErrorCard message={res.error} onRetry={() => res.reload()} />
        </div>
      {/if}
      <div
        class="mx-auto w-full transition-opacity {res.loading
          ? 'pointer-events-none opacity-50'
          : ''}"
        style={`max-width: ${stripMaxWidth}px;`}
      >
        <div
          role="img"
          aria-label="Number of transactions per day"
          class="flex gap-0.5"
          onpointerover={handleGridPointerOver}
          onpointerleave={clearHover}
        >
          {#each columns as week (week.key)}
            <div class="flex min-w-0 flex-1 flex-col gap-0.5">
              <div
                class="h-4 font-mono text-[10px] leading-4 text-muted-foreground"
                aria-hidden="true"
              >
                {week.label}
              </div>
              {#each week.days as day (day.key)}
                <div
                  data-day={day.key}
                  data-in-range={day.dimmed ? undefined : ''}
                  class="aspect-square w-full rounded-[3px] border border-foreground/10 {day.dimmed
                    ? 'opacity-40'
                    : ''}"
                  style={`background: ${day.background};`}
                ></div>
              {/each}
            </div>
          {/each}
        </div>
      </div>
      {#if hovered}
        <div
          role="tooltip"
          class="pointer-events-none fixed z-50 max-w-xs -translate-x-1/2 rounded-md bg-foreground px-3 py-1.5 text-xs whitespace-nowrap text-background shadow-sm {hovered.below
            ? ''
            : '-translate-y-full'}"
          style:left="{hovered.x}px"
          style:top="{hovered.y}px"
        >
          {hoverText}
        </div>
      {/if}
      <div
        class="mt-3 flex items-center justify-end gap-1 text-[10px] text-muted-foreground"
        aria-hidden="true"
      >
        <span>Less</span>
        {#each CELL_RAMP as color (color)}
          <span
            class="size-3 rounded-[3px] border border-foreground/10"
            style={`background: ${color};`}
          ></span>
        {/each}
        <span>More</span>
      </div>
    {/if}
  </Card.Content>
</Card.Root>
