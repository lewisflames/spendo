import { dbSession } from '$lib/stores/db.svelte';
import { bookHolder } from '$lib/stores/book-holder.svelte';

/**
 * Whether the open book takes writes. A book saved by a newer Spendo and one
 * another device holds (device presence) both open with `summary.readOnly`,
 * so this one flag covers both. Reads stores, so call it from a `$derived`
 * or the template.
 */
export function bookWritable(): boolean {
  return !!dbSession.value && !dbSession.value.summary.readOnly;
}

/**
 * Why writes are off, for the tooltip on a disabled write action; `null`
 * while the book is writable (or none is open).
 */
export function readOnlyReason(): string | null {
  const summary = dbSession.value?.summary;
  if (!summary?.readOnly) return null;
  const holder = bookHolder.value;
  return holder
    ? `Read-only while ${holder.deviceName} has this book open`
    : 'Read-only: a newer Spendo saved this book';
}
