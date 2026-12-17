import type { Schedule, ScheduleFrequency } from '$lib/tauri';
import type { StatusBadge } from '$lib/utils/status';

export const FREQUENCY_OPTIONS: { value: ScheduleFrequency; label: string }[] = [
  { value: 'daily', label: 'Daily' },
  { value: 'weekly', label: 'Weekly' },
  { value: 'biweekly', label: 'Every 2 weeks' },
  { value: 'monthly', label: 'Monthly' },
  { value: 'quarterly', label: 'Quarterly' },
  { value: 'yearly', label: 'Yearly' }
];

const SINGULAR: Record<ScheduleFrequency, string> = {
  daily: 'day',
  weekly: 'week',
  biweekly: '2 weeks',
  monthly: 'month',
  quarterly: 'quarter',
  yearly: 'year'
};

const PLURAL: Record<ScheduleFrequency, string> = {
  daily: 'days',
  weekly: 'weeks',
  biweekly: '2 weeks',
  monthly: 'months',
  quarterly: 'quarters',
  yearly: 'years'
};

/**
 * Human label for a recurrence rule: the preset name at ×1 ("Monthly",
 * "Every 2 weeks"), otherwise "Every N <units>" ("Every 3 months").
 */
export function frequencyLabel(frequency: ScheduleFrequency, intervalMult: number): string {
  if (intervalMult <= 1) {
    switch (frequency) {
      case 'daily':
        return 'Daily';
      case 'weekly':
        return 'Weekly';
      case 'biweekly':
        return 'Every 2 weeks';
      case 'monthly':
        return 'Monthly';
      case 'quarterly':
        return 'Quarterly';
      case 'yearly':
        return 'Yearly';
    }
  }
  if (frequency === 'biweekly') return `Every ${2 * intervalMult} weeks`;
  return `Every ${intervalMult} ${intervalMult === 1 ? SINGULAR[frequency] : PLURAL[frequency]}`;
}

export type ScheduleStatus = 'paused' | 'completed' | 'overdue' | 'due' | 'upcoming';

/**
 * Card/table status for a schedule against `today` (YYYY-MM-DD, lexicographic
 * comparison is safe for zero-padded ISO dates).
 */
export function scheduleStatus(schedule: Schedule, today: string): ScheduleStatus {
  if (!schedule.active) return 'paused';
  if (!schedule.nextDueDate) return 'completed';
  if (schedule.nextDueDate < today) return 'overdue';
  return schedule.nextDueDate === today ? 'due' : 'upcoming';
}

/** Each schedule status on the status badge scale: due today is never Overdue. */
export const SCHEDULE_STATUS_BADGE: Record<ScheduleStatus, StatusBadge> = {
  upcoming: { label: 'Scheduled', tone: 'neutral' },
  due: { label: 'Due today', tone: 'warning' },
  overdue: { label: 'Overdue', tone: 'destructive' },
  paused: { label: 'Paused', tone: 'muted' },
  completed: { label: 'Completed', tone: 'muted' }
};

/** A reminder can be posted once its due date has arrived (never before). */
export function isPostable(nextDueDate: string, today: string): boolean {
  return nextDueDate <= today;
}

/** "3 of 12" / "3 posted" / "2 skipped" / "3 posted · 1 skipped" progress. */
export function occurrenceLabel(schedule: Schedule): string {
  const passed = schedule.occurrencesPosted + schedule.skippedCount;
  if (schedule.maxOccurrences) return `${passed} of ${schedule.maxOccurrences}`;
  const parts: string[] = [];
  if (schedule.occurrencesPosted > 0) parts.push(`${schedule.occurrencesPosted} posted`);
  if (schedule.skippedCount > 0) parts.push(`${schedule.skippedCount} skipped`);
  return parts.length > 0 ? parts.join(' · ') : '—';
}

/** A schedule with an occurrence still to come. */
export type DueSchedule = Schedule & { nextDueDate: string };

/**
 * Active schedules by next due date: every one that can be posted now, then
 * the next ones until `limit` rows (due ones are never cut). `more` counts the
 * active schedules left out.
 */
export function upcomingSchedules(
  schedules: Schedule[],
  today: string,
  limit: number
): { items: DueSchedule[]; more: number } {
  const active = schedules
    .filter((s): s is DueSchedule => s.active && s.nextDueDate !== null)
    .sort((a, b) => a.nextDueDate.localeCompare(b.nextDueDate) || a.name.localeCompare(b.name));
  const due = active.filter((s) => isPostable(s.nextDueDate, today)).length;
  const items = active.slice(0, Math.max(limit, due));
  return { items, more: active.length - items.length };
}
