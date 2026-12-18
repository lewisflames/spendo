<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import OverflowMenu from '$lib/components/shared/overflow-menu.svelte';
  import { page } from '$app/state';
  import { beforeNavigate, goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { isTauri } from '@tauri-apps/api/core';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { open as openFileDialog } from '@tauri-apps/plugin-dialog';
  import { untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { CalendarDays, CircleCheck, FileUp, Undo2 } from '@lucide/svelte';
  import { toast } from '$lib/components/ui/sonner';
  import { Button } from '$lib/components/ui/button';
  import { dbSession, dbBootstrapping } from '$lib/stores/db.svelte';
  import { appSettings } from '$lib/stores/settings.svelte';
  import {
    csvDetect,
    fetchReconcileInfo,
    fetchReconcileStatements,
    deleteReconcileStatementFile,
    type AttachmentInfo,
    finishReconciliation,
    markReconcileSplits,
    parseStatementCsv,
    reopenLastReconciliation,
    type CsvDetectResult,
    type ReconcileInfo,
    type StatementCsvRow,
    type TxSortKey
  } from '$lib/tauri';
  import { sessionCurrency, plural, formatSignedCurrency } from '$lib/utils/format.svelte';
  import { fromUnits, unitsToDecimal, ZERO_UNITS, type Units } from '$lib/utils/units';
  import { useFileDrop } from '$lib/hooks/use-file-drop.svelte';
  import { errMsg } from '$lib/utils/error';
  import { today } from '$lib/utils/date-utils.svelte';
  import BookGate from '$lib/components/shared/book-gate.svelte';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import DimWrapper from '$lib/components/shared/dim-wrapper.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';
  import FilteredEmptyState from '$lib/components/shared/filtered-empty-state.svelte';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';
  import { FilterToolbar } from '$lib/components/shared/filter-toolbar';
  import { useDebouncedSearch } from '$lib/hooks/use-debounced-search.svelte';
  import { useUrlParams, dateParam, debouncedSearchParam } from '$lib/hooks/use-url-params.svelte';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { useTableSort } from '$lib/hooks/use-table-sort.svelte';
  import ReconcileKpiCards from '$lib/features/reconcile/reconcile-kpi-cards.svelte';
  import ReconcileStatementForm from '$lib/features/reconcile/reconcile-statement-form.svelte';
  import ReconcileTable from '$lib/features/reconcile/reconcile-table.svelte';
  import ReconcileLeaveDialog from '$lib/features/reconcile/reconcile-leave-dialog.svelte';
  import ReconcileFinishDialog from '$lib/features/reconcile/reconcile-finish-dialog.svelte';
  import ReconcileUndoDialog from '$lib/features/reconcile/reconcile-undo-dialog.svelte';
  import ReconcileStatementMatch from '$lib/features/reconcile/reconcile-statement-match.svelte';
  import ReconcileStatementColumnsDialog from '$lib/features/reconcile/reconcile-statement-columns-dialog.svelte';
  import ReconcileCreateDialog from '$lib/features/reconcile/reconcile-create-dialog.svelte';
  import ReconcileStatementHistory from '$lib/features/reconcile/reconcile-statement-history.svelte';
  import {
    STATEMENT_FILE_EXTENSIONS,
    selectStatementFiles
  } from '$lib/features/reconcile/statement-files';
  import { attachmentFileName } from '$lib/features/transactions/attachment-utils';
  import {
    matchStatement,
    statementEnding,
    statementLines,
    type StatementLine
  } from '$lib/features/reconcile/statement-match';
  import {
    columnsFromDetect,
    columnsToMapping,
    type StatementColumns
  } from '$lib/features/reconcile/statement-columns';
  import {
    carryMarks,
    filterAndSortCandidates,
    pendingReconcileUpdates
  } from '$lib/features/reconcile/candidates';
  import {
    readReconcileDraft,
    removeReconcileDraft,
    writeReconcileDraft
  } from '$lib/features/reconcile/reconcile-draft';
  import {
    clearedTotal,
    duplicateCandidateGuids,
    isBalanced,
    parseStatementAmount,
    rangeSplitGuids,
    statementDifference,
    targetBalance
  } from '$lib/features/reconcile/math';

  let guid = $derived(page.params.guid);
  let session = $derived(sessionCurrency());

  let statementDate = $state(today.value);
  let endingBalanceInput = $state('');
  let searchInput = $state('');
  let search = useDebouncedSearch(() => searchInput);
  // Oldest-first is deliberate for reconcile (check off in statement order),
  // opposite of the ledger default (newest-first).
  const sort = useTableSort<'date' | 'description' | 'amount'>({ sortBy: 'date', sortDir: 'asc' }, [
    'amount'
  ]);

  useUrlParams([
    dateParam(
      'statement',
      () => (statementDate === today.value ? null : statementDate || null),
      (v) => (statementDate = v ?? today.value)
    ),
    debouncedSearchParam(
      'q',
      () => search.value || null,
      (v) => {
        searchInput = v;
        search.set(v);
      }
    )
  ]);

  const res = useAsyncData({
    enabled: () => !!dbSession.value && !!guid && /^\d{4}-\d{2}-\d{2}$/.test(statementDate),
    fetch: () => {
      const g = guid;
      if (!g) return Promise.reject(new Error('No account selected'));
      return fetchReconcileInfo(g, statementDate);
    },
    label: 'We couldn’t load this reconciliation'
  });

  // Finished statements and their files; a write anywhere refetches it.
  const statements = useAsyncData({
    enabled: () => !!dbSession.value && !!guid,
    fetch: () => {
      const g = guid;
      if (!g) return Promise.reject(new Error('No account selected'));
      return fetchReconcileStatements(g);
    },
    label: 'We couldn’t load the finished statements'
  });
  let waitingFiles = $derived(statements.data?.pending ?? []);

  let candidates = $derived(res.data?.candidates ?? []);
  let startingBalance = $derived(res.data?.startingBalance ?? ZERO_UNITS);
  // Statement amounts are in the account's commodity (what the bank shows);
  // only the account list converts balances to the report currency.
  let currency = $derived(res.data?.commodity ?? session);

  // Local cleared set, seeded from the backend 'c' states per statement.
  // SvelteSet (not a reassigned $state Set) so checkbox toggles stay reactive.
  let checked = new SvelteSet<string>();
  // The last data object `checked` was synced with. A refetch of the same
  // statement (after any write to the book, here or elsewhere) carries unsaved
  // ticks over; another account or statement date reseeds from the stored
  // states; same-object renders only prune.
  let syncedInfo = $state<ReconcileInfo | null>(null);
  let lastClicked = $state<string | null>(null);
  // Set when reading a statement file moves the date: that date change isn't
  // a switch to another statement, so it carries ticks over too.
  let keepMarksOnDateMove = false;

  // ── statement CSV ─────────────────────────────────────────────────────────

  let statementSource = $state<{
    path: string;
    detect: CsvDetectResult;
    columns: StatementColumns;
  } | null>(null);
  let statement = $state<{ filename: string; rows: StatementCsvRow[] } | null>(null);
  let statementBusy = $state(false);
  let columnsOpen = $state(false);
  let createLine = $state<StatementLine | null>(null);
  // Matches already ticked once for this statement, so an untick sticks
  // until another statement is read.
  const autoTicked = new SvelteSet<string>();

  let lines = $derived(statement ? statementLines(statement.rows) : []);
  let match = $derived(
    statement && res.data
      ? matchStatement(lines, candidates, {
          statementDate: res.data.statementDate,
          lastReconciledDate: res.data.lastReconciledDate
        })
      : null
  );

  $effect(() => {
    const info = res.data;
    const matchedGuids = match?.matched.map((m) => m.candidate.splitGuid) ?? [];
    if (!info) return;
    untrack(() => {
      if (info !== syncedInfo) {
        const sameStatement =
          syncedInfo?.accountGuid === info.accountGuid &&
          (syncedInfo.statementDate === info.statementDate || keepMarksOnDateMove);
        const ticks = carryMarks(
          sameStatement && syncedInfo ? syncedInfo.candidates : [],
          info.candidates,
          checked
        );
        keepMarksOnDateMove = false;
        syncedInfo = info;
        checked.clear();
        for (const g of ticks) checked.add(g);
        if (!sameStatement) autoTicked.clear();
        if (!sameStatement || !info.candidates.some((c) => c.splitGuid === lastClicked)) {
          lastClicked = null;
        }
      } else {
        // Same data reloaded in place: drop guids that disappeared (e.g.
        // reconciled elsewhere) so `dirty` can't wedge on rows no longer shown.
        const known = new Set(info.candidates.map((c) => c.splitGuid));
        for (const g of [...checked]) {
          if (!known.has(g)) checked.delete(g);
        }
        if (lastClicked && !known.has(lastClicked)) lastClicked = null;
      }
      for (const g of matchedGuids) {
        if (autoTicked.has(g)) continue;
        autoTicked.add(g);
        checked.add(g);
      }
    });
  });

  const isStatementPath = (p: string) => /\.(csv|txt|tsv)$/i.test(p);

  async function pickStatement() {
    if (statementBusy) return;
    try {
      const picked = await openFileDialog({
        multiple: false,
        filters: [{ name: 'Statement CSV', extensions: ['csv', 'txt', 'tsv'] }]
      });
      if (picked) await openStatement(picked);
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t open that file'));
    }
  }

  const drop = useFileDrop((paths) => {
    // The Finish dialog keeps dropped files with the statement.
    if (confirmFinishOpen) {
      addFinishPaths(paths);
      return;
    }
    // The create dialog's form takes its own drops (attachments).
    if (createLine || statementBusy || !res.data) return;
    const path = paths.find(isStatementPath);
    if (path) void openStatement(path);
    else if (paths.length > 0) toast.error('Drop a statement CSV (.csv, .txt or .tsv)');
  });

  /** Detect the file; a saved mapping reads it straight away, otherwise the
   * columns dialog asks first. */
  async function openStatement(path: string) {
    statementBusy = true;
    try {
      const detect = await csvDetect(path);
      const { columns, fromPreset } = columnsFromDetect(detect);
      statementSource = { path, detect, columns };
      if (fromPreset) await readStatement(columns, false);
      else columnsOpen = true;
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t read that statement'));
    } finally {
      statementBusy = false;
    }
  }

  async function readStatement(columns: StatementColumns, remember: boolean) {
    const source = statementSource;
    const g = guid;
    if (!source || !g) return;
    const d = source.detect;
    statementBusy = true;
    try {
      const out = await parseStatementCsv({
        path: source.path,
        fileSha256: d.sha256,
        encoding: d.encoding,
        delimiter: d.preset?.delimiter ?? d.delimiter,
        hasHeader: d.preset?.hasHeader ?? d.hasHeader,
        mapping: columnsToMapping(columns, d.preset?.mapping),
        datePreference: columns.datePreference,
        rememberForAccount: remember ? g : null
      });
      statementSource = { ...source, columns };
      columnsOpen = false;
      autoTicked.clear();
      statement = { filename: out.filename, rows: out.rows };
      // A balance column closes the statement: its last row gives the date
      // and the ending balance.
      const ending = statementEnding(statementLines(out.rows));
      if (ending && ending.balance !== null) {
        const date = ending.date > today.value ? today.value : ending.date;
        if (date !== statementDate) {
          keepMarksOnDateMove = true;
          statementDate = date;
        }
        endingBalanceInput = unitsToDecimal(ending.balance);
      }
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t read that statement'));
    } finally {
      statementBusy = false;
    }
  }

  function closeStatement() {
    statement = null;
    statementSource = null;
    autoTicked.clear();
  }

  function statementTransactionCreated() {
    toast.success('Transaction created');
    res.reload();
  }

  function pendingUpdates() {
    return pendingReconcileUpdates(candidates, checked);
  }

  let dirty = $derived(pendingUpdates().length > 0);

  let amountByGuid = $derived(new Map(candidates.map((c) => [c.splitGuid, c.amount] as const)));
  let cleared = $derived(clearedTotal([...checked].map((g) => amountByGuid.get(g) ?? ZERO_UNITS)));
  let target = $derived(targetBalance(startingBalance, cleared));
  let endingBalance = $derived(parseStatementAmount(endingBalanceInput, appSettings.value.locale));
  let balanceIssue = $derived.by<'empty' | 'invalid' | 'none'>(() => {
    if (endingBalanceInput.trim() === '') return 'empty';
    return endingBalance === null ? 'invalid' : 'none';
  });
  let difference = $derived(
    endingBalance === null ? null : statementDifference(endingBalance, target)
  );
  let balanced = $derived(difference !== null && isBalanced(difference));
  let saving = $state(false);
  let finishing = $state(false);
  // Finishing promotes every cleared split, so the header button opens a
  // confirmation instead of committing straight away.
  let confirmFinishOpen = $state(false);
  // Files the Finish keeps with the statement: the matched CSV by default.
  let finishPaths = $state<string[]>([]);

  function openFinish() {
    // The matched statement CSV, unless a reopened statement already left it
    // waiting (undo, match again, finish) or there's no room for it.
    const csv = statement && statementSource ? statementSource.path : null;
    const waitingAlready =
      !!csv && waitingFiles.some((f) => f.filename === attachmentFileName(csv));
    finishPaths =
      csv && !waitingAlready ? selectStatementFiles([], [csv], waitingFiles.length).added : [];
    confirmFinishOpen = true;
  }

  let removingWaiting = $state(false);

  async function removeWaitingFile(file: AttachmentInfo) {
    if (removingWaiting) return;
    removingWaiting = true;
    try {
      await deleteReconcileStatementFile(file.guid);
      toast.success(`Deleted ${file.filename}`);
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t delete that file'));
    } finally {
      removingWaiting = false;
    }
  }

  function addFinishPaths(paths: string[]) {
    const result = selectStatementFiles(finishPaths, paths, waitingFiles.length);
    if (result.added.length > 0) finishPaths = [...finishPaths, ...result.added];
    if (result.unsupported.length > 0) {
      toast.error(
        result.unsupported.length === 1
          ? `${attachmentFileName(result.unsupported[0])} isn’t a PDF, statement CSV or picture, so it was skipped`
          : `${result.unsupported.length} files aren’t PDFs, statement CSVs or pictures, so they were skipped`
      );
    }
    if (result.overflow > 0) toast.error('That’s more files than one statement keeps');
  }

  async function pickFinishFiles() {
    try {
      const picked = await openFileDialog({
        multiple: true,
        filters: [{ name: 'Statements', extensions: STATEMENT_FILE_EXTENSIONS }]
      });
      if (picked) addFinishPaths(Array.isArray(picked) ? picked : [picked]);
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t open the file picker'));
    }
  }
  // Finish sends unsaved marks with the same call, so dirty must not block it
  // — only a missing/invalid ending balance, an unbalanced statement, or an
  // empty selection does.
  let canFinish = $derived(
    !!res.data && endingBalance !== null && balanced && !saving && !finishing && checked.size > 0
  );

  // Jump straight to the candidate(s) that explain an off-by amount.
  let amountFilter = $state<Units | null>(null);
  let searchAmount = $derived.by(() => {
    const q = search.value.trim();
    return q ? parseStatementAmount(q, appSettings.value.locale) : null;
  });

  let filtered = $derived(
    filterAndSortCandidates(candidates, {
      query: search.value,
      queryAmount: searchAmount,
      amountFilter,
      sortBy: sort.sortBy,
      sortDir: sort.sortDir
    })
  );

  let hiddenCount = $derived(candidates.length - filtered.length);
  let duplicates = $derived(duplicateCandidateGuids(candidates));

  function toggle(splitGuid: string, next: boolean) {
    if (next) checked.add(splitGuid);
    else checked.delete(splitGuid);
    lastClicked = splitGuid;
  }

  function toggleAll(next: boolean) {
    for (const row of filtered) {
      if (next) checked.add(row.splitGuid);
      else checked.delete(row.splitGuid);
    }
    lastClicked = null;
  }

  /** Shift-click range: set every row between the last click and this one. */
  function rangeSelect(splitGuid: string) {
    const guids = rangeSplitGuids(filtered, lastClicked, splitGuid);
    if (guids.length === 0) return;
    const next = !checked.has(splitGuid);
    for (const g of guids) {
      if (next) checked.add(g);
      else checked.delete(g);
    }
    lastClicked = splitGuid;
  }

  // ── draft persistence ─────────────────────────────────────────────────────

  let draftFor = $state<string | null>(null);

  $effect(() => {
    const g = guid;
    if (!g || draftFor === g) return;
    draftFor = g;
    const draft = readReconcileDraft(g);
    if (!draft) return;
    endingBalanceInput = draft.endingBalance;
    // A `statement` URL param was shared/bookmarked explicitly, so it wins.
    if (draft.statementDate && !page.url.searchParams.has('statement')) {
      statementDate = draft.statementDate;
    }
  });

  $effect(() => {
    const g = draftFor;
    const balance = endingBalanceInput;
    const date = statementDate;
    if (!g) return;
    // Don't litter storage with pristine accounts.
    if (balance.trim() === '' && date === today.value) {
      removeReconcileDraft(g);
      return;
    }
    writeReconcileDraft(g, { endingBalance: balance, statementDate: date });
  });

  function clearDraft(g: string) {
    removeReconcileDraft(g);
    // Reset to the pristine form before releasing the key: the read effect would
    // otherwise re-seed `draftFor` and the write effect would immediately save
    // the still-populated inputs back to storage.
    endingBalanceInput = '';
    statementDate = today.value;
    draftFor = g;
  }

  // ── leaving with unsaved marks ────────────────────────────────────────────

  let leaveOpen = $state(false);
  let pendingLeaveUrl: string | null = null;
  let bypassGuard = $state(false);
  /** True when the prompt came from the window close button, not navigation. */
  let closeRequested = $state(false);

  // Closing the window with unsaved marks must prompt. SvelteKit's
  // `willUnload` has no native confirmation, so hook Tauri's close-requested
  // event (and `beforeunload` for the browser dev shell).
  $effect(() => {
    if (!dirty || bypassGuard) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    // Guard the Tauri-only call: getCurrentWindow() throws synchronously on a
    // plain-browser host, and a throwing effect corrupts Svelte's effect tree.
    if (isTauri()) {
      void getCurrentWindow()
        .onCloseRequested((event) => {
          event.preventDefault();
          pendingLeaveUrl = null;
          closeRequested = true;
          leaveOpen = true;
        })
        .then((fn) => {
          if (disposed) fn();
          else unlisten = fn;
        })
        .catch(() => {
          // Registration failed; the beforeunload listener below still prompts.
        });
    }
    const beforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', beforeUnload);
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener('beforeunload', beforeUnload);
    };
  });

  beforeNavigate((nav) => {
    if (bypassGuard || saving || !dirty) return;
    // Same-page query refinements (search, statement date) aren't leaving.
    const to = nav.to;
    if (to && to.route.id === page.route.id && to.url.pathname === page.url.pathname) return;
    if (nav.type === 'leave' || nav.willUnload) {
      // Window closes are handled by the close-requested effect; external links
      // fall back to the browser's unload prompt.
      nav.cancel();
      return;
    }
    if (!to) return;
    pendingLeaveUrl = to.url.href;
    leaveOpen = true;
    nav.cancel();
  });

  async function leaveWithoutSaving() {
    leaveOpen = false;
    bypassGuard = true;
    if (closeRequested) {
      await getCurrentWindow().destroy();
      return;
    }
    // The target is an already-resolved href captured from beforeNavigate.
    // eslint-disable-next-line svelte/no-navigation-without-resolve
    await goto(pendingLeaveUrl ?? resolve('/reconcile'));
  }

  async function saveAndLeave() {
    const ok = await save();
    if (!ok) return; // Stay put with the error toast and the marks intact.
    leaveOpen = false;
    bypassGuard = true;
    if (closeRequested) {
      await getCurrentWindow().destroy();
      return;
    }
    // The target is an already-resolved href captured from beforeNavigate.
    // eslint-disable-next-line svelte/no-navigation-without-resolve
    await goto(pendingLeaveUrl ?? resolve('/reconcile'));
  }

  // ── actions ───────────────────────────────────────────────────────────────

  async function save(): Promise<boolean> {
    const g = guid;
    if (!g) return false;
    const updates = pendingUpdates();
    if (updates.length === 0) return true;
    saving = true;
    try {
      await markReconcileSplits(g, statementDate, updates);
      toast.success('Progress saved');
      res.reload();
      return true;
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t save your progress'));
      return false;
    } finally {
      saving = false;
    }
  }

  async function finish() {
    const g = guid;
    if (!g || endingBalance === null) return;
    finishing = true;
    try {
      // Unsaved marks ride along with Finish so the balance check, the update
      // and the promotion commit (or roll back) as one transaction.
      const updates = pendingUpdates();
      const out = await finishReconciliation(g, statementDate, endingBalance, updates, finishPaths);
      toast.success(
        out.statementFileCount > 0
          ? `Reconciled ${plural(out.reconciledCount, 'split')} and kept ${plural(out.statementFileCount, 'statement file')}`
          : `Reconciled ${plural(out.reconciledCount, 'split')}`
      );
      clearDraft(g);
      bypassGuard = true;
      void goto(resolve('/reconcile'));
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t finish reconciling'));
    } finally {
      finishing = false;
    }
  }

  let undoOpen = $state(false);
  let undoing = $state(false);

  async function undoLastReconciliation() {
    const g = guid;
    if (!g) return;
    undoing = true;
    try {
      const out = await reopenLastReconciliation(g);
      toast.success(`Reopened ${plural(out.reopenedCount, 'split')}`);
      undoOpen = false;
      res.reload();
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t reopen the last statement'));
    } finally {
      undoing = false;
    }
  }

  function onSort(key: TxSortKey) {
    if (key === 'date' || key === 'description' || key === 'amount') sort.toggle(key);
  }

  function onWindowKeydown(e: KeyboardEvent) {
    // The create dialog's form saves itself on Ctrl+S.
    if (createLine) return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      if (dirty && !saving && !finishing) void save();
    }
  }
</script>

<svelte:head>
  <title>{res.data ? `Reconcile ${res.data.accountName} · Spendo` : 'Reconcile · Spendo'}</title>
  <meta name="description" content="Tick cleared transactions until the difference is zero" />
</svelte:head>

<svelte:window onkeydown={onWindowKeydown} />

{#snippet readOnlyHistory()}
  {#if statements.data && (statements.data.finished.length > 0 || statements.data.pending.length > 0)}
    <ReconcileStatementHistory statements={statements.data} writable={false} />
  {/if}
{/snippet}

<BookGate
  writes
  title="Reconcile"
  description="Tick cleared transactions until the difference is zero"
  readOnlyContent={readOnlyHistory}
>
  <div class="page-stack">
    <PageHeader
      title={res.data ? `Reconcile ${res.data.accountName}` : 'Reconcile'}
      breadcrumbs={[{ label: PAGE_META.reconcile.title, href: resolve('/reconcile') }]}
    >
      {#snippet description()}
        {#if res.data?.accountDescription}
          {res.data.accountDescription} &middot;
        {/if}
        Tick cleared transactions until the difference is zero, then finish.
      {/snippet}
      <Button
        variant="outline"
        disabled={!dirty || saving || finishing}
        {@attach tooltip('Save progress (Ctrl+S)')}
        onclick={() => void save()}
      >
        {saving ? 'Saving…' : 'Save progress'}
      </Button>
      <Button disabled={!canFinish || saving || finishing} onclick={openFinish}>
        {finishing ? 'Finishing…' : 'Finish reconciliation'}
      </Button>
      {#if res.data && res.data.lastReconciledDate && res.data.lastReconciledCount > 0}
        <OverflowMenu
          actions={[
            { label: 'Undo last statement', icon: Undo2, onSelect: () => (undoOpen = true) }
          ]}
        />
      {/if}
    </PageHeader>

    {#if (res.loading || dbBootstrapping.value) && !res.data && !res.error}
      <PageSkeleton variant="reconcile-detail" />
    {:else if res.data && !res.error}
      <DimWrapper active={res.loading} class="flex flex-col gap-6">
        <ReconcileKpiCards
          {currency}
          {startingBalance}
          {cleared}
          {target}
          {difference}
          {balanced}
          onFindDifference={() => {
            amountFilter = difference;
          }}
        />

        <ReconcileStatementForm
          bind:statementDate
          bind:endingBalanceInput
          {balanceIssue}
          checkedCount={checked.size}
          totalCount={candidates.length}
          {dirty}
          {balanced}
          lastReconciledDate={res.data.lastReconciledDate}
          maxDate={today.value}
        >
          {#snippet statementAction()}
            <Button
              variant="outline"
              size="sm"
              disabled={statementBusy}
              onclick={() => void pickStatement()}
            >
              <FileUp aria-hidden="true" class="size-4" />
              {statementBusy ? 'Reading…' : 'Match a statement CSV'}
            </Button>
          {/snippet}
        </ReconcileStatementForm>

        {#if statement && match}
          <ReconcileStatementMatch
            filename={statement.filename}
            {match}
            unreadable={statement.rows.length - lines.length}
            {currency}
            {checked}
            onCreate={(line) => (createLine = line)}
            onChangeColumns={() => (columnsOpen = true)}
            onClose={closeStatement}
          />
        {/if}

        <div class="flex flex-col gap-4">
          <FilterToolbar
            label="Filter transactions"
            idPrefix="reconcile"
            searchLabel="Search description, number, memo or amount"
            searchPlaceholder="Search description, number, memo or amount…"
            bind:search={searchInput}
            filters={[
              {
                key: 'amount',
                label: 'Amount',
                value:
                  amountFilter === null
                    ? null
                    : formatSignedCurrency(fromUnits(amountFilter), currency),
                clear: () => (amountFilter = null)
              }
            ]}
            onClear={() => search.set('')}
          />

          {#if hiddenCount > 0}
            <p class="text-sm text-muted-foreground">
              {plural(hiddenCount, 'transaction')} hidden by filters. “Mark all” only covers the
              {filtered.length} shown.
            </p>
          {/if}

          {#if candidates.length > 500}
            <p class="text-sm text-muted-foreground">
              This is a long list ({candidates.length} candidates). Reconciling an earlier statement date
              first keeps it manageable.
            </p>
          {/if}

          {#if filtered.length === 0}
            {#if search.value || amountFilter !== null}
              <FilteredEmptyState
                title="No matching transactions"
                onClear={() => {
                  searchInput = '';
                  search.set('');
                  amountFilter = null;
                }}
              />
            {:else}
              <EmptyState
                card
                title="Nothing to reconcile"
                description="No unreconciled transactions at or before the statement date."
              >
                {#snippet icon()}
                  <CircleCheck aria-hidden="true" class="text-muted-foreground" />
                {/snippet}
              </EmptyState>
            {/if}
          {:else}
            <ReconcileTable
              rows={filtered}
              {checked}
              {currency}
              {duplicates}
              sortBy={sort.sortBy}
              sortDir={sort.sortDir}
              {onSort}
              onToggle={toggle}
              onToggleAll={toggleAll}
              onRangeSelect={rangeSelect}
            />
          {/if}
        </div>
        {#if statements.data && (statements.data.finished.length > 0 || statements.data.pending.length > 0)}
          <ReconcileStatementHistory statements={statements.data} />
        {/if}
      </DimWrapper>
    {:else if res.error}
      <ErrorCard message={res.error} onRetry={() => res.reload()} />
    {:else if res.loading}
      <PageSkeleton variant="reconcile-detail" />
    {:else}
      <EmptyState
        card
        title="Choose a statement date"
        description="Enter a valid statement date to load reconciliation candidates."
      >
        {#snippet icon()}
          <CalendarDays aria-hidden="true" class="text-muted-foreground" />
        {/snippet}
      </EmptyState>
    {/if}
  </div>
</BookGate>

<ReconcileLeaveDialog
  bind:open={leaveOpen}
  {closeRequested}
  {saving}
  onStay={() => {
    leaveOpen = false;
    closeRequested = false;
  }}
  onLeave={leaveWithoutSaving}
  onSaveAndLeave={saveAndLeave}
/>

<ReconcileFinishDialog
  bind:open={confirmFinishOpen}
  checkedCount={checked.size}
  {finishing}
  paths={finishPaths}
  waiting={waitingFiles}
  {removingWaiting}
  onRemoveWaiting={(file) => void removeWaitingFile(file)}
  onAddFiles={() => void pickFinishFiles()}
  onRemovePath={(path) => (finishPaths = finishPaths.filter((p) => p !== path))}
  onConfirm={() => void finish()}
/>

{#if statementSource}
  <ReconcileStatementColumnsDialog
    bind:open={columnsOpen}
    detect={statementSource.detect}
    initial={statementSource.columns}
    reading={statementBusy}
    onApply={(columns, remember) => void readStatement(columns, remember)}
  />
{/if}

{#if res.data && guid}
  <ReconcileCreateDialog
    bind:line={createLine}
    accountGuid={guid}
    accountType={res.data.accountType}
    onCreated={statementTransactionCreated}
  />
{/if}

{#if drop.dragging && !createLine && !confirmFinishOpen && res.data}
  <div
    class="pointer-events-none fixed inset-4 z-40 flex items-center justify-center rounded-xl border-2 border-dashed border-primary/50 bg-background/80 backdrop-blur-sm"
  >
    <div class="flex flex-col items-center gap-3 text-center">
      <FileUp aria-hidden="true" class="size-7 text-primary" />
      <p class="text-sm font-medium">Drop the statement CSV to match it</p>
    </div>
  </div>
{/if}

{#if res.data && res.data.lastReconciledDate && res.data.lastReconciledCount > 0}
  <ReconcileUndoDialog
    bind:open={undoOpen}
    lastReconciledCount={res.data.lastReconciledCount}
    lastReconciledDate={res.data.lastReconciledDate}
    fileCount={statements.data?.finished[0]?.files.length ?? 0}
    {undoing}
    onConfirm={undoLastReconciliation}
  />
{/if}
