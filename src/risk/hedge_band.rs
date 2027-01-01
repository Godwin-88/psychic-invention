//! When to hedge, how far, and what hedging now and then costs (GraphAlpha plan SR3, BR9, HR9, HR10, GR8).
//!
//! **Band.** Whalley & Wilmott (1997, *Math. Finance* 7:307), proportional cost λ, exponential utility: do nothing while the net
//! delta is within B of its target, and then go back to the edge of the band, not to the target:
//!   B = (3/2 · e^(−rT) · λ · S · Γ² / γ)^(1/3),  Γ of the whole position in shares per $1, γ risk aversion per $1, B in shares.
//! The same formula per share of n shares uses γ·n. γ = 10 / equity by default.
//!
//! **Simulation.** Hull, *Options, Futures and Other Derivatives* 8e, 18.2–18.4: sell one call, hedge at discrete times on
//! geometric Brownian motion, carry the cost at r. Performance = standard deviation of the discounted cost / Black-Scholes price.
//! A stop-loss rule (hold the share above the strike) never gets below about 0.7, however often it looks.
//!
//! **Insurance.** Hull 16.1: β·V/(100·S₀) index puts, at the index level where the CAPM brings the portfolio to its floor.
//!
//! **Jump to ruin.** Gatheral, *The Volatility Surface* ch. 6: at hazard rate h a put is worth at least K·e^(−rT)·(1 − e^(−hT)).

use crate::black_scholes::{norm_cdf, norm_pdf, price_call_internal};
use rand::prelude::*;
use rand_distr::StandardNormal;
use serde::{Deserialize, Serialize};

fn good(xs: &[f64]) -> bool {
    xs.iter().all(|x| x.is_finite())
}

/// Half width in shares for a position with gamma `gamma` (shares per $1).
pub fn width(spot: f64, gamma: f64, cost: f64, risk_aversion: f64, rate: f64, years: f64) -> Result<f64, String> {
    crate::rl::dp::band(spot, gamma, cost, risk_aversion, rate, years)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub symbol: String,
    /// In shares; `target` is what the book means to hold (0 for a plain hedge).
    pub net_delta: f64,
    #[serde(default)]
    pub target: f64,
    /// Of the whole position, shares per $1.
    pub gamma: f64,
    pub spot: f64,
    /// One way, as a fraction of the value.
    pub cost: f64,
    pub volatility: f64,
    pub years: f64,
    #[serde(default)]
    pub rate: f64,
    pub equity: f64,
    /// γ · equity: 10 by default, 2 is half Kelly.
    #[serde(default = "ten")]
    pub risk_aversion: f64,
    /// Learned correction of the band (rl/correct.rs); theory if left out.
    #[serde(default)]
    pub correction: Option<crate::rl::correct::Correction>,
}

fn ten() -> f64 {
    10.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Advice {
    pub symbol: String,
    pub net_delta: f64,
    /// Half width in use, and the three it is compared with (γ·equity of 3, as set, and 30).
    pub band: f64,
    pub bands: [f64; 3],
    /// The floor decided: a smaller gap would not move the account by 1 bp on a 1% move.
    pub floored: bool,
    /// Signed whole shares; 0 when nothing is to be done.
    pub trade: f64,
    /// Dollars: cost of that trade, and the one-day standard deviation that it takes away.
    pub cost: f64,
    pub risk_removed: f64,
    pub reason: String,
}

pub fn advise(p: &Position) -> Result<Advice, String> {
    if !good(&[p.net_delta, p.target, p.gamma, p.spot, p.cost, p.volatility, p.years, p.rate, p.equity, p.risk_aversion]) {
        return Err("every input of a hedge must be a number".into());
    }
    if !(p.spot > 0.0 && p.equity > 0.0 && p.volatility > 0.0 && p.risk_aversion > 0.0 && p.years >= 0.0 && p.cost >= 0.0) {
        return Err("price, equity, volatility and risk aversion must be positive".into());
    }
    let at = |a: f64| width(p.spot, p.gamma, p.cost, a / p.equity, p.rate, p.years);
    // 1% of the price times the floor is 1 bp of the account.
    let floor = 1e-4 * p.equity / (0.01 * p.spot);
    let raw = at(p.risk_aversion)?;
    // A correction widens or narrows the band and moves its middle by a part of its theoretical half width, towards more delta hedged.
    let c = p.correction.unwrap_or(crate::rl::correct::Correction::THEORY);
    if !c.allowed() {
        return Err("a correction is a width of .5 to 3 and a centre of −.3 to .3".into());
    }
    let band = (raw * c.width).max(floor);
    let gap = p.net_delta - p.target - c.centre * raw;
    let none = |reason: String| Advice { symbol: p.symbol.clone(), net_delta: p.net_delta, band, bands: [0.0; 3], floored: raw < floor, trade: 0.0, cost: 0.0, risk_removed: 0.0, reason };
    let bands = [at(3.0)?, raw, at(30.0)?];
    if gap.abs() <= band {
        return Ok(Advice { bands, ..none(format!("{gap:+.1} shares from its target, inside the band of {band:.1}")) });
    }
    let shares = ((gap.abs() - band) + 1e-9).floor();
    let (cost, risk) = (shares * p.spot * p.cost, shares * p.spot * p.volatility / 252f64.sqrt());
    if shares < 1.0 {
        return Ok(Advice { bands, ..none(format!("less than one share outside the band of {band:.1}")) });
    }
    if risk < cost {
        return Ok(Advice { bands, ..none(format!("the trade costs ${cost:.2} and takes away ${risk:.2} of risk")) });
    }
    Ok(Advice {
        bands,
        trade: -shares * gap.signum(),
        cost,
        risk_removed: risk,
        ..none(format!("{gap:+.1} shares from its target, outside the band of {band:.1}; back to its edge"))
    })
}

/// Δ with the slope of the smile (Hull 19.7; Gatheral ch. 5): Δ + vega · ∂σ/∂S, held to ±1. Vega per 1.00 of volatility.
pub fn skew_delta(delta: f64, vega: f64, slope: f64) -> Result<f64, String> {
    if !good(&[delta, vega, slope]) || delta.abs() > 1.0 + 1e-9 {
        return Err("a delta within ±1, a vega and a slope are needed".into());
    }
    Ok((delta + vega * slope).clamp(-1.0, 1.0))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// The full delta at every step.
    Delta,
    /// The share is held above the strike and sold below it.
    StopLoss,
    /// Whalley-Wilmott, risk aversion per $1 on one share.
    Band(f64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct World {
    pub spot: f64,
    pub strike: f64,
    pub years: f64,
    pub rate: f64,
    pub drift: f64,
    /// Volatility that the option was sold and is hedged at, and the one that comes.
    pub implied: f64,
    pub realised: f64,
    pub cost: f64,
    pub steps: usize,
    pub paths: usize,
    pub seed: u64,
    pub rule: Rule,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// Standard deviation of the discounted cost / price, and its Monte Carlo error (1/√(2n)).
    pub performance: f64,
    pub performance_error: f64,
    /// Mean profit of the seller / price, and its error.
    pub mean: f64,
    pub mean_error: f64,
    /// Mean trading cost / price.
    pub cost: f64,
    pub trades: f64,
    pub price: f64,
}

pub fn simulate(w: &World) -> Result<Outcome, String> {
    if w.steps < 1 || w.paths < 1000 {
        return Err("at least one step and 1,000 paths are needed".into());
    }
    if w.steps.saturating_mul(w.paths) > 200_000_000 {
        return Err("too many steps and paths: at most 200 million together".into());
    }
    if !good(&[w.spot, w.strike, w.years, w.rate, w.drift, w.implied, w.realised, w.cost])
        || !(w.spot > 0.0 && w.strike > 0.0 && w.years > 0.0 && w.implied > 0.0 && w.realised >= 0.0 && w.cost >= 0.0)
        || matches!(w.rule, Rule::Band(a) if !(a.is_finite() && a > 0.0))
    {
        return Err("prices, time, volatility and risk aversion must be positive".into());
    }
    let (k, r, v, dt) = (w.strike, w.rate, w.implied, w.years / w.steps as f64);
    let price = price_call_internal(w.spot, k, w.years, r, v);
    let (m, sd, grow) = ((w.drift - 0.5 * w.realised * w.realised) * dt, w.realised * dt.sqrt(), (r * dt).exp());
    let want = |s: f64, left: f64, held: f64| -> f64 {
        let d1 = ((s / k).ln() + (r + 0.5 * v * v) * left) / (v * left.sqrt());
        match w.rule {
            Rule::StopLoss => f64::from(s > k),
            Rule::Delta => norm_cdf(d1),
            Rule::Band(a) => {
                let (delta, gamma) = (norm_cdf(d1), norm_pdf(d1) / (s * v * left.sqrt()));
                let b = (1.5 * (-r * left).exp() * w.cost * s * gamma * gamma / a).cbrt();
                held.clamp(delta - b, delta + b)
            }
        }
    };
    let mut rng = StdRng::seed_from_u64(w.seed);
    let (mut sum, mut square, mut costs, mut trades) = (0.0, 0.0, 0.0, 0.0);
    let end = (-r * w.years).exp();
    for _ in 0..w.paths {
        let (mut s, mut held, mut debt, mut paid) = (w.spot, 0.0f64, 0.0f64, 0.0f64);
        for i in 0..w.steps {
            let next = want(s, w.years - i as f64 * dt, held);
            if next != held {
                let fee = w.cost * s * (next - held).abs();
                debt += (next - held) * s + fee;
                paid += fee * (-r * i as f64 * dt).exp();
                trades += 1.0;
                held = next;
            }
            s *= (m + sd * rng.sample::<f64, _>(StandardNormal)).exp();
            debt *= grow;
        }
        // At expiry the holder takes the share at the strike, or the rest is sold.
        let cost = (debt + (s - k).max(0.0) - held * s) * end;
        sum += cost;
        square += cost * cost;
        costs += paid;
    }
    let n = w.paths as f64;
    let mean = sum / n;
    let dev = ((square / n - mean * mean) * n / (n - 1.0)).max(0.0).sqrt();
    Ok(Outcome {
        performance: dev / price,
        performance_error: dev / price / (2.0 * n).sqrt(),
        mean: (price - mean) / price,
        mean_error: dev / price / n.sqrt(),
        cost: costs / n / price,
        trades: trades / n,
        price,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InsuranceRequest {
    pub value: f64,
    pub beta: f64,
    pub index: f64,
    /// A year, continuously compounded rates are not used here: Hull's example adds simple returns of the period.
    pub rate: f64,
    pub index_yield: f64,
    pub portfolio_yield: f64,
    pub years: f64,
    pub floor: f64,
    /// $ per index point of one contract.
    pub multiplier: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Insurance {
    pub strike: f64,
    /// Not rounded; whoever buys rounds up.
    pub contracts: f64,
}

/// Worth of the portfolio by the CAPM when the index ends at `level`.
pub fn portfolio_at(q: &InsuranceRequest, level: f64) -> f64 {
    let t = q.years;
    let index = level / q.index - 1.0 + q.index_yield * t;
    q.value * (1.0 + q.rate * t + q.beta * (index - q.rate * t) - q.portfolio_yield * t)
}

pub fn insurance(q: &InsuranceRequest) -> Result<Insurance, String> {
    if !good(&[q.value, q.beta, q.index, q.rate, q.index_yield, q.portfolio_yield, q.years, q.floor, q.multiplier])
        || !(q.value > 0.0 && q.index > 0.0 && q.years > 0.0 && q.multiplier > 0.0 && q.floor > 0.0)
    {
        return Err("value, index, time, floor and multiplier must be positive".into());
    }
    if q.beta <= 0.0 {
        return Err("with a beta of zero or below, puts on the index do not protect the book".into());
    }
    let t = q.years;
    let asked = q.floor / q.value - 1.0 - q.rate * t + q.portfolio_yield * t;
    let strike = q.index * (1.0 + asked / q.beta + q.rate * t - q.index_yield * t);
    if strike <= 0.0 {
        return Err("the index would have to fall to nothing first: no put is needed".into());
    }
    Ok(Insurance { strike, contracts: q.beta * q.value / (q.multiplier * q.index) })
}

/// The least a put is worth when the company can fail. `spread` of its bonds a year, `recovery` of their value.
pub fn ruin_floor(strike: f64, rate: f64, years: f64, spread: f64, recovery: f64) -> Result<f64, String> {
    if !good(&[strike, rate, years, spread, recovery]) || !(strike > 0.0 && years > 0.0 && spread >= 0.0 && (0.0..1.0).contains(&recovery)) {
        return Err("a strike, a time, a spread and a recovery below 1 are needed".into());
    }
    let hazard = spread / (1.0 - recovery);
    Ok(strike * (-rate * years).exp() * -(-hazard * years).exp_m1())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hull(steps: usize, rule: Rule) -> World {
        World { spot: 49.0, strike: 50.0, years: 20.0 / 52.0, rate: 0.05, drift: 0.13, implied: 0.2, realised: 0.2, cost: 0.0, steps, paths: 40_000, seed: 7, rule }
    }

    /// Hull 8e, Tables 18.1 and 18.4 (1,000 paths there, so its own error is about 2% of each figure and the table is rounded).
    #[test]
    fn hull_table_18_4_and_stop_loss_18_1() {
        for (weeks, book) in [(5.0, 0.43), (4.0, 0.39), (2.0, 0.26), (1.0, 0.19), (0.5, 0.14), (0.25, 0.09)] {
            let got = simulate(&hull((20.0 / weeks) as usize, Rule::Delta)).unwrap();
            assert!((got.performance - book).abs() < 0.02, "{weeks}: {} against {book}", got.performance);
            assert!((got.price - 2.40).abs() < 0.005);
            let stop = simulate(&hull((20.0 / weeks) as usize, Rule::StopLoss)).unwrap();
            assert!(stop.performance > 0.7, "{}", stop.performance);
        }
    }

    /// Without cost the mean is zero whatever the drift, and the error falls with 1/√steps (Hull 18.4; Boyle & Emanuel 1980).
    #[test]
    fn no_drift_in_the_result_and_error_by_root_n() {
        // Hedging at discrete times leaves a mean of the order (μ − r)²·dt, so it is zero only as dt → 0: 4 standard errors
        // (a false alarm in 16,000) and .002 for what 640 steps leave.
        for drift in [-0.2, 0.05, 0.4] {
            let got = simulate(&World { drift, ..hull(640, Rule::Delta) }).unwrap();
            assert!(got.mean.abs() < 4.0 * got.mean_error + 0.002, "{drift}: {} ± {}", got.mean, got.mean_error);
        }
        let (a, b) = (simulate(&hull(20, Rule::Delta)).unwrap(), simulate(&hull(320, Rule::Delta)).unwrap());
        assert!((a.performance / b.performance - 4.0).abs() < 0.35, "{}", a.performance / b.performance);
    }

    /// Plan 9.4: 30 days at the money, 15% volatility, 5 bp: the band has less risk than the daily rule at no more cost.
    #[test]
    fn the_band_beats_the_clock() {
        let w = |steps, rule| World { spot: 100.0, strike: 100.0, years: 30.0 / 365.0, rate: 0.0, drift: 0.0, implied: 0.15, realised: 0.15, cost: 0.0005, steps, paths: 20_000, seed: 11, rule };
        let (daily, often) = (simulate(&w(21, Rule::Delta)).unwrap(), simulate(&w(168, Rule::Delta)).unwrap());
        let (three, ten) = (simulate(&w(168, Rule::Band(3.0))).unwrap(), simulate(&w(168, Rule::Band(10.0))).unwrap());
        for (got, cost, risk) in [(&daily, 0.056, 0.191), (&often, 0.134, 0.082), (&three, 0.049, 0.134), (&ten, 0.058, 0.109)] {
            println!("{:.4} {:.4} against {cost} {risk}", got.cost, got.performance);
        }
        assert!(three.cost <= daily.cost && three.performance < 0.8 * daily.performance);
        assert!(ten.performance < three.performance && ten.cost < 0.6 * often.cost);
    }

    #[test]
    fn a_correction_of_nothing_is_theory_and_a_wild_one_is_refused() {
        use crate::rl::correct::Correction;
        let with = |c: Option<Correction>, d: f64| advise(&Position { correction: c, ..position(d) });
        let plain = with(None, 200.0).unwrap();
        assert_eq!(plain, with(Some(Correction::THEORY), 200.0).unwrap());
        let wide = with(Some(Correction { width: 2.0, centre: 0.0 }), 200.0).unwrap();
        assert!((wide.band - 2.0 * plain.band).abs() < 1e-9 && wide.trade.abs() < plain.trade.abs());
        // The middle moves by .3 of theory's half width: that many shares fewer are sold.
        let moved = with(Some(Correction { width: 1.0, centre: 0.3 }), 200.0).unwrap();
        assert!(((moved.trade - plain.trade) - 0.3 * plain.band).abs() <= 1.0, "{moved:?} {plain:?}");
        assert!(with(Some(Correction { width: 9.0, centre: 0.0 }), 200.0).is_err());
    }

    fn position(net_delta: f64) -> Position {
        // 1,000 options of the plan's example: Γ .0927 each, equity so that γ = 10 / equity is 1/1000 on the whole.
        Position { symbol: "X".into(), net_delta, target: 0.0, gamma: 92.7, spot: 100.0, cost: 0.0005, volatility: 0.15, years: 30.0 / 365.0, rate: 0.0, equity: 10_000.0, risk_aversion: 10.0, correction: None }
    }

    #[test]
    fn back_to_the_edge_of_the_band_and_no_further() {
        let a = advise(&position(200.0)).unwrap();
        assert!((a.band - 86.4).abs() < 0.1, "{}", a.band); // .0864 a share on 1,000 shares
        assert_eq!(a.trade, -113.0);
        assert_eq!(advise(&position(-200.0)).unwrap().trade, 113.0);
        assert_eq!(advise(&position(86.0)).unwrap().trade, 0.0);
        assert!(a.bands[0] > a.bands[1] && a.bands[1] > a.bands[2]);
        // The same answer for the whole position and for one share with γ·n.
        assert!((a.band / 1000.0 - width(100.0, 0.0927, 0.0005, 1.0, 0.0, 30.0 / 365.0).unwrap()).abs() < 1e-12);
        // No cost: the floor of 1 bp of the account is what is left.
        let free = advise(&Position { cost: 0.0, ..position(200.0) }).unwrap();
        assert!(free.floored && (free.band - 1.0).abs() < 1e-12 && free.trade == -199.0);
        // A trade that costs more than the risk it takes away is not made.
        assert_eq!(advise(&Position { cost: 0.05, gamma: 0.01, ..position(200.0) }).unwrap().trade, 0.0);
        assert!(advise(&Position { equity: 0.0, ..position(1.0) }).is_err() && advise(&Position { gamma: f64::NAN, ..position(1.0) }).is_err());
    }

    /// Hull 8e, Examples of 16.1: β 2, index 1,000, r 12%, yields 4%, three months, floor $450,000: ten contracts at 960,
    /// and exactly the floor when the index falls to 880 (Table 16.1, 16.2).
    #[test]
    fn hull_portfolio_insurance() {
        let q = InsuranceRequest { value: 500_000.0, beta: 2.0, index: 1000.0, rate: 0.12, index_yield: 0.04, portfolio_yield: 0.04, years: 0.25, floor: 450_000.0, multiplier: 100.0 };
        let i = insurance(&q).unwrap();
        assert!((i.strike - 960.0).abs() < 1e-9 && (i.contracts - 10.0).abs() < 1e-12);
        for level in [960.0, 880.0, 700.0] {
            assert!((portfolio_at(&q, level) + i.contracts * 100.0 * (i.strike - level) - 450_000.0).abs() < 1e-6);
        }
        assert!((portfolio_at(&q, 1040.0) - 530_000.0).abs() < 1e-6);
        // β 1 and equal yields: the strike is the floor itself (Hull 16.1, first example).
        let one = insurance(&InsuranceRequest { beta: 1.0, floor: 450_000.0, ..q.clone() }).unwrap();
        assert!((one.strike - 900.0).abs() < 1e-9 && (one.contracts - 5.0).abs() < 1e-12);
        assert!(insurance(&InsuranceRequest { beta: 0.0, ..q }).is_err());
    }

    /// Gatheral, Table 6.1: one year, strike .5, hazard rates 2.5%, 5%, 7.5% → .0123, .0244, .0361.
    #[test]
    fn gatheral_jump_to_ruin() {
        for (h, want) in [(0.025, 0.0123), (0.05, 0.0244), (0.075, 0.0361)] {
            assert!((ruin_floor(0.5, 0.0, 1.0, h * 0.6, 0.4).unwrap() - want).abs() < 6e-5);
        }
        // Merton: with ruin the put is worth Black-Scholes at r + h plus the floor's strike, never less than the floor.
        let (k, r, t, h) = (90.0, 0.04, 0.5, 0.0759);
        let call = price_call_internal(100.0, k, t, r + h, 0.3);
        let put = call - 100.0 + k * (-r * t).exp();
        assert!(put > ruin_floor(k, r, t, h * 0.6, 0.4).unwrap());
        assert_eq!(ruin_floor(90.0, 0.04, 0.5, 0.0, 0.4).unwrap(), 0.0);
        assert!(ruin_floor(90.0, 0.04, 0.5, 0.01, 1.0).is_err());
    }

    #[test]
    fn a_flat_smile_changes_no_delta() {
        assert_eq!(skew_delta(-0.3, 20.0, 0.0).unwrap(), -0.3);
        assert!((skew_delta(0.5, 20.0, -0.005).unwrap() - 0.4).abs() < 1e-12);
        assert_eq!(skew_delta(-0.9, 20.0, -0.05).unwrap(), -1.0);
        assert!(skew_delta(f64::NAN, 1.0, 1.0).is_err());
    }

    #[test]
    fn bad_worlds_are_refused() {
        assert!(simulate(&World { steps: 0, ..hull(1, Rule::Delta) }).is_err());
        assert!(simulate(&World { paths: 999, ..hull(1, Rule::Delta) }).is_err());
        assert!(simulate(&World { implied: f64::NAN, ..hull(1, Rule::Delta) }).is_err());
    }
}
