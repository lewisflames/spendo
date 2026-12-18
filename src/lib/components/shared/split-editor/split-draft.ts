import type { SplitInput } from '$lib/tauri';
import { INVESTMENT_ACCOUNT_TYPES } from '$lib/features/accounts/account-types';
import {
  QUANTITY_MAX_ABS,
  QUANTITY_SCALE,
  quantityFromUnits,
  quantityToDecimal,
  type Quantity
} from '$lib/utils/quantity';
import { UNIT_SCALE, unitsToDecimal, ZERO_UNITS, type Units } from '$lib/utils/units';

export interface SplitDraft {
  key: number;
  /** The stored split this row edits (transaction edit form only); new rows
   * have none. */
  guid?: string;
  accountGuid: string;
  amount: string;
  quantity: string;
  showQuantity: boolean;
  memo: string;
}

export function makeSplitDraft(key: number): SplitDraft {
  return {
    key,
    accountGuid: '',
    amount: '',
    quantity: '',
    showQuantity: false,
    memo: ''
  };
}

export function isInvestmentAccountType(t: string | null | undefined): boolean {
  return !!t && INVESTMENT_ACCOUNT_TYPES.has(t.toUpperCase());
}

const CURRENCY_SYMBOLS = new Set(['$', '€', '£', '¥', '₹', '₩', '₪', '₽', '₺']);

function stripCurrencyEnds(s: string): string {
  let out = s.trim();
  while (out.length > 0 && CURRENCY_SYMBOLS.has(out[0])) out = out.slice(1).trim();
  while (out.length > 0 && CURRENCY_SYMBOLS.has(out[out.length - 1])) out = out.slice(0, -1).trim();
  return out;
}

/**
 * Normalize raw input to an evaluable expression: strips currency symbols,
 * spaces/apostrophes used as thousands separators and resolves `,` handling.
 * Returns `null` when the shape is not a number or simple arithmetic.
 */
function normalizeAmountInput(raw: string): string | null {
  let t = stripCurrencyEnds(raw);
  if (!t) return null;
  if (t.length > 64) return null;
  // Spaces, apostrophes and no-break spaces are thousands separators.
  t = t.replace(/[\s'’‘`\u00a0\u202f]/g, '');
  if (!t) return null;
  const hasDot = t.includes('.');
  const hasComma = t.includes(',');
  if (hasDot && hasComma) {
    // `1,000.50` or `1.000,50`: the last separator is the decimal one.
    const lastDot = t.lastIndexOf('.');
    const lastComma = t.lastIndexOf(',');
    if (lastComma > lastDot) {
      t = t.replace(/\./g, '').replace(',', '.');
    } else {
      t = t.replace(/,/g, '');
    }
  } else if (hasComma) {
    // Thousands (`1,000`, `12,345,678`) vs decimal comma (`1,5`).
    if (/^[+-]?\d{1,3}(,\d{3})+$/.test(t)) {
      t = t.replace(/,/g, '');
    } else if (/^[+-]?\d+,\d+$/.test(t)) {
      t = t.replace(',', '.');
    } else {
      return null;
    }
  }
  // Only digits, decimal points, operators and parens survive normalization.
  if (!/^[0-9.+\-*/()]+$/.test(t)) return null;
  if (/[0-9.]e|[eE]/.test(t)) return null;
  return t;
}

/** An exact fraction `n / d` (`d > 0`), so `0.1 + 0.2` is exactly `0.3`. */
interface Fraction {
  n: bigint;
  d: bigint;
}

type Token = Fraction | string;

/** A decimal literal (`12.345`) as an exact fraction, or null when malformed. */
function literal(text: string, negative: boolean): Fraction | null {
  const match = /^(\d+)(?:\.(\d+))?$/.exec(text);
  if (!match) return null;
  const [, whole, fraction = ''] = match;
  const n = BigInt(whole + fraction);
  return { n: negative ? -n : n, d: 10n ** BigInt(fraction.length) };
}

function readNumber(expr: string, start: number): string {
  let end = start;
  while (end < expr.length && /[0-9.]/.test(expr[end])) end += 1;
  return expr.slice(start, end);
}

function tokenize(expr: string): Token[] | null {
  const tokens: Token[] = [];
  let i = 0;
  const isOp = (c: string) => c === '+' || c === '-' || c === '*' || c === '/';
  // At a value position a leading `-`/`+` (possibly repeated) is a sign.
  let expectValue = true;
  while (i < expr.length) {
    const c = expr[i];
    if (c === '(') {
      tokens.push('(');
      i += 1;
      expectValue = true;
      continue;
    }
    if (c === ')') {
      tokens.push(')');
      i += 1;
      expectValue = false;
      continue;
    }
    if (isOp(c)) {
      if (expectValue && (c === '+' || c === '-')) {
        // Parse a run of signs (`--5` → `5`, `+-5` → `-5`).
        let negative = false;
        while (i < expr.length && (expr[i] === '+' || expr[i] === '-')) {
          if (expr[i] === '-') negative = !negative;
          i += 1;
        }
        if (expr[i] === '(') {
          // Unary sign before a group: `-(a+b)` → `-1 * (a+b)`.
          if (negative) tokens.push({ n: -1n, d: 1n }, '*');
          continue;
        }
        const text = readNumber(expr, i);
        const value = literal(text, negative);
        if (!value) return null;
        tokens.push(value);
        i += text.length;
        expectValue = false;
        continue;
      }
      tokens.push(c);
      i += 1;
      expectValue = true;
      continue;
    }
    if (/[0-9.]/.test(c)) {
      const text = readNumber(expr, i);
      const value = literal(text, false);
      if (!value) return null;
      tokens.push(value);
      i += text.length;
      expectValue = false;
      continue;
    }
    return null;
  }
  return tokens;
}

function gcd(a: bigint, b: bigint): bigint {
  let x = a < 0n ? -a : a;
  let y = b;
  while (y !== 0n) [x, y] = [y, x % y];
  return x;
}

function reduce(n: bigint, d: bigint): Fraction {
  if (d < 0n) [n, d] = [-n, -d];
  const g = gcd(n, d);
  return g > 1n ? { n: n / g, d: d / g } : { n, d };
}

function apply(op: string, a: Fraction, b: Fraction): Fraction | null {
  switch (op) {
    case '+':
      return reduce(a.n * b.d + b.n * a.d, a.d * b.d);
    case '-':
      return reduce(a.n * b.d - b.n * a.d, a.d * b.d);
    case '*':
      return reduce(a.n * b.n, a.d * b.d);
    case '/':
      return b.n === 0n ? null : reduce(a.n * b.d, a.d * b.n);
    default:
      return null;
  }
}

function evaluateTokens(tokens: Token[]): Fraction | null {
  // Shunting-yard to RPN, then evaluate. No functions or variables.
  const prec = (op: string) => (op === '+' || op === '-' ? 1 : 2);
  const output: Token[] = [];
  const ops: string[] = [];
  for (const t of tokens) {
    if (typeof t !== 'string') {
      output.push(t);
    } else if (t === '(') {
      ops.push(t);
    } else if (t === ')') {
      let found = false;
      while (ops.length > 0) {
        const op = ops.pop() as string;
        if (op === '(') {
          found = true;
          break;
        }
        output.push(op);
      }
      if (!found) return null;
    } else if (t === '+' || t === '-' || t === '*' || t === '/') {
      while (
        ops.length > 0 &&
        ops[ops.length - 1] !== '(' &&
        prec(ops[ops.length - 1]) >= prec(t)
      ) {
        output.push(ops.pop() as string);
      }
      ops.push(t);
    } else {
      return null;
    }
  }
  while (ops.length > 0) {
    const op = ops.pop() as string;
    if (op === '(') return null;
    output.push(op);
  }
  const stack: Fraction[] = [];
  for (const t of output) {
    if (typeof t !== 'string') {
      stack.push(t);
      continue;
    }
    if (stack.length < 2) return null;
    const b = stack.pop() as Fraction;
    const a = stack.pop() as Fraction;
    const r = apply(t, a, b);
    if (!r) return null;
    stack.push(r);
  }
  if (stack.length !== 1) return null;
  return stack[0];
}

/**
 * Evaluate raw input to an integer count of `1/scale`, rounding half away
 * from zero like the backend (`Units::from_fraction`). Null when the input
 * doesn't parse or the count isn't a safe integer.
 */
function parseScaled(raw: string, scale: number): number | null {
  const normalized = normalizeAmountInput(raw);
  if (normalized === null) return null;
  const tokens = tokenize(normalized);
  if (!tokens || tokens.length === 0 || tokens.length > 32) return null;
  // A bare expression must not end with an operator or start with `*`/`/`.
  const first = tokens[0];
  const last = tokens[tokens.length - 1];
  if (typeof last === 'string' && last !== ')') return null;
  if (first === '*' || first === '/') return null;
  const value = evaluateTokens(tokens);
  if (!value) return null;
  const abs = value.n < 0n ? -value.n : value.n;
  const rounded = (abs * BigInt(scale) * 2n + value.d) / (value.d * 2n);
  if (rounded > BigInt(Number.MAX_SAFE_INTEGER)) return null;
  if (rounded === 0n) return 0;
  return value.n < 0n ? -Number(rounded) : Number(rounded);
}

/**
 * Parse a raw split amount to exact units. Accepts thousands separators
 * (`1,000.50`, `1 000`, `1'000`), leading currency symbols (`$12.50`) and
 * simple arithmetic (`10+5`, `100/4`, `(10+2)*3`), evaluated as exact
 * fractions and rounded to the nearest unit at the end. A `,` acts as the
 * decimal separator only when it is the sole separator (`1,5`); when both
 * `.` and `,` are present the last one wins. Rejects blanks, hex (`0x10`),
 * scientific notation (`1e3`) and malformed text so a mistyped amount can’t
 * silently parse as a different number. Returns `null` when empty/invalid.
 */
export function parseAmount(raw: string): Units | null {
  return parseScaled(raw, UNIT_SCALE) as Units | null;
}

/** Parse a raw share count (same syntax as `parseAmount`) to an exact quantity. */
export function parseQuantity(raw: string): Quantity | null {
  return parseScaled(raw, QUANTITY_SCALE) as Quantity | null;
}

/** Format a computed amount back into a draft string. */
export function formatDraftAmount(units: Units): string {
  return unitsToDecimal(units);
}

export function draftFromSplit(
  split: {
    guid?: string;
    accountGuid: string;
    amount: Units;
    quantity?: Quantity | null;
    memo?: string | null;
  },
  key: number
): SplitDraft {
  const qty = split.quantity ?? null;
  const qtyDiffers = qty !== null && qty !== quantityFromUnits(split.amount);
  return {
    key,
    ...(split.guid ? { guid: split.guid } : {}),
    accountGuid: split.accountGuid,
    amount: unitsToDecimal(split.amount),
    quantity: qtyDiffers ? quantityToDecimal(qty) : '',
    showQuantity: qtyDiffers,
    memo: split.memo ?? ''
  };
}

export function splitBalance(splits: SplitDraft[]): Units | null {
  let sum = 0;
  for (const s of splits) {
    const n = parseAmount(s.amount);
    if (n === null) return null;
    sum += n;
  }
  return sum as Units;
}

/**
 * Index of the one split that still needs an amount when every other row
 * parses and at least one row carries a value, or -1. Powers the "fill
 * remaining" button, the ghost placeholder and Enter-to-fill.
 */
export function autoFillIndex(splits: SplitDraft[]): number {
  let candidate = -1;
  let invalid = 0;
  let valid = 0;
  for (let i = 0; i < splits.length; i += 1) {
    if (parseAmount(splits[i].amount) === null) {
      candidate = i;
      invalid += 1;
    } else {
      valid += 1;
    }
  }
  return invalid === 1 && valid >= 1 ? candidate : -1;
}

/** Amount that would balance the given row, or null when other rows are invalid. */
export function remainderFor(index: number, splits: SplitDraft[]): Units | null {
  let sumOthers = 0;
  for (let i = 0; i < splits.length; i += 1) {
    if (i === index) continue;
    const n = parseAmount(splits[i].amount);
    if (n === null) return null;
    sumOthers += n;
  }
  return (sumOthers === 0 ? 0 : -sumOthers) as Units;
}

/** Whether the splits net to exactly zero, as the backend requires. */
export function isBalanced(balance: Units | null): boolean {
  return balance === 0;
}

export function splitQuantityInvalid(s: SplitDraft): boolean {
  if (!s.showQuantity || !s.quantity.trim()) return false;
  const quantity = parseQuantity(s.quantity);
  return quantity === null || Math.abs(quantity) > QUANTITY_MAX_ABS * QUANTITY_SCALE;
}

/** First failing field in a split draft, matching SplitEditor input ID suffixes. */
export function splitErrorField(s: SplitDraft): 'account' | 'amount' | 'qty' | null {
  if (!s.accountGuid) return 'account';
  if (parseAmount(s.amount) === null) return 'amount';
  if (splitQuantityInvalid(s)) return 'qty';
  return null;
}

/** Whether two split lists carry the exact same editable fields (ignoring row keys). */
export function sameSplitDrafts(a: readonly SplitDraft[], b: readonly SplitDraft[]): boolean {
  return (
    a.length === b.length &&
    a.every(
      (s, i) =>
        s.accountGuid === b[i].accountGuid &&
        s.amount === b[i].amount &&
        s.quantity === b[i].quantity &&
        s.showQuantity === b[i].showQuantity &&
        s.memo === b[i].memo
    )
  );
}

export function splitErrors(splits: SplitDraft[]): string[] {
  return splits.map((s, i) => {
    if (!s.accountGuid) return `Split ${i + 1}: choose an account`;
    if (parseAmount(s.amount) === null) return `Split ${i + 1}: enter an amount`;
    if (s.showQuantity && s.quantity.trim()) {
      const quantity = parseQuantity(s.quantity);
      if (quantity === null) return `Split ${i + 1}: enter the share count as a number`;
      if (Math.abs(quantity) > QUANTITY_MAX_ABS * QUANTITY_SCALE)
        return `Split ${i + 1}: keep the quantity under 90,000,000`;
    }
    return '';
  });
}

export function splitToInput(s: SplitDraft): SplitInput {
  return {
    ...(s.guid ? { guid: s.guid } : {}),
    accountGuid: s.accountGuid,
    amount: parseAmount(s.amount) ?? ZERO_UNITS,
    quantity: s.showQuantity && s.quantity.trim() ? parseQuantity(s.quantity) : null,
    memo: s.memo.trim() ? s.memo.trim() : null
  };
}
