import type { Component } from 'svelte';
import { toast } from '$lib/components/ui/sonner';
import { undoChange, type UndoEntry } from '$lib/tauri';
import { bookRevision, refreshSession } from '$lib/stores/db.svelte';
import { errKind, errMsg } from '$lib/utils/error';
import UndoButton from './undo-button.svelte';

/** Undo lives in memory only (`undo.rs`); the toast's button says so. */
export const UNDO_HINT = 'Undo lasts until Spendo restarts or the book reloads';

/** Undoable toasts stay up longer than the default 4 s, so Undo is reachable. */
const UNDO_TOAST_MS = 8000;

/**
 * Success toast for a recorded change, with an Undo action when the backend
 * returned an entry (a change that wrote nothing has none).
 */
export function toastUndoable(message: string, entry: UndoEntry | null | undefined): void {
  if (!entry) {
    toast.success(message);
    return;
  }
  const id = `undo-${entry.id}`;
  // svelte-sonner renders a component action without props, so bind them here.
  const action: Component = (internals, props) =>
    UndoButton(internals, { ...props, entry, toastId: id });
  toast.success(message, { id, action, duration: UNDO_TOAST_MS });
}

function lowerFirst(text: string): string {
  return text.charAt(0).toLowerCase() + text.slice(1);
}

/**
 * Undo `id` (a toast's entry) or, without one, the newest change
 * (Ctrl/Cmd+Z), then refetch the page. A refusal (the rows changed since)
 * shows the backend's reason.
 */
export async function undoLastChange(id?: number): Promise<void> {
  try {
    const entry = await undoChange(id);
    toast.success(`Undone: ${lowerFirst(entry.label)}`);
    bookRevision.value += 1;
    refreshSession();
  } catch (e: unknown) {
    if (id === undefined && errKind(e) === 'notFound') toast.info(errMsg(e, 'Nothing to undo'));
    else toast.error(errMsg(e, 'We couldn’t undo that'));
  }
}
