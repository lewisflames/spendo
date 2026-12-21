<script lang="ts">
  import { page } from '$app/state';
  import SettingsLayout from '$lib/features/settings/settings-layout.svelte';
  import {
    DEFAULT_SETTINGS_SECTION,
    isSettingsSection
  } from '$lib/features/settings/settings-sections';

  let { children } = $props();

  const section = $derived.by(() => {
    const s = page.params.section ?? '';
    return isSettingsSection(s) ? s : DEFAULT_SETTINGS_SECTION;
  });
</script>

<SettingsLayout {section}>
  {@render children()}
</SettingsLayout>
