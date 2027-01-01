//! How fat are the tails of this record? (plan TFR6; Taleb, *Statistical Consequences of Fat Tails*, ch. 3, 9-10)
//!
//! - Tail index by Hill (1975): 1/α̂ = (1/k)·Σ ln(xᵢ/x₍ₖ₊₁₎) over the worst 2% of the days, standard error α̂/√k.
//!   Smaller is fatter; below 4 the fourth moment does not exist. Under 40 tail days nothing is fitted: α = 3, the
//!   median of our own names, and `fitted` says so.
//! - The share of Σx⁴ that one day makes up. 10,000 normal days: about .009. Large: the kurtosis is that day.
//! - Expected shortfall over VaR at 97.5%: 1.19 for the normal distribution, α/(α − 1) in a power tail.
//! - The result with and without the five best and worst days.

use super::tail::var_es;
use serde::Serialize;

pub const TAIL: f64 = 0.02;
pub const ENOUGH: usize = 40;
pub const POOLED: f64 = 3.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tail {
    pub alpha: f64,
    pub error: Option<f64>,
    pub days: usize,
    pub fitted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Panel {
    pub n: usize,
    pub falls: Tail,
    pub rises: Tail,
    pub largest_day: f64,
    pub largest_day_share: f64,
    pub var975: f64,
    pub es975: f64,
    pub es_over_var: Option<f64>,
    /// Sums of the daily results.
    pub total: f64,
    pub without_best: f64,
    pub without_worst: f64,
}

/// Hill estimate from the `share` largest values of `x` (losses for the left tail).
pub fn hill(x: &[f64], share: f64) -> Tail {
    let mut s = x.to_vec();
    s.sort_by(|a, b| b.total_cmp(a));
    let k = (share * x.len() as f64).floor() as usize;
    let none = Tail { alpha: POOLED, error: None, days: k, fitted: false };
    if k < ENOUGH || k >= s.len() || !(s[k] > 0.0) {
        return none;
    }
    let m = s[..k].iter().map(|v| (v / s[k]).ln()).sum::<f64>() / k as f64;
    if !(m > 0.0) {
        return none;
    }
    Tail { alpha: 1.0 / m, error: Some(1.0 / m / (k as f64).sqrt()), days: k, fitted: true }
}

pub fn panel(r: &[f64]) -> Result<Panel, String> {
    if r.len() < 20 || r.iter().any(|x| !x.is_finite()) {
        return Err("a tail panel needs 20 daily results or more, all numbers".into());
    }
    let falls: Vec<f64> = r.iter().map(|x| -x).collect();
    let fourth: f64 = r.iter().map(|x| x.powi(4)).sum();
    let big = r.iter().copied().fold(0.0f64, |a, x| if x.abs() > a.abs() { x } else { a });
    let (var975, es975) = var_es(&mut falls.clone(), 0.975, 0.975);
    let mut s = r.to_vec();
    s.sort_by(f64::total_cmp);
    let total: f64 = r.iter().sum();
    Ok(Panel {
        n: r.len(),
        falls: hill(&falls, TAIL),
        rises: hill(r, TAIL),
        largest_day: big,
        largest_day_share: if fourth > 0.0 { big.powi(4) / fourth } else { 0.0 },
        var975,
        es975,
        es_over_var: (var975 > 0.0).then(|| es975 / var975),
        total,
        without_best: total - s[s.len() - 5..].iter().sum::<f64>(),
        without_worst: total - s[..5].iter().sum::<f64>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, Rng, SeedableRng};
    use rand_distr::{StandardNormal, StudentT};

    #[test]
    fn a_pure_power_tail_gives_its_own_index() {
        // P(X > x) = x^(−α): exact for Hill. 50,000 draws, 1,000 in the tail: error α/√1000 = .095 for α = 3; 4 of them.
        let mut g = StdRng::seed_from_u64(1);
        for a in [2.0, 3.0, 5.0] {
            let x: Vec<f64> = (0..50_000).map(|_| (1.0 - g.random::<f64>()).powf(-1.0 / a)).collect();
            let t = hill(&x, TAIL);
            assert!(t.fitted && (t.alpha - a).abs() < 4.0 * t.error.unwrap(), "{a}: {t:?}");
        }
    }

    #[test]
    fn one_day_makes_up_a_hundredth_of_the_fourth_moment_of_ten_thousand_normal_days() {
        let mut g = StdRng::seed_from_u64(2);
        let m = (0..300)
            .map(|_| panel(&(0..10_000).map(|_| g.sample::<f64, _>(StandardNormal)).collect::<Vec<_>>()).unwrap().largest_day_share)
            .sum::<f64>()
            / 300.0;
        assert!((m - 0.009).abs() < 0.001, "{m}");
        let t3 = StudentT::new(3.0).unwrap();
        let fat = (0..100).map(|_| panel(&(0..10_000).map(|_| g.sample(t3)).collect::<Vec<_>>()).unwrap().largest_day_share).sum::<f64>() / 100.0;
        assert!(fat > 0.2, "{fat}");
    }

    #[test]
    fn es_over_var_of_the_normal_distribution() {
        // φ(1.96)/(.025·1.96) = 1.193
        let mut g = StdRng::seed_from_u64(3);
        let r: Vec<f64> = (0..400_000).map(|_| 0.01 * g.sample::<f64, _>(StandardNormal)).collect();
        assert!((panel(&r).unwrap().es_over_var.unwrap() - 1.193).abs() < 0.01);
    }

    #[test]
    fn a_short_record_uses_the_pooled_index_and_says_so() {
        let r: Vec<f64> = (0..500).map(|i| 0.01 * ((i * 7919 % 101) as f64 / 50.0 - 1.0)).collect();
        let p = panel(&r).unwrap();
        assert_eq!((p.falls.alpha, p.falls.fitted, p.falls.days), (3.0, false, 10));
        assert!(p.without_best < p.total && p.without_worst > p.total);
        assert!(panel(&[0.1; 3]).is_err() && panel(&[f64::NAN; 30]).is_err());
    }
}
