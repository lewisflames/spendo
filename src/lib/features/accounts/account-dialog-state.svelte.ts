import { bookWritable } from '$lib/features/book/read-only';

/**
 * Shared create-account dialog. Mounted once in the layout and opened from the
 * command palette and empty states so account creation no longer needs a
 * dedicated accounts route.
 */
export const accountDialog = $state({ value: false });

export function openAccountDialog(): void {
  // A read-only book refuses the save; its buttons are disabled already.
  if (!bookWritable()) return;
  accountDialog.value = true;
}
