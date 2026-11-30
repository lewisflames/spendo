//! Exact money amounts: integer counts of 1/[`Units::SCALE`] of a currency
//! unit, the same scale manual splits are stored at
//! (`transactions::VALUE_DENOM`). Sums of these are exact, so balances and
//! statement differences compare with `==`, never a tolerance. FX conversions
//! and market values are estimates: they go through `f64` and are rounded back
//! with [`Units::from_f64`].
//!
//! Crosses IPC as a branded `Units` number; `$lib/utils/units.ts` converts
//! and formats it on the frontend.

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

use rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Units(i64);

/// Exports as `number & { readonly __brand: "Units" }`, so a plain number
/// can't be passed where units are expected. The payload is declared as `i32`
/// only because specta refuses `i64` inside a brand (the bindings' bigint cast
/// doesn't reach it); every value stays far below 2^53.
impl specta::Type for Units {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        let ty = types.define::<i32>();
        specta::datatype::DataType::Reference(specta::datatype::Reference::opaque(
            specta_typescript::Branded::new("Units", ty),
        ))
    }
}

/// Signed split value in [`Units`], for `SUM(...)` without floats. Integer
/// math when the stored denominator divides the scale (every split Spendo
/// writes and the usual 1/100 imports); any other denominator is rounded per
/// split before summing, so totals stay integers.
pub const VALUE_UNITS: &str = "(CASE WHEN 10000 % s.value_denom = 0 \
     THEN s.value_num * (10000 / s.value_denom) \
     ELSE CAST(ROUND(s.value_num * 10000.0 / s.value_denom) AS INTEGER) END)";

impl Units {
    /// Units per whole currency unit (mirrored as `UNIT_SCALE` in `units.ts`).
    pub const SCALE: i64 = 10_000;
    pub const ZERO: Units = Units(0);

    pub const fn new(units: i64) -> Self {
        Units(units)
    }

    /// Exact units for a plain decimal (`-12.5`, `+0.1234`, `7.`, `.5`), read
    /// digit by digit. `None` for anything else, more than four decimals or
    /// an amount outside `i64` (mirrors `decimalToUnits` in `units.ts`).
    pub fn parse_decimal(text: &str) -> Option<Units> {
        let (negative, rest) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (whole, frac) = rest.split_once('.').unwrap_or((rest, ""));
        if (whole.is_empty() && frac.is_empty())
            || frac.len() > 4
            || !whole
                .bytes()
                .chain(frac.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let whole: i64 = if whole.is_empty() {
            0
        } else {
            whole.parse().ok()?
        };
        let frac: i64 = format!("{frac:0<4}").parse().ok()?;
        let units = whole.checked_mul(Self::SCALE)?.checked_add(frac)?;
        Some(Units(if negative { -units } else { units }))
    }

    /// The integer count of 1/[`Units::SCALE`].
    pub const fn raw(self) -> i64 {
        self.0
    }

    /// A stored fraction `num/denom` (any denominator, as imported books
    /// store them) rounded to the nearest unit, half away from zero: the same
    /// value [`VALUE_UNITS`] reads in SQL.
    pub fn from_fraction(num: i64, denom: i64) -> Self {
        Units(round_fraction(num, denom, Self::SCALE))
    }

    /// Whole currency units, for estimates (FX, prices) and charts.
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / Self::SCALE as f64
    }

    /// Round an estimated amount (FX conversion, market value) to the nearest
    /// unit. Non-finite inputs read as zero.
    pub fn from_f64(amount: f64) -> Self {
        if !amount.is_finite() {
            return Units(0);
        }
        Units((amount * Self::SCALE as f64).round() as i64)
    }

    /// Units per cent: budgets and spread schedules work in whole cents.
    pub const PER_CENT: i64 = Self::SCALE / 100;

    pub const fn from_cents(cents: i64) -> Self {
        Units(cents * Self::PER_CENT)
    }

    /// Nearest whole cent, half away from zero.
    pub fn round_to_cents(self) -> i64 {
        let c = Self::PER_CENT;
        self.0.signum() * ((2 * self.0.abs() + c) / (2 * c))
    }

    /// Whole cents, or `None` when the amount has sub-cent digits.
    pub fn to_cents(self) -> Option<i64> {
        (self.0 % Self::PER_CENT == 0).then_some(self.0 / Self::PER_CENT)
    }

    /// `self · num / den` rounded half away from zero, in integers (so an
    /// amount and its negation round to exact opposites). Widened to `i128`,
    /// so the product can't overflow.
    pub fn mul_div_round(self, num: i64, den: i64) -> Self {
        let den = i128::from(den.max(1));
        let product = i128::from(self.0) * i128::from(num);
        let rounded = product.signum() * ((2 * product.abs() + den) / (2 * den));
        Units(rounded as i64)
    }

    /// `self / other` as a percentage (0 when `other` is zero). A ratio is
    /// display-only, so it may be a float.
    pub fn percent_of(self, other: Units) -> f64 {
        if other.is_zero() {
            0.0
        } else {
            self.0 as f64 / other.0 as f64 * 100.0
        }
    }

    pub fn max(self, other: Units) -> Self {
        Units(self.0.max(other.0))
    }

    pub fn abs(self) -> Self {
        Units(self.0.abs())
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl Add for Units {
    type Output = Units;
    fn add(self, rhs: Units) -> Units {
        Units(self.0 + rhs.0)
    }
}

impl Sub for Units {
    type Output = Units;
    fn sub(self, rhs: Units) -> Units {
        Units(self.0 - rhs.0)
    }
}

impl Neg for Units {
    type Output = Units;
    fn neg(self) -> Units {
        Units(-self.0)
    }
}

impl AddAssign for Units {
    fn add_assign(&mut self, rhs: Units) {
        self.0 += rhs.0;
    }
}

impl SubAssign for Units {
    fn sub_assign(&mut self, rhs: Units) {
        self.0 -= rhs.0;
    }
}

impl Sum for Units {
    fn sum<I: Iterator<Item = Units>>(iter: I) -> Units {
        Units(iter.map(|u| u.0).sum())
    }
}

impl<'a> Sum<&'a Units> for Units {
    fn sum<I: Iterator<Item = &'a Units>>(iter: I) -> Units {
        iter.copied().sum()
    }
}

/// Plain decimal with at least two fraction digits (`-12.30`, `0.1234`), for
/// validation messages. The UI formats amounts itself.
impl fmt::Display for Units {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let abs = self.0.unsigned_abs();
        let scale = Self::SCALE as u64;
        let whole = abs / scale;
        let mut frac = format!("{:04}", abs % scale);
        while frac.len() > 2 && frac.ends_with('0') {
            frac.pop();
        }
        write!(f, "{sign}{whole}.{frac}")
    }
}

/// `num/denom` scaled to `scale` and rounded half away from zero (SQLite's
/// `ROUND`), in `i128` so the product can't overflow.
fn round_fraction(num: i64, denom: i64, scale: i64) -> i64 {
    let denom = i128::from(denom.max(1));
    let product = i128::from(num) * i128::from(scale);
    let rounded = product.signum() * ((2 * product.abs() + denom) / (2 * denom));
    rounded as i64
}

/// Exact split quantities (share counts, or the account currency's amount):
/// integer counts of 1/[`Quantity::SCALE`], the denominator manual splits are
/// stored at (`transactions::QUANTITY_DENOM`). Crosses IPC as a branded
/// `Quantity` number (`$lib/utils/quantity.ts`), exact up to
/// [`Quantity::MAX_ABS`] whole units.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Quantity(i64);

/// Same brand trick as [`Units`].
impl specta::Type for Quantity {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        let ty = types.define::<i32>();
        specta::datatype::DataType::Reference(specta::datatype::Reference::opaque(
            specta_typescript::Branded::new("Quantity", ty),
        ))
    }
}

/// Signed split quantity in [`Quantity`] counts, the [`VALUE_UNITS`]
/// counterpart for `quantity_num/quantity_denom`.
pub const QUANTITY_UNITS: &str = "(CASE WHEN 100000000 % s.quantity_denom = 0 \
     THEN s.quantity_num * (100000000 / s.quantity_denom) \
     ELSE CAST(ROUND(s.quantity_num * 100000000.0 / s.quantity_denom) AS INTEGER) END)";

// `MAX_ABS` whole units stay a safe integer in JavaScript.
const _: () = assert!(Quantity::MAX_ABS * Quantity::SCALE < (1_i64 << 53));

impl Quantity {
    /// Counts per whole unit (mirrored as `QUANTITY_SCALE` in `quantity.ts`).
    pub const SCALE: i64 = 100_000_000;
    /// Largest whole amount a quantity may hold: its count stays below 2^53,
    /// so the frontend's `number` carries it exactly.
    pub const MAX_ABS: i64 = 90_000_000;

    pub const fn new(count: i64) -> Self {
        Quantity(count)
    }

    pub const fn raw(self) -> i64 {
        self.0
    }

    /// The quantity of a split whose quantity equals its value (a split in
    /// its own currency).
    pub const fn from_units(units: Units) -> Self {
        Quantity(units.0 * (Self::SCALE / Units::SCALE))
    }

    /// A stored fraction rounded like [`QUANTITY_UNITS`].
    pub fn from_fraction(num: i64, denom: i64) -> Self {
        Quantity(round_fraction(num, denom, Self::SCALE))
    }

    /// Whether the whole amount stays within [`Quantity::MAX_ABS`].
    pub fn in_range(self) -> bool {
        self.0.unsigned_abs() <= (Self::MAX_ABS as u64) * (Self::SCALE as u64)
    }
}

impl FromSql for Quantity {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        i64::column_result(value).map(Quantity)
    }
}

impl FromSql for Units {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        i64::column_result(value).map(Units)
    }
}

impl ToSql for Units {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        self.0.to_sql()
    }
}

/// Plain decimal text for `count / 10^digits`, without trailing zeros
/// (`-42.1`, `7`).
fn scaled_to_decimal(count: i64, digits: usize) -> String {
    let sign = if count < 0 { "-" } else { "" };
    let abs = count.unsigned_abs();
    let scale = 10_u64.pow(digits as u32);
    let frac = format!("{:0digits$}", abs % scale);
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() {
        format!("{sign}{}", abs / scale)
    } else {
        format!("{sign}{}.{frac}", abs / scale)
    }
}

/// Read a JSON number's text (`-42.1`, `1e-8`, `12.30`) exactly as counts
/// of `10^-digits`, rounding any further digits half away from zero. `None`
/// for anything else or a value outside `i64`.
fn decimal_to_scaled(text: &str, digits: u32) -> Option<i64> {
    let (mantissa, exp) = match text.find(['e', 'E']) {
        Some(i) => (&text[..i], text[i + 1..].parse::<i64>().ok()?),
        None => (text, 0),
    };
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, mantissa),
    };
    let (whole, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let all = format!("{whole}{frac}");
    let significant = all.trim_start_matches('0');
    if significant.is_empty() {
        return Some(0);
    }
    // value = significant × 10^shift counts.
    let shift = exp - frac.len() as i64 + i64::from(digits);
    let magnitude: i128 = if shift >= 0 {
        if significant.len() as i64 + shift > 19 {
            return None;
        }
        significant.parse::<i128>().ok()? * 10_i128.pow(shift as u32)
    } else {
        let cut = shift.unsigned_abs() as usize;
        if cut > significant.len() {
            0
        } else {
            let kept = &significant[..significant.len() - cut];
            if kept.len() > 19 {
                return None;
            }
            let kept: i128 = if kept.is_empty() {
                0
            } else {
                kept.parse().ok()?
            };
            let next = significant.as_bytes()[significant.len() - cut] - b'0';
            kept + i128::from(next >= 5)
        }
    };
    let signed = if negative { -magnitude } else { magnitude };
    i64::try_from(signed).ok()
}

/// Decimal JSON numbers for amounts kept in stored JSON (schedule templates),
/// which predate [`Units`] and [`Quantity`] and stay readable by older
/// versions: written as exact decimal text, read back without going through
/// `f64`.
pub(crate) mod json_decimal {
    use super::{decimal_to_scaled, scaled_to_decimal, Quantity, Units};
    use serde::de::Error as _;
    use serde::ser::Error as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::value::RawValue;

    const UNIT_DIGITS: u32 = 4;
    const QUANTITY_DIGITS: u32 = 8;

    fn write<S: Serializer>(count: i64, digits: u32, serializer: S) -> Result<S::Ok, S::Error> {
        RawValue::from_string(scaled_to_decimal(count, digits as usize))
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }

    fn read<'de, D: Deserializer<'de>>(raw: &RawValue, digits: u32) -> Result<i64, D::Error> {
        decimal_to_scaled(raw.get().trim(), digits)
            .ok_or_else(|| D::Error::custom(format!("not an amount: {}", raw.get())))
    }

    pub(crate) mod units {
        use super::*;

        pub(crate) fn serialize<S: Serializer>(v: &Units, s: S) -> Result<S::Ok, S::Error> {
            write(v.raw(), UNIT_DIGITS, s)
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Units, D::Error> {
            let raw = Box::<RawValue>::deserialize(d)?;
            read::<D>(&raw, UNIT_DIGITS).map(Units::new)
        }
    }

    pub(crate) mod quantity_opt {
        use super::*;

        pub(crate) fn serialize<S: Serializer>(
            v: &Option<Quantity>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            match v {
                Some(q) => write(q.raw(), QUANTITY_DIGITS, s),
                None => s.serialize_none(),
            }
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Quantity>, D::Error> {
            Option::<Box<RawValue>>::deserialize(d)?
                .map(|raw| read::<D>(&raw, QUANTITY_DIGITS).map(Quantity::new))
                .transpose()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn scale_matches_stored_value_denominator() {
        assert_eq!(Units::SCALE, crate::transactions::VALUE_DENOM);
        assert!(VALUE_UNITS.contains(&Units::SCALE.to_string()));
    }

    #[test]
    fn display_keeps_two_decimals_and_trims_the_rest() {
        assert_eq!(Units::new(-123_000).to_string(), "-12.30");
        assert_eq!(Units::new(1_234).to_string(), "0.1234");
        assert_eq!(Units::new(50).to_string(), "0.005");
        assert_eq!(Units::ZERO.to_string(), "0.00");
    }

    #[test]
    fn from_f64_rounds_estimates() {
        assert_eq!(Units::from_f64(0.1 + 0.2), Units::new(3_000));
        assert_eq!(Units::from_f64(-1.23456), Units::new(-12_346));
        assert_eq!(Units::from_f64(f64::NAN), Units::ZERO);
    }

    #[test]
    fn quantity_scale_matches_stored_quantity_denominator() {
        assert_eq!(Quantity::SCALE, crate::transactions::QUANTITY_DENOM);
        assert!(QUANTITY_UNITS.contains(&Quantity::SCALE.to_string()));
        assert_eq!(
            Quantity::from_units(Units::new(-12_345)),
            Quantity::new(-123_450_000)
        );
    }

    #[test]
    fn from_fraction_rounds_half_away_from_zero() {
        assert_eq!(Units::from_fraction(1, 3), Units::new(3_333));
        assert_eq!(Units::from_fraction(-2, 3), Units::new(-6_667));
        assert_eq!(Units::from_fraction(1, 20_000), Units::new(1));
        assert_eq!(Units::from_fraction(-1, 20_000), Units::new(-1));
        assert_eq!(Units::from_fraction(42_10, 100), Units::new(421_000));
        assert_eq!(Quantity::from_fraction(1, 3), Quantity::new(33_333_333));
        assert_eq!(
            Quantity::from_fraction(123_456_789, 100_000_000),
            Quantity::new(123_456_789)
        );
    }

    #[test]
    fn quantity_units_matches_from_fraction() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE splits (quantity_num INTEGER, quantity_denom INTEGER);
             INSERT INTO splits VALUES (123456789, 100000000), (-2, 3), (1999, 100), (7, 1);",
        )
        .unwrap();
        let rows: Vec<(Quantity, i64, i64)> = conn
            .prepare(&format!(
                "SELECT {QUANTITY_UNITS}, quantity_num, quantity_denom FROM splits s"
            ))
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (q, num, denom) in rows {
            assert_eq!(q, Quantity::from_fraction(num, denom));
        }
    }

    #[test]
    fn parse_decimal_is_exact_and_strict() {
        assert_eq!(Units::parse_decimal("0.1"), Some(Units::new(1_000)));
        assert_eq!(Units::parse_decimal("-42.10"), Some(Units::new(-421_000)));
        assert_eq!(Units::parse_decimal("+.5"), Some(Units::new(5_000)));
        assert_eq!(Units::parse_decimal("7."), Some(Units::new(70_000)));
        assert_eq!(
            Units::parse_decimal("999999999.9999"),
            Some(Units::new(9_999_999_999_999))
        );
        assert_eq!(Units::parse_decimal("0.12345"), None);
        assert_eq!(Units::parse_decimal("1.2.3"), None);
        assert_eq!(Units::parse_decimal("--1"), None);
        assert_eq!(Units::parse_decimal("."), None);
        assert_eq!(Units::parse_decimal(""), None);
        assert_eq!(Units::parse_decimal("99999999999999999999"), None);
    }

    #[test]
    fn decimal_text_reads_exactly() {
        assert_eq!(decimal_to_scaled("42.1", 4), Some(421_000));
        assert_eq!(decimal_to_scaled("-42.10", 4), Some(-421_000));
        assert_eq!(decimal_to_scaled("0.30000000000000004", 4), Some(3_000));
        assert_eq!(decimal_to_scaled("1e-8", 8), Some(1));
        assert_eq!(decimal_to_scaled("1.5E3", 4), Some(15_000_000));
        assert_eq!(
            decimal_to_scaled("89999999.99999999", 8),
            Some(8_999_999_999_999_999)
        );
        assert_eq!(decimal_to_scaled("0.00005", 4), Some(1));
        assert_eq!(decimal_to_scaled("-0.00005", 4), Some(-1));
        assert_eq!(decimal_to_scaled("0.00004999", 4), Some(0));
        assert_eq!(decimal_to_scaled("7", 4), Some(70_000));
        assert_eq!(decimal_to_scaled("0", 8), Some(0));
        assert_eq!(decimal_to_scaled("1e30", 4), None);
        assert_eq!(decimal_to_scaled("abc", 4), None);
        assert_eq!(decimal_to_scaled(".5", 4), None);
        assert_eq!(decimal_to_scaled("null", 4), None);
    }

    #[test]
    fn decimal_text_round_trips() {
        for (count, digits) in [(-421_000, 4), (1, 8), (8_999_999_999_999_999, 8), (0, 4)] {
            let text = scaled_to_decimal(count, digits);
            assert_eq!(
                decimal_to_scaled(&text, digits as u32),
                Some(count),
                "{text}"
            );
        }
        assert_eq!(scaled_to_decimal(-421_000, 4), "-42.1");
        assert_eq!(scaled_to_decimal(70_000, 4), "7");
    }

    #[test]
    fn value_units_sums_any_denominator_as_integers() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE splits (value_num INTEGER, value_denom INTEGER);
             INSERT INTO splits VALUES (10, 100), (20, 100), (-30, 100),
                                       (1, 3), (12345, 10000), (7, 1);",
        )
        .unwrap();
        let (total, kind): (Units, String) = conn
            .query_row(
                &format!("SELECT SUM({VALUE_UNITS}), typeof(SUM({VALUE_UNITS})) FROM splits s"),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(kind, "integer");
        // 0.1 + 0.2 - 0.3 is exactly 0; 1/3 rounds to 3333; 1.2345; 7.
        assert_eq!(total, Units::new(3_333 + 12_345 + 70_000));
    }
}
