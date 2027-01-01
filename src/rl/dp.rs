//! A hedging problem small enough to solve exactly (plan SBR2; Sutton & Barto ch. 4, 8).
//!
//! One call on one share is sold at the Black-Scholes price and hedged once a day. Score of a history =
//! Σ [Δ(hedge·S − C) − cost·S·|trade| − (γ/2)·Δ²]; the first hedge pays too, and at expiry the option's own settlement closes the hedge. Backward induction on a
//! grid of prices and hedges gives the best score there is; the same recursion scores any fixed rule, so there is no
//! simulation error. Rules: no hedge; the full delta every day; the Whalley-Wilmott (1997) band around the delta,
//!
//!   B = (3/2 · e^(−rT)·λ·S·Γ²/γ)^(1/3),
//!
//! hedging back only to its edge.

use crate::black_scholes::norm_cdf;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

fn d_steps() -> usize {
    21
}

#[derive(Debug, Clone, Deserialize)]
pub struct World {
    pub spot: f64,
    pub strike: f64,
    /// Yearly volatility of the market.
    pub vol: f64,
    /// Volatility the rules believe in; the market's own if left out.
    #[serde(default)]
    pub believed: Option<f64>,
    /// One-way cost as a fraction of the value traded.
    pub cost: f64,
    pub risk_aversion: f64,
    #[serde(default = "d_steps")]
    pub steps: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Yardstick {
    pub none: f64,
    pub full: f64,
    pub band: f64,
    pub optimum: f64,
}

pub fn band(spot: f64, gamma: f64, cost: f64, risk_aversion: f64, rate: f64, years: f64) -> Result<f64, String> {
    if !(spot > 0.0 && gamma.is_finite() && cost >= 0.0 && cost.is_finite() && risk_aversion > 0.0 && rate.is_finite() && years >= 0.0) {
        return Err("a band needs a price, a gamma, a cost and a positive risk aversion".into());
    }
    Ok((1.5 * (-rate * years).exp() * cost * spot * gamma * gamma / risk_aversion).cbrt())
}

/// (price, delta, gamma) of a call without interest.
fn call(s: f64, k: f64, vol: f64, t: f64) -> (f64, f64, f64) {
    if t <= 0.0 {
        return ((s - k).max(0.0), if s > k { 1.0 } else { 0.0 }, 0.0);
    }
    let sd = vol * t.sqrt();
    let d1 = (s / k).ln() / sd + 0.5 * sd;
    let pdf = (-0.5 * d1 * d1).exp() / (2.0 * std::f64::consts::PI).sqrt();
    (s * norm_cdf(d1) - k * norm_cdf(d1 - sd), norm_cdf(d1), pdf / (s * sd))
}

/// Nodes of a standard normal variable: the midpoints of 41 equal steps over ±4.5, weights scaled to sum to 1.
fn normal_nodes() -> Vec<(f64, f64)> {
    let m = 41;
    let z: Vec<f64> = (0..m).map(|i| -4.5 + 9.0 * (i as f64 + 0.5) / m as f64).collect();
    let w: Vec<f64> = z.iter().map(|z| (-0.5 * z * z).exp()).collect();
    let t: f64 = w.iter().sum();
    z.into_iter().zip(w.into_iter().map(|w| w / t)).collect()
}

pub fn yardstick(w: &World) -> Result<Yardstick, String> {
    let ok = |x: f64| x.is_finite() && x > 0.0;
    let believed = w.believed.unwrap_or(w.vol);
    if !(ok(w.spot) && ok(w.strike) && ok(w.vol) && ok(believed) && ok(w.risk_aversion) && w.cost.is_finite() && w.cost >= 0.0)
        || !(1..=252).contains(&w.steps)
    {
        return Err("a world needs positive price, strike, volatility and risk aversion, a cost, and 1 to 252 steps".into());
    }
    const NS: usize = 161;
    const NH: usize = 81;
    let dt: f64 = 1.0 / 252.0;
    let sd = w.vol * dt.sqrt();
    let wide = 5.0 * sd * (w.steps as f64).sqrt();
    let xs: Vec<f64> = (0..NS).map(|i| -wide + 2.0 * wide * i as f64 / (NS - 1) as f64).collect();
    let hs: Vec<f64> = (0..NH).map(|i| i as f64 / (NH - 1) as f64).collect();
    let step = xs[1] - xs[0];
    let nodes = normal_nodes();
    // A hedge between two grid values is worth the line between them.
    let at_h = |v: &[f64], h: f64| {
        let y = h.clamp(0.0, 1.0) * (NH - 1) as f64;
        let i = (y as usize).min(NH - 2);
        v[i] + (y - i as f64) * (v[i + 1] - v[i])
    };
    // value[rule][price][hedge]
    let mut value = vec![vec![vec![0.0; NH]; NS]; 4];
    for n in (0..w.steps).rev() {
        let (t0, t1) = ((w.steps - n) as f64 * dt, (w.steps - n - 1) as f64 * dt);
        let new: Vec<[Vec<f64>; 4]> = xs
            .par_iter()
            .map(|x| {
                let s = w.spot * x.exp();
                let c = call(s, w.strike, w.vol, t0).0;
                let moves: Vec<(f64, f64, f64, usize, f64)> = nodes
                    .iter()
                    .map(|(z, p)| {
                        let y = x + sd * z - 0.5 * sd * sd;
                        let s1 = w.spot * y.exp();
                        let g = ((y - xs[0]) / step).clamp(0.0, (NS - 1) as f64);
                        let i = (g as usize).min(NS - 2);
                        (*p, s1 - s, call(s1, w.strike, w.vol, t1).0 - c, i, g - i as f64)
                    })
                    .collect();
                // what it is worth to hold h over the day, for each rule's own future
                let hold = |rule: usize, h: f64| -> f64 {
                    moves
                        .iter()
                        .map(|(p, ds, dc, i, f)| {
                            let d = h * ds - dc;
                            let v = &value[rule];
                            p * (d - 0.5 * w.risk_aversion * d * d + (1.0 - f) * at_h(&v[*i], h) + f * at_h(&v[i + 1], h))
                        })
                        .sum()
                };
                let pay = |from: f64, to: f64| w.cost * s * (to - from).abs();
                let (_, delta, gamma) = call(s, w.strike, believed, t0);
                let b = (1.5 * w.cost * s * gamma * gamma / w.risk_aversion).cbrt();
                let all: Vec<f64> = hs.iter().map(|h| hold(3, *h)).collect();
                let none = hold(0, 0.0);
                let full = hold(1, delta);
                [
                    hs.iter().map(|h| none - pay(*h, 0.0)).collect(),
                    hs.iter().map(|h| full - pay(*h, delta)).collect(),
                    hs.iter().map(|h| { let to = h.clamp((delta - b).max(0.0), (delta + b).min(1.0)); hold(2, to) - pay(*h, to) }).collect(),
                    hs.iter().map(|h| (0..NH).map(|j| all[j] - pay(*h, hs[j])).fold(f64::NEG_INFINITY, f64::max)).collect(),
                ]
            })
            .collect();
        let mut next: Vec<Vec<Vec<f64>>> = (0..4).map(|_| Vec::with_capacity(NS)).collect();
        for row in new {
            row.into_iter().enumerate().for_each(|(r, v)| next[r].push(v));
        }
        value = next;
    }
    let mid = NS / 2;
    Ok(Yardstick { none: value[0][mid][0], full: value[1][mid][0], band: value[2][mid][0], optimum: value[3][mid][0] })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple() -> World {
        World { spot: 100.0, strike: 100.0, vol: 0.20, believed: None, cost: 0.001, risk_aversion: 0.1, steps: 21 }
    }

    #[test]
    fn the_simple_world_of_the_plan() {
        let y = yardstick(&simple()).unwrap();
        println!("{y:?}");
        assert!((y.full + 0.204).abs() < 0.01, "{y:?}");
        assert!((y.band + 0.129).abs() < 0.01, "{y:?}");
        assert!((y.optimum + 0.117).abs() < 0.01, "{y:?}");
        assert!(y.none < y.full && y.full < y.band && y.band < y.optimum);
    }

    #[test]
    fn without_cost_the_band_closes_and_the_full_hedge_is_the_optimum() {
        let y = yardstick(&World { cost: 0.0, ..simple() }).unwrap();
        assert!((y.full - y.band).abs() < 1e-9 && (y.optimum - y.full).abs() < 2e-3, "{y:?}");
        // What is left is γ/2 times the variance of a daily hedge, about (π/4)/21 of the option's vega risk
        // (Derman & Kamal 1999): vega 11.5 · .2 · √(π/4/21) = .44 → .05 · .2 = .0099.
        assert!((y.full + 0.0099).abs() < 0.002, "{y:?}");
    }

    #[test]
    fn whalley_wilmott_bands_of_the_plan() {
        // S 100, σ 15%, 30 days, λ 5 bp, Γ .0927
        assert!((band(100.0, 0.0927, 0.0005, 1.0, 0.0, 30.0 / 365.0).unwrap() - 0.0864).abs() < 1e-4);
        assert!((band(100.0, 0.0927, 0.0005, 3.0, 0.0, 30.0 / 365.0).unwrap() - 0.0599).abs() < 1e-4);
        assert_eq!(band(100.0, 0.0927, 0.0, 1.0, 0.0, 0.1).unwrap(), 0.0);
        assert!(band(100.0, 0.09, 0.001, 0.0, 0.0, 0.1).is_err());
    }

    #[test]
    fn bad_worlds_are_refused() {
        assert!(yardstick(&World { vol: f64::NAN, ..simple() }).is_err());
        assert!(yardstick(&World { steps: 0, ..simple() }).is_err());
    }
}
