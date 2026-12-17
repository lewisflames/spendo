import { describe, expect, it } from 'vitest';
import { toUnits } from '$lib/utils/units';
import type { Schedule } from '$lib/tauri';
import {
  frequencyLabel,
  isPostable,
  occurrenceLabel,
  SCHEDULE_STATUS_BADGE,
  scheduleStatus,
  upcomingSchedules
} from './schedule-utils';

function schedule(partial: Partial<Schedule> = {}): Schedule {
  return {
    guid: 'sched-1',
    name: 'Rent',
    frequency: 'monthly',
    intervalMult: 1,
    startDate: '2024-01-01',
    endDate: null,
    maxOccurrences: null,
    occurrencesPosted: 0,
    skippedCount: 0,
    nextDueDate: '2024-02-01',
    active: true,
    description: 'Monthly rent',
    num: null,
    notes: null,
    payee: null,
    splits: [],
    previewAmount: toUnits(1000),
    autoPost: false,
    spreadTotal: false,
    createdAt: '2024-01-01T00:00:00Z',
    ...partial
  };
}

describe('frequencyLabel', () => {
  it('names presets at ×1', () => {
    expect(frequencyLabel('daily', 1)).toBe('Daily');
    expect(frequencyLabel('weekly', 1)).toBe('Weekly');
    expect(frequencyLabel('biweekly', 1)).toBe('Every 2 weeks');
    expect(frequencyLabel('monthly', 1)).toBe('Monthly');
    expect(frequencyLabel('quarterly', 1)).toBe('Quarterly');
    expect(frequencyLabel('yearly', 1)).toBe('Yearly');
  });

  it('builds every-N labels', () => {
    expect(frequencyLabel('daily', 3)).toBe('Every 3 days');
    expect(frequencyLabel('weekly', 2)).toBe('Every 2 weeks');
    expect(frequencyLabel('monthly', 1)).toBe('Monthly');
    expect(frequencyLabel('monthly', 6)).toBe('Every 6 months');
    expect(frequencyLabel('quarterly', 2)).toBe('Every 2 quarters');
    expect(frequencyLabel('yearly', 2)).toBe('Every 2 years');
    expect(frequencyLabel('biweekly', 2)).toBe('Every 4 weeks');
  });
});

describe('scheduleStatus', () => {
  it('prioritizes paused, then completed, then due comparison', () => {
    expect(scheduleStatus(schedule({ active: false }), '2024-05-01')).toBe('paused');
    expect(scheduleStatus(schedule({ nextDueDate: null }), '2024-05-01')).toBe('completed');
    expect(scheduleStatus(schedule({ nextDueDate: '2024-05-01' }), '2024-05-01')).toBe('due');
    expect(scheduleStatus(schedule({ nextDueDate: '2024-04-30' }), '2024-05-01')).toBe('overdue');
    expect(scheduleStatus(schedule({ nextDueDate: '2024-06-01' }), '2024-05-01')).toBe('upcoming');
  });

  it('never badges a schedule due today as Overdue', () => {
    const badge =
      SCHEDULE_STATUS_BADGE[scheduleStatus(schedule({ nextDueDate: '2024-05-01' }), '2024-05-01')];
    expect(badge).toEqual({ label: 'Due today', tone: 'warning' });
  });

  it('keeps the normal state quiet and finished states muted', () => {
    expect(SCHEDULE_STATUS_BADGE.upcoming.tone).toBe('neutral');
    expect(SCHEDULE_STATUS_BADGE.overdue.tone).toBe('destructive');
    expect(SCHEDULE_STATUS_BADGE.paused.tone).toBe('muted');
    expect(SCHEDULE_STATUS_BADGE.completed.tone).toBe('muted');
  });
});

describe('isPostable', () => {
  it('allows due and overdue dates only', () => {
    expect(isPostable('2024-05-01', '2024-05-01')).toBe(true);
    expect(isPostable('2024-04-01', '2024-05-01')).toBe(true);
    expect(isPostable('2024-06-01', '2024-05-01')).toBe(false);
  });
});

describe('occurrenceLabel', () => {
  it('shows cap progress, posted/skipped counts, or a dash', () => {
    expect(occurrenceLabel(schedule({ maxOccurrences: 12, occurrencesPosted: 3 }))).toBe('3 of 12');
    // Skipped occurrences consume the cap too.
    expect(
      occurrenceLabel(schedule({ maxOccurrences: 12, occurrencesPosted: 3, skippedCount: 2 }))
    ).toBe('5 of 12');
    expect(occurrenceLabel(schedule({ occurrencesPosted: 3 }))).toBe('3 posted');
    expect(occurrenceLabel(schedule({ skippedCount: 2 }))).toBe('2 skipped');
    expect(occurrenceLabel(schedule({ occurrencesPosted: 3, skippedCount: 1 }))).toBe(
      '3 posted · 1 skipped'
    );
    expect(occurrenceLabel(schedule())).toBe('—');
  });
});

describe('upcomingSchedules', () => {
  const today = '2024-03-10';
  const names = (r: { items: Schedule[] }) => r.items.map((s) => s.name);

  it('lists active schedules by next due date and counts the rest', () => {
    const r = upcomingSchedules(
      [
        schedule({ guid: 'c', name: 'Gym', nextDueDate: '2024-03-20' }),
        schedule({ guid: 'a', name: 'Rent', nextDueDate: '2024-04-01' }),
        schedule({ guid: 'b', name: 'Power', nextDueDate: '2024-03-12' }),
        schedule({ guid: 'p', name: 'Paused', active: false, nextDueDate: '2024-03-11' }),
        schedule({ guid: 'd', name: 'Done', nextDueDate: null })
      ],
      today,
      2
    );
    expect(names(r)).toEqual(['Power', 'Gym']);
    expect(r.more).toBe(1);
  });

  it('never cuts a schedule that is already due', () => {
    const r = upcomingSchedules(
      [
        schedule({ guid: 'a', name: 'B', nextDueDate: '2024-03-01' }),
        schedule({ guid: 'b', name: 'A', nextDueDate: '2024-03-01' }),
        schedule({ guid: 'c', name: 'Today', nextDueDate: today }),
        schedule({ guid: 'd', name: 'Later', nextDueDate: '2024-03-11' })
      ],
      today,
      2
    );
    expect(names(r)).toEqual(['A', 'B', 'Today']);
    expect(r.more).toBe(1);
  });
});
