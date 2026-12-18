import type { CsvDetectResult, CsvMapping } from '$lib/tauri';
import { guessMapping } from './guess';

export interface CsvMappingState {
  delimiter: string;
  hasHeader: boolean;
  datePreference: 'dmy' | 'mdy';
  usePair: boolean;
  dateCol: number;
  descCol: number;
  amountCol: number | null;
  debitCol: number | null;
  creditCol: number | null;
  numCol: number | null;
  notesCol: number | null;
  /** Not mapped in the wizard: reconcile reads it, and a saved mapping keeps it. */
  balanceCol: number | null;
  targetAccountGuid: string;
  offsetAccountGuid: string;
  rememberMapping: boolean;
}

export function createDefaultMappingState(): CsvMappingState {
  return {
    delimiter: ',',
    hasHeader: true,
    datePreference: 'dmy',
    usePair: false,
    dateCol: 0,
    descCol: 1,
    amountCol: 2,
    debitCol: null,
    creditCol: null,
    numCol: null,
    notesCol: null,
    balanceCol: null,
    targetAccountGuid: '',
    offsetAccountGuid: '',
    rememberMapping: true
  };
}

/**
 * Derive initial column mapping from a `csvDetect` response, restoring a saved
 * preset (including `dateCol` and `descCol`, clamped to the file's columns)
 * when present.
 */
export function mappingStateFromDetect(
  d: CsvDetectResult,
  current: Pick<
    CsvMappingState,
    'datePreference' | 'targetAccountGuid' | 'offsetAccountGuid' | 'rememberMapping'
  >
): {
  mapping: CsvMappingState;
  presetApplied: boolean;
  presetAccounts: { target: string; offset: string } | null;
} {
  const maxCol = Math.max(0, d.columnCount - 1);
  const clamp = (i: number) => Math.max(0, Math.min(i, maxCol));
  const clampOpt = (i: number | null | undefined) => (i != null ? clamp(i) : null);

  const g = guessMapping(d.headers, d.columnCount);
  const mapping: CsvMappingState = {
    delimiter: d.delimiter,
    hasHeader: d.hasHeader,
    datePreference: current.datePreference,
    usePair: g.usePair,
    dateCol: clamp(g.dateCol),
    descCol: clamp(g.descCol),
    amountCol: clampOpt(g.amountCol),
    debitCol: clampOpt(g.debitCol),
    creditCol: clampOpt(g.creditCol),
    numCol: clampOpt(g.numCol),
    notesCol: clampOpt(g.notesCol),
    balanceCol: null,
    targetAccountGuid: current.targetAccountGuid,
    offsetAccountGuid: current.offsetAccountGuid,
    rememberMapping: current.rememberMapping
  };

  const p = d.preset;
  if (!p) {
    return { mapping, presetApplied: false, presetAccounts: null };
  }

  mapping.delimiter = p.delimiter;
  mapping.hasHeader = p.hasHeader;
  mapping.datePreference = p.datePreference === 'mdy' ? 'mdy' : 'dmy';
  mapping.dateCol = clamp(p.mapping.dateCol);
  mapping.descCol = clamp(p.mapping.descCol);
  mapping.usePair = p.mapping.debitCol != null || p.mapping.creditCol != null;
  mapping.amountCol = clampOpt(p.mapping.amountCol);
  mapping.debitCol = clampOpt(p.mapping.debitCol);
  mapping.creditCol = clampOpt(p.mapping.creditCol);
  mapping.numCol = clampOpt(p.mapping.numCol);
  mapping.notesCol = clampOpt(p.mapping.notesCol);
  mapping.balanceCol = clampOpt(p.mapping.balanceCol);

  return {
    mapping,
    presetApplied: true,
    presetAccounts: { target: p.targetAccountGuid, offset: p.offsetAccountGuid }
  };
}

/** Convert wizard mapping state into the IPC `CsvMapping` payload. */
export function toCsvMapping(state: CsvMappingState): CsvMapping {
  return {
    dateCol: state.dateCol,
    descCol: state.descCol,
    amountCol: state.usePair ? null : state.amountCol,
    debitCol: state.usePair ? state.debitCol : null,
    creditCol: state.usePair ? state.creditCol : null,
    numCol: state.numCol,
    notesCol: state.notesCol,
    balanceCol: state.balanceCol
  };
}
