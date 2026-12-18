<script lang="ts">
  import { open } from '@tauri-apps/plugin-dialog';
  import { basename } from '@tauri-apps/api/path';
  import { SvelteSet } from 'svelte/reactivity';
  import { tick } from 'svelte';
  import { toast } from '$lib/components/ui/sonner';
  import {
    csvCommit,
    csvDetect,
    csvPreview,
    deleteCsvPreset,
    type CsvCommitResult,
    type CsvDetectResult,
    type CsvPreviewResult
  } from '$lib/tauri';
  import { loadAccountList } from '$lib/stores/catalog.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { errMsg } from '$lib/utils/error';
  import { plural } from '$lib/utils/format.svelte';
  import { flattenAccountsForPicker } from '$lib/features/accounts/account-picker-utils';
  import {
    createDefaultMappingState,
    mappingStateFromDetect,
    toCsvMapping,
    type CsvMappingState
  } from '$lib/features/csv-import/mapping-state';
  import FileStep from '$lib/features/csv-import/steps/file-step.svelte';
  import MappingStep from '$lib/features/csv-import/steps/mapping-step.svelte';
  import PreviewStep from '$lib/features/csv-import/steps/preview-step.svelte';
  import DoneStep from '$lib/features/csv-import/steps/done-step.svelte';

  type Step = 'file' | 'mapping' | 'preview' | 'done';

  const STEPS: { id: Step; label: string }[] = [
    { id: 'file', label: 'File' },
    { id: 'mapping', label: 'Map' },
    { id: 'preview', label: 'Preview' },
    { id: 'done', label: 'Done' }
  ];

  let step = $state<Step>('file');
  let stepIndex = $derived(STEPS.findIndex((s) => s.id === step));
  let stepRoot = $state<HTMLElement | null>(null);
  let stepsMounted = false;

  // Move focus to the incoming step so keyboard/screen-reader users land in
  // the new content instead of on the button that disappeared.
  $effect(() => {
    void step;
    if (!stepsMounted) {
      stepsMounted = true;
      return;
    }
    void tick().then(() => stepRoot?.focus());
  });
  let path = $state('');
  let filename = $state('');
  let detect = $state.raw<CsvDetectResult | null>(null);
  let mapping = $state<CsvMappingState>(createDefaultMappingState());

  let signature = $state<string | null>(null);
  let presetApplied = $state(false);
  let presetAccounts = $state<{ target: string; offset: string } | null>(null);

  let preview = $state.raw<CsvPreviewResult | null>(null);
  let selected = new SvelteSet<number>();
  let page = $state(1);
  // Local preview pagination (deliberately not the global pageSize: the wizard
  // shows dense 50-row dry-run pages independent of ledger preferences).
  let pageSize = $state(50);

  let picking = $state(false);
  let previewing = $state(false);
  let committing = $state(false);
  let detectError = $state<string | null>(null);
  let previewError = $state<string | null>(null);
  let commitError = $state<string | null>(null);
  let commitResult = $state.raw<CsvCommitResult | null>(null);

  // Load account trees once a book is present (for both pickers). A failed
  // load surfaces inline: without an error the pickers just stay empty and
  // Preview looks inexplicably disabled.
  const accountsRes = useAsyncData({
    enabled: () => !!dbSession.value,
    fetch: loadAccountList,
    label: 'We couldn’t load your accounts'
  });

  let pickerOptions = $derived(
    flattenAccountsForPicker(accountsRes.data?.trees, { hidePlaceholders: true })
  );

  const targetCommodity = $derived(
    mapping.targetAccountGuid
      ? (pickerOptions.find((a) => a.guid === mapping.targetAccountGuid)?.commodity ?? null)
      : null
  );

  function applyDetect(d: CsvDetectResult) {
    detect = d;
    signature = d.signature;
    const next = mappingStateFromDetect(d, mapping);
    mapping = next.mapping;
    presetApplied = next.presetApplied;
    presetAccounts = next.presetAccounts;
  }

  // Apply the saved preset’s accounts once the tree is available. The picker
  // only accepts real account guids, so the check also drops stale presets.
  $effect(() => {
    if (!presetAccounts || !accountsRes.data) return;
    const guids = new Set(pickerOptions.map((a) => a.guid));
    if (guids.has(presetAccounts.target)) mapping.targetAccountGuid = presetAccounts.target;
    if (guids.has(presetAccounts.offset)) mapping.offsetAccountGuid = presetAccounts.offset;
    presetAccounts = null;
  });

  async function handlePickFile() {
    if (picking) return;
    picking = true;
    detectError = null;
    try {
      const picked = await open({
        multiple: false,
        filters: [{ name: 'CSV', extensions: ['csv', 'txt', 'tsv'] }]
      });
      if (!picked) return;
      path = picked;
      filename = await basename(picked);
      const d = await csvDetect(picked);
      applyDetect(d);
      preview = null;
      commitResult = null;
      page = 1;
      step = 'mapping';
    } catch (e: unknown) {
      detectError = errMsg(e, 'We couldn’t read that CSV file');
    } finally {
      picking = false;
    }
  }

  async function handlePreview() {
    if (!path || previewing) return;
    if (!mapping.targetAccountGuid || !mapping.offsetAccountGuid) {
      previewError = 'Pick both the target and the offset account.';
      return;
    }
    previewing = true;
    previewError = null;
    try {
      const result = await csvPreview({
        path,
        fileSha256: detect?.sha256 ?? '',
        encoding: detect?.encoding ?? null,
        delimiter: mapping.delimiter,
        hasHeader: mapping.hasHeader,
        mapping: toCsvMapping(mapping),
        targetAccountGuid: mapping.targetAccountGuid,
        offsetAccountGuid: mapping.offsetAccountGuid,
        datePreference: mapping.datePreference
      });
      preview = result;
      selected.clear();
      for (const r of result.rows) {
        if (r.valid && !r.duplicate) selected.add(r.key);
      }
      page = 1;
      step = 'preview';
    } catch (e: unknown) {
      previewError = errMsg(e, 'We couldn’t preview that CSV');
    } finally {
      previewing = false;
    }
  }

  async function handleCommit() {
    if (!preview || committing || selected.size === 0) return;
    committing = true;
    commitError = null;
    try {
      const result = await csvCommit({
        path,
        fileSha256: detect?.sha256 ?? '',
        encoding: detect?.encoding ?? null,
        delimiter: mapping.delimiter,
        hasHeader: mapping.hasHeader,
        mapping: toCsvMapping(mapping),
        targetAccountGuid: mapping.targetAccountGuid,
        offsetAccountGuid: mapping.offsetAccountGuid,
        datePreference: mapping.datePreference,
        selectedKeys: [...selected],
        rememberMapping: mapping.rememberMapping
      });
      commitResult = result;
      step = 'done';
      toast.success(`Imported ${plural(result.created, 'transaction')}`);
    } catch (e: unknown) {
      commitError = errMsg(e, 'CSV import failed');
    } finally {
      committing = false;
    }
  }

  async function forgetPreset() {
    if (!signature) return;
    try {
      await deleteCsvPreset(signature);
      presetApplied = false;
      toast.success('Mapping forgotten');
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t forget that mapping'));
    }
  }

  function resetWizard() {
    step = 'file';
    path = '';
    filename = '';
    detect = null;
    preview = null;
    commitResult = null;
    selected.clear();
    page = 1;
    mapping = createDefaultMappingState();
    detectError = null;
    previewError = null;
    commitError = null;
    signature = null;
    presetApplied = false;
    presetAccounts = null;
  }
</script>

<div bind:this={stepRoot} tabindex="-1" class="flex flex-col gap-6 outline-none">
  <ol class="flex flex-wrap items-center gap-2 text-sm" aria-label="Import steps">
    {#each STEPS as s, i (s.id)}
      <li class="flex items-center gap-2" aria-current={i === stepIndex ? 'step' : undefined}>
        <span
          class="flex size-5 items-center justify-center rounded-full text-xs font-medium {i <=
          stepIndex
            ? 'bg-primary text-primary-foreground'
            : 'bg-muted text-muted-foreground'}"
        >
          {i + 1}
        </span>
        <span class={i === stepIndex ? 'font-medium' : 'text-muted-foreground'}>{s.label}</span>
      </li>
    {/each}
  </ol>

  {#if step === 'file'}
    <FileStep {detectError} {picking} onDetect={() => void handlePickFile()} />
  {:else if step === 'mapping' && detect}
    <MappingStep
      {detect}
      {filename}
      bind:mapping
      {pickerOptions}
      accountsError={accountsRes.error}
      {previewError}
      {previewing}
      {presetApplied}
      hasSignature={signature !== null}
      onForgetPreset={() => void forgetPreset()}
      onPreview={() => void handlePreview()}
      onReset={resetWizard}
      onRetryAccounts={() => accountsRes.reload()}
    />
  {:else if step === 'preview' && preview}
    <PreviewStep
      {preview}
      {selected}
      bind:page
      bind:pageSize
      {commitError}
      {committing}
      {targetCommodity}
      onCommit={() => void handleCommit()}
      onBack={() => (step = 'mapping')}
    />
  {:else if step === 'done' && commitResult}
    <DoneStep {commitResult} onReset={resetWizard} />
  {/if}
</div>
