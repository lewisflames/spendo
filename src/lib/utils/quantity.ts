import { scaledToDecimal, UNIT_SCALE, type Units } from './units';

/**
 * Exact split quantities from the backend (`Quantity` in `units.rs`): share
 * counts, or an amount in the account's own currency, as integer counts of
 * 1/`QUANTITY_SCALE`. The backend keeps entered ones within
 * `QUANTITY_MAX_ABS` whole units, so they stay safe integers here.
 */
export type Quantity = number & { readonly __brand: 'Quantity' };

/** Counts per whole unit (`Quantity::SCALE` in Rust, the stored quantity denominator). */
export const QUANTITY_SCALE = 100_000_000;

/** Largest whole quantity the backend accepts (`Quantity::MAX_ABS`). */
export const QUANTITY_MAX_ABS = 90_000_000;

/** Whole units, for formatting and unit prices. */
export function fromQuantity(quantity: Quantity): number {
  return quantity / QUANTITY_SCALE;
}

/** The quantity a split in its own currency stores: its amount. */
export function quantityFromUnits(units: Units): Quantity {
  const quantity = units * (QUANTITY_SCALE / UNIT_SCALE);
  return (Object.is(quantity, -0) ? 0 : quantity) as Quantity;
}

/** Exact decimal text for a quantity, as an editable value (`12.34567891`). */
export function quantityToDecimal(quantity: Quantity): string {
  return scaledToDecimal(quantity, String(QUANTITY_SCALE).length - 1);
}
