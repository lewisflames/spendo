<script lang="ts">
  import type { Snippet } from 'svelte';
  import Lock from '@lucide/svelte/icons/lock';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { readOnlyReason } from '$lib/features/book/read-only';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import EmptyBookPrompt from '$lib/components/shared/empty-book-prompt.svelte';
  import EmptyState from '$lib/components/shared/empty-state.svelte';

  let {
    title,
    description,
    writes = false,
    readOnlyContent,
    children
  }: {
    title: string;
    description?: string;
    /** The page only writes (a create or edit form, the CSV import): a
     * read-only book gets a note instead of a form whose save is refused. */
    writes?: boolean;
    /** What a `writes` page still shows below the note in a read-only book. */
    readOnlyContent?: Snippet;
    children: Snippet;
  } = $props();

  let readOnly = $derived(writes ? readOnlyReason() : null);
</script>

{#if dbSession.value && readOnly}
  <div class="page-stack">
    <PageHeader {title} {description} />
    <EmptyState card title="This book is read-only" description={readOnly}>
      {#snippet icon()}
        <Lock aria-hidden="true" class="text-muted-foreground" />
      {/snippet}
    </EmptyState>
    {@render readOnlyContent?.()}
  </div>
{:else if dbSession.value || dbBootstrapping.value}
  {@render children()}
{:else}
  <div class="page-stack">
    <PageHeader {title} {description} />
    <EmptyBookPrompt />
  </div>
{/if}
