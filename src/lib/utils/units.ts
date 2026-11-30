/**
 * Exact money amounts from the backend (`units.rs`): integer counts of
 * 1/`UNIT_SCALE` of a currency unit. Add and compare them as integers; turn
 * them into decimals only to format or chart them.
 */
export type Units = number & { readonly __brand: 'Units' };

/** Units per whole currency unit (`Units::SCALE` in Rust). */
export const UNIT_SCALE = 10_000;

export const ZERO_UNITS = 0 as Units;

/**
 * A plain decimal number, never a branded count: formatters and `<Amount
 * value>` take this, so passing `Units` (or a `Quantity`) by mistake fails
 * type-checking instead of showing a value 10,000 times too large.
 */
export type Decimal = number & { readonly __brand?: never };

/** Whole currency units, for formatting and charts. */
export function fromUnits(units: Units): number {
  return units / UNIT_SCALE;
}

/** Round a decimal amount to the nearest unit. */
export function toUnits(amount: number): Units {
  const units = Math.round(amount * UNIT_SCALE);
  return (Object.is(units, -0) ? 0 : units) as Units;
}

export function sumUnits(values: Iterable<Units>): Units {
  let total = 0;
  for (const v of values) total += v;
  return total as Units;
}

export function addUnits(a: Units, b: Units): Units {
  return (a + b) as Units;
}

export function subUnits(a: Units, b: Units): Units {
  return (a - b) as Units;
}

export function negUnits(a: Units): Units {
  return (a === 0 ? 0 : -a) as Units;
}

/**
 * Plain decimal text for an integer count of `10^-digits` (`-42.1`, `7`),
 * without float rounding or trailing zeros. Shared with `quantity.ts`.
 */
export function scaledToDecimal(count: number, digits: number): string {
  const scale = 10 ** digits;
  const abs = Math.abs(count);
  // Remainder first: both steps stay exact integer math for safe integers.
  const frac = abs % scale;
  const whole = (abs - frac) / scale;
  const fracText = String(frac).padStart(digits, '0').replace(/0+$/, '');
  const sign = count < 0 ? '-' : '';
  return fracText ? `${sign}${whole}.${fracText}` : `${sign}${whole}`;
}

/** Exact decimal text for units, as an editable amount (`-42.1`, `0.0001`). */
export function unitsToDecimal(units: Units): string {
  return scaledToDecimal(units, String(UNIT_SCALE).length - 1);
}

/**
 * Exact units for a plain decimal string (`-12.5`, `+0.1234`, `7`), read
 * digit by digit so no float rounding is involved. `null` for anything else,
 * including more than four decimals.
 */
export function decimalToUnits(text: string): Units | null {
  const match = /^([+-]?)(\d+)(?:\.(\d+))?$/.exec(text);
  if (!match) return null;
  const [, sign, whole, fraction = ''] = match;
  const digits = String(UNIT_SCALE).length - 1;
  if (fraction.length > digits) return null;
  const units = Number(whole) * UNIT_SCALE + Number(fraction.padEnd(digits, '0'));
  if (!Number.isSafeInteger(units)) return null;
  return (sign === '-' && units !== 0 ? -units : units) as Units;
}
