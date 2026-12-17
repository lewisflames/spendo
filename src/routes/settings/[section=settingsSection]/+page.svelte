<script lang="ts">
  import { page } from '$app/state';
  import SettingsPage from '$lib/features/settings/settings-page.svelte';
  import {
    DEFAULT_SETTINGS_SECTION,
    isSettingsSection
  } from '$lib/features/settings/settings-sections';

  // The route's matcher already refused unknown sections.
  const section = $derived.by(() => {
    const s = page.params.section ?? '';
    return isSettingsSection(s) ? s : DEFAULT_SETTINGS_SECTION;
  });
</script>

<SettingsPage {section} />
