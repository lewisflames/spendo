import { describe, expect, it } from 'vitest';
import type { CsvDetectResult } from '$lib/tauri';
import { createDefaultMappingState, mappingStateFromDetect, toCsvMapping } from './mapping-state';

function baseDetect(extra: Partial<CsvDetectResult> = {}): CsvDetectResult {
  return {
    encoding: 'utf-8',
    delimiter: ',',
    hasHeader: true,
    headers: ['Date', 'Description', 'Amount', 'Posted', 'Merchant', 'Balance'],
    columnCount: 6,
    rowCount: 10,
    sampleRows: [],
    filename: 'bank.csv',
    sha256: 'abc',
    signature: 'sig',
    preset: null,
    ...extra
  };
}

describe('mappingStateFromDetect', () => {
  it('restores dateCol and descCol (and clamps all columns) from a saved preset', () => {
    const detect = baseDetect({
      preset: {
        name: 'Bank preset',
        signature: 'sig',
        encoding: 'utf-8',
        delimiter: ';',
        hasHeader: false,
        datePreference: 'mdy',
        targetAccountGuid: 'acct-bank',
        offsetAccountGuid: 'acct-food',
        mapping: {
          dateCol: 3,
          descCol: 4,
          amountCol: 2,
          debitCol: null,
          creditCol: null,
          numCol: 1,
          notesCol: 99,
          balanceCol: 5
        }
      }
    });

    const { mapping, presetApplied, presetAccounts } = mappingStateFromDetect(
      detect,
      createDefaultMappingState()
    );

    expect(presetApplied).toBe(true);
    expect(presetAccounts).toEqual({ target: 'acct-bank', offset: 'acct-food' });
    expect(mapping.delimiter).toBe(';');
    expect(mapping.hasHeader).toBe(false);
    expect(mapping.datePreference).toBe('mdy');
    // Preset dateCol/descCol override guessed 0/1.
    expect(mapping.dateCol).toBe(3);
    expect(mapping.descCol).toBe(4);
    expect(mapping.amountCol).toBe(2);
    expect(mapping.numCol).toBe(1);
    // Out-of-range column index is clamped to columnCount - 1.
    expect(mapping.notesCol).toBe(5);
    expect(mapping.balanceCol).toBe(5);
  });

  it('falls back to guessed columns when no preset exists', () => {
    const detect = baseDetect({
      headers: ['Date', 'Description', 'Amount'],
      columnCount: 3
    });

    const { mapping, presetApplied, presetAccounts } = mappingStateFromDetect(
      detect,
      createDefaultMappingState()
    );

    expect(presetApplied).toBe(false);
    expect(presetAccounts).toBeNull();
    expect(mapping.dateCol).toBe(0);
    expect(mapping.descCol).toBe(1);
    expect(mapping.amountCol).toBe(2);
  });

  it('serializes single vs debit/credit pair mappings cleanly', () => {
    const single = { ...createDefaultMappingState(), usePair: false, amountCol: 2, debitCol: 3 };
    expect(toCsvMapping(single)).toMatchObject({ amountCol: 2, debitCol: null, creditCol: null });

    const pair = {
      ...createDefaultMappingState(),
      usePair: true,
      amountCol: 2,
      debitCol: 3,
      creditCol: 4
    };
    expect(toCsvMapping(pair)).toMatchObject({ amountCol: null, debitCol: 3, creditCol: 4 });
  });
});
