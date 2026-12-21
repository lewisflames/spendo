<script lang="ts">
  import { cn } from '$lib/utils';
  import {
    clampZero,
    formatSessionCurrency,
    resultColor,
    withSign
  } from '$lib/utils/format.svelte';
  import { fromUnits, type Decimal, type Units } from '$lib/utils/units';

  /**
   * One money value, rendered the same way everywhere: tabular digits, no
   * wrapping, -0 clamped to 0 and an optional result tint. Pass `format` for
   * foreign-currency output; the default is the session currency. Exact
   * backend amounts go in `units` instead of `value`.
   */
  let {
    value = 0,
    units,
    format = formatSessionCurrency,
    tone = false,
    positiveGood = true,
    weight = 'medium',
    class: className = ''
  }: {
    value?: Decimal;
    units?: Units;
    format?: (n: number) => string;
    /**
     * A result (net income, gain/loss, variance, over/under budget): tint it
     * by its sign (zero stays neutral) and print the sign, '+' included.
     * Balances, totals, income and spending stay untoned.
     */
    tone?: boolean;
    positiveGood?: boolean;
    weight?: 'normal' | 'medium' | 'semibold';
    class?: string;
  } = $props();

  let n = $derived(clampZero(units === undefined ? value : fromUnits(units)));
  let spanClass = $derived.by(() => {
    const color = tone ? resultColor(n, positiveGood) : '';
    let cls = 'whitespace-nowrap tabular-nums';
    if (weight === 'medium') cls += ' font-medium';
    else if (weight === 'semibold') cls += ' font-semibold';
    if (color) cls += ` ${color}`;
    return className ? cn(cls, className) : cls;
  });
</script>

<span class={spanClass}>{tone ? withSign(format(n), n) : format(n)}</span>
