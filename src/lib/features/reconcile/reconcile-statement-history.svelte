<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import InlineDeleteConfirm from '$lib/components/shared/inline-delete-confirm.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import { open as openFileDialog } from '@tauri-apps/plugin-dialog';
  import FileText from '@lucide/svelte/icons/file-text';
  import History from '@lucide/svelte/icons/rotate-ccw-clock';
  import Image from '@lucide/svelte/icons/image';
  import Plus from '@lucide/svelte/icons/plus';
  import {
    addReconcileStatementFiles,
    deleteReconcileStatementFile,
    openReconcileStatementFile,
    type AttachmentInfo,
    type ReconcileStatements
  } from '$lib/tauri';
  import { attachmentFileName } from '$lib/features/transactions/attachment-utils';
  import {
    MAX_STATEMENT_FILES,
    STATEMENT_FILE_EXTENSIONS,
    isStatementFile,
    statementFileRoom
  } from './statement-files';
  import { errMsg } from '$lib/utils/error';
  import { formatBytes, formatDate, plural } from '$lib/utils/format.svelte';

  /** Statements listed before "Show all". */
  const SHOWN = 6;

  let {
    statements,
    writable = true
  }: {
    statements: ReconcileStatements;
    /** A read-only book only lists and opens files. */
    writable?: boolean;
  } = $props();

  let showAll = $state(false);
  let busy = $state(false);
  let confirmDelete = $state<string | null>(null);

  let finished = $derived(showAll ? statements.finished : statements.finished.slice(0, SHOWN));

  async function addFiles(batchGuid: string, files: AttachmentInfo[]) {
    if (busy) return;
    let picked: string | string[] | null;
    try {
      picked = await openFileDialog({
        multiple: true,
        filters: [{ name: 'Statements', extensions: STATEMENT_FILE_EXTENSIONS }]
      });
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t open the file picker'));
      return;
    }
    if (!picked) return;
    const all = Array.isArray(picked) ? picked : [picked];
    const paths = all.filter(isStatementFile);
    if (paths.length < all.length) {
      toast.error('Only PDFs, statement CSVs and pictures can be kept, so some were skipped');
    }
    if (paths.length === 0) return;
    if (paths.length > statementFileRoom(files)) {
      toast.error(`Up to ${MAX_STATEMENT_FILES} files per statement`);
      return;
    }
    busy = true;
    try {
      const added = await addReconcileStatementFiles({ batchGuid, paths });
      toast.success(
        added.length === 1 ? `Kept ${attachmentFileName(paths[0])}` : `Kept ${added.length} files`
      );
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t keep that file'));
    } finally {
      busy = false;
    }
  }

  async function openFile(file: AttachmentInfo) {
    if (busy) return;
    busy = true;
    try {
      await openReconcileStatementFile(file.guid);
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t open that file'));
    } finally {
      busy = false;
    }
  }

  async function deleteFile(file: AttachmentInfo) {
    if (busy) return;
    busy = true;
    try {
      await deleteReconcileStatementFile(file.guid);
      confirmDelete = null;
      toast.success(`Deleted ${file.filename}`);
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t delete that file'));
    } finally {
      busy = false;
    }
  }
</script>

{#snippet fileRow(file: AttachmentInfo)}
  <li class="flex items-center gap-2 rounded-lg border border-border-subtle px-3 py-1.5">
    {#if file.mimeType.startsWith('image/')}
      <Image aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
    {:else}
      <FileText aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
    {/if}
    <button
      type="button"
      class="min-w-0 flex-1 cursor-pointer truncate text-left text-sm font-medium hover:underline focus-visible:underline focus-visible:outline-none"
      disabled={busy}
      {@attach tooltip(`Open ${file.filename}`)}
      onclick={() => openFile(file)}
    >
      {file.filename}
    </button>
    <span class="shrink-0 text-xs text-muted-foreground tabular-nums">
      {formatBytes(file.byteSize)}
    </span>
    {#if writable}
      <InlineDeleteConfirm
        confirming={confirmDelete === file.guid}
        deleting={busy && confirmDelete === file.guid}
        disabled={busy}
        label="Delete {file.filename}"
        hint="Delete file"
        confirmLabel="Delete"
        onRequest={() => (confirmDelete = file.guid)}
        onConfirm={() => void deleteFile(file)}
        onCancel={() => (confirmDelete = null)}
      />
    {/if}
  </li>
{/snippet}

<Card.Root role="region" aria-label="Finished statements">
  <IconCardHeader
    title="Finished statements"
    description="Statements reconciled in Spendo and the files kept with them"
  >
    {#snippet icon()}
      <History aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </IconCardHeader>
  <Card.Content class="flex flex-col gap-4">
    {#if statements.pending.length > 0}
      <section class="flex flex-col gap-2" aria-labelledby="statement-files-waiting">
        <div>
          <h3 id="statement-files-waiting" class="text-sm font-medium">Waiting for Finish</h3>
          <p class="text-xs text-muted-foreground">
            From a reopened statement. The next Finish keeps them.
          </p>
        </div>
        <ul class="flex flex-col gap-1.5">
          {#each statements.pending as file (file.guid)}
            {@render fileRow(file)}
          {/each}
        </ul>
      </section>
    {/if}
    <ul class="flex flex-col divide-y divide-border-subtle">
      {#each finished as statement (statement.guid)}
        <li class="flex flex-col gap-2 py-3 first:pt-0 last:pb-0">
          <div class="flex items-center justify-between gap-3">
            <div class="min-w-0">
              <p class="text-sm font-medium">Through {formatDate(statement.throughDate)}</p>
              <p class="text-xs text-muted-foreground">
                {plural(statement.splitCount, 'split')} &middot; finished {formatDate(
                  statement.finishedAt
                )}
              </p>
            </div>
            {#if writable && statementFileRoom(statement.files) > 0}
              <Button
                variant="ghost"
                size="sm"
                disabled={busy}
                aria-label="Add file to the statement through {formatDate(statement.throughDate)}"
                onclick={() => addFiles(statement.guid, statement.files)}
              >
                <Plus aria-hidden="true" class="size-4" />
                Add file
              </Button>
            {/if}
          </div>
          {#if statement.files.length > 0}
            <ul class="flex flex-col gap-1.5">
              {#each statement.files as file (file.guid)}
                {@render fileRow(file)}
              {/each}
            </ul>
          {/if}
        </li>
      {/each}
    </ul>
    {#if statements.finished.length > SHOWN}
      <Button variant="ghost" size="sm" class="self-start" onclick={() => (showAll = !showAll)}>
        {showAll ? 'Show fewer' : `Show all ${statements.finished.length}`}
      </Button>
    {/if}
  </Card.Content>
</Card.Root>
