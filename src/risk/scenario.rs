//! What the book loses if the market jumps (GraphAlpha plan HR3, GR5, TDR2, TDR3, TDR6, HR8).
//!
//! VaR speaks of ordinary bad days. The grid revalues every option in full (American, with its own rate
//! and dividends; `option`) at price and volatility moves together, now and one day later (Hull, *Options,
//! Futures and Other Derivatives*, Table 18.5; Taleb, *Dynamic Hedging*, chs. 8, 9 and 11).
//!
//! Price. All names together by 0, ±1, ±2, ±3 of their own daily standard deviations and by ±10%; each name
//! alone by ±20%, and a single company also by ±30% and −50%. *Why alone:* the S&P 500 has lost 20% in a day
//! once (1987-10-19), single companies do it every month; charged on everything at once it would halve a book of
//! plain shares that the other limits call safe.
//!
//! Volatility. −5, 0, +10 and +25 points at 30 days, times σ/20% for a name more volatile than that (GR5),
//! and by maturity: short options move more (`weight`). Never below 1%.
//!
//! Losses are positive. Signs of the Greeks are the holder's.

use super::types::{AssetClass, Instrument, Quote};
use crate::option::{self, Contract};
use serde::Serialize;
use std::collections::BTreeMap;

pub const POINTS: [f64; 4] = [-5.0, 0.0, 10.0, 25.0];
pub const CALM_VOL: f64 = 0.20;
/// Move of implied volatility at each maturity (days) relative to 3 months: VIX family, daily, 2011–2026.
pub const MOVES: [(f64, f64); 5] = [(9.0, 2.4), (30.0, 1.5), (91.0, 1.0), (182.0, 0.74), (365.0, 0.55)];
/// Correlations of those five moves, 2017–2026 (2,511 days).
const TOGETHER: [[f64; 5]; 5] = [
    [1.0, 0.958, 0.899, 0.858, 0.795],
    [0.958, 1.0, 0.964, 0.935, 0.872],
    [0.899, 0.964, 1.0, 0.987, 0.924],
    [0.858, 0.935, 0.987, 1.0, 0.929],
    [0.795, 0.872, 0.924, 0.929, 1.0],
];
/// Standard deviation of the daily change of 3-month volatility, in points, same days.
pub const DAILY_MOVE: f64 = 1.35;
/// Points that 30-day volatility moves when the market falls or rises 1% (S&P 500 and VIX, 2006–2026).
pub const PER_FALL: f64 = 1.6;
pub const PER_RISE: f64 = -1.2;

/// Piecewise linear in ln(days), flat outside.
fn by_maturity(days: f64, at: impl Fn(usize) -> f64) -> f64 {
    let n = MOVES.len();
    if days <= MOVES[0].0 {
        return at(0);
    }
    for i in 1..n {
        let (a, b) = (MOVES[i - 1].0, MOVES[i].0);
        if days <= b {
            let f = (days / a).ln() / (b / a).ln();
            return at(i - 1) * (1.0 - f) + at(i) * f;
        }
    }
    at(n - 1)
}

/// Move of the volatility of an option with `days` to go, in 3-month points (TDR3).
pub fn weight(days: f64) -> f64 {
    by_maturity(days, |i| MOVES[i].1)
}

/// Vega by maturity under a GARCH model: (1 − e^(−aT))/(aT) × σ(0)/σ(T), T in sessions, `v0` today's and `vl`
/// the long-run variance (Hull, equation 22.15 and Table 22.4).
pub fn garch_weight(a: f64, v0: f64, vl: f64, sessions: f64) -> f64 {
    let x = a * sessions;
    let k = if x < 1e-9 { 1.0 } else { -(-x).exp_m1() / x };
    k * (v0 / (vl + k * (v0 - vl))).sqrt()
}
/// Hull's estimate for the S&P 500, α + β = 0.9935.
pub const HULL_A: f64 = 0.006_511;

#[derive(Debug, Clone)]
pub enum Kind {
    Share(f64),
    Option(Contract),
}

/// One instrument, ready to be revalued.
#[derive(Debug, Clone)]
pub struct Line {
    pub und: String,
    pub multiplier: f64,
    pub kind: Kind,
}

/// What is known of an underlying.
#[derive(Debug, Clone, Copy)]
pub struct Under {
    /// Daily standard deviation today, as a fraction.
    pub sd: f64,
    /// Implied volatility of its options, a year.
    pub atm: f64,
    /// A single company, not a fund, a coin or an index.
    pub single: bool,
}

impl Line {
    /// None without a price, a volatility or a rate. Event contracts are not revalued here.
    pub fn new(inst: &Instrument, quotes: &BTreeMap<String, Quote>, today: i64) -> Option<Line> {
        let q = quotes.get(&inst.symbol)?;
        let kind = match inst.asset_class {
            AssetClass::Event => return None,
            AssetClass::Option => Kind::Option(super::gateway::contract_of(inst, quotes, today)?),
            _ => Kind::Share(Some(q.mid()).filter(|p| p.is_finite() && *p > 0.0)?),
        };
        Some(Line { und: inst.underlying().to_string(), multiplier: inst.multiplier(), kind })
    }

    pub fn days(&self) -> f64 {
        match &self.kind {
            Kind::Option(c) => c.tau * 365.0,
            Kind::Share(_) => 0.0,
        }
    }
}

/// Price with the volatility and time as they are; the payoff when it has expired.
fn worth(c: Option<Contract>, expired: f64, steps: usize) -> f64 {
    c.map_or(expired, |c| option::value(&c, steps).price)
}

/// The contract after a move of the price by the fraction `x` and of its volatility by `points`, `days` later,
/// and its payoff if it has expired by then.
fn moved(c: &Contract, x: f64, points: f64, days: f64) -> (Option<Contract>, f64) {
    let mut n = c.clone();
    n.spot = c.spot * (1.0 + x).max(0.01);
    n.sigma = (c.sigma + points / 100.0).max(0.01);
    // Cash dividends cannot be worth more than what is left of the price.
    if n.pv_dividends() >= 0.5 * n.spot {
        n.dividends.clear();
    }
    let p = n.payoff(n.spot);
    (if days > 0.0 { n.after(days) } else { Some(n) }, p)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Move {
    /// Daily standard deviations of each name.
    Sd(f64),
    Pct(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Cell {
    #[serde(rename = "move")]
    pub mv: Move,
    pub points: f64,
    pub days: f64,
    /// Each name alone, the others standing still.
    pub alone: bool,
    /// Only for single companies.
    pub single: bool,
}

pub fn cells() -> Vec<Cell> {
    let mut moves = vec![];
    for k in -3..=3 {
        moves.push((Move::Sd(k as f64), false, false));
    }
    for (x, alone, single) in [(-0.10, false, false), (0.10, false, false), (-0.20, true, false), (0.20, true, false), (-0.30, true, true), (0.30, true, true), (-0.50, true, true)] {
        moves.push((Move::Pct(x), alone, single));
    }
    let mut out = vec![];
    for days in [0.0, 1.0] {
        for &(mv, alone, single) in &moves {
            for points in POINTS {
                out.push(Cell { mv, points, days, alone, single });
            }
        }
    }
    out
}

impl Cell {
    pub fn fraction(&self, u: &Under) -> f64 {
        match self.mv {
            Move::Sd(k) => k * u.sd,
            Move::Pct(x) => x,
        }
    }

    pub fn words(&self, und: Option<&str>) -> String {
        let p = match self.mv {
            Move::Sd(0.0) => "price unchanged".to_string(),
            Move::Sd(k) => format!("{k:+.0} daily standard deviations"),
            Move::Pct(x) => format!("{:+.0}%", x * 100.0),
        };
        format!(
            "{}{p}{}{}",
            und.map(|u| format!("{u} ")).unwrap_or_default(),
            if self.points == 0.0 { String::new() } else { format!(", volatility {:+.0} points", self.points) },
            if self.days > 0.0 { ", one day later" } else { "" }
        )
    }
}

/// Points at the option's own maturity and level of volatility.
pub fn shock(points: f64, days: f64, atm: f64) -> f64 {
    let w = (weight(days) / weight(30.0)).max(garch_weight(HULL_A, 1.0, 1.0, days * 252.0 / 365.0));
    points * w * (atm / CALM_VOL).max(1.0)
}

/// Profit of one unit of the instrument in every cell.
pub fn profits(l: &Line, u: &Under, cells: &[Cell]) -> Vec<f64> {
    let base = match &l.kind {
        Kind::Share(p) => *p,
        Kind::Option(c) => option::value(c, option::STEPS).price,
    };
    cells
        .iter()
        .map(|k| {
            if k.single && !u.single {
                return 0.0;
            }
            let x = k.fraction(u);
            l.multiplier
                * match &l.kind {
                    Kind::Share(p) => p * x.max(-1.0),
                    Kind::Option(c) => {
                        let (n, p) = moved(c, x, shock(k.points, l.days(), u.atm), k.days);
                        worth(n, p, option::STEPS) - base
                    }
                }
        })
        .collect()
}

/// Convexity either side of today's price, in the gate's unit (½·Γ·(1% of S)²·multiplier), at moves of −2, −1, +1
/// and +2 standard deviations, with the volatility moving as it does in the market (TDR2).
/// `ratio`: the name's volatility over the market's.
pub fn side_gammas(l: &Line, u: &Under, ratio: f64) -> [f64; 4] {
    let Kind::Option(c) = &l.kind else { return [0.0; 4] };
    let at = |x: f64, pts: f64| match moved(c, x, pts, 0.0) {
        (Some(n), _) => option::value(&n, option::STEPS).delta,
        _ => 0.0,
    };
    let base = at(0.0, 0.0);
    [-2.0, -1.0, 1.0, 2.0].map(|k| {
        let x: f64 = k * u.sd;
        let per = if x < 0.0 { -PER_FALL } else { PER_RISE };
        let pts = per * x * 100.0 * ratio * weight(l.days()) / weight(30.0);
        let g = (at(x, pts) - base) / (x * c.spot);
        0.5 * g * (0.01 * c.spot).powi(2) * l.multiplier
    })
}

// ── Vega by maturity ─────────────────────────────────────────────────────────

/// Upper ends of the buckets in days.
pub const BUCKETS: [f64; 6] = [30.0, 60.0, 90.0, 180.0, 365.0, f64::INFINITY];

/// An option's volatility is the average over its life, so its vega is spread over the buckets in proportion to time.
pub fn spread_vega(vega: f64, days: f64, into: &mut [f64; 6]) {
    let days = days.max(1.0);
    let mut from = 0.0;
    for (b, to) in into.iter_mut().zip(BUCKETS) {
        *b += vega * ((days.min(to) - from).max(0.0) / days);
        from = to;
    }
}

/// Standard deviation of a day's vega profit, √(xᵀRx) with x = vega × daily move of each bucket.
pub fn bucket_risk(v: &[f64; 6], moves: &[f64; 6], r: &[[f64; 6]; 6]) -> f64 {
    let x: Vec<f64> = v.iter().zip(moves).map(|(a, b)| a * b).collect();
    (0..6).flat_map(|i| (0..6).map(move |j| (i, j))).map(|(i, j)| x[i] * r[i][j] * x[j]).sum::<f64>().max(0.0).sqrt()
}

const MIDDLE: [f64; 6] = [15.0, 45.0, 75.0, 135.0, 270.0, 365.0];

/// Measured daily moves and correlations of the buckets.
pub fn market_moves() -> ([f64; 6], [[f64; 6]; 6]) {
    let at = |a: f64, b: f64| by_maturity(a, |i| by_maturity(b, |j| TOGETHER[i][j]));
    let mut r = [[1.0; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            if i != j {
                r[i][j] = at(MIDDLE[i], MIDDLE[j]);
            }
        }
    }
    (MIDDLE.map(|d| DAILY_MOVE * weight(d)), r)
}

// ── Stability ────────────────────────────────────────────────────────────────

/// What becomes of a book that is delta-hedged today and then left alone (TDR6).
#[derive(Debug, Clone, Serialize)]
pub struct Stability {
    /// (days from today, shares of delta that have appeared, worst loss of the hedged book on the grid's prices).
    pub later: Vec<(f64, f64, f64)>,
    /// Change of delta in shares when volatility moves −5 and +5 points.
    pub delta_vol: (f64, f64),
    /// Vega today and with volatility 50 points higher; a change of sign is a hidden short position.
    pub vega: f64,
    pub vega_far: f64,
    pub flips: bool,
}

/// `lines`: one underlying's options with their signed number of units. Shares only move the hedge.
pub fn stability(lines: &[(&Line, f64)], u: &Under) -> Option<Stability> {
    let opts: Vec<(&Contract, f64, f64)> = lines
        .iter()
        .filter_map(|(l, q)| match &l.kind {
            Kind::Option(c) if *q != 0.0 => Some((c, q * l.multiplier, l.days())),
            _ => None,
        })
        .collect();
    let spot = opts.first()?.0.spot;
    let steps = option::STEPS;
    // (value, delta) of the options after a move.
    let at = |x: f64, pts: f64, days: f64| {
        opts.iter().fold((0.0, 0.0), |(v, d), (c, n, left)| match moved(c, x, shock(pts, *left, u.atm), days) {
            (Some(k), _) => {
                let r = option::value(&k, steps);
                (v + n * r.price, d + n * r.delta)
            }
            (None, p) => (v + n * p, d + if p > 0.0 { n * if c.is_call() { 1.0 } else { -1.0 } } else { 0.0 }),
        })
    };
    let (v0, d0) = at(0.0, 0.0, 0.0);
    let next = opts.iter().map(|o| o.2).fold(f64::INFINITY, f64::min);
    let mut days = vec![0.0, 1.0, 7.0, next + 1.0];
    days.sort_by(f64::total_cmp);
    days.dedup();
    let later = days
        .iter()
        .map(|&t| {
            let worst = (-3..=3)
                .map(|k| k as f64 * u.sd)
                .chain([-0.10, 0.10])
                .map(|x| -(at(x, 0.0, t).0 - v0 - d0 * x * spot))
                .fold(0.0, f64::max);
            (t, at(0.0, 0.0, t).1 - d0, worst)
        })
        .collect();
    let vega = |up: f64| {
        opts.iter().map(|(c, n, _)| {
            let p = |s: f64| option::value(&Contract { sigma: s, ..(*c).clone() }, steps).price;
            let s = c.sigma + up;
            let h = 0.005_f64.min(0.5 * s);
            n * (p(s + h) - p(s - h)) / (2.0 * h) / 100.0
        }).sum::<f64>()
    };
    let (near, far) = (vega(0.0), vega(0.5));
    Some(Stability {
        later,
        delta_vol: (at(0.0, -5.0, 0.0).1 - d0, at(0.0, 5.0, 0.0).1 - d0),
        vega: near,
        vega_far: far,
        flips: near * far < 0.0,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::risk::types::Right;

    pub fn opt(right: Right, k: f64, days: f64, sigma: f64) -> Line {
        Line { und: "A".into(), multiplier: 100.0, kind: Kind::Option(Contract { spot: 100.0, strike: k, tau: days / 365.0, rate: 0.0, sigma, right, american: true, dividend_yield: 0.0, dividends: vec![] }) }
    }
    const U: Under = Under { sd: 0.0126, atm: 0.20, single: false };

    fn book(lines: &[(Line, f64)], u: &Under) -> Vec<f64> {
        let k = cells();
        let mut t = vec![0.0; k.len()];
        for (l, q) in lines {
            for (t, p) in t.iter_mut().zip(profits(l, u, &k)) {
                *t += q * p;
            }
        }
        t
    }

    #[test]
    fn weights_by_maturity_are_hulls_and_the_markets() {
        for (t, w) in [(10.0, 0.97), (30.0, 0.92), (50.0, 0.87), (100.0, 0.77), (500.0, 0.33)] {
            assert!((garch_weight(HULL_A, 0.0003, 0.000_207_5, t) - w).abs() < 0.006, "{t}");
        }
        assert_eq!((weight(1.0), weight(30.0), weight(91.0), weight(2000.0)), (2.4, 1.5, 1.0, 0.55));
        assert!(weight(50.0) < 1.5 && weight(50.0) > 1.0);
    }

    #[test]
    fn the_grid_finds_the_loss_in_the_middle() {
        // A short butterfly loses most when the price does not move (Hull, p. 397): the corners do not show it.
        let b = [(opt(Right::Call, 95.0, 3.0, 0.2), -1.0), (opt(Right::Call, 100.0, 3.0, 0.2), 2.0), (opt(Right::Call, 105.0, 3.0, 0.2), -1.0)];
        let (k, p) = (cells(), book(&b, &U));
        let i = (0..p.len()).min_by(|a, b| p[*a].total_cmp(&p[*b])).unwrap();
        assert!(k[i].mv == Move::Sd(0.0) && k[i].days == 1.0 && p[i] < 0.0, "{:?} {}", k[i], p[i]);
    }

    #[test]
    fn small_moves_agree_with_the_greeks() {
        let l = opt(Right::Put, 97.0, 45.0, 0.25);
        let Kind::Option(c) = &l.kind else { unreachable!() };
        let g = option::greeks(c).unwrap();
        let u = Under { sd: 0.002, atm: 0.2, single: false };
        let k = [Cell { mv: Move::Sd(1.0), points: 0.1, days: 0.0, alone: false, single: false }];
        let (ds, dv) = (0.2, shock(0.1, 45.0, 0.2));
        let want = 100.0 * (g.delta * ds + 0.5 * g.gamma * ds * ds + g.vega * dv);
        // Third order in the move, and the error of the tree: under half a cent a share.
        assert!((profits(&l, &u, &k)[0] - want).abs() < 0.5, "{} {want}", profits(&l, &u, &k)[0]);
    }

    #[test]
    fn a_volatile_name_gets_a_larger_shock_and_never_a_smaller_one() {
        assert!((shock(25.0, 30.0, 0.20) - 25.0).abs() < 1e-12 && (shock(25.0, 30.0, 0.40) - 50.0).abs() < 1e-12);
        assert!(shock(25.0, 30.0, 0.10) == shock(25.0, 30.0, 0.20) && shock(25.0, 9.0, 0.2) > 39.9);
        // Ten short straddles: far beyond what delta, zero, says.
        let s = [(opt(Right::Call, 100.0, 30.0, 0.2), -10.0), (opt(Right::Put, 100.0, 30.0, 0.2), -10.0)];
        let worst = -book(&s, &U).into_iter().fold(0.0, f64::min);
        assert!(worst > 14_000.0, "{worst}");
        // A company is also tested for −50%; shares lose exactly that.
        let share = Line { und: "A".into(), multiplier: 1.0, kind: Kind::Share(50.0) };
        let one = |single| -book(&[(share.clone(), 100.0)], &Under { single, ..U }).into_iter().fold(0.0, f64::min);
        assert!((one(true) - 2500.0).abs() < 1e-9 && (one(false) - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn gamma_differs_by_side() {
        // Without a volatility move and for a small step the side does not matter.
        let atm = opt(Right::Call, 100.0, 30.0, 0.2);
        let Kind::Option(c) = &atm.kind else { unreachable!() };
        let plain = 0.5 * option::greeks(c).unwrap().gamma * 100.0;
        let g = side_gammas(&atm, &Under { sd: 0.004, ..U }, 0.0);
        assert!(g.iter().all(|x| (x / plain - 1.0).abs() < 0.03), "{g:?} {plain}");
        // A risk reversal: short gamma below, long gamma above.
        let (p, c) = (opt(Right::Put, 95.0, 30.0, 0.16), opt(Right::Call, 105.0, 30.0, 0.14));
        let u = Under { sd: 0.0095, atm: 0.15, single: false };
        let net = |ratio: f64| {
            let (p, c) = (side_gammas(&p, &u, ratio), side_gammas(&c, &u, ratio));
            [c[0] - p[0], c[1] - p[1], c[2] - p[2], c[3] - p[3]]
        };
        let (still, moving) = (net(0.0), net(1.0));
        assert!(still[0] < 0.0 && still[3] > 0.0, "{still:?}");
        // With the volatility moving as it does, the fall is worse than the plain figure says.
        assert!(moving[0] < 1.2 * still[0], "{moving:?} {still:?}");
    }

    #[test]
    fn vega_that_nets_to_nothing_still_has_risk() {
        let mut b = [0.0; 6];
        spread_vega(1000.0, 60.0, &mut b);
        assert!((b[0] - 500.0).abs() < 1e-9 && (b[1] - 500.0).abs() < 1e-9 && b[2] == 0.0);
        spread_vega(-1000.0, 60.0, &mut b);
        spread_vega(4000.0, 20.0, &mut b);
        spread_vega(-10_000.0, 730.0, &mut b);
        assert!((b.iter().sum::<f64>() + 6000.0).abs() < 1e-6);
        let (m, r) = market_moves();
        let flat = [1000.0, 0.0, 0.0, 0.0, 0.0, -1000.0 * m[0] / m[5]];
        // Perfectly together it would be nothing.
        assert!(bucket_risk(&flat, &m, &[[1.0; 6]; 6]) < 1e-6 && bucket_risk(&flat, &m, &r) > 0.5 * 1000.0 * m[0]);
        let full: Vec<Vec<f64>> = r.iter().map(|x| x.to_vec()).collect();
        assert!(crate::risk::stats::min_eigenvalue(&full).unwrap() > -1e-9);
    }

    #[test]
    fn far_options_hide_a_short_position() {
        // Long 1 near call, short 3 far ones: long volatility now, short once volatility is high (Taleb, p. 201).
        let (a, b) = (opt(Right::Call, 110.0, 30.0, 0.15), opt(Right::Call, 130.0, 30.0, 0.15));
        let s = stability(&[(&a, 1.0), (&b, -3.0)], &Under { sd: 0.0095, atm: 0.15, single: false }).unwrap();
        assert!(s.vega > 0.0 && s.vega_far < 0.0 && s.flips);
        assert_eq!(s.later[0].1, 0.0);
        assert_eq!(s.later.last().unwrap().0, 31.0);
        assert!(stability(&[], &U).is_none());
    }
}
