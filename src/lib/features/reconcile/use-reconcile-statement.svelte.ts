import { open as openFileDialog } from '@tauri-apps/plugin-dialog';
import { SvelteSet } from 'svelte/reactivity';
import { toast } from '$lib/components/ui/sonner';
import {
  csvDetect,
  parseStatementCsv,
  type CsvDetectResult,
  type ReconcileInfo,
  type StatementCsvRow
} from '$lib/tauri';
import { today } from '$lib/utils/date-utils.svelte';
import { errMsg } from '$lib/utils/error';
import { unitsToDecimal } from '$lib/utils/units';
import { columnsFromDetect, columnsToMapping, type StatementColumns } from './statement-columns';
import {
  matchStatement,
  statementEnding,
  statementLines,
  type StatementLine
} from './statement-match';

export interface StatementSource {
  path: string;
  detect: CsvDetectResult;
  columns: StatementColumns;
}

export interface LoadedStatement {
  filename: string;
  rows: StatementCsvRow[];
}

export interface ReconcileStatementOptions {
  guid: () => string | undefined;
  getInfo: () => ReconcileInfo | null;
  /** Called when a parsed statement carries a running balance on its last row. */
  onStatementEnding: (date: string, endingBalanceDecimal: string) => void;
}

const STATEMENT_PATH_RE = /\.(csv|txt|tsv)$/i;

export function isStatementPath(path: string): boolean {
  return STATEMENT_PATH_RE.test(path);
}

/**
 * Statement CSV detect → columns → parse → match workflow for the reconcile
 * page. Uses `$state.raw` for parsed CSV rows to avoid deep proxying large arrays.
 */
export function useReconcileStatement({
  guid,
  getInfo,
  onStatementEnding
}: ReconcileStatementOptions) {
  let source = $state.raw<StatementSource | null>(null);
  let statement = $state.raw<LoadedStatement | null>(null);
  let busy = $state(false);
  let columnsOpen = $state(false);
  let createLine = $state<StatementLine | null>(null);
  // Matches already ticked once for this statement, so an untick sticks
  // until another statement is read.
  const autoTicked = new SvelteSet<string>();

  const lines = $derived(statement ? statementLines(statement.rows) : []);
  const match = $derived.by(() => {
    const info = getInfo();
    if (!statement || !info) return null;
    return matchStatement(lines, info.candidates, {
      statementDate: info.statementDate,
      lastReconciledDate: info.lastReconciledDate
    });
  });

  async function pick() {
    if (busy) return;
    try {
      const picked = await openFileDialog({
        multiple: false,
        filters: [{ name: 'Statement CSV', extensions: ['csv', 'txt', 'tsv'] }]
      });
      if (picked) await open(picked);
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t open that file'));
    }
  }

  /** Detect the file; a saved mapping reads it straight away, otherwise the
   * columns dialog asks first. */
  async function open(path: string) {
    busy = true;
    try {
      const detect = await csvDetect(path);
      const { columns, fromPreset } = columnsFromDetect(detect);
      source = { path, detect, columns };
      if (fromPreset) await read(columns, false);
      else columnsOpen = true;
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t read that statement'));
    } finally {
      busy = false;
    }
  }

  async function read(columns: StatementColumns, remember: boolean) {
    const current = source;
    const g = guid();
    if (!current || !g) return;
    const d = current.detect;
    busy = true;
    try {
      const out = await parseStatementCsv({
        path: current.path,
        fileSha256: d.sha256,
        encoding: d.encoding,
        delimiter: d.preset?.delimiter ?? d.delimiter,
        hasHeader: d.preset?.hasHeader ?? d.hasHeader,
        mapping: columnsToMapping(columns, d.preset?.mapping),
        datePreference: columns.datePreference,
        rememberForAccount: remember ? g : null
      });
      source = { ...current, columns };
      columnsOpen = false;
      autoTicked.clear();
      statement = { filename: out.filename, rows: out.rows };
      // A balance column closes the statement: its last row gives the date
      // and the ending balance.
      const ending = statementEnding(statementLines(out.rows));
      if (ending && ending.balance !== null) {
        const date = ending.date > today.value ? today.value : ending.date;
        onStatementEnding(date, unitsToDecimal(ending.balance));
      }
    } catch (e) {
      toast.error(errMsg(e, 'We couldn’t read that statement'));
    } finally {
      busy = false;
    }
  }

  function close() {
    statement = null;
    source = null;
    autoTicked.clear();
  }

  return {
    get source() {
      return source;
    },
    get statement() {
      return statement;
    },
    get busy() {
      return busy;
    },
    get columnsOpen() {
      return columnsOpen;
    },
    set columnsOpen(value: boolean) {
      columnsOpen = value;
    },
    get createLine() {
      return createLine;
    },
    set createLine(value: StatementLine | null) {
      createLine = value;
    },
    get lines() {
      return lines;
    },
    get match() {
      return match;
    },
    autoTicked,
    pick,
    open,
    read,
    close
  };
}
