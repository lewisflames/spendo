import { browser } from '$app/environment';
import { fetchTitleBar, setTitleBarStyle, type TitleBarInfo, type TitleBarStyle } from '$lib/tauri';

const TITLE_BAR_HINT_KEY = 'spendo-title-bar-current';

function readCachedStyle(): TitleBarStyle | null {
  if (!browser) return null;
  try {
    const raw = localStorage.getItem(TITLE_BAR_HINT_KEY);
    return raw === 'native' || raw === 'custom' ? raw : null;
  } catch {
    return null;
  }
}

function writeCachedStyle(style: TitleBarStyle): void {
  if (!browser) return;
  try {
    localStorage.setItem(TITLE_BAR_HINT_KEY, style);
  } catch {
    // storage unavailable
  }
}

/**
 * Cached Linux title bar style from the previous launch so the title bar can
 * reserve WindowControls space on first paint before `fetch_title_bar` answers.
 */
export function getCachedTitleBarCurrent(): TitleBarStyle | null {
  return readCachedStyle();
}

/**
 * The title bar this window was created with (`current`) and the one saved
 * for the next launch (`style`, Linux only). `null` until the desktop shell
 * answers; a plain browser never asks.
 */
export const titleBar = $state<{ value: TitleBarInfo | null }>({ value: null });

/**
 * Ask once per window. If it fails, fall back to Spendo's own bar: drawing
 * window controls a decorated window doesn't need beats an undecorated one
 * with no close button. The setting is hidden then, since it couldn't be read.
 */
export async function loadTitleBar(): Promise<void> {
  try {
    const info = await fetchTitleBar();
    titleBar.value = info;
    writeCachedStyle(info.current);
  } catch {
    titleBar.value = { configurable: false, style: 'custom', current: 'custom' };
  }
}

/** Save the style for the next launch; this window keeps its own. */
export async function saveTitleBarStyle(style: TitleBarStyle): Promise<void> {
  const info = await setTitleBarStyle(style);
  titleBar.value = info;
  writeCachedStyle(info.style);
}
