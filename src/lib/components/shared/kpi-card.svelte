<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import { cn } from '$lib/utils';
  import {
    clampZero,
    EMPTY_DASH,
    fmtPct,
    formatSessionCurrency,
    resultColor,
    withSign
  } from '$lib/utils/format.svelte';
  import type { Decimal } from '$lib/utils/units';
  import type { KpiChange } from '$lib/utils/kpi-change';
  import type { Snippet } from 'svelte';

  /**
   * What the number means, which decides its colour (never a free-form class):
   * - `neutral`: balances, totals, income, spending. Shows `value` uncoloured.
   * - `result`: net income, a gain or loss, a variance. Shows `result` through
   *   `format`, signed and tinted by its sign (zero neutral, `null` a muted dash).
   * - `status`: a difference that should settle at zero (reconcile). Shows
   *   `value`, success when `settled`, a warning when not, uncoloured when `null`.
   */
  type KpiTone = 'neutral' | 'result' | 'status';

  let {
    icon,
    title = '',
    value,
    tone = 'neutral',
    result,
    format = formatSessionCurrency,
    positiveGood = true,
    settled = null,
    loading = false,
    href,
    linkLabel,
    change = null,
    reserveChange = false
  }: {
    icon?: Snippet;
    title?: string;
    value?: string | Snippet;
    tone?: KpiTone;
    /** The signed number of a `result` card (convert `Units` first); `null` when there is none. */
    result?: Decimal | null;
    /** Formats `result`; the sign is added for positives. Defaults to the session currency. */
    format?: (n: number) => string;
    /** For `result`: false when a positive number is bad (more spending). */
    positiveGood?: boolean;
    /** For `status`: whether the difference settled at zero; `null` when unknown. */
    settled?: boolean | null;
    loading?: boolean;
    /** Makes the whole card a link to the page behind the number. */
    href?: string;
    /** Accessible name for the card link; defaults to `title`. */
    linkLabel?: string;
    /**
     * A move against an earlier period, under the value: the percentage tinted
     * like a result (`positiveGood` decides which way is good), then the signed
     * difference through `format`. `null` hides it.
     */
    change?: KpiChange | null;
    /** Reserve the change subline height while loading or waiting on secondary data. */
    reserveChange?: boolean;
  } = $props();

  let changeValue = $derived(change ? clampZero(change.difference) : null);
  let changeSummaryText = $derived.by(() => {
    if (!change || changeValue === null) return undefined;
    if (changeValue === 0) return `No change ${change.label}`;
    if (change.pct === null) return `${withSign(format(changeValue), changeValue)} ${change.label}`;
    return `${fmtPct(change.pct)} · ${withSign(format(changeValue), changeValue)} ${change.label}`;
  });

  let resultValue = $derived(
    tone === 'result' && result !== null && result !== undefined ? clampZero(result) : null
  );

  let toneClass = $derived.by(() => {
    if (tone === 'result') {
      return resultValue === null
        ? 'text-muted-foreground'
        : resultColor(resultValue, positiveGood);
    }
    if (tone === 'status' && settled !== null) {
      return settled ? 'text-success' : 'text-warning-text';
    }
    return '';
  });

  let shown = $derived.by((): string | Snippet | undefined => {
    if (tone !== 'result') return value;
    return resultValue === null ? EMPTY_DASH : withSign(format(resultValue), resultValue);
  });
</script>

<div
  data-slot="kpi-card"
  class={cn(
    'flex min-w-0 flex-col px-(--kpi-px) py-(--kpi-py)',
    href && !loading && 'relative transition-colors hover:bg-muted/50'
  )}
>
  {#if href && !loading}
    <!-- Stretched link: the whole cell is clickable, middle-click and keyboard included. -->
    <!-- eslint-disable svelte/no-navigation-without-resolve -- callers pass resolved hrefs -->
    <a
      {href}
      aria-label={linkLabel ?? title}
      class="absolute inset-0 z-10 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none focus-visible:ring-inset"
    ></a>
    <!-- eslint-enable svelte/no-navigation-without-resolve -->
  {/if}
  {#if loading}
    <div class="flex h-4 items-center">
      <Skeleton class="h-3.5 w-20" />
    </div>
    <div class="mt-1.5 min-w-0">
      <Skeleton class="h-7 w-28" />
      {#if reserveChange}
        <Skeleton class="mt-1 h-4 w-32" />
      {/if}
    </div>
  {:else}
    <div class="flex h-4 items-center justify-between gap-2">
      <span class="truncate text-xs leading-4 font-medium text-muted-foreground">{title}</span>
      {#if icon}
        <span class="shrink-0 [&_svg]:size-3.5">{@render icon()}</span>
      {/if}
    </div>
    {#if shown !== undefined}
      <div class="mt-1.5 min-w-0">
        {#if typeof shown === 'function'}
          <div
            class={cn('text-[22px] leading-7 font-semibold tracking-tight tabular-nums', toneClass)}
          >
            {@render shown()}
          </div>
        {:else}
          <p
            class={cn('text-[22px] leading-7 font-semibold tracking-tight tabular-nums', toneClass)}
          >
            {shown}
          </p>
        {/if}
        {#if change && changeValue !== null}
          <p
            class="mt-1 truncate text-xs leading-4 text-muted-foreground tabular-nums"
            {@attach tooltip(changeSummaryText, { truncated: true })}
          >
            {#if changeValue === 0}
              No change {change.label}
            {:else if change.pct === null}
              <span class={cn('font-medium', resultColor(changeValue, positiveGood))}
                >{withSign(format(changeValue), changeValue)}</span
              >
              {change.label}
            {:else}
              <span class={cn('font-medium', resultColor(changeValue, positiveGood))}
                >{fmtPct(change.pct)}</span
              >
              · {withSign(format(changeValue), changeValue)}
              {change.label}
            {/if}
          </p>
        {:else if reserveChange}
          <div class="mt-1 h-4" aria-hidden="true"></div>
        {/if}
      </div>
    {/if}
  {/if}
</div>
