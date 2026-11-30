import { describe, expect, it } from 'vitest';
import { fromQuantity, quantityFromUnits, quantityToDecimal, type Quantity } from './quantity';
import {
  decimalToUnits,
  fromUnits,
  negUnits,
  sumUnits,
  toUnits,
  unitsToDecimal,
  type Units
} from './units';

describe('units', () => {
  it('rounds decimals to the nearest unit without a negative zero', () => {
    expect(toUnits(12.34)).toBe(123_400);
    expect(toUnits(0.00004)).toBe(0);
    expect(Object.is(toUnits(-0.00004), -0)).toBe(false);
    expect(fromUnits(toUnits(-12.5))).toBe(-12.5);
  });

  it('sums cents exactly', () => {
    expect(sumUnits([toUnits(0.1), toUnits(0.2)])).toBe(toUnits(0.3));
    expect(Object.is(negUnits(toUnits(0)), -0)).toBe(false);
  });

  it('parses plain decimals digit by digit', () => {
    expect(decimalToUnits('7')).toBe(70_000);
    expect(decimalToUnits('-12.5')).toBe(-125_000);
    expect(decimalToUnits('+0.1234')).toBe(1_234);
    expect(Object.is(decimalToUnits('-0.00'), -0)).toBe(false);
    expect(decimalToUnits('0.12345')).toBeNull();
    expect(decimalToUnits('1e3')).toBeNull();
    expect(decimalToUnits('.5')).toBeNull();
    expect(decimalToUnits('')).toBeNull();
    expect(decimalToUnits('9'.repeat(20))).toBeNull();
  });

  it('writes exact decimal text', () => {
    expect(unitsToDecimal(toUnits(-42.1))).toBe('-42.1');
    expect(unitsToDecimal(toUnits(7))).toBe('7');
    expect(unitsToDecimal(toUnits(0))).toBe('0');
    expect(unitsToDecimal(toUnits(-0.0001))).toBe('-0.0001');
    expect(unitsToDecimal(1_234_567_891_234 as Units)).toBe('123456789.1234');
    expect(decimalToUnits(unitsToDecimal(-12_345_678 as Units))).toBe(-12_345_678);
  });
});

describe('quantity', () => {
  it('converts amounts and writes eight decimals exactly', () => {
    expect(quantityFromUnits(toUnits(-42.1))).toBe(-4_210_000_000);
    expect(Object.is(quantityFromUnits(negUnits(toUnits(0))), -0)).toBe(false);
    expect(quantityToDecimal(1_234_567_891 as Quantity)).toBe('12.34567891');
    expect(quantityToDecimal(-1 as Quantity)).toBe('-0.00000001');
    expect(quantityToDecimal(9_000_000_000_000_000 as Quantity)).toBe('90000000');
    expect(fromQuantity(250_000_000 as Quantity)).toBe(2.5);
  });
});
