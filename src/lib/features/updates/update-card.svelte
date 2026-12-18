<script lang="ts">
  import { openUrl } from '@tauri-apps/plugin-opener';
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
  import { Progress } from '$lib/components/ui/progress';
  import { Switch } from '$lib/components/ui/switch';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import SettingSelectRow from '$lib/features/settings/setting-select-row.svelte';
  import { appSettings, saveSettings } from '$lib/stores/settings.svelte';
  import {
    canSelfUpdate,
    checkForUpdates,
    installUpdate,
    updates
  } from '$lib/stores/updates.svelte';

  const AUR_URL = 'https://aur.archlinux.org/packages/spendo-bin';
  const AUR_COMMAND = 'yay -Syu spendo-bin';
  const RELEASES_URL = 'https://github.com/lewisflames/spendo/releases/latest';

  let percent = $derived(
    updates.value.progress === null ? null : Math.round(updates.value.progress * 100)
  );

  function handleCheck() {
    void checkForUpdates();
  }

  function handleInstall() {
    void installUpdate();
  }

  function handleRetry() {
    if (canSelfUpdate() && updates.value.version) {
      void installUpdate();
    } else {
      void checkForUpdates();
    }
  }

  function handleViewAur() {
    // Native opener; a failure is non-fatal, the command is on screen.
    void openUrl(AUR_URL).catch(() => {});
  }

  function handleViewRelease() {
    void openUrl(RELEASES_URL).catch(() => {});
  }
</script>

<Card.Root id="updates" class="scroll-mt-(--page-padding)">
  <IconCardHeader title="Updates">
    {#snippet icon()}
      <RefreshCw aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </IconCardHeader>
  <Card.Content class="flex flex-col items-start gap-4">
    <div aria-live="polite" class="flex w-full flex-col items-start gap-3">
      {#if updates.value.status === 'idle'}
        <p class="text-sm text-muted-foreground">Check for a newer release of Spendo</p>
        <Button onclick={handleCheck}>Check for updates</Button>
      {:else if updates.value.status === 'checking'}
        <Button disabled>
          <LoaderCircle aria-hidden="true" class="size-4 animate-spin" />
          Checking…
        </Button>
      {:else if updates.value.status === 'up-to-date'}
        <p class="text-sm text-muted-foreground">You’re on the latest version.</p>
        <Button variant="outline" onclick={handleCheck}>Check again</Button>
      {:else if updates.value.status === 'available'}
        <p class="text-sm">
          Version <span class="font-medium">{updates.value.version}</span> is available.
        </p>
        {#if updates.value.notes}
          <p class="line-clamp-4 text-sm whitespace-pre-line text-muted-foreground">
            {updates.value.notes}
          </p>
        {/if}
        {#if updates.value.installKind === 'selfUpdate'}
          <Button onclick={handleInstall}>
            <RefreshCw aria-hidden="true" class="size-4" />
            Download &amp; install
          </Button>
        {:else if updates.value.installKind === 'packageManager'}
          <p class="text-sm text-muted-foreground">
            Update through your package manager. On Arch Linux:
          </p>
          <code class="block rounded-md bg-muted px-2 py-1 font-mono text-xs">{AUR_COMMAND}</code>
          <div class="flex flex-wrap items-center gap-2">
            <Button variant="outline" onclick={handleViewAur}>
              <ExternalLink aria-hidden="true" class="size-4" />
              View on AUR
            </Button>
            <Button variant="outline" onclick={handleCheck}>Check again</Button>
          </div>
        {:else}
          <p class="text-sm text-muted-foreground">
            This build of Spendo can’t update itself. Download the new release instead.
          </p>
          <div class="flex flex-wrap items-center gap-2">
            <Button variant="outline" onclick={handleViewRelease}>
              <ExternalLink aria-hidden="true" class="size-4" />
              View release
            </Button>
            <Button variant="outline" onclick={handleCheck}>Check again</Button>
          </div>
        {/if}
      {:else if updates.value.status === 'downloading'}
        <p class="text-sm">
          Downloading update…{percent === null ? '' : ` ${percent}%`}
        </p>
        <Progress aria-label="Download progress" value={percent ?? null} class="w-full" />
      {:else}
        <p class="text-sm text-destructive">{updates.value.error}</p>
        <Button variant="outline" onclick={handleRetry}>Try again</Button>
      {/if}
    </div>
    <SettingSelectRow
      class="w-full border-t pt-4"
      label="Check automatically"
      description="After startup, then once a day; nothing installs without you"
    >
      <Switch
        checked={appSettings.value.autoUpdateCheck}
        onCheckedChange={(v) => saveSettings({ autoUpdateCheck: v })}
        aria-label="Check for updates automatically"
      />
    </SettingSelectRow>
  </Card.Content>
</Card.Root>
