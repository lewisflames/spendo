import { formatDate } from '$lib/utils/format.svelte';

/** When another device claimed the book: its time today ("10:42"), else the
 * date too ("Nov 28, 10:42"). */
export function formatHolderSince(since: string, now = new Date()): string {
  const d = new Date(since);
  if (Number.isNaN(d.getTime())) return since;
  const sameDay = d.toDateString() === now.toDateString();
  return formatDate(
    d,
    sameDay
      ? { hour: '2-digit', minute: '2-digit' }
      : { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }
  );
}
