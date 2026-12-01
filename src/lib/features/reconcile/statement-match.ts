/** Pure statement-CSV matching for the reconcile page (tested, no Svelte state). */
import type { StatementCsvRow } from '$lib/tauri';
import type { Units } from '$lib/utils/units';

/** A statement row that parsed: a date and a nonzero amount. */
export interface StatementLine {
  key: number;
  postDate: string;
  description: string;
  amount: Units;
  balance: Units | null;
}

/** What matching needs from a reconcile candidate. */
export interface MatchableCandidate {
  splitGuid: string;
  postDate: string;
  amount: Units;
}

/** A statement line and a book split may differ by this many days. */
export const MATCH_WINDOW_DAYS = 3;

export interface StatementMatch<C extends MatchableCandidate> {
  /** One-to-one pairs, in statement date order. */
  matched: { line: StatementLine; candidate: C }[];
  /** On the statement, not in the book. */
  missing: StatementLine[];
  /** In the book, not on the statement (candidate order). */
  bookOnly: C[];
  /** Unmatched lines on or before the last reconciled date: most likely
   * reconciled with an earlier statement, so they aren't offered as missing. */
  earlier: StatementLine[];
  /** Lines after the statement date: they belong to the next statement. */
  later: StatementLine[];
}

/** Rows that parsed, as lines; the rest only count as unreadable. */
export function statementLines(rows: readonly StatementCsvRow[]): StatementLine[] {
  const lines: StatementLine[] = [];
  for (const row of rows) {
    if (row.error || !row.postDate || row.amount == null) continue;
    lines.push({
      key: row.key,
      postDate: row.postDate,
      description: row.description,
      amount: row.amount,
      balance: row.balance ?? null
    });
  }
  return lines;
}

function dayNumber(iso: string): number {
  const [y, m, d] = iso.split('-').map(Number);
  return Date.UTC(y, m - 1, d) / 86_400_000;
}

function byDateThen<T>(date: (t: T) => string, tie: (a: T, b: T) => number) {
  return (a: T, b: T) => {
    const da = date(a);
    const db = date(b);
    if (da !== db) return da < db ? -1 : 1;
    return tie(a, b);
  };
}

const lineOrder = byDateThen<StatementLine>(
  (l) => l.postDate,
  (a, b) => a.key - b.key
);

/**
 * Pair statement lines with reconcile candidates: the amount must be exact
 * and the dates at most {@link MATCH_WINDOW_DAYS} apart. Each line and each
 * candidate is used once. The closest dates pair first (ties: earlier line,
 * then earlier candidate); then any line left over takes a candidate from a
 * farther pair when that pair's line can move to another one, so a tight
 * window never leaves a match on the table.
 */
export function matchStatement<C extends MatchableCandidate>(
  lines: readonly StatementLine[],
  candidates: readonly C[],
  {
    statementDate,
    lastReconciledDate
  }: { statementDate: string; lastReconciledDate: string | null }
): StatementMatch<C> {
  const inRange = lines.filter((l) => l.postDate <= statementDate).sort(lineOrder);
  const later = lines.filter((l) => l.postDate > statementDate).sort(lineOrder);
  const cands = [...candidates].sort(
    byDateThen<C>(
      (c) => c.postDate,
      (a, b) => (a.splitGuid < b.splitGuid ? -1 : a.splitGuid > b.splitGuid ? 1 : 0)
    )
  );

  // Candidate indexes per amount, so each line only looks at equal amounts.
  const byAmount = new Map<Units, number[]>();
  cands.forEach((c, i) => {
    const list = byAmount.get(c.amount);
    if (list) list.push(i);
    else byAmount.set(c.amount, [i]);
  });

  // Each line's reachable candidates, closest first (candidate order on ties).
  const options: number[][] = inRange.map((line) => {
    const day = dayNumber(line.postDate);
    return (byAmount.get(line.amount) ?? [])
      .map((ci) => ({ ci, gap: Math.abs(dayNumber(cands[ci].postDate) - day) }))
      .filter((o) => o.gap <= MATCH_WINDOW_DAYS)
      .sort((a, b) => a.gap - b.gap || a.ci - b.ci)
      .map((o) => o.ci);
  });

  const lineOf = new Array<number>(cands.length).fill(-1);
  const candOf = new Array<number>(inRange.length).fill(-1);

  // Closest pairs first.
  const pairs: { li: number; ci: number; gap: number }[] = [];
  options.forEach((opts, li) => {
    const day = dayNumber(inRange[li].postDate);
    for (const ci of opts)
      pairs.push({ li, ci, gap: Math.abs(dayNumber(cands[ci].postDate) - day) });
  });
  pairs.sort((a, b) => a.gap - b.gap || a.li - b.li || a.ci - b.ci);
  for (const { li, ci } of pairs) {
    if (candOf[li] !== -1 || lineOf[ci] !== -1) continue;
    candOf[li] = ci;
    lineOf[ci] = li;
  }

  // Augmenting paths (Kuhn) for the lines still unmatched.
  function augment(li: number, seen: Set<number>): boolean {
    for (const ci of options[li]) {
      if (seen.has(ci)) continue;
      seen.add(ci);
      const owner = lineOf[ci];
      if (owner === -1 || augment(owner, seen)) {
        candOf[li] = ci;
        lineOf[ci] = li;
        return true;
      }
    }
    return false;
  }
  for (let li = 0; li < inRange.length; li++) {
    if (candOf[li] === -1 && options[li].length > 0) augment(li, new Set());
  }

  const matched: StatementMatch<C>['matched'] = [];
  const missing: StatementLine[] = [];
  const earlier: StatementLine[] = [];
  inRange.forEach((line, li) => {
    const ci = candOf[li];
    if (ci !== -1) matched.push({ line, candidate: cands[ci] });
    else if (lastReconciledDate && line.postDate <= lastReconciledDate) earlier.push(line);
    else missing.push(line);
  });
  const matchedGuids = new Set(matched.map((m) => m.candidate.splitGuid));
  const bookOnly = candidates.filter((c) => !matchedGuids.has(c.splitGuid));
  return { matched, missing, bookOnly, earlier, later };
}

/**
 * The statement's closing date and balance: the latest line's date and the
 * running balance after it. Banks list newest-first or oldest-first, so the
 * file order (first vs last line) decides which line on that date came last.
 * `balance` is null when that line has none.
 */
export function statementEnding(
  lines: readonly StatementLine[]
): { date: string; balance: Units | null } | null {
  if (lines.length === 0) return null;
  const inFileOrder = [...lines].sort((a, b) => a.key - b.key);
  const newestFirst = inFileOrder[0].postDate > inFileOrder[inFileOrder.length - 1].postDate;
  let date = inFileOrder[0].postDate;
  for (const l of inFileOrder) if (l.postDate > date) date = l.postDate;
  const onLastDay = inFileOrder.filter((l) => l.postDate === date);
  const last = newestFirst ? onLastDay[0] : onLastDay[onLastDay.length - 1];
  return { date, balance: last.balance };
}

/** Header index of a running-balance column (`Balance`, `Saldo`…), or null. */
export function guessBalanceCol(headers: readonly string[]): number | null {
  const lower = headers.map((h) => h.trim().toLowerCase());
  for (const key of ['balance', 'saldo', 'solde', 'kontostand']) {
    const idx = lower.findIndex((h) => h.includes(key));
    if (idx >= 0) return idx;
  }
  return null;
}
