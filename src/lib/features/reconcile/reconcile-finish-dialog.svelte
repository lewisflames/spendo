<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { Button } from '$lib/components/ui/button';
  import * as Dialog from '$lib/components/ui/dialog';
  import FileText from '@lucide/svelte/icons/file-text';
  import Image from '@lucide/svelte/icons/image';
  import Paperclip from '@lucide/svelte/icons/paperclip';
  import Trash2 from '@lucide/svelte/icons/trash';
  import X from '@lucide/svelte/icons/x';
  import type { AttachmentInfo } from '$lib/tauri';
  import { attachmentFileName } from '$lib/features/transactions/attachment-utils';
  import { MAX_STATEMENT_FILES, isImagePath } from './statement-files';
  import { plural } from '$lib/utils/format.svelte';

  let {
    open = $bindable(),
    checkedCount,
    finishing,
    paths,
    waiting,
    removingWaiting = false,
    onRemoveWaiting,
    onAddFiles,
    onRemovePath,
    onConfirm
  }: {
    open: boolean;
    checkedCount: number;
    finishing: boolean;
    /** Files on disk this Finish keeps with the statement. */
    paths: string[];
    /** Files a reopened statement left waiting; this Finish keeps them too. */
    waiting: AttachmentInfo[];
    removingWaiting?: boolean;
    /** Deletes a waiting file from the book. */
    onRemoveWaiting: (file: AttachmentInfo) => void;
    onAddFiles: () => void;
    onRemovePath: (path: string) => void;
    onConfirm: () => void;
  } = $props();

  let full = $derived(paths.length + waiting.length >= MAX_STATEMENT_FILES);
</script>

<Dialog.Root bind:open>
  <Dialog.Content class="max-h-[90vh] overflow-y-auto sm:max-w-lg">
    <Dialog.Header>
      <Dialog.Title>Finish reconciliation?</Dialog.Title>
      <Dialog.Description>
        This saves your progress and marks the {checkedCount} ticked splits as reconciled. Editing a transaction
        later will ask before putting its splits back to New.
      </Dialog.Description>
    </Dialog.Header>

    <section class="flex flex-col gap-2" aria-labelledby="finish-statement-files">
      <div class="flex items-center justify-between gap-2">
        <h3 id="finish-statement-files" class="text-sm font-medium">Statement files</h3>
        <Button variant="outline" size="sm" disabled={finishing || full} onclick={onAddFiles}>
          <Paperclip aria-hidden="true" class="size-4" />
          Add file
        </Button>
      </div>
      {#if paths.length === 0 && waiting.length === 0}
        <p class="text-sm text-muted-foreground">
          Keep the statement you checked against with this reconciliation: a PDF, the CSV or a
          picture, up to {MAX_STATEMENT_FILES}.
        </p>
      {:else}
        <ul class="flex flex-col gap-1.5">
          {#each waiting as file (file.guid)}
            <li class="flex items-center gap-2 rounded-lg border px-3 py-2">
              {#if file.mimeType.startsWith('image/')}
                <Image aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
              {:else}
                <FileText aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
              {/if}
              <span class="min-w-0 flex-1">
                <span class="block truncate text-sm font-medium">{file.filename}</span>
                <span class="block text-xs text-muted-foreground">From the reopened statement</span>
              </span>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label="Delete {file.filename}"
                {@attach tooltip('Delete this file from the book')}
                disabled={finishing || removingWaiting}
                onclick={() => onRemoveWaiting(file)}
              >
                <Trash2 aria-hidden="true" class="size-4" />
              </Button>
            </li>
          {/each}
          {#each paths as path (path)}
            <li class="flex items-center gap-2 rounded-lg border px-3 py-2">
              {#if isImagePath(path)}
                <Image aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
              {:else}
                <FileText aria-hidden="true" class="size-4 shrink-0 text-muted-foreground" />
              {/if}
              <span class="min-w-0 flex-1">
                <span class="block truncate text-sm font-medium">{attachmentFileName(path)}</span>
                <span class="block text-xs text-muted-foreground">Kept when you finish</span>
              </span>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label="Don’t keep {attachmentFileName(path)}"
                {@attach tooltip('Don’t keep this file')}
                disabled={finishing}
                onclick={() => onRemovePath(path)}
              >
                <X aria-hidden="true" class="size-4" />
              </Button>
            </li>
          {/each}
        </ul>
        <p class="text-xs text-muted-foreground">
          {plural(paths.length + waiting.length, 'file')} will be kept in your book with this statement{full
            ? ` (the most it holds)`
            : ''}.
        </p>
      {/if}
    </section>

    <Dialog.Footer>
      <Button variant="outline" onclick={() => (open = false)} disabled={finishing}>Cancel</Button>
      <Button
        disabled={finishing}
        onclick={() => {
          open = false;
          onConfirm();
        }}
      >
        {finishing ? 'Finishing…' : 'Finish reconciliation'}
      </Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
