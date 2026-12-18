import type { SplitDraft } from '$lib/components/shared/split-editor';
import { normalizePayeeName, payeeNameError } from '$lib/features/payees/payee-utils';
import type { ScheduleFrequency } from '$lib/tauri';
import { isIsoDate } from '$lib/utils/date-utils.svelte';

export interface ScheduleFormFields {
  name: string;
  intervalMult: string;
  startDate: string;
  endDate: string;
  maxOccurrences: string;
  payee: string;
  spreadTotal: boolean;
  splits: readonly SplitDraft[];
}

export interface ScheduleValidation {
  nameError: string;
  payeeError: string;
  multError: string;
  startError: string;
  endError: string;
  countError: string;
  spreadError: string;
  valid: boolean;
}

/** Validate schedule form fields (independent of split balance/errors). */
export function validateScheduleForm(fields: ScheduleFormFields): ScheduleValidation {
  const trimmedName = fields.name.trim();
  const nameError = !trimmedName
    ? 'Give this schedule a name'
    : trimmedName.length > 200
      ? 'Keep the name under 200 characters'
      : '';

  const payeeError = payeeNameError(normalizePayeeName(fields.payee)) ?? '';

  const mult = Number(fields.intervalMult);
  const multError =
    !Number.isInteger(mult) || mult < 1 || mult > 100 ? 'Use a whole number between 1 and 100' : '';

  const startError = !fields.startDate
    ? 'Pick a start date'
    : !isIsoDate(fields.startDate)
      ? 'Pick a valid date'
      : '';

  let endError = '';
  if (fields.endDate) {
    if (!isIsoDate(fields.endDate)) endError = 'Pick a valid date';
    else if (!startError && fields.endDate < fields.startDate) {
      endError = 'The end date is before the start date';
    }
  }

  let countError = '';
  if (fields.maxOccurrences.trim()) {
    const count = Number(fields.maxOccurrences);
    if (!Number.isInteger(count) || count < 1 || count > 1200) {
      countError = 'Use a whole number between 1 and 1200';
    }
  }

  let spreadError = '';
  if (fields.spreadTotal) {
    if (!fields.maxOccurrences.trim()) {
      spreadError = 'Set how many times it repeats to spread the total';
    } else if (fields.splits.some((s) => s.showQuantity && s.quantity.trim())) {
      spreadError = 'A spread total can’t carry share quantities';
    }
  }

  const valid =
    !nameError &&
    !payeeError &&
    !multError &&
    !startError &&
    !endError &&
    !countError &&
    !spreadError;

  return {
    nameError,
    payeeError,
    multError,
    startError,
    endError,
    countError,
    spreadError,
    valid
  };
}

/** Unit label displayed next to the schedule interval multiplier input. */
export function scheduleIntervalUnit(frequency: ScheduleFrequency, intervalMult: string): string {
  const one = Math.abs(Number(intervalMult)) === 1;
  switch (frequency) {
    case 'daily':
      return one ? 'day' : 'days';
    case 'weekly':
      return one ? 'week' : 'weeks';
    case 'biweekly':
      return '× 2 weeks';
    case 'monthly':
      return one ? 'month' : 'months';
    case 'quarterly':
      return one ? 'quarter' : 'quarters';
    default:
      return one ? 'year' : 'years';
  }
}

/** Unit label displayed next to the max-occurrences input. */
export function scheduleOccurrenceUnit(maxOccurrences: string): string {
  return Math.abs(Number(maxOccurrences)) === 1 ? 'occurrence' : 'occurrences';
}
