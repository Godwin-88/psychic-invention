//! Position sizing from a signal score: fractional Kelly with caps.
//!
//! A score s ∈ [-1, 1] maps to a win probability at payoff odds b, linearly
//! from the breakeven p₀ = 1/(1+b) at s = 0 (no edge, no bet) to
//! `max_win_prob` at |s| = 1. Full Kelly is f* = (p·b − (1 − p)) / b; the
//! engine uses a fraction of it (half by default, since estimation error in p
//! makes full Kelly overbet: Thorp, Chan ch. 6), scaled by an optional risk
//! weight, capped, and turned into a notional of `nav · f · max_position_pct`.
//!
//! A caller with a calibrated win probability (see `alpha::calibration`) passes
//! it as `win_prob`; the score then only gives the direction, and a zero score
//! is still no bet.
//!
//! The mapping starts at breakeven, not ½: with b > 1 a coin flip already has
//! positive expectancy, so p = ½ + ¼|s| would size a zero-information signal
//! as a real bet (f* = 1/6 at b = 1.5).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SizingParams {
    /// Payoff odds b (win amount per unit risked).
    pub payoff_odds: f64,
    /// Fraction of full Kelly to bet (0.5 = half-Kelly).
    pub kelly_multiplier: f64,
    /// Upper bound on the resulting fraction.
    pub max_fraction: f64,
    /// Fraction of NAV a full-size position takes.
    pub max_position_pct: f64,
    /// Below this quantity no order is generated.
    pub min_quantity: f64,
    /// Win probability assigned to a score of ±1.
    pub max_win_prob: f64,
}

impl Default for SizingParams {
    fn default() -> Self {
        SizingParams {
            payoff_odds: 1.5,
            kelly_multiplier: 0.5,
            max_fraction: 1.0,
            max_position_pct: 0.20,
            min_quantity: 1e-4,
            max_win_prob: 0.75,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SizeRequest {
    pub score: f64,
    pub nav: f64,
    pub price: f64,
    #[serde(default)]
    pub risk_weight: Option<f64>,
    /// Calibrated P(win) in [0, 1]; replaces the linear score map when set.
    #[serde(default)]
    pub win_prob: Option<f64>,
    /// Round-trip transaction cost, fraction of notional (`costs::estimate`).
    #[serde(default)]
    pub round_trip_cost: Option<f64>,
    /// Loss of a losing bet, fraction of notional (e.g. σ_d·√horizon): the unit
    /// the payoff odds are quoted in. Needed to put the cost in those units.
    #[serde(default)]
    pub risk_unit: Option<f64>,
    #[serde(default)]
    pub params: SizingParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SizeResult {
    pub side: Option<String>,
    pub kelly_fraction: f64,
    pub notional: f64,
    pub quantity: f64,
    pub reason: String,
}

/// Fractional-Kelly fraction for a score; 0 for a zero or non-finite score.
pub fn kelly_fraction(score: f64, risk_weight: Option<f64>, p: &SizingParams) -> f64 {
    kelly_fraction_with(score, None, risk_weight, p)
}

/// Kelly with a cost c per unit staked (round-trip cost in units of the loss).
/// A bet then wins b − c and loses 1 + c, so (Kelly 1956, two outcomes)
///
///   f* = (p·(b − c) − (1 − p)·(1 + c)) / ((b − c)(1 + c))
///      = (p·(1 + b) − (1 + c)) / ((b − c)(1 + c)),
///
/// zero below the cost-adjusted breakeven p* = (1 + c)/(1 + b), and zero when
/// c ≥ b (the cost eats the whole win). c = 0 gives (p·(1 + b) − 1)/b.
/// Written in the second form so the breakeven is an exact zero.
pub fn kelly_full_with_cost(win: f64, b: f64, c: f64) -> f64 {
    if !(win.is_finite() && b.is_finite() && c.is_finite()) || b <= 0.0 || c < 0.0 || c >= b {
        return 0.0;
    }
    ((win * (1.0 + b) - (1.0 + c)) / ((b - c) * (1.0 + c))).max(0.0)
}

/// As `kelly_fraction`, with an optional calibrated win probability.
/// Kelly (1956): f* = (p·b − (1 − p)) / b, floored at 0 (no edge, no bet).
/// Computed as (p·(1 + b) − 1) / b: the textbook form subtracts two nearly
/// equal terms at breakeven and left a 3.7e-17 bet at p = 1/(1+b).
pub fn kelly_fraction_with(
    score: f64,
    win_prob: Option<f64>,
    risk_weight: Option<f64>,
    p: &SizingParams,
) -> f64 {
    kelly_fraction_net(score, win_prob, risk_weight, 0.0, p)
}

/// As `kelly_fraction_with`, net of a cost `c` per unit staked (see `kelly_full_with_cost`).
pub fn kelly_fraction_net(
    score: f64,
    win_prob: Option<f64>,
    risk_weight: Option<f64>,
    c: f64,
    p: &SizingParams,
) -> f64 {
    if !score.is_finite() || score == 0.0 || p.payoff_odds.is_nan() || p.payoff_odds <= 0.0 {
        return 0.0;
    }
    let win = match win_prob {
        Some(w) if w.is_finite() && (0.0..=1.0).contains(&w) => w,
        Some(_) => return 0.0, // a supplied but invalid probability is no information
        None => {
            let s = score.abs().min(1.0);
            let breakeven = 1.0 / (1.0 + p.payoff_odds);
            let top = if p.max_win_prob.is_finite() {
                p.max_win_prob.clamp(breakeven, 1.0)
            } else {
                breakeven
            };
            breakeven + s * (top - breakeven)
        }
    };
    let full = kelly_full_with_cost(win, p.payoff_odds, c);
    let mut f = full * p.kelly_multiplier;
    if let Some(w) = risk_weight.filter(|w| w.is_finite() && *w > 0.0 && *w <= 1.0) {
        f *= w;
    }
    f.clamp(0.0, p.max_fraction)
}

pub fn size(req: &SizeRequest) -> SizeResult {
    let none = |reason: &str| SizeResult {
        side: None,
        kelly_fraction: 0.0,
        notional: 0.0,
        quantity: 0.0,
        reason: reason.into(),
    };
    if !(req.nav.is_finite() && req.nav > 0.0) {
        return none("nav must be positive");
    }
    if !(req.price.is_finite() && req.price > 0.0) {
        return none("no valid price");
    }
    let c = match (req.round_trip_cost, req.risk_unit) {
        (None, _) => 0.0,
        (Some(cost), Some(unit))
            if cost.is_finite() && cost >= 0.0 && unit.is_finite() && unit > 0.0 =>
        {
            cost / unit
        }
        (Some(_), _) => return none("cost needs a finite cost >= 0 and a positive risk unit"),
    };
    let f = kelly_fraction_net(req.score, req.win_prob, req.risk_weight, c, &req.params);
    if f <= 0.0 {
        return none(if c > 0.0 {
            "kelly fraction is zero after costs"
        } else {
            "kelly fraction is zero"
        });
    }
    let notional = req.nav * f * req.params.max_position_pct;
    let quantity = notional / req.price;
    if quantity < req.params.min_quantity {
        return none("quantity below minimum");
    }
    SizeResult {
        side: Some(if req.score > 0.0 { "buy" } else { "sell" }.into()),
        kelly_fraction: f,
        notional,
        quantity,
        reason: "sized".into(),
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GoalRequest {
    /// Fraction of full Kelly, in (0, 2).
    pub fraction: f64,
    /// Wealth to reach and wealth not to fall to, as multiples of today's.
    pub target: f64,
    pub floor: f64,
    /// Yearly Sharpe ratio of the bets and the years given; both or neither.
    #[serde(default)]
    pub sharpe: Option<f64>,
    #[serde(default)]
    pub years: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Goals {
    pub target_before_floor: f64,
    pub ever_to_floor: f64,
    pub target_in_time: Option<f64>,
    pub floor_in_time: Option<f64>,
    /// The same when the true edge is half of what is believed: the fraction is then twice as large.
    pub half_edge: Option<Box<Goals>>,
    /// Largest fraction that keeps P(ever to the floor) under 5% with the edge halved.
    pub careful_fraction: f64,
    pub warning: Option<String>,
}

/// What a size implies (plan SR8; Sinclair, *Volatility Trading* ch. 8; Thorp 2006 § 3). At a fraction c of Kelly the log of
/// wealth drifts at (c − c²/2)·S² and moves with c·S, so with θ = 2/c − 1
///
///   P(B before A) = (A^(−θ) − 1)/(A^(−θ) − B^(−θ)),   P(ever A) = A^θ,
///
/// and within T years P = Φ((gT − b)/(s√T)) + e^(2gb/s²)·Φ((−gT − b)/(s√T)), b the distance in log wealth (Harrison 1985).
pub fn goals(r: &GoalRequest) -> Result<Goals, String> {
    let (c, a, b) = (r.fraction, r.floor, r.target);
    if !(c > 0.0 && c < 2.0 && a > 0.0 && a < 1.0 && b > 1.0 && b.is_finite()) {
        return Err("the fraction lies in (0, 2), the floor in (0, 1) and the target above 1".into());
    }
    let time = match (r.sharpe, r.years) {
        (None, None) => None,
        (Some(s), Some(t)) if s.is_finite() && s > 0.0 && t.is_finite() && t > 0.0 => Some((s, t)),
        _ => return Err("the time needs a positive Sharpe ratio and a number of years".into()),
    };
    let at = |c: f64, s: f64| {
        let theta = 2.0 / c - 1.0;
        let (pa, pb) = (a.powf(theta), b.powf(-theta)); // both stay finite; (1 − A^θ)/(1 − A^θB^−θ)
        let reach = |d: f64, up: f64| {
            time.map(|(_, t)| {
                let (g, v) = (up * (c * s * s - 0.5 * c * c * s * s), c * s * t.sqrt());
                let far = crate::black_scholes::norm_cdf((-g * t - d) / v);
                let tail = if far > 0.0 { (2.0 * g * d / (c * s).powi(2)).exp() * far } else { 0.0 };
                (crate::black_scholes::norm_cdf((g * t - d) / v) + tail).clamp(0.0, 1.0)
            })
        };
        Goals {
            target_before_floor: if theta.abs() < 1e-9 { -a.ln() / (b / a).ln() } else { (1.0 - pa) / (1.0 - pa * pb) },
            ever_to_floor: pa.min(1.0),
            target_in_time: reach(b.ln(), 1.0),
            floor_in_time: reach(-a.ln(), -1.0),
            half_edge: None,
            careful_fraction: 1.0 / (1.0 + 0.05f64.ln() / a.ln()),
            warning: (c > 1.0).then(|| "above full Kelly more risk lowers growth".into()),
        }
    };
    let s = time.map_or(1.0, |x| x.0);
    let mut out = at(c, s);
    if 2.0 * c < 2.0 {
        out.half_edge = Some(Box::new(at(2.0 * c, s / 2.0)));
    } else {
        out.warning = Some("with half the edge this size has no growth left: in time it loses everything".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_kelly_matches_closed_form() {
        let p = SizingParams::default();
        // s = 1: p = .75, f* = (.75·1.5 − .25)/1.5 = 0.58333, half = 0.29167
        assert!((kelly_fraction(1.0, None, &p) - 0.875 / 3.0).abs() < 1e-12);
        assert!((kelly_fraction(-1.0, Some(0.5), &p) - 0.875 / 6.0).abs() < 1e-12);
        assert_eq!(kelly_fraction(0.0, None, &p), 0.0);
        assert_eq!(kelly_fraction(f64::NAN, None, &p), 0.0);
        // Scores beyond 1 are clipped, not extrapolated.
        assert_eq!(kelly_fraction(5.0, None, &p), kelly_fraction(1.0, None, &p));
    }

    #[test]
    fn no_information_means_no_bet() {
        // Continuous at 0 and monotone: a tiny score gets a tiny bet.
        let p = SizingParams::default();
        assert!(kelly_fraction(1e-9, None, &p) < 1e-9);
        let fs: Vec<f64> = (0..=20)
            .map(|i| kelly_fraction(i as f64 / 20.0, None, &p))
            .collect();
        assert!(fs.windows(2).all(|w| w[1] >= w[0]));
        // Linear in s: at b = 1.5, f* = (2.5p − 1)/1.5 and p is linear, so f is too.
        assert!(
            (kelly_fraction(0.5, None, &p) - 0.5 * kelly_fraction(1.0, None, &p)).abs() < 1e-12
        );
    }

    #[test]
    fn size_turns_fraction_into_quantity() {
        let r = size(&SizeRequest {
            score: -1.0,
            nav: 10_000.0,
            price: 100.0,
            risk_weight: None,
            win_prob: None,
            round_trip_cost: None,
            risk_unit: None,
            params: SizingParams::default(),
        });
        assert_eq!(r.side.as_deref(), Some("sell"));
        assert!((r.notional - 10_000.0 * 0.875 / 3.0 * 0.2).abs() < 1e-9);
        assert!((r.quantity - r.notional / 100.0).abs() < 1e-12);
        assert!(size(&SizeRequest {
            score: 1.0,
            nav: 1e4,
            price: 0.0,
            risk_weight: None,
            win_prob: None,
            round_trip_cost: None,
            risk_unit: None,
            params: SizingParams::default()
        })
        .side
        .is_none());
    }

    #[test]
    fn calibrated_probability_sizes_by_kelly_and_zero_score_stays_flat() {
        let p = SizingParams::default();
        // p = 0.6, b = 1.5: f* = (0.9 − 0.4)/1.5 = 1/3; half-Kelly 1/6.
        let f = kelly_fraction_with(0.3, Some(0.6), None, &p);
        assert!((f - 1.0 / 6.0).abs() < 1e-15);
        assert_eq!(kelly_fraction_with(0.0, Some(0.9), None, &p), 0.0);
        assert_eq!(kelly_fraction_with(0.5, Some(f64::NAN), None, &p), 0.0);
        assert_eq!(
            kelly_fraction_with(0.5, None, None, &p),
            kelly_fraction(0.5, None, &p)
        );
    }

    #[test]
    fn breakeven_probability_is_exactly_zero_bet() {
        // Regression: p·b − (1 − p) gave 3.7e-17 at p = 0.4, b = 1.5.
        let p = SizingParams::default();
        assert_eq!(kelly_fraction_with(0.5, Some(0.4), None, &p), 0.0);
        for b in [0.5, 1.0, 1.5, 2.0, 3.0, 7.0] {
            let q = SizingParams {
                payoff_odds: b,
                ..SizingParams::default()
            };
            assert_eq!(
                kelly_fraction_with(1.0, Some(1.0 / (1.0 + b)), None, &q),
                0.0,
                "b={b}"
            );
        }
    }

    #[test]
    fn cost_moves_the_breakeven_and_zero_cost_changes_nothing() {
        let p = SizingParams::default();
        let b = p.payoff_odds;
        for &w in &[0.41, 0.5, 0.6, 0.75] {
            let plain = (w * (1.0 + b) - 1.0) / b;
            assert!((kelly_full_with_cost(w, b, 0.0) - plain.max(0.0)).abs() < 1e-15);
        }
        // Cost-adjusted breakeven p* = (1 + c)/(1 + b) is an exact zero bet.
        let c = 0.1;
        assert_eq!(kelly_full_with_cost((1.0 + c) / (1.0 + b), b, c), 0.0);
        // A cost at or above the win is never a bet.
        assert_eq!(kelly_full_with_cost(0.99, b, b), 0.0);
        // Costs only shrink a bet.
        assert!(kelly_full_with_cost(0.6, b, c) < kelly_full_with_cost(0.6, b, 0.0));
    }

    #[test]
    fn small_edge_is_no_bet_once_costs_are_charged() {
        let mut r = SizeRequest {
            score: 0.05,
            nav: 1e6,
            price: 100.0,
            risk_weight: None,
            win_prob: None,
            round_trip_cost: None,
            risk_unit: None,
            params: SizingParams::default(),
        };
        assert!(size(&r).quantity > 0.0);
        // 30 bps round trip against a 2%·√5 ≈ 4.47% loss unit: c ≈ 0.067. A 0.05
        // score maps to p = 0.4175, so p·(1 + b) = 1.044 < 1 + c: no edge left.
        r.round_trip_cost = Some(0.003);
        r.risk_unit = Some(0.02 * 5f64.sqrt());
        let s = size(&r);
        assert_eq!(s.quantity, 0.0);
        assert!(s.reason.contains("after costs"), "{}", s.reason);
        // A cost without its unit fails closed.
        r.risk_unit = None;
        assert_eq!(size(&r).quantity, 0.0);
    }

    #[test]
    fn what_a_size_implies() {
        let g = |c| goals(&GoalRequest { fraction: c, target: 2.0, floor: 0.5, sharpe: None, years: None }).unwrap();
        for (c, reach, ever) in [(1.0, 0.667, 0.5), (0.5, 0.889, 0.125), (0.25, 0.992, 0.0078)] {
            assert!((g(c).target_before_floor - reach).abs() < 5e-4 && (g(c).ever_to_floor - ever).abs() < 5e-5, "{c}");
        }
        let half = g(0.5).half_edge.unwrap();
        assert!((half.target_before_floor - g(1.0).target_before_floor).abs() < 1e-12); // half the edge at half Kelly is full Kelly
        assert!(g(1.5).warning.is_some() && g(0.5).warning.is_none() && g(1.0).half_edge.is_none());
        let careful = |floor| goals(&GoalRequest { fraction: 0.5, target: 2.0, floor, sharpe: None, years: None }).unwrap().careful_fraction;
        assert!((careful(0.8) - 0.07).abs() < 0.005 && (careful(0.5) - 0.19).abs() < 0.005);
        // Given for ever, the chance in time is the chance at all.
        let long = goals(&GoalRequest { fraction: 0.5, target: 2.0, floor: 0.5, sharpe: Some(1.0), years: Some(1e5) }).unwrap();
        assert!((long.floor_in_time.unwrap() - 0.125).abs() < 1e-6 && long.target_in_time.unwrap() > 0.999999);
        assert!(goals(&GoalRequest { fraction: 2.0, target: 2.0, floor: 0.5, sharpe: None, years: None }).is_err());
    }
}
