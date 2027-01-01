//! One day's variance from its open, high, low and close (GraphAlpha plan SR1).
//!
//! Garman and Klass (1980) as in Sinclair, *Volatility Trading*, (2.15), plus the overnight gap:
//! vₜ = (ln O/C₋₁)² + ½(ln H/L)² − (2 ln 2 − 1)(ln C/O)². The range sees the way the price took, so its error
//! is several times smaller than that of a squared close-to-close return.

pub type Bar = (f64, f64, f64, f64); // open, high, low, close

pub fn fits(b: &Bar) -> bool {
    let (o, h, l, c) = *b;
    [o, h, l, c].iter().all(|x| x.is_finite() && *x > 0.0) && h >= o.max(c) && l <= o.min(c)
}

pub fn day(previous_close: f64, b: &Bar) -> f64 {
    let (o, h, l, c) = *b;
    (o / previous_close).ln().powi(2) + 0.5 * (h / l).ln().powi(2) - (2.0 * std::f64::consts::LN_2 - 1.0) * (c / o).ln().powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    #[test]
    fn the_worked_day_of_the_plan() {
        assert!((day(100.5, &(100.0, 102.0, 99.0, 101.0)) - 4.322e-4).abs() < 5e-8);
    }

    #[test]
    fn its_error_is_at_least_five_times_smaller_than_from_closes() {
        // 4,000 days of 2,000 steps without a gap. Theory: 7.4 times in continuous time; steps cost a little.
        let mut g = StdRng::seed_from_u64(11);
        let (n, s) = (2000, 0.01 / 2000f64.sqrt());
        let (mut a, mut b) = (vec![], vec![]);
        for _ in 0..4000 {
            let (mut x, mut hi, mut lo) = (0.0f64, 0.0f64, 0.0f64);
            for _ in 0..n {
                let z: f64 = StandardNormal.sample(&mut g);
                x += s * z;
                hi = hi.max(x);
                lo = lo.min(x);
            }
            a.push(day(1.0, &(1.0, hi.exp(), lo.exp(), x.exp())));
            b.push(x * x);
        }
        let var = |v: &[f64]| { let m = v.iter().sum::<f64>() / v.len() as f64; (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64, m) };
        let (va, ma) = var(&a);
        assert!(var(&b).0 / va >= 5.0 && (ma / 1e-4 - 1.0).abs() < 0.05, "{} {ma}", var(&b).0 / va);
    }
}
