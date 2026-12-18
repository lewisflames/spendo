use chrono::{Datelike, NaiveDate};

use crate::db::AppError;
use crate::transactions;
use crate::units::Units;

use super::StoredTemplate;

fn last_day_of_month(year: i32, month: u32) -> u32 {
    let first_next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    match first_next {
        Some(d) => (d - chrono::Duration::days(1)).day(),
        None => 28,
    }
}

/// Month arithmetic with end-of-month clamping (Jan 31 + 1mo → Feb 28/29),
/// implemented explicitly instead of relying on chrono's month behavior.
fn add_months_clamped(date: NaiveDate, months: i64) -> Option<NaiveDate> {
    let total = date.year() as i64 * 12 + date.month0() as i64 + months;
    let year = total.div_euclid(12);
    let month0 = total.rem_euclid(12);
    if !(1..=9999).contains(&year) {
        return None;
    }
    let month = (month0 + 1) as u32;
    let day = date.day().min(last_day_of_month(year as i32, month));
    NaiveDate::from_ymd_opt(year as i32, month, day)
}

/// Occurrence following `from` for `(frequency, interval_mult)`.
/// `biweekly` is 14 days × mult; quarterly/yearly are month-based (clamped).
pub(crate) fn next_occurrence(
    from: NaiveDate,
    frequency: &str,
    interval_mult: i64,
) -> Result<NaiveDate, AppError> {
    let mult = interval_mult.max(1);
    let next = match frequency {
        "daily" => from.checked_add_days(chrono::Days::new(mult as u64)),
        "weekly" => from.checked_add_days(chrono::Days::new((7 * mult) as u64)),
        "biweekly" => from.checked_add_days(chrono::Days::new((14 * mult) as u64)),
        "monthly" => add_months_clamped(from, mult),
        "quarterly" => add_months_clamped(from, 3 * mult),
        "yearly" => add_months_clamped(from, 12 * mult),
        _ => {
            return Err(AppError::Validation(format!(
                "Invalid frequency: {frequency}"
            )));
        }
    };
    next.ok_or_else(|| {
        AppError::Validation("Schedule date overflowed the supported range".to_string())
    })
}

pub(super) fn parse_stored_date(raw: &str) -> Result<NaiveDate, AppError> {
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .map_err(|_| AppError::Validation(format!("Corrupt schedule date: {raw}")))
}

/// Advance a date by `steps` occurrences (the pointer position after `steps`
/// posted/skipped occurrences). Used to resume a completed schedule at the
/// first occurrence it never passed, instead of replaying from the start.
pub(super) fn advance_occurrences(
    from: NaiveDate,
    frequency: &str,
    interval_mult: i64,
    steps: i64,
) -> Result<NaiveDate, AppError> {
    let mut date = from;
    for _ in 0..steps.max(0) {
        date = next_occurrence(date, frequency, interval_mult)?;
    }
    Ok(date)
}

/// The amounts occurrence `index` (0-based, posted + skipped before it) of a
/// spread schedule posts: each split's slice is `round(total·(k+1)/n) −
/// round(total·k/n)`, so the `n` slices sum exactly to the total and differ by
/// at most a cent. The largest split absorbs any cross-split rounding so every
/// occurrence balances on its own. Slices are whole cents (totals are
/// validated to be), computed in widened integer math via [`Units::mul_div_round`].
pub(super) fn spread_occurrence_amounts(
    totals: &[Units],
    occurrences: i64,
    index: i64,
) -> Vec<Units> {
    let n = occurrences.max(1);
    let k = index.clamp(0, n - 1);
    let mut cents: Vec<i64> = totals
        .iter()
        .map(|t| {
            let total_cents = Units::new(t.round_to_cents());
            (total_cents.mul_div_round(k + 1, n) - total_cents.mul_div_round(k, n)).raw()
        })
        .collect();
    if let Some(anchor) = (0..totals.len()).max_by_key(|&i| totals[i].abs()) {
        let others: i64 = cents
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != anchor)
            .map(|(_, c)| c)
            .sum();
        cents[anchor] = -others;
    }
    cents.into_iter().map(Units::from_cents).collect()
}

/// The split amounts the occurrence at `index` posts: the template as-is, or
/// its slice of the total for a spread schedule.
pub(super) fn occurrence_amounts(
    template: &StoredTemplate,
    spread: Option<i64>,
    index: i64,
) -> Result<Vec<Units>, AppError> {
    let totals = template
        .splits
        .iter()
        .map(|s| transactions::split_units(s.amount))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match spread {
        Some(n) => spread_occurrence_amounts(&totals, n, index),
        None => totals,
    })
}

/// Occurrence count a spread schedule divides by (`None` when not spread).
pub(super) fn spread_count(spread_total: bool, max_occurrences: Option<i64>) -> Option<i64> {
    if spread_total {
        max_occurrences
    } else {
        None
    }
}

pub(super) fn preview_amount(amounts: &[Units]) -> Units {
    amounts.iter().filter(|a| **a > Units::ZERO).sum()
}

/// Re-apply the end-date / occurrence-count caps to a candidate pointer.
/// `passed_occurrences` is posted + skipped: a skipped occurrence consumes the
/// same capacity as a posted one. Returns `None` when the schedule is complete.
pub(super) fn apply_caps(
    next: Option<String>,
    max_occurrences: Option<i64>,
    passed_occurrences: i64,
    end_date: Option<&str>,
) -> Option<String> {
    if max_occurrences
        .map(|m| passed_occurrences >= m)
        .unwrap_or(false)
    {
        return None;
    }
    match (next, end_date) {
        (Some(n), Some(e)) if n.as_str() > e => None,
        (n, _) => n,
    }
}

/// Whether a completed schedule (`next_due_date IS NULL`) has room again after
/// an edit that extended the count cap or end date.
pub(super) fn has_room_again(
    max_occurrences: Option<i64>,
    passed_occurrences: i64,
    end_date: Option<&str>,
    start_date: &str,
) -> bool {
    if max_occurrences
        .map(|m| passed_occurrences >= m)
        .unwrap_or(false)
    {
        return false;
    }
    if let Some(e) = end_date {
        if start_date > e {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn cents(amounts: &[f64]) -> Vec<Units> {
        amounts.iter().map(|a| Units::from_f64(*a)).collect()
    }

    #[test]
    fn spread_slices_sum_to_total_and_balance() {
        let totals = cents(&[1199.0, -1199.0]);
        let slices: Vec<Vec<Units>> = (0..96)
            .map(|k| spread_occurrence_amounts(&totals, 96, k))
            .collect();
        let sum: Units = slices.iter().map(|s| s[0]).sum();
        assert_eq!(sum, totals[0]);
        for s in &slices {
            assert!((s[0] + s[1]).is_zero());
            let c = s[0].to_cents().expect("slices are whole cents");
            assert!((1248..=1249).contains(&c));
        }
        // Three legs that round independently still balance per occurrence.
        let totals = cents(&[10.0, -5.0, -5.0]);
        let mut legs = [Units::ZERO; 3];
        for k in 0..3 {
            let s = spread_occurrence_amounts(&totals, 3, k);
            assert!(s.iter().sum::<Units>().is_zero());
            for (leg, a) in legs.iter_mut().zip(&s) {
                *leg += *a;
            }
        }
        assert_eq!(legs.to_vec(), totals);
    }

    #[test]
    fn next_occurrence_handles_all_frequencies() {
        assert_eq!(
            next_occurrence(d("2024-01-01"), "daily", 1).unwrap(),
            d("2024-01-02")
        );
        assert_eq!(
            next_occurrence(d("2024-01-01"), "daily", 3).unwrap(),
            d("2024-01-04")
        );
        assert_eq!(
            next_occurrence(d("2024-01-01"), "weekly", 1).unwrap(),
            d("2024-01-08")
        );
        assert_eq!(
            next_occurrence(d("2024-01-01"), "biweekly", 1).unwrap(),
            d("2024-01-15")
        );
        assert_eq!(
            next_occurrence(d("2024-01-01"), "monthly", 1).unwrap(),
            d("2024-02-01")
        );
        assert_eq!(
            next_occurrence(d("2024-01-01"), "quarterly", 1).unwrap(),
            d("2024-04-01")
        );
        assert_eq!(
            next_occurrence(d("2024-01-01"), "yearly", 1).unwrap(),
            d("2025-01-01")
        );
        assert_eq!(
            next_occurrence(d("2024-01-01"), "monthly", 2).unwrap(),
            d("2024-03-01")
        );
        assert!(next_occurrence(d("2024-01-01"), "hourly", 1).is_err());
    }

    #[test]
    fn next_occurrence_clamps_month_ends() {
        // Jan 31 → Feb 29 in a leap year, Feb 28 otherwise.
        assert_eq!(
            next_occurrence(d("2024-01-31"), "monthly", 1).unwrap(),
            d("2024-02-29")
        );
        assert_eq!(
            next_occurrence(d("2023-01-31"), "monthly", 1).unwrap(),
            d("2023-02-28")
        );
        // Feb 29 → Feb 28 in a common year.
        assert_eq!(
            next_occurrence(d("2024-02-29"), "yearly", 1).unwrap(),
            d("2025-02-28")
        );
        // Quarterly from Nov 30 → Feb 29.
        assert_eq!(
            next_occurrence(d("2023-11-30"), "quarterly", 1).unwrap(),
            d("2024-02-29")
        );
    }
}
