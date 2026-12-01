import { describe, expect, it } from 'vitest';
import type { CsvDetectResult, CsvPreset } from '$lib/tauri';
import { columnsFromDetect, columnsIssue, columnsToMapping } from './statement-columns';

function detect(headers: string[], preset: CsvPreset | null = null): CsvDetectResult {
  return {
    encoding: 'utf-8',
    delimiter: ',',
    hasHeader: true,
    headers,
    columnCount: headers.length,
    rowCount: 1,
    sampleRows: [],
    filename: 'statement.csv',
    sha256: 'hash',
    signature: 'sig',
    preset
  };
}

const preset = (mapping: Partial<CsvPreset['mapping']>): CsvPreset => ({
  signature: 'sig',
  name: 'Bank',
  encoding: null,
  delimiter: ',',
  hasHeader: true,
  datePreference: 'mdy',
  mapping: { dateCol: 0, descCol: 1, amountCol: 2, ...mapping },
  targetAccountGuid: 'bank',
  offsetAccountGuid: 'food'
});

describe('columnsFromDetect', () => {
  it('guesses the columns and the balance by name', () => {
    const { columns, fromPreset } = columnsFromDetect(
      detect(['Date', 'Description', 'Amount', 'Balance'])
    );
    expect(fromPreset).toBe(false);
    expect(columns).toMatchObject({ dateCol: 0, descCol: 1, amountCol: 2, balanceCol: 3 });
  });

  it('never guesses the amount column as the balance', () => {
    // No amount header: the amount falls back to the last column.
    const { columns } = columnsFromDetect(detect(['Date', 'Text', 'Balance']));
    expect(columns.amountCol).toBe(2);
    expect(columns.balanceCol).toBeNull();
  });

  it('uses the saved mapping, guessing a balance it lacks', () => {
    const { columns, fromPreset } = columnsFromDetect(
      detect(['Date', 'Text', 'Amount', 'Saldo'], preset({}))
    );
    expect(fromPreset).toBe(true);
    expect(columns).toMatchObject({ amountCol: 2, balanceCol: 3, datePreference: 'mdy' });
  });

  it('keeps a saved balance and debit/credit pair', () => {
    const { columns } = columnsFromDetect(
      detect(
        ['Date', 'Text', 'Out', 'In', 'Bal'],
        preset({ amountCol: null, debitCol: 2, creditCol: 3, balanceCol: 4 })
      )
    );
    expect(columns).toMatchObject({ usePair: true, debitCol: 2, creditCol: 3, balanceCol: 4 });
  });
});

describe('columnsIssue', () => {
  const base = columnsFromDetect(detect(['Date', 'Text', 'Amount', 'Balance'])).columns;

  it('accepts a complete mapping', () => {
    expect(columnsIssue(base)).toBeNull();
  });

  it('refuses a balance that is also the amount', () => {
    expect(columnsIssue({ ...base, balanceCol: 2 })).not.toBeNull();
  });

  it('needs both columns of a pair', () => {
    expect(columnsIssue({ ...base, usePair: true, debitCol: 2, creditCol: null })).not.toBeNull();
  });
});

describe('columnsToMapping', () => {
  it('keeps a saved reference and notes column', () => {
    const base = columnsFromDetect(detect(['Date', 'Text', 'Amount', 'Ref', 'Note'])).columns;
    expect(
      columnsToMapping(base, { dateCol: 0, descCol: 1, numCol: 3, notesCol: 4 })
    ).toMatchObject({ amountCol: 2, debitCol: null, numCol: 3, notesCol: 4 });
  });
});
