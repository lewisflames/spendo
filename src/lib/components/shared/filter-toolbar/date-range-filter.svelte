<script lang="ts">
  import * as Popover from '$lib/components/ui/popover';
  import { Button } from '$lib/components/ui/button';
  import { Separator } from '$lib/components/ui/separator';
  import { DatePicker } from '$lib/components/shared/date-picker';
  import CalendarIcon from '@lucide/svelte/icons/calendar';
  import Check from '@lucide/svelte/icons/check';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import { today } from '$lib/utils/date-utils.svelte';
  import { bookSettings } from '$lib/stores/book-settings.svelte';
  import {
    DATE_RANGE_PRESETS,
    dateRangeLabel,
    matchDateRangePreset,
    type DateRangePreset
  } from '$lib/utils/date-range-presets';
  import { cn } from '$lib/utils.js';

  let {
    from = $bindable(''),
    to = $bindable(''),
    idPrefix
  }: {
    /** Inclusive `YYYY-MM-DD` bounds; '' leaves that side open. */
    from?: string;
    to?: string;
    /** Ids: `<prefix>-dates` (button), `<prefix>-from`, `<prefix>-to` (custom range). */
    idPrefix: string;
  } = $props();

  let open = $state(false);
  let fyStartMonth = $derived(bookSettings.value.fiscalYearStartMonth);

  let label = $derived(dateRangeLabel({ from, to }, today.value, fyStartMonth));
  let active = $derived(matchDateRangePreset({ from, to }, today.value, fyStartMonth)?.id ?? null);
  let any = $derived(!from && !to);

  function pick(preset: DateRangePreset | null) {
    const range = preset?.range(today.value, fyStartMonth) ?? { from: '', to: '' };
    from = range.from;
    to = range.to;
    open = false;
  }
</script>

<Popover.Root bind:open>
  <Popover.Trigger id="{idPrefix}-dates">
    {#snippet child({ props })}
      <Button
        {...props}
        variant="outline"
        class={cn(
          'max-w-full min-w-0 text-xs',
          any
            ? 'bg-card font-normal'
            : 'border-primary/25 bg-primary-soft font-medium text-primary-text hover:bg-primary-soft hover:text-primary-text dark:border-primary/30 dark:bg-primary-soft dark:hover:bg-primary-soft'
        )}
      >
        <CalendarIcon
          aria-hidden="true"
          class={cn('size-3.5', any ? 'text-muted-foreground' : 'text-primary-text')}
        />
        <span class="sr-only">Dates:</span>
        <span class={cn('truncate', any && 'text-muted-foreground')}>{label}</span>
        <ChevronDown
          aria-hidden="true"
          class={cn('size-3.5', any ? 'text-muted-foreground' : 'text-primary-text opacity-75')}
        />
      </Button>
    {/snippet}
  </Popover.Trigger>
  <Popover.Content class="w-72 gap-0 p-0" align="start">
    <div class="flex flex-col p-1" role="group" aria-label="Date presets">
      {#each [null, ...DATE_RANGE_PRESETS] as preset (preset?.id ?? 'any')}
        {@const selected = preset ? active === preset.id : any}
        <Button
          variant="ghost"
          class="justify-start font-normal"
          aria-pressed={selected}
          onclick={() => pick(preset)}
        >
          <Check aria-hidden="true" class={selected ? 'opacity-100' : 'opacity-0'} />
          {preset?.label ?? 'Any date'}
        </Button>
      {/each}
    </div>
    <Separator />
    <fieldset class="grid grid-cols-[auto_1fr] items-center gap-x-3 gap-y-2 p-3">
      <legend class="mb-2 text-xs font-medium text-muted-foreground">Custom range</legend>
      <label for="{idPrefix}-from" class="text-sm">From</label>
      <DatePicker id="{idPrefix}-from" bind:value={from} placeholder="Start date" clearable />
      <label for="{idPrefix}-to" class="text-sm">To</label>
      <DatePicker id="{idPrefix}-to" bind:value={to} placeholder="End date" clearable />
    </fieldset>
  </Popover.Content>
</Popover.Root>
