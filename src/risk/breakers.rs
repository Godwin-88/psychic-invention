//! Breakers on the trajectory, not the order: when to freeze the book and when
//! to stop trading a strategy.
//!
//! The gateway already refuses new risk past the drawdown and daily-loss limits
//! (order by order). `portfolio` says when that state should *latch* into the
//! kill switch, so it stays on until a person resets it, even if a mark-up
//! lifts equity back over the line.
//!
//! `strategy` is a one-sided test on a strategy's realised per-bet returns
//! (after costs): trip when their mean is significantly below the forecast
//! edge μ₀ (0 by default: "it is losing money"),
//!
//!   z = (r̄ − μ₀) / (s / √n) ≤ −z_α,   z_α = Φ⁻¹(1 − α / m),
//!
//! with a Bonferroni correction for the m strategies monitored together, so
//! the family-wise false-alarm rate stays ≤ α. A normal approximation to the
//! t-test (n ≥ `min_obs`, 30 by default, where t₂₉ and N(0,1) differ by < 4% at
//! the 1% quantile). Too few observations never trips: no information, no
//! action (the promotion gate already keeps short records out of live).

use serde::{Deserialize, Serialize};

use super::stats::norm_ppf;
use crate::alpha::selection::{psr, sharpe_stats};
use crate::alpha::tail::{imagined_loss, rare_losses};

/// Ratios like 1 − 90/100 land a few ulps under their exact value
/// (0.09999999999999998), so "at the limit" is compared with this slack:
/// a book exactly at its limit is in breach.
pub const LIMIT_EPS: f64 = 1e-12;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioBreakerRequest {
    pub equity: f64,
    #[serde(default)]
    pub peak_equity: Option<f64>,
    #[serde(default)]
    pub day_start_equity: Option<f64>,
    pub max_drawdown_pct: f64,
    pub max_daily_loss_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BreakerDecision {
    pub trip: bool,
    pub reason: String,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub limit: Option<f64>,
}

pub fn portfolio(r: &PortfolioBreakerRequest) -> BreakerDecision {
    if !r.equity.is_finite() {
        return BreakerDecision {
            trip: true,
            reason: "equity is not a finite number".into(),
            value: None,
            limit: None,
        };
    }
    let mut reasons = Vec::new();
    let mut worst: Option<(f64, f64)> = None;
    if let Some(peak) = r.peak_equity.filter(|p| p.is_finite() && *p > 0.0) {
        let dd = (1.0 - r.equity / peak).max(0.0);
        if dd >= r.max_drawdown_pct - LIMIT_EPS {
            reasons.push(format!(
                "drawdown {:.2}% from high-water mark ≥ {:.2}%",
                dd * 100.0,
                r.max_drawdown_pct * 100.0
            ));
            worst = Some((dd, r.max_drawdown_pct));
        }
    }
    if let Some(start) = r.day_start_equity.filter(|p| p.is_finite() && *p > 0.0) {
        let dl = (1.0 - r.equity / start).max(0.0);
        if dl >= r.max_daily_loss_pct - LIMIT_EPS {
            reasons.push(format!(
                "down {:.2}% today ≥ {:.2}%",
                dl * 100.0,
                r.max_daily_loss_pct * 100.0
            ));
            worst = worst.or(Some((dl, r.max_daily_loss_pct)));
        }
    }
    BreakerDecision {
        trip: !reasons.is_empty(),
        reason: if reasons.is_empty() {
            "within loss limits".into()
        } else {
            reasons.join("; ")
        },
        value: worst.map(|w| w.0),
        limit: worst.map(|w| w.1),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StrategyBreakerParams {
    /// Family-wise false-alarm rate.
    pub alpha: f64,
    /// Strategies monitored together (Bonferroni m).
    pub n_strategies: u32,
    pub min_obs: usize,
    /// Forecast per-bet edge μ₀ the realised mean is tested against.
    pub expected_edge: f64,
    /// 0: the t-test for every record. 2: records with rare large losses are judged by
    /// the probabilistic Sharpe ratio with one imagined loss (`alpha::tail`).
    pub rules: u32,
    pub sells_options: bool,
}

impl Default for StrategyBreakerParams {
    fn default() -> Self {
        StrategyBreakerParams {
            alpha: 0.01,
            n_strategies: 1,
            min_obs: 30,
            expected_edge: 0.0,
            rules: 0,
            sells_options: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategyBreakerRequest {
    /// Realised per-bet returns after costs, oldest first.
    pub returns: Vec<f64>,
    #[serde(default)]
    pub params: StrategyBreakerParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategyBreakerDecision {
    pub trip: bool,
    pub reason: String,
    pub n: usize,
    pub mean: Option<f64>,
    pub z: Option<f64>,
    pub z_crit: f64,
}

pub fn strategy(r: &StrategyBreakerRequest) -> StrategyBreakerDecision {
    let p = &r.params;
    let alpha = if p.alpha.is_finite() && p.alpha > 0.0 && p.alpha < 1.0 {
        p.alpha
    } else {
        0.01
    };
    let m = p.n_strategies.max(1) as f64;
    let z_crit = norm_ppf(1.0 - alpha / m);
    let xs: Vec<f64> = r
        .returns
        .iter()
        .copied()
        .filter(|x| x.is_finite())
        .collect();
    let n = xs.len();
    let out =
        |trip: bool, reason: String, mean: Option<f64>, z: Option<f64>| StrategyBreakerDecision {
            trip,
            reason,
            n,
            mean,
            z,
            z_crit,
        };
    if xs.len() != r.returns.len() {
        return out(
            true,
            "non-finite realised return: record is corrupt".into(),
            None,
            None,
        );
    }
    if n < p.min_obs.max(2) {
        return out(
            false,
            format!("{n} outcomes < {} needed", p.min_obs.max(2)),
            None,
            None,
        );
    }
    let mean = xs.iter().sum::<f64>() / n as f64;
    if p.rules >= 2 && (p.sells_options || rare_losses(&xs)) {
        let mut ys: Vec<f64> = xs.iter().map(|x| x - p.expected_edge).collect();
        ys.extend(imagined_loss(&xs, None).map(|x| -x));
        let better = sharpe_stats(&ys).map_or(0.0, |s| psr(s.sharpe, 0.0, s.n, s.skew, s.kurtosis));
        let z = norm_ppf(better.clamp(1e-12, 1.0 - 1e-12));
        return out(
            z <= -z_crit,
            format!("rare large losses: P(edge is there) = {better:.4} over {n} bets and one imagined loss, z = {z:+.2} vs −{z_crit:.2}"),
            Some(mean),
            Some(z),
        );
    }
    let var = xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n as f64 - 1.0);
    let se = (var / n as f64).sqrt();
    let diff = mean - p.expected_edge;
    if se == 0.0 {
        let trip = diff < 0.0;
        return out(
            trip,
            format!(
                "zero-variance record, mean {mean:+.5} vs edge {:+.5}",
                p.expected_edge
            ),
            Some(mean),
            None,
        );
    }
    let z = diff / se;
    let trip = z <= -z_crit;
    out(
        trip,
        format!("mean {mean:+.5} over {n} bets, z = {z:+.2} vs −{z_crit:.2} (α = {alpha} / {m})"),
        Some(mean),
        Some(z),
    )
}

/// A breaker that may be looked at after every bet (plan DR5).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sequential {
    pub trip: bool,
    /// Likelihood ratio now, and its largest value while the sum was negative.
    pub ratio: f64,
    pub worst: f64,
    /// Bet at which it first passed the limit.
    pub at: Option<usize>,
    pub n: usize,
    pub sum: f64,
    pub limit: f64,
}

/// The mixture sequential probability ratio test (Robbins 1970): with S the sum of n results in units of their known
/// standard deviation and a prior N(0, τ²) on the mean,
///
///   Λ = (1 + nτ²)^(−½)·exp(τ²S²/(2(1 + nτ²))).
///
/// Without an edge Λ is a martingale with mean 1, so the chance that it *ever* reaches 1/α is at most α (Ville 1939), however
/// often one looks. It trips at 1/α with S < 0 and stays tripped: a good run afterwards does not undo it.
pub fn sequential(results: &[f64], tau: f64, alpha: f64) -> Result<Sequential, String> {
    if !(tau.is_finite() && tau > 0.0 && alpha > 0.0 && alpha < 1.0) || results.iter().any(|x| !x.is_finite()) {
        return Err("needs finite results, a positive spread and a false-alarm rate in (0, 1)".into());
    }
    let (t2, limit) = (tau * tau, 1.0 / alpha);
    let mut out = Sequential { trip: false, ratio: 1.0, worst: 0.0, at: None, n: results.len(), sum: 0.0, limit };
    for (i, x) in results.iter().enumerate() {
        out.sum += x;
        let d = 1.0 + (i + 1) as f64 * t2;
        out.ratio = (t2 * out.sum * out.sum / (2.0 * d) - 0.5 * d.ln()).min(700.0).exp();
        if out.sum < 0.0 {
            out.worst = out.worst.max(out.ratio);
            if out.ratio >= limit && out.at.is_none() {
                out.at = Some(i + 1);
            }
        }
    }
    out.trip = out.at.is_some();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(equity: f64) -> PortfolioBreakerRequest {
        PortfolioBreakerRequest {
            equity,
            peak_equity: Some(100.0),
            day_start_equity: Some(95.0),
            max_drawdown_pct: 0.10,
            max_daily_loss_pct: 0.03,
        }
    }

    #[test]
    fn portfolio_breaker_trips_past_either_limit() {
        assert!(!portfolio(&pr(94.0)).trip); // dd 6%, day −1.05%
        assert!(portfolio(&pr(92.0)).trip); // day −3.16%
        let d = portfolio(&pr(90.0));
        assert!(d.trip && d.reason.contains("drawdown"));
        assert!(portfolio(&pr(f64::NAN)).trip);
        // Exactly at the drawdown limit: 1 − 90/100 = 0.0999…98 still trips.
        let at = PortfolioBreakerRequest {
            day_start_equity: None,
            ..pr(90.0)
        };
        assert!(portfolio(&at).trip);
    }

    fn seq(n: usize, mean: f64) -> Vec<f64> {
        // Deterministic ±1% around `mean` (sample sd ≈ 0.01).
        (0..n)
            .map(|i| mean + if i % 2 == 0 { 0.01 } else { -0.01 })
            .collect()
    }

    #[test]
    fn strategy_breaker_trips_on_a_significant_loss_not_on_noise() {
        let run = |r: Vec<f64>, m: u32| {
            strategy(&StrategyBreakerRequest {
                returns: r,
                params: StrategyBreakerParams {
                    n_strategies: m,
                    ..Default::default()
                },
            })
        };
        // mean −0.5% with se ≈ 0.01/√100 = 0.1%: z ≈ −5 → trips.
        assert!(run(seq(100, -0.005), 1).trip);
        // mean −0.1%: z ≈ −1 → noise.
        assert!(!run(seq(100, -0.001), 1).trip);
        // Too few bets: never trips.
        assert!(!run(seq(10, -0.05), 1).trip);
        // z ≈ −2.5: trips alone (z₀.₀₁ = 2.33), not among 20 strategies (z = 3.48).
        let r = seq(100, -0.0025);
        assert!(run(r.clone(), 1).trip);
        assert!(!run(r, 20).trip);
        assert!(run(vec![0.0, f64::NAN], 1).trip);
    }

    #[test]
    fn rare_loss_records_use_the_sharpe_probability_and_others_do_not_change() {
        let run = |r: &[f64], rules: u32| {
            strategy(&StrategyBreakerRequest {
                returns: r.to_vec(),
                params: StrategyBreakerParams {
                    rules,
                    ..Default::default()
                },
            })
        };
        let plain = seq(100, -0.0025);
        assert_eq!(run(&plain, 0), run(&plain, 2));
        // 97 gains of 1 and three losses near 40: the t-test sees z ≈ −0.3 and waits.
        let mut seller = vec![1.0; 97];
        seller.extend([-35.0, -40.0, -45.0]);
        let (old, new) = (run(&seller, 0), run(&seller, 2));
        assert!(
            new.reason.starts_with("rare") && new.z < old.z,
            "{old:?} {new:?}"
        );
    }

    #[test]
    fn a_breaker_for_every_look() {
        // Plan DR5: τ .2, n 100, S −40 gives 269.
        let r = sequential(&[-0.4; 100], 0.2, 0.01).unwrap();
        assert!((r.ratio - 269.0).abs() < 1.0 && r.trip && r.sum < 0.0, "{r:?}");
        assert!(!sequential(&[0.4; 100], 0.2, 0.01).unwrap().trip); // gains never trip it
        assert!(sequential(&[f64::NAN], 0.2, 0.01).is_err());
        assert!(!sequential(&[], 0.2, 0.01).unwrap().trip);
        // 4,000 records without an edge, looked at 1,000 times each: under 1% (two-sided bound α, one side about half).
        use rand::{rngs::StdRng, SeedableRng};
        use rand_distr::{Distribution, StandardNormal};
        let mut g = StdRng::seed_from_u64(7);
        let false_alarms = (0..4000).filter(|_| sequential(&(0..1000).map(|_| StandardNormal.sample(&mut g)).collect::<Vec<f64>>(), 0.2, 0.01).unwrap().trip).count();
        assert!(false_alarms < 40, "{false_alarms}");
    }
}
