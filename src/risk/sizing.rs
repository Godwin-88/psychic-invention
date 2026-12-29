//! Position sizing from a signal score: fractional Kelly with caps.
//!
//! A score s ∈ [-1, 1] maps to a win probability p = ½ + ¼·|s| at payoff odds
//! b. Full Kelly is f* = (p·b − (1 − p)) / b; the engine uses a fraction of it
//! (half by default), scaled by an optional risk weight, capped, and turned
//! into a notional of `nav · f · max_position_pct`.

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
}

impl Default for SizingParams {
    fn default() -> Self {
        SizingParams {
            payoff_odds: 1.5,
            kelly_multiplier: 0.5,
            max_fraction: 1.0,
            max_position_pct: 0.20,
            min_quantity: 1e-4,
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
    if !score.is_finite() || score == 0.0 || p.payoff_odds.is_nan() || p.payoff_odds <= 0.0 {
        return 0.0;
    }
    let s = score.abs().min(1.0);
    let win = 0.5 + 0.25 * s;
    let full = (win * p.payoff_odds - (1.0 - win)) / p.payoff_odds;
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
    let f = kelly_fraction(req.score, req.risk_weight, &req.params);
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
    fn size_turns_fraction_into_quantity() {
        let r = size(&SizeRequest {
            score: -1.0,
            nav: 10_000.0,
            price: 100.0,
            risk_weight: None,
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
            params: SizingParams::default()
        })
        .side
        .is_none());
    }
}
