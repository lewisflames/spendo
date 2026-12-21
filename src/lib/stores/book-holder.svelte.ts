import { fetchBookHolder, type BookHolder } from '$lib/tauri';

/** The other device holding the open book, when it opened read-only because
 * of one (device presence); `null` otherwise. */
export const bookHolder = $state<{ value: BookHolder | null }>({ value: null });

let seq = 0;

/** Adopt a presence holder snapshot from `bootstrap_session` or `OpenedBook` without an IPC. */
export function setBookHolder(holder: BookHolder | null): void {
  seq += 1;
  bookHolder.value = holder;
}

/**
 * Ask who holds the open book (`open: false` clears it). The banner is a
 * hint, so failures just clear it; only the latest call's answer is kept.
 */
export async function refreshBookHolder(open: boolean): Promise<void> {
  const mine = ++seq;
  if (!open) {
    bookHolder.value = null;
    return;
  }
  try {
    const holder = await fetchBookHolder();
    if (mine === seq) bookHolder.value = holder;
  } catch {
    if (mine === seq) bookHolder.value = null;
  }
}
