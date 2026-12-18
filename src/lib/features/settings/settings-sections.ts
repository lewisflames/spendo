import type { Component } from 'svelte';
import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
import BookOpen from '@lucide/svelte/icons/book-open';
import DatabaseBackup from '@lucide/svelte/icons/database-backup';
import Palette from '@lucide/svelte/icons/palette';
import Receipt from '@lucide/svelte/icons/receipt';
import Rows3 from '@lucide/svelte/icons/rows-3';
import TriangleAlert from '@lucide/svelte/icons/triangle-alert';

/** Settings' rail, in order. The first one is what `/settings` opens. */
export const SETTINGS_SECTIONS = [
  { id: 'appearance', label: 'Appearance', icon: Palette },
  { id: 'display', label: 'Display', icon: Rows3 },
  { id: 'book', label: 'Book', icon: BookOpen },
  { id: 'reporting', label: 'Reporting', icon: Receipt },
  { id: 'import-export', label: 'Import and export', icon: ArrowLeftRight },
  { id: 'backups', label: 'Backups', icon: DatabaseBackup },
  { id: 'danger-zone', label: 'Danger zone', icon: TriangleAlert }
] as const satisfies readonly { id: string; label: string; icon: Component }[];

export type SettingsSectionId = (typeof SETTINGS_SECTIONS)[number]['id'];

export const DEFAULT_SETTINGS_SECTION: SettingsSectionId = 'appearance';

export function isSettingsSection(value: string): value is SettingsSectionId {
  return SETTINGS_SECTIONS.some((s) => s.id === value);
}
