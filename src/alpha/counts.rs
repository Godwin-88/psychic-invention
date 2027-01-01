//! How unusual is today's number of articles? (GraphAlpha plan DR8; Downey, *Think Bayes* 2e, ch. 8 and 18.)
//!
//! The rate of a name in one hour of the week is Gamma(α, β) (β a rate). After k articles in t weeks it is Gamma(α + k, β + t).
//! What comes next is then negative binomial, not Poisson: it allows for the rate not being known. Surprise = P(N ≥ today's
//! count); hours of a day have rates of their own, so the chance over several hours is that of their sum, by convolution.

use serde::{Deserialize, Serialize};
use statrs::function::gamma::ln_gamma;

/// Weeks of the name's own record before a count says anything.
pub const WEEKS: f64 = 8.0;

/// α and β after `k` events in `t` periods.
pub fn update(alpha: f64, beta: f64, k: f64, t: f64) -> (f64, f64) {
    (alpha + k, beta + t)
}

/// Chance of n = 0, 1, … in the next period: Γ(α + n)/(Γ(α)·n!)·(β/(β + 1))^α·(1/(β + 1))ⁿ.
pub fn predictive(alpha: f64, beta: f64, up_to: usize) -> Vec<f64> {
    (0..=up_to).map(|n| {
        let n = n as f64;
        (ln_gamma(alpha + n) - ln_gamma(alpha) - ln_gamma(n + 1.0) + alpha * (beta / (beta + 1.0)).ln() - n * (beta + 1.0).ln()).exp()
    }).collect()
}

#[derive(Debug, Clone, Deserialize)]
pub struct Hour {
    /// Articles in this hour of the week, over all past weeks; copies count once.
    pub past: f64,
    /// Articles in it now.
    pub now: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub hours: Vec<Hour>,
    pub weeks: f64,
    /// What is believed of a name before its own record: the mean rate of all names, worth this many weeks.
    pub prior_rate: f64,
    #[serde(default = "one")]
    pub prior_weeks: f64,
}

fn one() -> f64 { 1.0 }

#[derive(Debug, Clone, Serialize)]
pub struct Answer {
    pub expected: f64,
    pub count: u32,
    /// Chance of so many or more; small is unusual.
    pub p: f64,
}

/// None with under 8 weeks of record: no signal, which is not the same as nothing unusual.
pub fn surprise(r: &Request) -> Result<Option<Answer>, String> {
    if !(r.prior_rate.is_finite() && r.prior_rate > 0.0 && r.prior_weeks.is_finite() && r.prior_weeks > 0.0 && r.weeks.is_finite() && r.weeks >= 0.0) || r.hours.is_empty() {
        return Err("hours, weeks and a rate above zero are needed".into());
    }
    if r.hours.iter().any(|h| !(h.past.is_finite() && h.past >= 0.0)) || r.hours.len() > 168 {
        return Err("a count of articles is not below zero, and a week has 168 hours".into());
    }
    if r.weeks < WEEKS {
        return Ok(None);
    }
    let count: u32 = r.hours.iter().map(|h| h.now).sum();
    if count > 20_000 {
        return Err("more articles than can be counted here".into());
    }
    let mut below = vec![0.0; count as usize]; // P(sum = n) for n < count
    let mut expected = 0.0;
    for (i, h) in r.hours.iter().enumerate() {
        let (a, b) = update(r.prior_rate * r.prior_weeks, r.prior_weeks, h.past, r.weeks);
        expected += a / b;
        if count == 0 {
            continue;
        }
        let p = predictive(a, b, count as usize - 1);
        below = if i == 0 { p } else { (0..count as usize).map(|n| (0..=n).map(|k| below[k] * p[n - k]).sum()).collect() };
    }
    Ok(Some(Answer { expected, count, p: (1.0 - below.iter().sum::<f64>()).clamp(0.0, 1.0) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_goals_make_gamma_1_4_into_gamma_5_4() {
        let (a, b) = update(1.4, 1.0, 4.0, 1.0); // Think Bayes 2e, ch. 8
        assert!((a - 5.4).abs() < 1e-15 && b == 2.0 && (a / b - 2.7).abs() < 1e-15);
    }

    #[test]
    fn the_rule_and_a_grid_give_the_same_answer() {
        // Ch. 18: prior times likelihood on a grid of rates against the closed form; the same for what comes next.
        let (a0, b0, k, t) = (1.4, 1.0, 11.0, 8.0);
        let (a, b) = update(a0, b0, k, t);
        let step = 1e-4;
        let grid: Vec<f64> = (1..200_000).map(|i| i as f64 * step).collect();
        let w: Vec<f64> = grid.iter().map(|l| ((a0 - 1.0 + k) * l.ln() - (b0 + t) * l).exp()).collect();
        let s: f64 = w.iter().sum();
        let mean = grid.iter().zip(&w).map(|(l, w)| l * w).sum::<f64>() / s;
        assert!((mean - a / b).abs() < 1e-9);
        for (n, p) in predictive(a, b, 6).iter().enumerate() {
            let f: f64 = (1..=n).map(|i| i as f64).product();
            let q = grid.iter().zip(&w).map(|(l, w)| w * l.powi(n as i32) * (-l).exp() / f).sum::<f64>() / s;
            assert!((p - q).abs() < 1e-9, "{n}: {p} {q}");
        }
        assert!((predictive(a, b, 400).iter().sum::<f64>() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_busy_day_is_unusual_and_eight_weeks_are_needed() {
        let r = |now, weeks| Request { hours: vec![Hour { past: 10.0, now }, Hour { past: 2.0, now: 0 }], weeks, prior_rate: 1.0, prior_weeks: 1.0 };
        assert!(surprise(&r(5, 7.0)).unwrap().is_none());
        let (calm, busy) = (surprise(&r(1, 10.0)).unwrap().unwrap(), surprise(&r(9, 10.0)).unwrap().unwrap());
        assert!(calm.p > 0.5 && busy.p < 1e-3 && (calm.expected - 14.0 / 11.0).abs() < 1e-12, "{calm:?} {busy:?}");
        assert_eq!(surprise(&r(0, 10.0)).unwrap().unwrap().p, 1.0);
        // Two hours with one rate: their sum is again negative binomial, with α doubled.
        let two = surprise(&Request { hours: vec![Hour { past: 3.0, now: 2 }, Hour { past: 3.0, now: 2 }], weeks: 9.0, prior_rate: 1.0, prior_weeks: 1.0 }).unwrap().unwrap();
        assert!((two.p - (1.0 - predictive(8.0, 10.0, 3).iter().sum::<f64>())).abs() < 1e-12);
    }
}
