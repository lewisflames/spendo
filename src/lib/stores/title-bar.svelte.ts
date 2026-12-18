import { fetchTitleBar, setTitleBarStyle, type TitleBarInfo, type TitleBarStyle } from '$lib/tauri';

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
    titleBar.value = await fetchTitleBar();
  } catch {
    titleBar.value = { configurable: false, style: 'custom', current: 'custom' };
  }
}

/** Save the style for the next launch; this window keeps its own. */
export async function saveTitleBarStyle(style: TitleBarStyle): Promise<void> {
  titleBar.value = await setTitleBarStyle(style);
}
