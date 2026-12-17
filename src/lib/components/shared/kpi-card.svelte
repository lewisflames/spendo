<script lang="ts">
  import * as Card from '$lib/components/ui/card';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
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
    change = null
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
  } = $props();

  let changeValue = $derived(change ? clampZero(change.difference) : null);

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

<Card.Root class={href ? 'relative transition-colors hover:bg-muted/50' : undefined}>
  {#if href && !loading}
    <!-- Stretched link: the whole card is clickable, middle-click and keyboard included. -->
    <!-- eslint-disable svelte/no-navigation-without-resolve -- callers pass resolved hrefs -->
    <a
      {href}
      aria-label={linkLabel ?? title}
      class="absolute inset-0 z-10 rounded-[inherit] focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none focus-visible:ring-inset"
    ></a>
    <!-- eslint-enable svelte/no-navigation-without-resolve -->
  {/if}
  {#if loading}
    <Card.Header>
      <Skeleton class="h-4 w-20" />
    </Card.Header>
    <Card.Content>
      <Skeleton class="h-7 w-28" />
    </Card.Content>
  {:else}
    {#if icon}
      <IconCardHeader {title}>
        {#snippet icon()}
          {@render icon()}
        {/snippet}
      </IconCardHeader>
    {:else}
      <Card.Header>
        <Card.Title>{title}</Card.Title>
      </Card.Header>
    {/if}
    {#if shown !== undefined}
      <Card.Content>
        {#if typeof shown === 'function'}
          <div class={cn('text-2xl font-bold tracking-tight tabular-nums', toneClass)}>
            {@render shown()}
          </div>
        {:else}
          <p class={cn('text-2xl font-bold tracking-tight tabular-nums', toneClass)}>{shown}</p>
        {/if}
        {#if change && changeValue !== null}
          <p class="mt-1 text-xs text-muted-foreground tabular-nums">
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
        {/if}
      </Card.Content>
    {/if}
  {/if}
</Card.Root>
