import { sidebarCollapsed, toggleSidebar } from '$lib/stores/sidebar.svelte';
import { getContext, setContext } from 'svelte';

class SidebarState {
  get collapsed() {
    return sidebarCollapsed();
  }

  toggle() {
    toggleSidebar();
  }
}

const SYMBOL_KEY = 'scn-sidebar';

export function setSidebar(): SidebarState {
  return setContext(Symbol.for(SYMBOL_KEY), new SidebarState());
}

export function useSidebar(): SidebarState {
  return getContext(Symbol.for(SYMBOL_KEY));
}
