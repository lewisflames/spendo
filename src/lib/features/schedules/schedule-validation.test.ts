import { describe, expect, it } from 'vitest';
import { makeSplitDraft } from '$lib/components/shared/split-editor';
import {
  scheduleIntervalUnit,
  scheduleOccurrenceUnit,
  validateScheduleForm,
  type ScheduleFormFields
} from './schedule-validation';

function baseFields(extra: Partial<ScheduleFormFields> = {}): ScheduleFormFields {
  return {
    name: 'Monthly rent',
    intervalMult: '1',
    startDate: '2026-01-01',
    endDate: '',
    maxOccurrences: '',
    payee: '',
    spreadTotal: false,
    splits: [makeSplitDraft(1), makeSplitDraft(2)],
    ...extra
  };
}

describe('validateScheduleForm', () => {
  it('accepts valid schedule fields', () => {
    const res = validateScheduleForm(baseFields());
    expect(res.valid).toBe(true);
    expect(res.nameError).toBe('');
    expect(res.endError).toBe('');
    expect(res.spreadError).toBe('');
  });

  it('flags missing or overly long names', () => {
    expect(validateScheduleForm(baseFields({ name: '   ' })).nameError).toBe(
      'Give this schedule a name'
    );
    expect(validateScheduleForm(baseFields({ name: 'a'.repeat(201) })).nameError).toBe(
      'Keep the name under 200 characters'
    );
  });

  it('validates interval multiplier and occurrence bounds', () => {
    expect(validateScheduleForm(baseFields({ intervalMult: '0' })).multError).not.toBe('');
    expect(validateScheduleForm(baseFields({ intervalMult: '1.5' })).multError).not.toBe('');
    expect(validateScheduleForm(baseFields({ intervalMult: '101' })).multError).not.toBe('');
    expect(validateScheduleForm(baseFields({ maxOccurrences: '0' })).countError).not.toBe('');
    expect(validateScheduleForm(baseFields({ maxOccurrences: '1201' })).countError).not.toBe('');
    expect(validateScheduleForm(baseFields({ maxOccurrences: '12' })).countError).toBe('');
  });

  it('validates start and end dates', () => {
    expect(validateScheduleForm(baseFields({ startDate: '' })).startError).toBe(
      'Pick a start date'
    );
    expect(validateScheduleForm(baseFields({ startDate: '2026-02-31' })).startError).toBe(
      'Pick a valid date'
    );
    expect(
      validateScheduleForm(baseFields({ startDate: '2026-03-01', endDate: '2026-02-28' })).endError
    ).toBe('The end date is before the start date');
  });

  it('validates spread total requirements', () => {
    expect(validateScheduleForm(baseFields({ spreadTotal: true })).spreadError).toBe(
      'Set how many times it repeats to spread the total'
    );
    expect(
      validateScheduleForm(
        baseFields({
          spreadTotal: true,
          maxOccurrences: '12',
          splits: [{ ...makeSplitDraft(1), showQuantity: true, quantity: '5' }, makeSplitDraft(2)]
        })
      ).spreadError
    ).toBe('A spread total can’t carry share quantities');
    expect(
      validateScheduleForm(baseFields({ spreadTotal: true, maxOccurrences: '12' })).spreadError
    ).toBe('');
  });
});

describe('schedule unit labels', () => {
  it('pluralizes interval and occurrence units', () => {
    expect(scheduleIntervalUnit('monthly', '1')).toBe('month');
    expect(scheduleIntervalUnit('monthly', '3')).toBe('months');
    expect(scheduleIntervalUnit('biweekly', '1')).toBe('× 2 weeks');
    expect(scheduleOccurrenceUnit('1')).toBe('occurrence');
    expect(scheduleOccurrenceUnit('12')).toBe('occurrences');
  });
});
