<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { Button } from '$lib/components/ui/button';
  import Trash2 from '@lucide/svelte/icons/trash';

  let {
    confirming,
    deleting = false,
    disabled = false,
    label,
    hint = 'Delete',
    confirmLabel = 'Confirm delete',
    prompt,
    onRequest,
    onConfirm,
    onCancel
  }: {
    confirming: boolean;
    deleting?: boolean;
    disabled?: boolean;
    label: string;
    hint?: string;
    confirmLabel?: string;
    prompt?: string;
    onRequest: () => void;
    onConfirm: () => void;
    onCancel: () => void;
  } = $props();
</script>

{#if confirming}
  {#if prompt}
    <span class="text-xs text-destructive">{prompt}</span>
  {/if}
  <Button variant="destructive" size="sm" onclick={onConfirm} disabled={disabled || deleting}>
    {deleting ? 'Deleting…' : confirmLabel}
  </Button>
  <Button variant="ghost" size="sm" onclick={onCancel} disabled={disabled || deleting}>
    Cancel
  </Button>
{:else}
  <Button
    variant="ghost"
    size="icon-sm"
    class="text-destructive hover:text-destructive"
    aria-label={label}
    {@attach tooltip(hint)}
    disabled={disabled || deleting}
    onclick={onRequest}
  >
    <Trash2 aria-hidden="true" class="size-4" />
  </Button>
{/if}
