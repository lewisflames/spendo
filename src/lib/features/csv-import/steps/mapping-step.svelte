<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Card from '$lib/components/ui/card';
  import * as Select from '$lib/components/ui/select';
  import * as Table from '$lib/components/ui/table';
  import { Button } from '$lib/components/ui/button';
  import { Checkbox } from '$lib/components/ui/checkbox';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import { AccountPicker } from '$lib/components/shared/account-picker';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import type { CsvDetectResult } from '$lib/tauri';
  import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
  import type { CsvMappingState } from '$lib/features/csv-import/mapping-state';
  import { plural } from '$lib/utils/format.svelte';

  let {
    detect,
    filename,
    mapping = $bindable(),
    pickerOptions,
    accountsError,
    previewError,
    previewing,
    presetApplied,
    hasSignature,
    onForgetPreset,
    onPreview,
    onReset,
    onRetryAccounts
  }: {
    detect: CsvDetectResult;
    filename: string;
    mapping: CsvMappingState;
    pickerOptions: PickerAccount[];
    accountsError: string | null;
    previewError: string | null;
    previewing: boolean;
    presetApplied: boolean;
    hasSignature: boolean;
    onForgetPreset: () => void;
    onPreview: () => void;
    onReset: () => void;
    onRetryAccounts: () => void;
  } = $props();

  let columnOptions = $derived.by(() => {
    const headers = detect.headers ?? [];
    const count = detect.columnCount ?? 0;
    return Array.from({ length: count }, (_, i) => ({
      value: String(i),
      label: `${i + 1}. ${headers[i] || `Column ${i + 1}`}`
    }));
  });

  let optionalColumnOptions = $derived([
    { value: 'none', label: 'Not imported' },
    ...columnOptions
  ]);

  function columnLabel(i: number): string {
    return detect.headers[i] || `Column ${i + 1}`;
  }

  const delimiters = [
    { value: ',', label: 'Comma (,)' },
    { value: ';', label: 'Semicolon (;)' },
    { value: '\t', label: 'Tab' },
    { value: '|', label: 'Pipe (|)' }
  ];

  interface ColumnSelectConfig {
    id: string;
    label: string;
    value: number | null;
    onChange: (value: number | null) => void;
    placeholder?: string;
    optional?: boolean;
    fullSpan?: boolean;
  }
</script>

{#snippet columnSelect({
  id,
  label,
  value,
  onChange,
  placeholder,
  optional = false,
  fullSpan = false
}: ColumnSelectConfig)}
  <div class="flex flex-col gap-2 {fullSpan ? '@2xl:col-span-2' : ''}">
    <label for={id} class="text-sm font-medium">{label}</label>
    <Select.Root
      type="single"
      value={value !== null ? String(value) : optional ? 'none' : ''}
      onValueChange={(v) => onChange(optional && v === 'none' ? null : Number(v))}
      items={optional ? optionalColumnOptions : columnOptions}
    >
      <Select.Trigger {id}>
        <Select.Value {placeholder} />
      </Select.Trigger>
      <Select.Content>
        {#if optional}
          <Select.Item value="none" label="Not imported">Not imported</Select.Item>
        {/if}
        {#each columnOptions as opt (opt.value)}
          <Select.Item value={opt.value} label={opt.label}>{opt.label}</Select.Item>
        {/each}
      </Select.Content>
    </Select.Root>
  </div>
{/snippet}

<div class="flex flex-col gap-4">
  <Card.Root>
    <Card.Header>
      <Card.Title>{filename || 'Map columns'}</Card.Title>
      <Card.Description>
        {plural(detect.rowCount, 'data row')} · {plural(detect.columnCount, 'column')} · {detect.encoding}
        · delimiter
        {detect.delimiter === '\t' ? 'tab' : `“${detect.delimiter}”`}
      </Card.Description>
    </Card.Header>
    <Card.Content class="grid gap-4 @2xl:grid-cols-2">
      {#if presetApplied}
        <div class="flex items-center gap-2 @2xl:col-span-2">
          <p class="text-sm text-muted-foreground">We reused your saved mapping for this layout.</p>
          <Button variant="ghost" size="sm" onclick={onForgetPreset}>Forget</Button>
        </div>
      {/if}
      {@render columnSelect({
        id: 'csv-date-col',
        label: 'Date column',
        value: mapping.dateCol,
        placeholder: 'Date column',
        onChange: (v) => {
          if (v !== null) mapping.dateCol = v;
        }
      })}
      {@render columnSelect({
        id: 'csv-desc-col',
        label: 'Description column',
        value: mapping.descCol,
        placeholder: 'Description column',
        onChange: (v) => {
          if (v !== null) mapping.descCol = v;
        }
      })}
      <div class="flex items-center gap-2 @2xl:col-span-2">
        <Checkbox
          checked={mapping.usePair}
          onCheckedChange={(v) => (mapping.usePair = v === true)}
          id="csv-pair"
        />
        <label for="csv-pair" class="text-sm"
          >This file splits money in and out into two columns</label
        >
      </div>
      {#if mapping.usePair}
        {@render columnSelect({
          id: 'csv-debit-col',
          label: 'Debit column (money out)',
          value: mapping.debitCol,
          placeholder: 'Debit column',
          onChange: (v) => (mapping.debitCol = v)
        })}
        {@render columnSelect({
          id: 'csv-credit-col',
          label: 'Credit column (money in)',
          value: mapping.creditCol,
          placeholder: 'Credit column',
          onChange: (v) => (mapping.creditCol = v)
        })}
      {:else}
        {@render columnSelect({
          id: 'csv-amount-col',
          label: 'Amount column',
          value: mapping.amountCol,
          placeholder: 'Amount column',
          fullSpan: true,
          onChange: (v) => (mapping.amountCol = v)
        })}
      {/if}
      {@render columnSelect({
        id: 'csv-num-col',
        label: 'Reference / number (optional)',
        value: mapping.numCol,
        optional: true,
        onChange: (v) => (mapping.numCol = v)
      })}
      {@render columnSelect({
        id: 'csv-notes-col',
        label: 'Notes / memo (optional)',
        value: mapping.notesCol,
        optional: true,
        onChange: (v) => (mapping.notesCol = v)
      })}
      <div class="flex flex-col gap-2">
        <label for="csv-target-account" class="text-sm font-medium"
          >Which account is this statement for?</label
        >
        <AccountPicker
          id="csv-target-account"
          bind:value={mapping.targetAccountGuid}
          options={pickerOptions}
          placeholder="Money in/out of…"
        />
      </div>
      <div class="flex flex-col gap-2">
        <label for="csv-offset-account" class="text-sm font-medium"
          >Fallback category (when no rule matches)</label
        >
        <AccountPicker
          id="csv-offset-account"
          bind:value={mapping.offsetAccountGuid}
          options={pickerOptions}
          placeholder="Balanced against…"
        />
      </div>
      <div class="flex flex-col gap-2">
        <label for="csv-delimiter" class="text-sm font-medium">Delimiter</label>
        <Select.Root
          type="single"
          value={mapping.delimiter}
          onValueChange={(v) => {
            if (v) mapping.delimiter = v;
          }}
          items={delimiters}
        >
          <Select.Trigger id="csv-delimiter"><Select.Value /></Select.Trigger>
          <Select.Content>
            {#each delimiters as d (d.value)}
              <Select.Item value={d.value} label={d.label}>{d.label}</Select.Item>
            {/each}
          </Select.Content>
        </Select.Root>
      </div>
      <div class="flex flex-col gap-2">
        <label for="csv-date-preference" class="text-sm font-medium"
          >Ambiguous dates (01/02/2026)</label
        >
        <Select.Root
          type="single"
          value={mapping.datePreference}
          onValueChange={(v) => {
            if (v === 'dmy' || v === 'mdy') mapping.datePreference = v;
          }}
          items={[
            { value: 'dmy', label: 'Day first (DMY)' },
            { value: 'mdy', label: 'Month first (MDY)' }
          ]}
        >
          <Select.Trigger id="csv-date-preference"><Select.Value /></Select.Trigger>
          <Select.Content>
            <Select.Item value="dmy" label="Day first (DMY)">Day first (DMY)</Select.Item>
            <Select.Item value="mdy" label="Month first (MDY)">Month first (MDY)</Select.Item>
          </Select.Content>
        </Select.Root>
      </div>
      <div class="flex items-center gap-2 @2xl:col-span-2">
        <Checkbox
          checked={mapping.hasHeader}
          onCheckedChange={(v) => (mapping.hasHeader = v === true)}
          id="csv-header"
        />
        <label for="csv-header" class="text-sm">First row is a header</label>
      </div>
      {#if hasSignature}
        <div class="flex items-center gap-2 @2xl:col-span-2">
          <Checkbox
            checked={mapping.rememberMapping}
            onCheckedChange={(v) => (mapping.rememberMapping = v === true)}
            id="csv-remember"
          />
          <label for="csv-remember" class="text-sm"
            >Remember this for next time with this bank</label
          >
        </div>
      {/if}
    </Card.Content>
  </Card.Root>

  <Card.Root>
    <Card.Header>
      <Card.Title>Sample rows</Card.Title>
    </Card.Header>
    <Card.Content>
      <TableShell>
        <Table.Header>
          <Table.Row class="bg-muted/75">
            {#each detect.headers as _h, i (i)}
              <Table.Head class="text-muted-foreground">{columnLabel(i)}</Table.Head>
            {/each}
          </Table.Row>
        </Table.Header>
        <Table.Body>
          {#each detect.sampleRows as row, i (i)}
            <Table.Row>
              {#each row as cell, j (j)}
                <Table.Cell
                  class="max-w-56 truncate py-2"
                  {@attach tooltip(cell, { truncated: true })}
                >
                  {#if cell}
                    {cell}
                  {:else}
                    <EmptyValue />
                  {/if}
                </Table.Cell>
              {/each}
            </Table.Row>
          {/each}
        </Table.Body>
      </TableShell>
    </Card.Content>
  </Card.Root>

  {#if previewError}
    <ErrorCard message={previewError} onRetry={onPreview} />
  {/if}

  {#if accountsError}
    <ErrorCard message={accountsError} onRetry={onRetryAccounts} />
  {/if}

  <div class="flex items-center gap-2">
    <Button variant="outline" onclick={onReset}>
      <ArrowLeft aria-hidden="true" class="size-4" />
      Start over
    </Button>
    <Button onclick={onPreview} disabled={previewing}>
      {#if previewing}
        <LoaderCircle aria-hidden="true" class="size-4 animate-spin" />
        Previewing…
      {:else}
        Preview
        <ArrowRight aria-hidden="true" class="size-4" />
      {/if}
    </Button>
  </div>
</div>
