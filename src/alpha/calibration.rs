//! Calibrated win probability for a signal score, and forecast-quality metrics.
//!
//! Model (Downey, *Think Bayes* ch. 4–5, Beta–Binomial updating): scores are
//! bucketed by |s| into K equal bins on (0, 1]. In bin k with centre c_k the
//! prior is the engine's linear map p₀(c) = p_be + c·(p_top − p_be), with
//! p_be = 1/(1+b) the breakeven win rate, held as n₀ pseudo-observations:
//! Beta(n₀·p₀(c_k), n₀·(1 − p₀(c_k))). After w wins in n resolved signals the
//! posterior mean is
//!
//!   q_k = (n₀·p₀(c_k) + w) / (n₀ + n).
//!
//! The bin means are made non-decreasing in |s| by pool-adjacent-violators
//! (isotonic regression, weights n₀ + n; Zadrozny & Elkan 2002), then p(s) is
//! the piecewise-linear interpolation through (0, p_be), (c_1, q_1), …,
//! (c_K, q_K), extrapolated along the last segment to |s| = 1 and clamped to
//! [0, p_cap]. Consequences (tested):
//! - p(0) = p_be, so a zero score is still no bet (continuity at zero);
//! - with no evidence every q_k lies on the prior line, so p(s) = p₀(s)
//!   exactly and sizing is unchanged until outcomes arrive;
//! - as n → ∞ in a bin, q_k → the bin's observed win rate.
//!
//! Metrics: Brier score and Murphy's (1973) decomposition
//! BS = reliability − resolution + uncertainty (exact when forecasts are
//! constant within each bin), and expected calibration error.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalibParams {
    pub payoff_odds: f64,
    pub max_win_prob: f64,
    pub prior_n: f64,
    pub n_bins: usize,
    pub p_cap: f64,
}

impl Default for CalibParams {
    fn default() -> Self {
        CalibParams {
            payoff_odds: 1.5,
            max_win_prob: 0.75,
            prior_n: 20.0,
            n_bins: 5,
            p_cap: 0.95,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    pub wins: f64,
    pub n: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    /// Knots (|s|, p) including the anchor (0, p_be).
    pub knots: Vec<(f64, f64)>,
    pub breakeven: f64,
    pub evidence: f64,
}

pub fn bin_of(score: f64, n_bins: usize) -> Option<usize> {
    if !score.is_finite() || score == 0.0 || n_bins == 0 {
        return None;
    }
    let a = score.abs().min(1.0);
    Some(((a * n_bins as f64).ceil() as usize).clamp(1, n_bins) - 1)
}

fn breakeven(p: &CalibParams) -> f64 {
    if p.payoff_odds.is_finite() && p.payoff_odds > 0.0 {
        1.0 / (1.0 + p.payoff_odds)
    } else {
        1.0
    }
}

fn prior_p(c: f64, p: &CalibParams) -> f64 {
    let be = breakeven(p);
    let top = if p.max_win_prob.is_finite() {
        p.max_win_prob.clamp(be, 1.0)
    } else {
        be
    };
    be + c.clamp(0.0, 1.0) * (top - be)
}

/// Pool-adjacent-violators: the weighted least-squares non-decreasing fit.
pub fn pava(values: &[f64], weights: &[f64]) -> Vec<f64> {
    let mut blocks: Vec<(f64, f64, usize)> = Vec::new(); // (mean, weight, count)
    for (v, w) in values.iter().zip(weights) {
        blocks.push((*v, w.max(1e-300), 1));
        while blocks.len() > 1 {
            let n = blocks.len();
            if blocks[n - 2].0 <= blocks[n - 1].0 {
                break;
            }
            let (m2, w2, c2) = blocks.pop().unwrap_or((0.0, 0.0, 0));
            let (m1, w1, c1) = blocks.pop().unwrap_or((0.0, 0.0, 0));
            blocks.push(((m1 * w1 + m2 * w2) / (w1 + w2), w1 + w2, c1 + c2));
        }
    }
    blocks
        .iter()
        .flat_map(|(m, _, c)| std::iter::repeat_n(*m, *c))
        .collect()
}

pub fn curve(buckets: &[Bucket], p: &CalibParams) -> Curve {
    let k = p.n_bins.max(1);
    let n0 = if p.prior_n.is_finite() && p.prior_n > 0.0 {
        p.prior_n
    } else {
        0.0
    };
    let mut q = Vec::with_capacity(k);
    let mut wts = Vec::with_capacity(k);
    let mut evidence = 0.0;
    for i in 0..k {
        let c = (i as f64 + 0.5) / k as f64;
        let b = buckets.get(i).cloned().unwrap_or_default();
        let (n, w) = if b.n.is_finite() && b.n > 0.0 && b.wins.is_finite() {
            (b.n, b.wins.clamp(0.0, b.n))
        } else {
            (0.0, 0.0)
        };
        evidence += n;
        let denom = n0 + n;
        q.push(if denom > 0.0 {
            (n0 * prior_p(c, p) + w) / denom
        } else {
            prior_p(c, p)
        });
        wts.push(denom.max(1e-12));
    }
    let q = pava(&q, &wts);
    let mut knots = vec![(0.0, breakeven(p))];
    for (i, qi) in q.iter().enumerate() {
        knots.push(((i as f64 + 0.5) / k as f64, *qi));
    }
    Curve {
        knots,
        breakeven: breakeven(p),
        evidence,
    }
}

/// Calibrated win probability for a score (0 → breakeven).
pub fn win_prob(score: f64, curve: &Curve, p_cap: f64) -> f64 {
    let a = if score.is_finite() {
        score.abs().min(1.0)
    } else {
        0.0
    };
    let ks = &curve.knots;
    let cap = if p_cap.is_finite() {
        p_cap.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let interp = |x0: f64, y0: f64, x1: f64, y1: f64| {
        if x1 > x0 {
            y0 + (a - x0) * (y1 - y0) / (x1 - x0)
        } else {
            y1
        }
    };
    let p = match ks.iter().position(|(x, _)| *x >= a) {
        Some(0) => ks[0].1,
        Some(i) => interp(ks[i - 1].0, ks[i - 1].1, ks[i].0, ks[i].1),
        None if ks.len() >= 2 => {
            let n = ks.len();
            interp(ks[n - 2].0, ks[n - 2].1, ks[n - 1].0, ks[n - 1].1)
        }
        None => ks.first().map(|k| k.1).unwrap_or(0.0),
    };
    p.clamp(0.0, cap)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReliabilityBin {
    pub lo: f64,
    pub hi: f64,
    pub n: usize,
    pub mean_forecast: f64,
    pub observed: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub n: usize,
    pub brier: f64,
    pub reliability: f64,
    pub resolution: f64,
    pub uncertainty: f64,
    pub ece: f64,
    pub bins: Vec<ReliabilityBin>,
}

/// Brier score, Murphy decomposition and ECE over `n_bins` equal forecast bins.
pub fn metrics(probs: &[f64], outcomes: &[bool], n_bins: usize) -> Metrics {
    let k = n_bins.max(1);
    let pairs: Vec<(f64, f64)> = probs
        .iter()
        .zip(outcomes)
        .filter(|(p, _)| p.is_finite() && (0.0..=1.0).contains(*p))
        .map(|(p, o)| (*p, if *o { 1.0 } else { 0.0 }))
        .collect();
    let n = pairs.len();
    if n == 0 {
        return Metrics {
            n,
            brier: f64::NAN,
            reliability: f64::NAN,
            resolution: f64::NAN,
            uncertainty: f64::NAN,
            ece: f64::NAN,
            bins: vec![],
        };
    }
    let nf = n as f64;
    let brier = pairs.iter().map(|(p, o)| (p - o).powi(2)).sum::<f64>() / nf;
    let base = pairs.iter().map(|x| x.1).sum::<f64>() / nf;
    let mut acc = vec![(0usize, 0.0f64, 0.0f64); k];
    for (p, o) in &pairs {
        let i = ((p * k as f64).floor() as usize).min(k - 1);
        acc[i].0 += 1;
        acc[i].1 += p;
        acc[i].2 += o;
    }
    let (mut rel, mut res, mut ece) = (0.0, 0.0, 0.0);
    let mut bins = Vec::new();
    for (i, (c, sp, so)) in acc.iter().enumerate() {
        if *c == 0 {
            continue;
        }
        let cf = *c as f64;
        let (f, o) = (sp / cf, so / cf);
        rel += cf * (f - o).powi(2);
        res += cf * (o - base).powi(2);
        ece += cf * (f - o).abs();
        bins.push(ReliabilityBin {
            lo: i as f64 / k as f64,
            hi: (i + 1) as f64 / k as f64,
            n: *c,
            mean_forecast: f,
            observed: o,
        });
    }
    Metrics {
        n,
        brier,
        reliability: rel / nf,
        resolution: res / nf,
        uncertainty: base * (1.0 - base),
        ece: ece / nf,
        bins,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_evidence_reproduces_the_prior_map_exactly() {
        let p = CalibParams::default();
        let c = curve(&[], &p);
        for i in 0..=100 {
            let s = i as f64 / 100.0;
            assert!(
                (win_prob(s, &c, 1.0) - prior_p(s, &p)).abs() < 1e-12,
                "s={s}"
            );
        }
        assert_eq!(win_prob(0.0, &c, 1.0), 0.4);
    }

    #[test]
    fn large_samples_converge_to_observed_rate() {
        let p = CalibParams {
            n_bins: 1,
            ..Default::default()
        };
        let c = curve(
            &[Bucket {
                wins: 300_000.0,
                n: 1_000_000.0,
            }],
            &p,
        );
        assert!((c.knots[1].1 - 0.3).abs() < 1e-4);
    }

    #[test]
    fn curve_is_monotone_after_pava() {
        let p = CalibParams::default();
        let b = vec![
            Bucket {
                wins: 90.0,
                n: 100.0,
            },
            Bucket {
                wins: 10.0,
                n: 100.0,
            },
            Bucket {
                wins: 60.0,
                n: 100.0,
            },
            Bucket::default(),
            Bucket {
                wins: 50.0,
                n: 100.0,
            },
        ];
        let c = curve(&b, &p);
        assert!(c.knots[1..].windows(2).all(|w| w[0].1 <= w[1].1 + 1e-15));
    }

    #[test]
    fn murphy_decomposition_is_exact_for_binned_forecasts() {
        let probs: Vec<f64> = (0..1000).map(|i| [0.15, 0.45, 0.75, 0.95][i % 4]).collect();
        let outs: Vec<bool> = (0..1000).map(|i| (i * 7919 % 13) < 6).collect();
        let m = metrics(&probs, &outs, 10);
        assert!((m.brier - (m.reliability - m.resolution + m.uncertainty)).abs() < 1e-12);
        let perfect = metrics(&[1.0, 0.0, 1.0], &[true, false, true], 10);
        assert_eq!(perfect.brier, 0.0);
    }
}
