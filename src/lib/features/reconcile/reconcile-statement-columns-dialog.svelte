<script lang="ts">
  import { untrack } from 'svelte';
  import * as Dialog from '$lib/components/ui/dialog';
  import * as Select from '$lib/components/ui/select';
  import { Select as SelectPrimitive } from 'bits-ui';
  import { Button } from '$lib/components/ui/button';
  import { Checkbox } from '$lib/components/ui/checkbox';
  import type { CsvDetectResult } from '$lib/tauri';
  import { useDialogReset } from '$lib/hooks/use-dialog-reset.svelte';
  import { plural } from '$lib/utils/format.svelte';
  import { columnsIssue, type StatementColumns } from './statement-columns';

  let {
    open = $bindable(),
    detect,
    initial,
    reading,
    onApply
  }: {
    open: boolean;
    detect: CsvDetectResult;
    initial: StatementColumns;
    reading: boolean;
    onApply: (columns: StatementColumns, remember: boolean) => void;
  } = $props();

  // Seeded again on every open by `useDialogReset`.
  let columns = $state<StatementColumns>(untrack(() => ({ ...initial })));
  let remember = $state(true);

  useDialogReset(
    () => open,
    () => {
      columns = { ...initial };
      remember = true;
    }
  );

  let issue = $derived(columnsIssue(columns));

  let columnOptions = $derived(
    Array.from({ length: detect.columnCount }, (_, i) => {
      const sample = detect.sampleRows[0]?.[i]?.trim();
      const name = detect.headers[i] || `Column ${i + 1}`;
      return { value: String(i), label: sample ? `${name} (${sample})` : name };
    })
  );
  let optionalOptions = $derived([{ value: 'none', label: 'None' }, ...columnOptions]);

  type ColumnField = 'dateCol' | 'descCol' | 'amountCol' | 'debitCol' | 'creditCol' | 'balanceCol';

  const fields = $derived<{ key: ColumnField; label: string; optional?: boolean }[]>([
    { key: 'dateCol', label: 'Date' },
    { key: 'descCol', label: 'Description' },
    ...(columns.usePair
      ? [
          { key: 'debitCol' as const, label: 'Money out (debit)' },
          { key: 'creditCol' as const, label: 'Money in (credit)' }
        ]
      : [{ key: 'amountCol' as const, label: 'Amount' }]),
    { key: 'balanceCol', label: 'Balance (optional)', optional: true }
  ]);

  function setColumn(key: ColumnField, value: string) {
    const index = value === 'none' || value === '' ? null : Number(value);
    if (key === 'dateCol' || key === 'descCol') {
      if (index !== null) columns[key] = index;
    } else {
      columns[key] = index;
    }
  }
</script>

<Dialog.Root bind:open>
  <Dialog.Content class="max-h-[90vh] overflow-y-auto sm:max-w-lg">
    <Dialog.Header>
      <Dialog.Title>Statement columns</Dialog.Title>
      <Dialog.Description>
        {detect.filename} · {plural(detect.rowCount, 'row')}. Tell us where the date, description
        and amount are; a balance column fills in the ending balance.
      </Dialog.Description>
    </Dialog.Header>
    <div class="flex flex-col gap-4">
      <div class="flex items-center gap-2">
        <Checkbox
          id="statement-pair"
          checked={columns.usePair}
          onCheckedChange={(v) => (columns.usePair = v === true)}
        />
        <label for="statement-pair" class="text-sm">Money in and out are separate columns</label>
      </div>
      {#each fields as field (field.key)}
        {@const value = columns[field.key]}
        {@const items = field.optional ? optionalOptions : columnOptions}
        <div class="flex flex-col gap-1.5">
          <label for="statement-{field.key}" class="text-sm font-medium">{field.label}</label>
          <Select.Root
            type="single"
            value={value === null ? (field.optional ? 'none' : '') : String(value)}
            onValueChange={(v) => setColumn(field.key, v)}
            {items}
          >
            <Select.Trigger id="statement-{field.key}" class="w-full"
              ><SelectPrimitive.Value placeholder="Pick a column" /></Select.Trigger
            >
            <Select.Content>
              {#each items as opt (opt.value)}
                <Select.Item value={opt.value} label={opt.label}>{opt.label}</Select.Item>
              {/each}
            </Select.Content>
          </Select.Root>
        </div>
      {/each}
      <div class="flex flex-col gap-1.5">
        <label for="statement-date-order" class="text-sm font-medium"
          >Ambiguous dates (01/02/2026)</label
        >
        <Select.Root
          type="single"
          value={columns.datePreference}
          onValueChange={(v) => {
            if (v === 'dmy' || v === 'mdy') columns.datePreference = v;
          }}
          items={[
            { value: 'dmy', label: 'Day first' },
            { value: 'mdy', label: 'Month first' }
          ]}
        >
          <Select.Trigger id="statement-date-order" class="w-full"
            ><SelectPrimitive.Value /></Select.Trigger
          >
          <Select.Content>
            <Select.Item value="dmy" label="Day first">Day first</Select.Item>
            <Select.Item value="mdy" label="Month first">Month first</Select.Item>
          </Select.Content>
        </Select.Root>
      </div>
      {#if detect.signature}
        <div class="flex items-center gap-2">
          <Checkbox
            id="statement-remember"
            checked={remember}
            onCheckedChange={(v) => (remember = v === true)}
          />
          <label for="statement-remember" class="text-sm"
            >Remember these columns for this bank</label
          >
        </div>
      {/if}
      {#if issue}
        <p class="text-sm text-destructive">{issue}</p>
      {/if}
    </div>
    <Dialog.Footer>
      <Button variant="outline" onclick={() => (open = false)} disabled={reading}>Cancel</Button>
      <Button
        disabled={issue !== null || reading}
        onclick={() => onApply($state.snapshot(columns), remember && !!detect.signature)}
      >
        {reading ? 'Matching…' : 'Match statement'}
      </Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
