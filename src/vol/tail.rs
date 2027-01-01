//! Prices of far puts that nobody quotes, from the last ones that are quoted (GraphAlpha plan TFR7).
//!
//! Taleb, *Statistical Consequences of Fat Tails* ch. 27 (with Yarckin, Mihajlovic and others): beyond some strike the fall
//! k = 1 − K/S follows a power law with tail index α, and option prices scale without any other parameter:
//!   P(K₂)/P(K₁) = h(K₂)/h(K₁),  h = (k^(1−α) − 1)·α/(α − 1) − k·(k^(−α) − 1).
//! For valuing and stressing what is held, never as a signal. α is held between 1.5 and 6.

use serde::{Deserialize, Serialize};

pub const LOW: f64 = 1.5;
pub const HIGH: f64 = 6.0;

fn h(k: f64, a: f64) -> f64 {
    (k.powf(1.0 - a) - 1.0) * a / (a - 1.0) - k * (k.powf(-a) - 1.0)
}

/// Price of the put at `to` over the price of the put at `from`.
pub fn ratio(spot: f64, from: f64, to: f64, alpha: f64) -> Result<f64, String> {
    if ![spot, from, to, alpha].iter().all(|x| x.is_finite()) || !(to > 0.0 && from > 0.0 && from < spot && to < spot) {
        return Err("both strikes must lie below the price".into());
    }
    if !(LOW..=HIGH).contains(&alpha) {
        return Err(format!("a tail index from {LOW} to {HIGH} is needed"));
    }
    Ok(h(1.0 - to / spot, alpha) / h(1.0 - from / spot, alpha))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    pub alpha: f64,
    /// Largest miss of a quoted price, as a part of it.
    pub miss: f64,
    /// α stands at an end of its range: the quotes say less than it seems.
    pub at_the_edge: bool,
}

/// α that fits (strike, price) of the last usable puts best, in logarithms of the price: least squares with the level free.
pub fn fit(spot: f64, puts: &[(f64, f64)]) -> Result<Fit, String> {
    if puts.len() < 3 {
        return Err("three quoted strikes are needed".into());
    }
    if puts.iter().any(|(k, p)| !(k.is_finite() && p.is_finite() && *p > 0.0 && *k > 0.0 && *k < spot)) || !spot.is_finite() {
        return Err("strikes below the price with a positive price are needed".into());
    }
    let errors = |a: f64| -> Vec<f64> {
        let e: Vec<f64> = puts.iter().map(|(k, p)| p.ln() - h(1.0 - k / spot, a).ln()).collect();
        let m = e.iter().sum::<f64>() / e.len() as f64;
        e.iter().map(|x| x - m).collect()
    };
    let loss = |a: f64| errors(a).iter().map(|x| x * x).sum::<f64>();
    // A grid first, so that a second valley is not missed; then the golden section.
    let n = 90;
    let best = (0..=n).map(|i| LOW + (HIGH - LOW) * i as f64 / n as f64).min_by(|a, b| loss(*a).total_cmp(&loss(*b))).unwrap();
    let step = (HIGH - LOW) / n as f64;
    let (mut lo, mut hi) = ((best - step).max(LOW), (best + step).min(HIGH));
    let g = 0.618_033_988_749_895;
    for _ in 0..60 {
        let (a, b) = (hi - g * (hi - lo), lo + g * (hi - lo));
        if loss(a) < loss(b) { hi = b } else { lo = a }
    }
    let alpha = 0.5 * (lo + hi);
    Ok(Fit { alpha, miss: errors(alpha).iter().fold(0.0, |m, e| m.max(e.exp_m1().abs())), at_the_edge: alpha < LOW + 1e-3 || alpha > HIGH - 1e-3 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plan's example: puts at 80 and 90 on 100, α 3: .2305.
    #[test]
    fn the_worked_example() {
        assert!((ratio(100.0, 90.0, 80.0, 3.0).unwrap() - 0.2305).abs() < 5e-5);
        assert_eq!(ratio(100.0, 90.0, 90.0, 3.0).unwrap(), 1.0);
    }

    /// Put prices fall and are convex in the strike (no butterfly below zero), and a fatter tail decays more slowly.
    #[test]
    fn no_arbitrage_and_order() {
        for a in [1.5, 2.3, 3.0, 6.0] {
            let p: Vec<f64> = (40..=90).map(|k| ratio(100.0, 90.0, k as f64, a).unwrap()).collect();
            assert!(p.windows(2).all(|w| w[1] > w[0] && w[0] > 0.0));
            assert!(p.windows(3).all(|w| w[0] - 2.0 * w[1] + w[2] > -1e-15));
        }
        assert!(ratio(100.0, 90.0, 60.0, 2.0).unwrap() > ratio(100.0, 90.0, 60.0, 4.0).unwrap());
    }

    #[test]
    fn a_tail_is_found_again() {
        for a in [1.7, 2.3, 3.0, 5.0] {
            let puts: Vec<(f64, f64)> = [88.0, 84.0, 80.0].iter().map(|k| (*k, 1.3 * ratio(100.0, 90.0, *k, a).unwrap())).collect();
            let f = fit(100.0, &puts).unwrap();
            assert!((f.alpha - a).abs() < 1e-5 && f.miss < 1e-6 && !f.at_the_edge, "{a}: {f:?}");
        }
        // Prices of a normal distribution fall faster than any power: α ends at its bound, and says so.
        let thin: Vec<(f64, f64)> = [90.0, 80.0, 70.0].iter().map(|k| (*k, crate::black_scholes::price_put_internal(100.0, *k, 0.25, 0.0, 0.15))).collect();
        assert!(fit(100.0, &thin).unwrap().at_the_edge);
        assert!(fit(100.0, &[(90.0, 1.0), (80.0, 0.5)]).is_err() && fit(100.0, &[(90.0, 1.0), (80.0, 0.0), (70.0, 0.1)]).is_err());
    }
}
