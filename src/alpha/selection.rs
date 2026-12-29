//! Statistics for promoting a strategy without fooling ourselves.
//!
//! López de Prado, *Advances in Financial Machine Learning* (AFML) ch. 7 and 14;
//! Bailey & López de Prado (2012) "The Sharpe Ratio Efficient Frontier" and
//! (2014) "The Deflated Sharpe Ratio".
//!
//! Probabilistic Sharpe ratio, for T returns with per-period Sharpe SR̂,
//! skewness γ₃ and (non-excess) kurtosis γ₄:
//!
//!   PSR(SR*) = Φ( (SR̂ − SR*)·√(T − 1) / √(1 − γ₃·SR̂ + (γ₄ − 1)/4 · SR̂²) ).
//!
//! Expected maximum Sharpe of N independent trials with cross-trial variance V
//! when every true Sharpe is zero (false-strategy theorem):
//!
//!   E[max SR] ≈ √V · ((1 − γ)·Φ⁻¹(1 − 1/N) + γ·Φ⁻¹(1 − 1/(N·e))),  γ = Euler–Mascheroni.
//!
//! The deflated Sharpe ratio is DSR = PSR(E[max SR]): the probability that the
//! best of N tries beats what luck alone would produce. With N = 1, DSR = PSR(0).
//! Minimum track record length: T* = 1 + (1 − γ₃SR̂ + (γ₄−1)/4·SR̂²)·(z_α/(SR̂ − SR*))².
//!
//! Purged k-fold (AFML §7.4): test folds are contiguous blocks; a training
//! observation is dropped if its label window [i, i + h] reaches into the test
//! block (purge), and the first ⌈embargo·T⌉ observations after the block are
//! dropped too (embargo), so overlapping labels cannot leak.

use crate::black_scholes::norm_cdf;
use crate::risk::stats::norm_ppf;
use serde::{Deserialize, Serialize};

pub const EULER_GAMMA: f64 = std::f64::consts::EULER_GAMMA;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharpeStats {
    pub n: usize,
    pub mean: f64,
    pub sd: f64,
    pub sharpe: f64,
    pub skew: f64,
    pub kurtosis: f64,
}

/// Per-period Sharpe (sample sd, n − 1) and population skewness/kurtosis.
/// None when fewer than 3 finite returns or zero dispersion.
pub fn sharpe_stats(returns: &[f64]) -> Option<SharpeStats> {
    let r: Vec<f64> = returns.iter().copied().filter(|x| x.is_finite()).collect();
    let n = r.len();
    if n < 3 {
        return None;
    }
    let nf = n as f64;
    let mean = r.iter().sum::<f64>() / nf;
    let m2 = r.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / nf;
    if m2 <= 1e-300 {
        return None;
    }
    let m3 = r.iter().map(|x| (x - mean).powi(3)).sum::<f64>() / nf;
    let m4 = r.iter().map(|x| (x - mean).powi(4)).sum::<f64>() / nf;
    let sd = (m2 * nf / (nf - 1.0)).sqrt();
    Some(SharpeStats {
        n,
        mean,
        sd,
        sharpe: mean / sd,
        skew: m3 / m2.powf(1.5),
        kurtosis: m4 / (m2 * m2),
    })
}

fn sr_variance_term(sr: f64, skew: f64, kurt: f64) -> f64 {
    1.0 - skew * sr + (kurt - 1.0) / 4.0 * sr * sr
}

pub fn psr(sr: f64, sr_star: f64, n: usize, skew: f64, kurt: f64) -> f64 {
    let v = sr_variance_term(sr, skew, kurt);
    if n < 2 || !(v.is_finite() && v > 0.0) || !sr.is_finite() || !sr_star.is_finite() {
        return 0.0;
    }
    norm_cdf((sr - sr_star) * ((n - 1) as f64).sqrt() / v.sqrt())
}

pub fn expected_max_sharpe(var_trials: f64, n_trials: usize) -> f64 {
    if n_trials <= 1 || !(var_trials.is_finite() && var_trials > 0.0) {
        return 0.0;
    }
    let n = n_trials as f64;
    var_trials.sqrt()
        * ((1.0 - EULER_GAMMA) * norm_ppf(1.0 - 1.0 / n)
            + EULER_GAMMA * norm_ppf(1.0 - 1.0 / (n * std::f64::consts::E)))
}

/// Deflated Sharpe ratio. Without a measured cross-trial variance, use the
/// null sampling variance of an SR estimate, 1/(T − 1).
pub fn dsr(s: &SharpeStats, n_trials: usize, var_trials: Option<f64>) -> (f64, f64) {
    let v = var_trials
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0 / ((s.n.max(2) - 1) as f64));
    let emax = expected_max_sharpe(v, n_trials);
    (psr(s.sharpe, emax, s.n, s.skew, s.kurtosis), emax)
}

pub fn min_track_record(s: &SharpeStats, sr_star: f64, confidence: f64) -> f64 {
    if s.sharpe <= sr_star || !(confidence > 0.0 && confidence < 1.0) {
        return f64::INFINITY;
    }
    let z = norm_ppf(confidence);
    1.0 + sr_variance_term(s.sharpe, s.skew, s.kurtosis) * (z / (s.sharpe - sr_star)).powi(2)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fold {
    pub train: Vec<usize>,
    pub test: Vec<usize>,
}

pub fn purged_kfold(n: usize, k: usize, label_horizon: usize, embargo_pct: f64) -> Vec<Fold> {
    if k < 2 || n < k {
        return vec![];
    }
    let embargo = if embargo_pct.is_finite() && embargo_pct > 0.0 {
        (embargo_pct * n as f64).ceil() as usize
    } else {
        0
    };
    (0..k)
        .map(|f| {
            let (lo, hi) = (f * n / k, (f + 1) * n / k); // test = [lo, hi)
            let train = (0..n)
                .filter(|&i| {
                    let in_test = i >= lo && i < hi;
                    let purged = i < lo && i + label_horizon >= lo;
                    let embargoed = i >= hi && i < hi + embargo;
                    !(in_test || purged || embargoed)
                })
                .collect();
            Fold {
                train,
                test: (lo..hi).collect(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psr_is_half_at_the_benchmark_and_dsr_with_one_trial_is_psr_zero() {
        assert!((psr(0.1, 0.1, 250, -0.3, 5.0) - 0.5).abs() < 1e-15);
        let r: Vec<f64> = (0..300)
            .map(|i| 0.001 + 0.01 * ((i * 7919 % 101) as f64 / 50.0 - 1.0))
            .collect();
        let s = sharpe_stats(&r).unwrap();
        let (d, emax) = dsr(&s, 1, None);
        assert_eq!(emax, 0.0);
        assert_eq!(d, psr(s.sharpe, 0.0, s.n, s.skew, s.kurtosis));
    }

    #[test]
    fn more_trials_deflate_more() {
        let r: Vec<f64> = (0..500)
            .map(|i| 0.002 + 0.01 * ((i * 104_729 % 997) as f64 / 498.0 - 1.0))
            .collect();
        let s = sharpe_stats(&r).unwrap();
        let d: Vec<f64> = [1, 10, 100, 1000]
            .iter()
            .map(|n| dsr(&s, *n, None).0)
            .collect();
        assert!(d.windows(2).all(|w| w[0] > w[1]), "{d:?}");
    }

    #[test]
    fn expected_max_matches_monte_carlo() {
        // Max of N iid N(0, V) draws: E[max] by simulation, k = 4 standard errors
        // (two-sided false-alarm rate ≈ 6e-5). The Bailey–LdP formula is an
        // asymptotic approximation; at N = 100 it is within ~1% of the exact value.
        use rand::{rngs::StdRng, Rng, SeedableRng};
        use rand_distr::StandardNormal;
        let (n, reps, v) = (100usize, 20_000usize, 0.04f64);
        let mut rng = StdRng::seed_from_u64(7);
        let maxes: Vec<f64> = (0..reps)
            .map(|_| {
                (0..n)
                    .map(|_| rng.sample::<f64, _>(StandardNormal))
                    .fold(f64::MIN, f64::max)
                    * v.sqrt()
            })
            .collect();
        let m = maxes.iter().sum::<f64>() / reps as f64;
        let se = (maxes.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (reps as f64 - 1.0)).sqrt()
            / (reps as f64).sqrt();
        let f = expected_max_sharpe(v, n);
        assert!(
            (f - m).abs() < 4.0 * se + 0.01 * m,
            "formula {f} vs MC {m} ± {se}"
        );
    }

    #[test]
    fn purged_kfold_never_leaks() {
        let (n, k, h) = (103, 5, 4);
        let folds = purged_kfold(n, k, h, 0.02);
        let mut all: Vec<usize> = folds.iter().flat_map(|f| f.test.clone()).collect();
        all.sort();
        assert_eq!(all, (0..n).collect::<Vec<_>>());
        let emb = (0.02 * n as f64).ceil() as usize;
        for f in &folds {
            let (lo, hi) = (f.test[0], *f.test.last().unwrap() + 1);
            for &i in &f.train {
                assert!(
                    i + h < lo || i >= hi + emb,
                    "train {i} leaks into [{lo},{hi})"
                );
            }
        }
    }

    #[test]
    fn min_track_record_inverts_psr() {
        let s = SharpeStats {
            n: 0,
            mean: 0.0,
            sd: 1.0,
            sharpe: 0.08,
            skew: -0.5,
            kurtosis: 6.0,
        };
        let t = min_track_record(&s, 0.0, 0.95);
        let at = psr(s.sharpe, 0.0, t.ceil() as usize, s.skew, s.kurtosis);
        assert!(
            at >= 0.95 && psr(s.sharpe, 0.0, t.floor() as usize - 1, s.skew, s.kurtosis) < 0.95
        );
    }
}
