import type { StatusBadge } from './status';

/** Reconcile state ('n'/'c'/'y') as a status badge: Cleared marks still need finishing. */
export function statusFor(reconcileState?: string | null): StatusBadge {
  if (reconcileState === 'y') return { label: 'Reconciled', tone: 'muted' };
  if (reconcileState === 'c') return { label: 'Cleared', tone: 'warning' };
  return { label: 'New', tone: 'neutral' };
}
