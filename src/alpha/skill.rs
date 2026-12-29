//! Measured skill of a signal source: an exponentially weighted information
//! coefficient, shrunk toward a prior.
//!
//! Grinold & Kahn ch. 6: the information coefficient IC = corr(forecast,
//! realised return) is the skill of a forecaster. We keep exponentially
//! weighted moments of (x = score, y = forward return) with decay
//! λ = 2^(−1/half_life) per observation (Sutton & Barto §2.5: a constant
//! step size tracks a non-stationary target), estimate IC as the weighted
//! Pearson correlation, and measure the evidence by Kish's effective sample
//! size n_eff = (Σw)² / Σw².
//!
//! The sample correlation has standard error ≈ 1/√n (Fisher), so treating the
//! prior as n₀ pseudo-observations at IC₀ gives the precision-weighted
//! (Normal–Normal) posterior mean
//!
//!   IC_post = (n₀·IC₀ + n_eff·IC_hat) / (n₀ + n_eff),  se ≈ 1/√(n₀ + n_eff).
//!
//! The combination weight is max(IC_post, 0): a source with no demonstrated
//! skill (IC₀ = 0 and no history) has weight 0 and cannot move a bet.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillState {
    pub w: f64,
    pub ww: f64,
    pub sx: f64,
    pub sy: f64,
    pub sxx: f64,
    pub syy: f64,
    pub sxy: f64,
    pub n_obs: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub ic_hat: f64,
    pub n_eff: f64,
    pub ic_post: f64,
    pub se: f64,
    pub weight: f64,
    pub n_obs: u64,
}

pub fn decay_for(half_life: f64) -> f64 {
    if half_life.is_finite() && half_life > 0.0 {
        0.5f64.powf(1.0 / half_life)
    } else {
        1.0
    }
}

/// Add one (score, forward return) observation. Non-finite pairs are ignored.
pub fn update(state: &SkillState, x: f64, y: f64, half_life: f64) -> SkillState {
    if !(x.is_finite() && y.is_finite()) {
        return state.clone();
    }
    let l = decay_for(half_life);
    SkillState {
        w: state.w * l + 1.0,
        ww: state.ww * l * l + 1.0,
        sx: state.sx * l + x,
        sy: state.sy * l + y,
        sxx: state.sxx * l + x * x,
        syy: state.syy * l + y * y,
        sxy: state.sxy * l + x * y,
        n_obs: state.n_obs + 1,
    }
}

pub fn posterior(state: &SkillState, prior_ic: f64, prior_n: f64) -> Skill {
    let prior_ic = if prior_ic.is_finite() {
        prior_ic.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let prior_n = if prior_n.is_finite() && prior_n > 0.0 {
        prior_n
    } else {
        0.0
    };
    let (mut ic_hat, mut n_eff) = (0.0, 0.0);
    if state.w > 0.0 && state.ww > 0.0 {
        let mx = state.sx / state.w;
        let my = state.sy / state.w;
        // Central moments; clamp tiny negative values from rounding.
        let vx = (state.sxx / state.w - mx * mx).max(0.0);
        let vy = (state.syy / state.w - my * my).max(0.0);
        let cxy = state.sxy / state.w - mx * my;
        if vx > 1e-300 && vy > 1e-300 {
            ic_hat = (cxy / (vx * vy).sqrt()).clamp(-1.0, 1.0);
            n_eff = state.w * state.w / state.ww;
        }
    }
    let denom = prior_n + n_eff;
    let ic_post = if denom > 0.0 {
        (prior_n * prior_ic + n_eff * ic_hat) / denom
    } else {
        prior_ic
    };
    Skill {
        ic_hat,
        n_eff,
        ic_post,
        se: if denom > 0.0 {
            1.0 / denom.sqrt()
        } else {
            f64::INFINITY
        },
        weight: ic_post.max(0.0),
        n_obs: state.n_obs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(xs: &[f64], ys: &[f64], hl: f64) -> SkillState {
        xs.iter()
            .zip(ys)
            .fold(SkillState::default(), |s, (x, y)| update(&s, *x, *y, hl))
    }

    #[test]
    fn no_history_is_the_prior_and_zero_prior_is_zero_weight() {
        let s = posterior(&SkillState::default(), 0.0, 50.0);
        assert_eq!((s.ic_post, s.weight, s.n_eff), (0.0, 0.0, 0.0));
        assert_eq!(posterior(&SkillState::default(), 0.05, 50.0).ic_post, 0.05);
    }

    #[test]
    fn perfect_and_inverse_forecasters() {
        let xs: Vec<f64> = (0..200)
            .map(|i| ((i * 37) % 101) as f64 / 50.0 - 1.0)
            .collect();
        let ys: Vec<f64> = xs.iter().map(|x| 0.01 * x).collect();
        let up = posterior(&feed(&xs, &ys, f64::INFINITY), 0.0, 0.0);
        assert!((up.ic_hat - 1.0).abs() < 1e-9 && (up.n_eff - 200.0).abs() < 1e-9);
        let neg: Vec<f64> = ys.iter().map(|y| -y).collect();
        let dn = posterior(&feed(&xs, &neg, f64::INFINITY), 0.0, 0.0);
        assert!((dn.ic_hat + 1.0).abs() < 1e-9 && dn.weight == 0.0);
    }

    #[test]
    fn decay_matches_kish_effective_size() {
        // n_eff of an infinite geometric stream with ratio λ is (1+λ)/(1−λ).
        let hl = 20.0;
        let l = decay_for(hl);
        let xs: Vec<f64> = (0..5000).map(|i| (i % 7) as f64).collect();
        let s = posterior(&feed(&xs, &xs, hl), 0.0, 0.0);
        assert!((s.n_eff - (1.0 + l) / (1.0 - l)).abs() < 1e-6);
    }

    #[test]
    fn shrinkage_is_precision_weighted() {
        let xs: Vec<f64> = (0..30).map(|i| (i % 5) as f64).collect();
        let ys: Vec<f64> = xs.iter().map(|x| 2.0 * x).collect();
        let s = posterior(&feed(&xs, &ys, f64::INFINITY), 0.0, 30.0);
        assert!((s.ic_post - 0.5).abs() < 1e-9);
    }
}
