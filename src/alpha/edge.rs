//! From evidence to a bet: sceptical prior, confidence score, Kelly on the net edge.
//!
//! s is the true mean of (signed return − drift)/σ per bet. Prior s ~ N(0, τ²):
//! no skill, with τ the spread of real strategies (annual Sharpe 0.5 over 50.4
//! five-session bets a year: τ = 0.5/√50.4). After n effective bets with mean z̄
//! (Downey, *Think Bayes* ch. 5 and 9; Normal–Normal updating):
//!
//!   v = 1/(n + 1/τ²),  m = n·z̄·v,
//!   confidence = P(s·σ > cost) = Φ((m − cost/σ)/√v),
//!   edge = m·σ − cost                       (fraction of notional, net),
//!   f = ½ · edge / (σ²(1 + v))              (Kelly on the predictive variance),
//!
//! f = 0 when edge ≤ 0. No evidence gives edge = −cost: never a bet.
//! `win_prob` is the predictive probability that a bet beats the drift, Φ(m/√(1 + v)).

use serde::{Deserialize, Serialize};
use statrs::distribution::{ContinuousCDF, Normal};

fn phi(x: f64) -> f64 {
    Normal::standard().cdf(x)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeRequest {
    /// Effective number of independent bets (`evidence::timing`).
    #[serde(deserialize_with = "missing")]
    pub n: f64,
    #[serde(deserialize_with = "missing")]
    pub z_bar: f64,
    /// Volatility over the holding horizon, fraction of price.
    #[serde(deserialize_with = "missing")]
    pub sigma: f64,
    /// Round-trip cost, fraction of notional.
    #[serde(deserialize_with = "missing")]
    pub cost: f64,
    pub tau: f64,
    #[serde(default = "half")]
    pub kelly_multiplier: f64,
    #[serde(default)]
    pub risk_weight: Option<f64>,
}

/// A missing number arrives as null (JSON has no NaN) and is refused by `decide`.
fn missing<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

fn half() -> f64 {
    0.5
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub mean: f64,
    pub variance: f64,
    pub confidence: f64,
    pub win_prob: f64,
    pub edge: f64,
    /// Notional as a fraction of equity, before the position caps.
    pub fraction: f64,
    pub reason: String,
}

pub fn decide(r: &EdgeRequest) -> Edge {
    let none = |reason: &str| Edge {
        mean: 0.0,
        variance: 0.0,
        confidence: 0.0,
        win_prob: 0.5,
        edge: 0.0,
        fraction: 0.0,
        reason: reason.into(),
    };
    if !(r.n.is_finite() && r.n >= 0.0 && r.z_bar.is_finite()) {
        return none("evidence is not a number");
    }
    if !(r.sigma.is_finite() && r.sigma > 0.0) {
        return none("no volatility estimate");
    }
    if !(r.cost.is_finite() && r.cost >= 0.0) {
        return none("no cost estimate");
    }
    if !(r.tau.is_finite() && r.tau > 0.0 && (0.0..=1.0).contains(&r.kelly_multiplier)) {
        return none("invalid prior or Kelly fraction");
    }
    if r.risk_weight.is_some_and(|w| !(0.0..=1.0).contains(&w)) {
        return none("risk weight must be between 0 and 1");
    }
    let v = 1.0 / (r.n + 1.0 / (r.tau * r.tau));
    let m = r.n * r.z_bar * v;
    let edge = m * r.sigma - r.cost;
    let fraction = if edge > 0.0 {
        r.kelly_multiplier * edge / (r.sigma * r.sigma * (1.0 + v)) * r.risk_weight.unwrap_or(1.0)
    } else {
        0.0
    };
    Edge {
        mean: m,
        variance: v,
        confidence: phi((m - r.cost / r.sigma) / v.sqrt()),
        win_prob: phi(m / (1.0 + v).sqrt()),
        edge,
        fraction,
        reason: if edge > 0.0 {
            "sized on the expected net edge".into()
        } else if r.n == 0.0 {
            "no evidence yet".into()
        } else {
            "expected edge does not cover the cost".into()
        },
    }
}

/// Weight of a source, zero until its skill is demonstrated.
///
/// Prior IC ~ N(prior_ic, 1/n₀) with n₀ = 1/σ_IC² (σ_IC = 0.04 gives 625: an IC of
/// 0.05 is good, Grinold & Kahn ch. 6). Posterior mean (n₀·prior + n·ic)/(n + n₀),
/// P(IC > 0) = Φ(mean·√(n + n₀)); the weight is the mean if P ≥ `min_prob`, else 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillWeight {
    pub ic_hat: f64,
    pub n_eff: f64,
    pub ic_post: f64,
    pub se: f64,
    pub prob_positive: f64,
    pub weight: f64,
}

pub fn skill_weight(
    ic: f64,
    n: f64,
    prior_ic: f64,
    prior_n: f64,
    min_prob: f64,
) -> Result<SkillWeight, String> {
    if !(ic.abs() <= 1.0 && prior_ic.abs() <= 1.0) {
        return Err("an information coefficient lies in [-1, 1]".into());
    }
    if !(n.is_finite() && n >= 0.0 && prior_n.is_finite() && prior_n > 0.0) {
        return Err("need n >= 0 and a positive prior strength".into());
    }
    if !(0.5..1.0).contains(&min_prob) {
        return Err("min_prob must be in [0.5, 1)".into());
    }
    let d = n + prior_n;
    let post = (prior_n * prior_ic + n * ic) / d;
    let prob = phi(post * d.sqrt());
    Ok(SkillWeight {
        ic_hat: ic,
        n_eff: n,
        ic_post: post,
        se: 1.0 / d.sqrt(),
        prob_positive: prob,
        weight: if prob >= min_prob { post.max(0.0) } else { 0.0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, Rng, SeedableRng};
    use rand_distr::StandardNormal;

    const TAU: f64 = 0.070_429_522_4; // 0.5/√50.4

    fn req(n: f64, z: f64) -> EdgeRequest {
        EdgeRequest {
            n,
            z_bar: z,
            sigma: 0.025,
            cost: 0.001,
            tau: TAU,
            kelly_multiplier: 0.5,
            risk_weight: None,
        }
    }

    #[test]
    fn worked_example_sixty_bets_is_not_enough() {
        let e = decide(&req(60.0, 0.10));
        assert!((e.mean - 0.0229).abs() < 5e-5, "{e:?}");
        assert!((e.confidence - 0.391).abs() < 5e-4, "{e:?}");
        assert!((e.edge + 0.00043).abs() < 5e-6, "{e:?}");
        assert_eq!(e.fraction, 0.0);
    }

    #[test]
    fn no_evidence_or_bad_input_is_no_bet() {
        let e = decide(&req(0.0, 0.9));
        assert_eq!((e.fraction, e.win_prob, e.mean), (0.0, 0.5, 0.0));
        assert_eq!(e.reason, "no evidence yet");
        for bad in [
            EdgeRequest {
                sigma: 0.0,
                ..req(1e6, 1.0)
            },
            EdgeRequest {
                sigma: f64::NAN,
                ..req(1e6, 1.0)
            },
            EdgeRequest {
                cost: f64::NAN,
                ..req(1e6, 1.0)
            },
            EdgeRequest {
                n: -1.0,
                ..req(1e6, 1.0)
            },
            EdgeRequest {
                z_bar: f64::INFINITY,
                ..req(1e6, 1.0)
            },
            EdgeRequest {
                risk_weight: Some(2.0),
                ..req(1e6, 1.0)
            },
        ] {
            assert_eq!(decide(&bad).fraction, 0.0);
        }
    }

    #[test]
    fn with_unlimited_evidence_it_is_half_kelly_on_the_net_edge() {
        // Kelly for a normal return: f* = μ/σ² (Thorp 2006).
        let e = decide(&req(1e12, 0.10));
        let want = 0.5 * (0.10 * 0.025 - 0.001) / (0.025f64 * 0.025);
        assert!((e.fraction - want).abs() < 1e-6, "{e:?}");
        let cut = decide(&EdgeRequest {
            risk_weight: Some(0.5),
            ..req(1e12, 0.10)
        });
        assert!((cut.fraction - 0.5 * e.fraction).abs() < 1e-12);
    }

    /// Section 5.6 of the plan: 20,000 strategies drawn from the prior. The rule must
    /// make money net, and must still do so when the assumed spread τ is half or double
    /// the true one. Tolerance: the standard error of the mean net result is below 1 bp.
    #[test]
    fn the_rule_earns_net_of_cost_even_with_a_wrong_prior() {
        let mut rng = StdRng::seed_from_u64(9);
        for assumed in [TAU, 0.5 * TAU, 2.0 * TAU] {
            let (mut traded, mut sum) = (0.0, 0.0);
            for _ in 0..20_000 {
                let s = TAU * rng.sample::<f64, _>(StandardNormal);
                let z = s + rng.sample::<f64, _>(StandardNormal) / 250f64.sqrt();
                if decide(&EdgeRequest {
                    tau: assumed,
                    ..req(250.0, z)
                })
                .fraction
                    > 0.0
                {
                    traded += 1.0;
                    sum += s * 0.025 - 0.001;
                }
            }
            assert!(
                sum / traded > 0.0003,
                "τ {assumed}: {} bp",
                1e4 * sum / traded
            );
            if assumed == TAU {
                assert!((traded / 20_000.0 - 0.22).abs() < 0.02, "{traded}");
                assert!(
                    (1e4 * sum / traded - 8.4).abs() < 1.0,
                    "{}",
                    1e4 * sum / traded
                );
            }
        }
    }

    #[test]
    fn weight_needs_demonstrated_skill() {
        let a = skill_weight(0.10, 400.0, 0.0, 625.0, 0.95).unwrap();
        assert!(
            (a.prob_positive - 0.894).abs() < 5e-4 && a.weight == 0.0,
            "{a:?}"
        );
        let b = skill_weight(0.10, 900.0, 0.0, 625.0, 0.95).unwrap();
        assert!((b.prob_positive - 0.989).abs() < 5e-4, "{b:?}");
        assert!((b.weight - 0.059).abs() < 5e-4, "{b:?}");
        assert_eq!(
            skill_weight(0.0, 0.0, 0.0, 625.0, 0.95).unwrap().weight,
            0.0
        );
        assert_eq!(
            skill_weight(-0.5, 5000.0, 0.0, 625.0, 0.95).unwrap().weight,
            0.0
        );
        assert!(skill_weight(1.2, 10.0, 0.0, 625.0, 0.95).is_err());
        assert!(skill_weight(f64::NAN, 10.0, 0.0, 625.0, 0.95).is_err());
        // Regime data counted once (D7): 50 outcomes at IC 1 against a prior worth 50.
        let d7 = skill_weight(1.0, 50.0, 0.0, 50.0, 0.95).unwrap();
        assert!((d7.ic_post - 0.5).abs() < 1e-15);
    }

    #[test]
    fn a_source_without_skill_rarely_gets_weight() {
        let mut rng = StdRng::seed_from_u64(4);
        for n in [50.0f64, 250.0, 1000.0] {
            let hits = (0..20_000)
                .filter(|_| {
                    let ic = (rng.sample::<f64, _>(StandardNormal) / n.sqrt()).clamp(-1.0, 1.0);
                    skill_weight(ic, n, 0.0, 625.0, 0.95).unwrap().weight > 0.03
                })
                .count() as f64
                / 20_000.0;
            assert!(hits < 0.05, "n {n}: {hits}");
        }
    }
}
