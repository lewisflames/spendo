import type { BadgeVariant } from '$lib/components/ui/badge';

/**
 * The one badge scale for statuses (schedules, reconcile states, import rows): the normal
 * state stays quiet so the busiest state on a page is never the loudest badge.
 * - `neutral`: the normal state (Scheduled, New, Ready)
 * - `warning`: needs attention soon (Due today, Cleared)
 * - `destructive`: late or failed (Overdue, Error)
 * - `muted`: finished or set aside (Paused, Completed, Reconciled, Duplicate)
 */
export type StatusTone = 'neutral' | 'warning' | 'destructive' | 'muted';

export const STATUS_VARIANT = {
  neutral: 'secondary',
  warning: 'warning',
  destructive: 'destructive',
  muted: 'muted'
} as const satisfies Record<StatusTone, BadgeVariant>;

/** A status badge's label and its place on the scale. */
export interface StatusBadge {
  label: string;
  tone: StatusTone;
}
