<script lang="ts">
  import FolderOpen from '@lucide/svelte/icons/folder-open';
  import ScrollText from '@lucide/svelte/icons/scroll-text';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
  import { toast } from '$lib/components/ui/sonner';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import { openLogsFolder } from '$lib/tauri';
  import { errMsg } from '$lib/utils/error';

  async function handleOpen() {
    try {
      await openLogsFolder();
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t open the logs folder'));
    }
  }
</script>

<Card.Root>
  <IconCardHeader title="Logs">
    {#snippet icon()}
      <ScrollText aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </IconCardHeader>
  <Card.Content class="flex flex-col items-start gap-4">
    <p class="text-sm text-muted-foreground">
      Spendo logs startups, book upgrades, backups and errors. The log never holds amounts, payees
      or descriptions, so you can attach it when you report a problem.
    </p>
    <Button variant="outline" onclick={handleOpen}>
      <FolderOpen aria-hidden="true" class="size-4" />
      Open logs folder
    </Button>
  </Card.Content>
</Card.Root>
