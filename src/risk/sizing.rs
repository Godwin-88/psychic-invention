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
    let full = (win * (1.0 + p.payoff_odds) - 1.0) / p.payoff_odds;
    let mut f = full.max(0.0) * p.kelly_multiplier;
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
    let f = kelly_fraction_with(req.score, req.win_prob, req.risk_weight, &req.params);
    if f <= 0.0 {
        return none("kelly fraction is zero");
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
}
