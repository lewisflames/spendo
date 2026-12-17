/** Below this window width the sidebar starts as icons, unless a choice is stored. */
export const SIDEBAR_AUTO_COLLAPSE_BELOW = 1100;

/** How the sidebar starts: automatic (by width) or the choice the user stored. */
export type SidebarChoice = 'auto' | 'expanded' | 'collapsed';

/** The stored `sidebarCollapsed` setting as a choice: `null` follows the width. */
export function sidebarChoice(stored: boolean | null): SidebarChoice {
  return stored === null ? 'auto' : stored ? 'collapsed' : 'expanded';
}

/** The setting that stores a choice. */
export function storedSidebarCollapsed(choice: SidebarChoice): boolean | null {
  return choice === 'auto' ? null : choice === 'collapsed';
}

/** Whether the sidebar shows icons only: a stored choice wins, else a narrow window collapses it. */
export function isSidebarCollapsed(stored: boolean | null, narrow: boolean): boolean {
  return stored ?? narrow;
}
