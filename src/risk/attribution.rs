//! Why a position made or lost money today (GraphAlpha plan TDR1).
//!
//! Taylor split from the start of the day (Hull 8e, 18.7; Taleb, *Dynamic Hedging* ch. 1 and 9):
//!   dV ≈ Δ·dS + ½Γ·dS² + vega·dσ + Θ·days,  unexplained = actual − the four.
//! Units: Γ per $1, vega per volatility point, Θ per calendar day (interest and expected dividends are inside Θ), all in $ of the
//! position (quantity × multiplier).
//!
//! The split fails on a large move: on −10% and +15 points its four terms of a 30-day call add up to +.04 and the truth is −1.60.
//! Then the exact split is shown: the option is priced again with time, price and volatility changed one after another, averaged
//! over the six orders (Shapley 1953), which leaves nothing unexplained against the model. What is left is the quote's own error.

use crate::option::{greeks, price, Contract, Greeks};
use serde::{Deserialize, Serialize};

/// A day is large beyond 2% of the price or 3 points of volatility.
pub const LARGE_MOVE: f64 = 0.02;
pub const LARGE_VOL: f64 = 0.03;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Day {
    /// As it stood at the start; `sigma` is its implied volatility then.
    pub start: Contract,
    pub spot: f64,
    pub sigma: f64,
    /// Calendar days from one mark to the next.
    pub days: f64,
    /// Signed quantity × multiplier.
    pub units: f64,
    /// Marks of one unit at the start and the end; None: what the model says.
    #[serde(default)]
    pub from: Option<f64>,
    #[serde(default)]
    pub to: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Exact {
    pub time: f64,
    pub price: f64,
    pub volatility: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Split {
    pub delta: f64,
    pub gamma: f64,
    pub vega: f64,
    pub theta: f64,
    pub unexplained: f64,
    pub actual: f64,
    pub large: bool,
    /// Always sums to the model's change; `quotes` is what the marks say beyond the model.
    pub exact: Exact,
    pub quotes: f64,
    pub greeks: Greeks,
}

fn at(c: &Contract, days: f64, spot: f64, sigma: f64) -> f64 {
    // `after` takes a dividend that went ex out of the price; the new price is given, so it is set after that.
    let mut x = match if days > 0.0 { c.after(days) } else { Some(c.clone()) } {
        Some(x) => x,
        None => return c.payoff(spot),
    };
    x.spot = spot;
    x.sigma = sigma;
    price(&x)
}

pub fn split(d: &Day) -> Result<Split, String> {
    let c = &d.start;
    let numbers = [d.spot, d.sigma, d.days, d.units];
    if numbers.iter().any(|x| !x.is_finite()) || d.spot <= 0.0 || d.sigma <= 0.0 || d.days < 0.0 {
        return Err("the end of the day needs a price, a volatility and the days between".into());
    }
    if [d.from, d.to].into_iter().flatten().any(|x| !x.is_finite() || x < 0.0) {
        return Err("a mark must be a number of zero or more".into());
    }
    let g = greeks(c)?;
    let (ds, dv) = (d.spot - c.spot, d.sigma - c.sigma);
    // Value with (time, price, volatility) moved or not.
    let mut v = [0.0; 8];
    for (i, x) in v.iter_mut().enumerate() {
        *x = at(c, if i & 1 > 0 { d.days } else { 0.0 }, if i & 2 > 0 { d.spot } else { c.spot }, if i & 4 > 0 { d.sigma } else { c.sigma });
    }
    // Shapley: 1/3 alone, 1/6 after one of the others, 1/3 last.
    let share = |bit: usize| {
        let (a, b) = match bit { 1 => (2, 4), 2 => (1, 4), _ => (1, 2) };
        (v[bit] - v[0]) / 3.0 + (v[bit | a] - v[a] + v[bit | b] - v[b]) / 6.0 + (v[7] - v[a | b]) / 3.0
    };
    let exact = Exact { time: d.units * share(1), price: d.units * share(2), volatility: d.units * share(4) };
    let model = d.units * (v[7] - v[0]);
    let actual = match (d.from, d.to) {
        (Some(a), Some(b)) => d.units * (b - a),
        (None, None) => model,
        _ => return Err("both marks are needed, or neither".into()),
    };
    let (delta, gamma, vega, theta) = (d.units * g.delta * ds, d.units * 0.5 * g.gamma * ds * ds, d.units * g.vega * dv * 100.0, d.units * g.theta * d.days);
    Ok(Split {
        delta,
        gamma,
        vega,
        theta,
        unexplained: actual - (delta + gamma + vega + theta),
        actual,
        large: ds.abs() > LARGE_MOVE * c.spot || dv.abs() > LARGE_VOL + 1e-12,
        exact,
        quotes: actual - model,
        greeks: g,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::risk::types::Right;

    fn call(american: bool) -> Contract {
        Contract { spot: 100.0, strike: 100.0, tau: 30.0 / 365.0, rate: 0.0, sigma: 0.2, right: Right::Call, american, dividend_yield: 0.0, dividends: vec![] }
    }

    fn day(ds: f64, dv: f64) -> Day {
        Day { start: call(false), spot: 100.0 + ds, sigma: 0.2 + dv, days: 1.0, units: 1.0, from: None, to: None }
    }

    /// The plan's example: S = K = 100, 30 days, 20%, no interest, one day. +2 and −1 point.
    #[test]
    fn a_small_day() {
        let s = split(&day(2.0, -0.01)).unwrap();
        for (got, want) in [(s.delta, 1.0229), (s.gamma, 0.1391), (s.vega, -0.1143), (s.actual, 1.0163)] {
            assert!((got - want).abs() < 1.1e-4, "{got} against {want}");
        }
        // The plan's Θ is the slope at this moment (−.0381); the engine's is the value one day later less today's (−.0384), which
        // also is what a day really takes: ½·Θ'·day² = −.0003 lies between them, and moves from "unexplained" (.0068) to Θ.
        assert!((s.theta + 0.0381).abs() < 4e-4 && (s.unexplained - 0.0068).abs() < 4e-4);
        assert!((s.theta + s.unexplained - (-0.0381 + 0.0068)).abs() < 2e-4);
        assert!(!s.large);
    }

    /// −10 and +15 points: the four terms say +.0399, the truth is −1.6037.
    #[test]
    fn a_large_day_needs_the_exact_split() {
        let s = split(&day(-10.0, 0.15)).unwrap();
        assert!((s.delta + s.gamma + s.vega + s.theta - 0.0399).abs() < 5e-4, "{}", s.delta + s.gamma + s.vega + s.theta);
        assert!((s.actual + 1.6037).abs() < 1e-4 && s.large);
        assert!((s.exact.time + s.exact.price + s.exact.volatility - s.actual).abs() < 1e-12);
        assert!(s.exact.price < 0.0 && s.exact.volatility > 0.0 && s.exact.time < 0.0);
    }

    #[test]
    fn the_parts_are_always_the_whole() {
        for american in [false, true] {
            for (ds, dv, days) in [(0.5, 0.002, 1.0), (-6.0, 0.08, 3.0), (12.0, -0.05, 1.0), (1.0, 0.0, 30.0)] {
                let mut c = call(american);
                (c.rate, c.dividends, c.right) = (0.04, vec![(1.5 / 365.0, 0.6)], Right::Put);
                let d = Day { start: c, spot: 100.0 + ds, sigma: 0.2 + dv, days, units: -300.0, from: Some(2.1), to: Some(2.6) };
                let s = split(&d).unwrap();
                assert!((s.actual + 150.0).abs() < 1e-9);
                assert!((s.delta + s.gamma + s.vega + s.theta + s.unexplained - s.actual).abs() < 1e-9);
                assert!((s.exact.time + s.exact.price + s.exact.volatility + s.quotes - s.actual).abs() < 1e-9);
            }
        }
    }

    /// Nothing moves: nothing is made. Only the price moves: only the price explains it (the dummy axiom).
    #[test]
    fn what_did_not_move_explains_nothing() {
        let s = split(&Day { days: 0.0, ..day(0.0, 0.0) }).unwrap();
        assert!(s.actual.abs() < 1e-12 && s.unexplained.abs() < 1e-12);
        let s = split(&Day { days: 0.0, ..day(3.0, 0.0) }).unwrap();
        assert!(s.exact.time.abs() < 1e-12 && s.exact.volatility.abs() < 1e-12 && (s.exact.price - s.actual).abs() < 1e-12);
    }

    #[test]
    fn a_missing_figure_is_an_error() {
        assert!(split(&Day { spot: f64::NAN, ..day(0.0, 0.0) }).is_err());
        assert!(split(&Day { from: Some(1.0), ..day(0.0, 0.0) }).is_err());
    }
}
