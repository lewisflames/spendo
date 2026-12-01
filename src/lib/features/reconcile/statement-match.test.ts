import { describe, expect, it } from 'vitest';
import { toUnits, type Units } from '$lib/utils/units';
import {
  guessBalanceCol,
  matchStatement,
  statementEnding,
  statementLines,
  type MatchableCandidate,
  type StatementLine
} from './statement-match';

let nextKey = 0;
function line(postDate: string, amount: number, balance: number | null = null): StatementLine {
  return {
    key: nextKey++,
    postDate,
    description: `line ${postDate} ${amount}`,
    amount: toUnits(amount),
    balance: balance === null ? null : toUnits(balance)
  };
}

const cand = (splitGuid: string, postDate: string, amount: number): MatchableCandidate => ({
  splitGuid,
  postDate,
  amount: toUnits(amount)
});

const opts = { statementDate: '2026-03-31', lastReconciledDate: null };

/** `[line date, candidate guid]` per pair, for compact assertions. */
const pairs = (m: ReturnType<typeof matchStatement>) =>
  m.matched.map((p) => [p.line.postDate, p.candidate.splitGuid]);

describe('matchStatement', () => {
  it('needs the exact amount', () => {
    const m = matchStatement([line('2026-03-05', -12.5)], [cand('a', '2026-03-05', -12.51)], opts);
    expect(m.matched).toEqual([]);
    expect(m.missing.map((l) => l.postDate)).toEqual(['2026-03-05']);
    expect(m.bookOnly.map((c) => c.splitGuid)).toEqual(['a']);
  });

  it('matches within three days either way, not four', () => {
    const lines = [line('2026-03-10', -5), line('2026-03-20', -7)];
    const m = matchStatement(
      lines,
      [cand('early', '2026-03-07', -5), cand('late', '2026-03-24', -7)],
      opts
    );
    expect(pairs(m)).toEqual([['2026-03-10', 'early']]);
    expect(m.missing.map((l) => l.postDate)).toEqual(['2026-03-20']);
    expect(m.bookOnly.map((c) => c.splitGuid)).toEqual(['late']);
  });

  it('counts the window across month ends', () => {
    const m = matchStatement([line('2026-03-01', -9)], [cand('a', '2026-02-27', -9)], opts);
    expect(pairs(m)).toEqual([['2026-03-01', 'a']]);
  });

  it('prefers the closest date', () => {
    const m = matchStatement(
      [line('2026-03-10', -20)],
      [cand('far', '2026-03-08', -20), cand('near', '2026-03-11', -20)],
      opts
    );
    expect(pairs(m)).toEqual([['2026-03-10', 'near']]);
    expect(m.bookOnly.map((c) => c.splitGuid)).toEqual(['far']);
  });

  it('breaks an equal-distance tie on the earlier candidate', () => {
    const m = matchStatement(
      [line('2026-03-10', -20)],
      [cand('after', '2026-03-11', -20), cand('before', '2026-03-09', -20)],
      opts
    );
    expect(pairs(m)).toEqual([['2026-03-10', 'before']]);
  });

  it('pairs duplicates of the same amount one-to-one', () => {
    const lines = [line('2026-03-03', -4), line('2026-03-03', -4), line('2026-03-17', -4)];
    const m = matchStatement(
      lines,
      [cand('x', '2026-03-03', -4), cand('y', '2026-03-04', -4), cand('z', '2026-03-16', -4)],
      opts
    );
    expect(pairs(m)).toEqual([
      ['2026-03-03', 'x'],
      ['2026-03-03', 'y'],
      ['2026-03-17', 'z']
    ]);
    expect(m.missing).toEqual([]);
    expect(m.bookOnly).toEqual([]);
  });

  it('leaves the extra copy unmatched when the book has fewer', () => {
    const m = matchStatement(
      [line('2026-03-03', -4), line('2026-03-03', -4)],
      [cand('x', '2026-03-03', -4)],
      opts
    );
    expect(m.matched).toHaveLength(1);
    expect(m.missing).toHaveLength(1);
  });

  it('gives up a closest pair when that matches one more line', () => {
    // Closest-first alone pairs 03-05 with 03-06 and strands 03-08, whose
    // only candidate that's in reach is 03-06; 03-05 can take 03-02 instead.
    const m = matchStatement(
      [line('2026-03-05', -30), line('2026-03-08', -30)],
      [cand('c02', '2026-03-02', -30), cand('c06', '2026-03-06', -30)],
      opts
    );
    expect(pairs(m)).toEqual([
      ['2026-03-05', 'c02'],
      ['2026-03-08', 'c06']
    ]);
  });

  it('keeps lines after the statement date for the next statement', () => {
    const m = matchStatement(
      [line('2026-03-30', -1), line('2026-04-01', -2)],
      [cand('a', '2026-03-31', -2)],
      opts
    );
    expect(m.later.map((l) => l.postDate)).toEqual(['2026-04-01']);
    expect(m.matched).toEqual([]);
    expect(m.missing.map((l) => l.postDate)).toEqual(['2026-03-30']);
  });

  it('sets unmatched lines up to the last reconciled date aside', () => {
    const m = matchStatement(
      [line('2026-02-27', -3), line('2026-02-28', -6), line('2026-03-02', -8)],
      [cand('a', '2026-02-26', -3)],
      { statementDate: '2026-03-31', lastReconciledDate: '2026-02-28' }
    );
    expect(pairs(m)).toEqual([['2026-02-27', 'a']]);
    expect(m.earlier.map((l) => l.postDate)).toEqual(['2026-02-28']);
    expect(m.missing.map((l) => l.postDate)).toEqual(['2026-03-02']);
  });

  it('returns the caller’s candidates with their extra fields', () => {
    const rich = [{ ...cand('a', '2026-03-05', -1), description: 'Bakery' }];
    const m = matchStatement([line('2026-03-05', -1)], rich, opts);
    expect(m.matched[0].candidate.description).toBe('Bakery');
  });
});

describe('statementEnding', () => {
  it('reads the last line of an oldest-first file', () => {
    const lines = [
      line('2026-03-01', 10, 110),
      line('2026-03-31', -5, 105),
      line('2026-03-31', -5, 100)
    ];
    expect(statementEnding(lines)).toEqual({ date: '2026-03-31', balance: toUnits(100) });
  });

  it('reads the first line of a newest-first file', () => {
    const lines = [
      line('2026-03-31', -5, 100),
      line('2026-03-31', -5, 105),
      line('2026-03-01', 10, 110)
    ];
    expect(statementEnding(lines)).toEqual({ date: '2026-03-31', balance: toUnits(100) });
  });

  it('has no balance when the last line has none', () => {
    expect(statementEnding([line('2026-03-01', 1, 5), line('2026-03-02', 1)])).toEqual({
      date: '2026-03-02',
      balance: null
    });
  });

  it('is null without lines', () => {
    expect(statementEnding([])).toBeNull();
  });
});

describe('statementLines', () => {
  it('drops rows that did not parse', () => {
    const amount = toUnits(-2) as Units;
    const lines = statementLines([
      { key: 0, postDate: '2026-03-01', description: 'ok', amount, balance: null, error: null },
      { key: 1, postDate: null, description: 'bad date', amount, balance: null, error: 'Bad date' },
      {
        key: 2,
        postDate: '2026-03-01',
        description: 'zero',
        amount: null,
        balance: null,
        error: 'Amounts can’t be zero'
      }
    ]);
    expect(lines.map((l) => l.key)).toEqual([0]);
  });
});

describe('guessBalanceCol', () => {
  it('finds common balance headers', () => {
    expect(guessBalanceCol(['Date', 'Text', 'Amount', 'Balance'])).toBe(3);
    expect(guessBalanceCol(['Datum', 'Betrag', 'Saldo'])).toBe(2);
    expect(guessBalanceCol(['Date', 'Amount'])).toBeNull();
  });
});
