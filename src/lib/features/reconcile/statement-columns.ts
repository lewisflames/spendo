/** Column mapping for a reconcile statement CSV (pure, tested). */
import type { CsvDetectResult, CsvMapping } from '$lib/tauri';
import { guessMapping } from '$lib/features/csv-import/guess';
import { guessBalanceCol } from './statement-match';

export interface StatementColumns {
  dateCol: number;
  descCol: number;
  /** Money in and out in two columns instead of one signed Amount. */
  usePair: boolean;
  amountCol: number | null;
  debitCol: number | null;
  creditCol: number | null;
  balanceCol: number | null;
  datePreference: 'dmy' | 'mdy';
}

/**
 * Starting columns for a detected file: its saved mapping when the header
 * layout has one (`fromPreset`), else the importer's guess plus a balance
 * column found by name. Columns outside the file are dropped or clamped.
 */
export function columnsFromDetect(detect: CsvDetectResult): {
  columns: StatementColumns;
  fromPreset: boolean;
} {
  const max = Math.max(0, detect.columnCount - 1);
  const clamp = (i: number) => Math.min(Math.max(0, i), max);
  const optional = (i: number | null | undefined) => (i != null && i <= max ? i : null);
  const balanceGuess = detect.hasHeader ? guessBalanceCol(detect.headers) : null;
  const preset = detect.preset;

  if (preset) {
    const m = preset.mapping;
    const usePair = m.debitCol != null || m.creditCol != null;
    return {
      fromPreset: true,
      columns: {
        dateCol: clamp(m.dateCol),
        descCol: clamp(m.descCol),
        usePair,
        amountCol: usePair ? null : optional(m.amountCol),
        debitCol: usePair ? optional(m.debitCol) : null,
        creditCol: usePair ? optional(m.creditCol) : null,
        balanceCol: optional(m.balanceCol ?? balanceGuess),
        datePreference: preset.datePreference === 'mdy' ? 'mdy' : 'dmy'
      }
    };
  }

  const g = guessMapping(detect.headers, detect.columnCount);
  const amountCols = [g.amountCol, g.debitCol, g.creditCol];
  return {
    fromPreset: false,
    columns: {
      dateCol: clamp(g.dateCol),
      descCol: clamp(g.descCol),
      usePair: g.usePair,
      amountCol: optional(g.amountCol),
      debitCol: optional(g.debitCol),
      creditCol: optional(g.creditCol),
      // The amount guess falls back to the last column, which is often the
      // balance: never read one column as both.
      balanceCol: amountCols.includes(balanceGuess) ? null : optional(balanceGuess),
      datePreference: 'dmy'
    }
  };
}

/** Why the columns can't be read yet, or null when they can. */
export function columnsIssue(c: StatementColumns): string | null {
  if (c.usePair) {
    if (c.debitCol === null || c.creditCol === null)
      return 'Pick both the debit and credit columns';
    if (c.debitCol === c.creditCol) return 'Debit and credit must be different columns';
  } else if (c.amountCol === null) {
    return 'Pick the amount column';
  }
  const money = c.usePair ? [c.debitCol, c.creditCol] : [c.amountCol];
  if (c.balanceCol !== null && money.includes(c.balanceCol))
    return 'The balance can’t be an amount column too';
  return null;
}

/** The IPC mapping for the columns. Reconcile reads no reference or notes
 * column; a saved mapping's are kept so remembering doesn't drop them. */
export function columnsToMapping(c: StatementColumns, saved?: CsvMapping | null): CsvMapping {
  return {
    dateCol: c.dateCol,
    descCol: c.descCol,
    amountCol: c.usePair ? null : c.amountCol,
    debitCol: c.usePair ? c.debitCol : null,
    creditCol: c.usePair ? c.creditCol : null,
    numCol: saved?.numCol ?? null,
    notesCol: saved?.notesCol ?? null,
    balanceCol: c.balanceCol
  };
}
