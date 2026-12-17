import { MediaQuery } from 'svelte/reactivity';
import { appSettings, saveSettings } from '$lib/stores/settings.svelte';
import {
  isSidebarCollapsed,
  SIDEBAR_AUTO_COLLAPSE_BELOW
} from '$lib/features/nav/sidebar-collapse';

const narrowWindow = new MediaQuery(`max-width: ${SIDEBAR_AUTO_COLLAPSE_BELOW - 1}px`);

/** Whether the sidebar shows icons only right now (stored choice, else the window width). */
export function sidebarCollapsed(): boolean {
  return isSidebarCollapsed(appSettings.value.sidebarCollapsed, narrowWindow.current);
}

/** Flips what's on screen and stores it as the user's choice. */
export function toggleSidebar(): void {
  saveSettings({ sidebarCollapsed: !sidebarCollapsed() });
}
