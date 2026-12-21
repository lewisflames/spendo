<script lang="ts" module>
  import type { Calendar as CalendarComponent } from '$lib/components/ui/calendar';
  import type { parseDate as parseDateFn } from '@internationalized/date';

  type LoadedCalendar = {
    Calendar: typeof CalendarComponent;
    parseDate: typeof parseDateFn;
  };

  let cachedCalendar: LoadedCalendar | null = null;
  let calendarPromise: Promise<LoadedCalendar> | null = null;

  function loadCalendar(): Promise<LoadedCalendar> {
    if (cachedCalendar) return Promise.resolve(cachedCalendar);
    calendarPromise ??= Promise.all([
      import('$lib/components/ui/calendar'),
      import('@internationalized/date')
    ])
      .then(([calMod, dateMod]) => {
        cachedCalendar = { Calendar: calMod.Calendar, parseDate: dateMod.parseDate };
        return cachedCalendar;
      })
      .catch((e) => {
        calendarPromise = null;
        throw e;
      });
    return calendarPromise;
  }
</script>

<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import type { DateValue } from '@internationalized/date';
  import CalendarIcon from '@lucide/svelte/icons/calendar';
  import X from '@lucide/svelte/icons/x';
  import * as Popover from '$lib/components/ui/popover';
  import { Button } from '$lib/components/ui/button';
  import { formatDate } from '$lib/utils/format.svelte';
  import { appSettings } from '$lib/stores/settings.svelte';

  let {
    value = $bindable(''),
    placeholder = 'Pick a date',
    id,
    class: className = '',
    invalid = false,
    disabled = false,
    describedBy = undefined,
    clearable = false,
    /** Latest selectable date (`YYYY-MM-DD`); later days are disabled. */
    max = undefined
  }: {
    value?: string;
    placeholder?: string;
    id?: string;
    class?: string;
    invalid?: boolean;
    disabled?: boolean;
    describedBy?: string;
    /** Shows a clear button once a value is set (for optional dates). */
    clearable?: boolean;
    max?: string;
  } = $props();

  let open = $state(false);
  let loaded = $state.raw<LoadedCalendar | null>(cachedCalendar);

  $effect(() => {
    if (!open || loaded) return;
    let cancelled = false;
    void loadCalendar().then((mod) => {
      if (!cancelled) loaded = mod;
    });
    return () => {
      cancelled = true;
    };
  });

  let calendarValue = $derived.by(() => {
    if (!loaded || !value) return undefined;
    try {
      return loaded.parseDate(value);
    } catch {
      return undefined;
    }
  });

  let maxValue = $derived.by(() => {
    if (!loaded || !max) return undefined;
    try {
      return loaded.parseDate(max);
    } catch {
      return undefined;
    }
  });

  // Week start follows the configured locale.
  let locale = $derived(appSettings.value.locale);
  let display = $derived(value ? formatDate(value) : placeholder);

  function onValueChange(d: DateValue | undefined) {
    value = d ? d.toString() : '';
    if (d) open = false;
  }
</script>

<div class="grid grid-cols-[1fr_auto] items-center gap-1 {className}">
  <Popover.Root bind:open>
    <Popover.Trigger {id} {disabled}>
      {#snippet child({ props })}
        <Button
          {...props}
          type="button"
          variant="outline"
          {disabled}
          aria-invalid={invalid || undefined}
          aria-describedby={describedBy}
          class={invalid ? 'border-destructive' : ''}
        >
          <CalendarIcon aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
          <span class={value ? '' : 'text-muted-foreground'}>{display}</span>
        </Button>
      {/snippet}
    </Popover.Trigger>
    <Popover.Content class="w-auto p-0" align="start">
      {#if loaded}
        {@const Calendar = loaded.Calendar}
        <Calendar
          type="single"
          value={calendarValue}
          {onValueChange}
          {locale}
          {maxValue}
          class="bg-transparent p-2 [--cell-size:--spacing(7)]"
        />
      {:else}
        <div class="h-60 w-56 p-2" aria-busy="true"></div>
      {/if}
    </Popover.Content>
  </Popover.Root>
  {#if clearable && value && !disabled}
    <Button
      type="button"
      variant="ghost"
      size="icon-sm"
      aria-label="Clear date"
      {@attach tooltip('Clear date')}
      onclick={() => (value = '')}
    >
      <X aria-hidden="true" class="size-3.5" />
    </Button>
  {/if}
</div>
