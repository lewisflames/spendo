use chrono::NaiveDate;

/// Dust below which cash flows and terminal values are ignored for XIRR
/// (matches the display-level zero snap in `format.svelte.ts`).
pub(super) const XIRR_DUST: f64 = 0.005;

/// Annualized money-weighted return, percent scale (like `fmtPct`), for
/// irregular dated cash flows. `None` when undefined: fewer than two flows,
/// no sign change, all flows on one date, or no convergence.
pub(super) fn xirr_percent(flows: &[(NaiveDate, f64)]) -> Option<f64> {
    if flows.len() < 2 {
        return None;
    }
    let mut sorted: Vec<(NaiveDate, f64)> = flows.to_vec();
    sorted.sort_by_key(|f| f.0);
    if !sorted.iter().any(|(_, a)| *a > 0.0) || !sorted.iter().any(|(_, a)| *a < 0.0) {
        return None;
    }
    let d0 = sorted[0].0;
    if sorted.iter().all(|(d, _)| *d == d0) {
        return None;
    }
    let years: Vec<f64> = sorted
        .iter()
        .map(|(d, _)| (*d - d0).num_days() as f64 / 365.0)
        .collect();
    let amounts: Vec<f64> = sorted.iter().map(|(_, a)| *a).collect();
    let scale: f64 = amounts.iter().map(|a| a.abs()).sum();
    let tol = 1e-9 * scale.max(1.0);

    let npv = |r: f64| -> f64 {
        let base = 1.0 + r;
        if base <= 0.0 {
            return f64::NAN;
        }
        let mut sum = 0.0;
        for (t, cf) in years.iter().zip(amounts.iter()) {
            let disc = base.powf(*t);
            if !disc.is_finite() || disc == 0.0 {
                return f64::NAN;
            }
            sum += cf / disc;
        }
        sum
    };

    // Newton–Raphson from 10%; only accept a verified root.
    let mut r: f64 = 0.1;
    for _ in 0..100 {
        let base = 1.0 + r;
        if base <= 0.0 {
            break;
        }
        let mut pv = 0.0;
        let mut deriv = 0.0;
        let mut ok = true;
        for (t, cf) in years.iter().zip(amounts.iter()) {
            let disc = base.powf(*t);
            if !disc.is_finite() || disc == 0.0 {
                ok = false;
                break;
            }
            pv += cf / disc;
            deriv += -t * cf / (disc * base);
        }
        if !ok || !pv.is_finite() || !deriv.is_finite() {
            break;
        }
        if pv.abs() <= tol {
            return Some(r * 100.0);
        }
        if deriv.abs() < 1e-12 {
            break;
        }
        let next = (r - pv / deriv).clamp(-0.999_999, 1e6);
        if !next.is_finite() {
            break;
        }
        if (next - r).abs() < 1e-12 {
            r = next;
            if npv(r).abs() <= tol * 10.0 {
                return Some(r * 100.0);
            }
            break;
        }
        r = next;
    }
    if npv(r).abs() <= tol {
        return Some(r * 100.0);
    }

    // Bisection fallback: investor outflows precede inflows, so NPV runs from
    // +inf near -100% down to the (negative) early flows at high rates.
    let mut lo = -0.9999;
    let mut hi = 10.0;
    let mut npv_lo = npv(lo);
    let mut npv_hi = npv(hi);
    for _ in 0..50 {
        if !npv_lo.is_finite() || !npv_hi.is_finite() {
            return None;
        }
        if npv_lo == 0.0 {
            return Some(lo * 100.0);
        }
        if npv_hi == 0.0 {
            return Some(hi * 100.0);
        }
        if npv_lo.signum() != npv_hi.signum() {
            break;
        }
        hi = hi * 2.0 + 1.0;
        if hi > 1e6 {
            return None;
        }
        npv_hi = npv(hi);
    }
    if !npv_lo.is_finite() || !npv_hi.is_finite() || npv_lo.signum() == npv_hi.signum() {
        return None;
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        let v = npv(mid);
        if !v.is_finite() {
            return None;
        }
        if v.abs() <= tol || (hi - lo) < 1e-12 {
            return Some(mid * 100.0);
        }
        if v.signum() == npv_lo.signum() {
            lo = mid;
            npv_lo = v;
        } else {
            hi = mid;
        }
    }
    Some(0.5 * (lo + hi) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(ymd: &str) -> NaiveDate {
        NaiveDate::parse_from_str(ymd, "%Y-%m-%d").unwrap()
    }

    fn flow(ymd: &str, amount: f64) -> (NaiveDate, f64) {
        (date(ymd), amount)
    }

    #[test]
    fn xirr_matches_exact_whole_year_returns() {
        // -1000 then +1100 exactly one (non-leap) year later is exactly 10%.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-01-01", 1100.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!((r - 10.0).abs() < 1e-6, "got {r}");

        // Doubling in one year is exactly 100%.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-01-01", 2000.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!((r - 100.0).abs() < 1e-6, "got {r}");

        // A 10% loss over one year is exactly -10%.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-01-01", 900.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!((r + 10.0).abs() < 1e-6, "got {r}");

        // Flat flows solve to 0% regardless of dates.
        let flows = vec![flow("2019-01-01", -1000.0), flow("2020-06-15", 1000.0)];
        let r = xirr_percent(&flows).unwrap();
        assert!(r.abs() < 1e-6, "got {r}");
    }

    #[test]
    fn xirr_returns_none_when_undefined() {
        assert_eq!(xirr_percent(&[]), None);
        assert_eq!(xirr_percent(&[flow("2019-01-01", -1000.0)]), None);
        // No sign change.
        assert_eq!(
            xirr_percent(&[flow("2019-01-01", -1000.0), flow("2020-01-01", -500.0)]),
            None
        );
        // All flows on one date: annualization is undefined.
        assert_eq!(
            xirr_percent(&[flow("2019-01-01", -1000.0), flow("2019-01-01", 1100.0)]),
            None
        );
    }
}
