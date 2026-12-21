<script lang="ts">
  import { resolve } from '$app/paths';
  import { Button } from '$lib/components/ui/button';
  import * as Card from '$lib/components/ui/card';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import AppearanceCard from './appearance-card.svelte';
  import BackupsCard from './backups-card.svelte';
  import BookCard from './book-card.svelte';
  import DangerZoneCard from './danger-zone-card.svelte';
  import DisplayCard from './display-card.svelte';
  import ImportExportCard from './import-export-card.svelte';
  import ReportingCard from './reporting-card.svelte';
  import type { SettingsSectionId } from './settings-sections';
  import { resetSettings } from '$lib/stores/settings.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { toast } from '$lib/components/ui/sonner';
  import ListFilter from '@lucide/svelte/icons/list-filter';

  let { section }: { section: SettingsSectionId } = $props();

  function handleResetPreferences() {
    resetSettings();
    toast.success('Preferences reset');
  }
</script>

{#if section === 'appearance'}
  <AppearanceCard />
{:else if section === 'display'}
  <DisplayCard />
{:else if section === 'book'}
  <BookCard />
{:else if section === 'reporting'}
  <ReportingCard />
{:else if section === 'import-export'}
  <ImportExportCard />
  <Card.Root>
    <IconCardHeader
      title="Import rules"
      description="Send imported rows to a category by their description. Rules have their own page under Manage."
    >
      {#snippet icon()}
        <ListFilter aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
    </IconCardHeader>
    {#if dbSession.value}
      <Card.Content>
        <Button variant="outline" href={resolve('/import-rules')}>Manage import rules</Button>
      </Card.Content>
    {/if}
  </Card.Root>
{:else if section === 'backups'}
  <BackupsCard />
{:else if section === 'danger-zone'}
  <DangerZoneCard onResetPreferences={handleResetPreferences} />
{/if}
