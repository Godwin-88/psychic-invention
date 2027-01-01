//! Transaction cost model: what one trade costs, as a fraction of its notional.
//!
//! Per side (entry or exit), as a fraction of notional:
//!
//!   cost = half-spread + impact + fees,   impact = k · σ_d · √(Q / ADV)
//!
//! - Half-spread: (ask − bid) / (2 · mid) from the quote; `default_half_spread_bps`
//!   when there is no two-sided quote.
//! - Impact: the square-root law (Torre 1997, BARRA Market Impact Model;
//!   Almgren, Thum, Hauptmann & Li 2005, "Direct estimation of equity market
//!   impact"; Bouchaud et al. 2018, *Trades, Quotes and Prices* ch. 12): cost
//!   grows with daily volatility σ_d and the square root of participation
//!   Q/ADV, with k of order 1. Without an ADV the participation is taken at
//!   `max_participation`, the worst the desk allows, so a missing ADV never
//!   makes a trade look cheaper.
//! - Fees: `fee_bps` per side.
//!
//! A round trip pays entry and exit: 2 · cost. A short also pays borrow,
//! `borrow_rate_annual · holding_days / 365` (calendar days, simple interest).
//! Everything is a pure function of its inputs; non-finite or non-positive
//! price or quantity is an error, never a NaN cost.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CostParams {
    /// Square-root impact coefficient k.
    pub impact_k: f64,
    /// Exchange / broker fees per side, bps of notional.
    pub fee_bps: f64,
    /// Half-spread used when there is no two-sided quote, bps.
    pub default_half_spread_bps: f64,
    /// Daily volatility used when none is supplied.
    pub default_daily_vol: f64,
    /// Participation Q/ADV assumed without an ADV, and the flag threshold.
    pub max_participation: f64,
    /// Annual borrow rate for shorts (general collateral ≈ 25 bps).
    pub borrow_rate_annual: f64,
}

impl Default for CostParams {
    fn default() -> Self {
        CostParams {
            impact_k: 1.0,
            fee_bps: 0.5,
            default_half_spread_bps: 5.0,
            default_daily_vol: 0.02,
            max_participation: 0.10,
            borrow_rate_annual: 0.0025,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostRequest {
    pub price: f64,
    pub quantity: f64,
    /// "buy" or "sell"; a sell to open pays borrow.
    #[serde(default = "default_side")]
    pub side: String,
    #[serde(default)]
    pub bid: Option<f64>,
    #[serde(default)]
    pub ask: Option<f64>,
    /// Average daily volume in units of the quantity.
    #[serde(default)]
    pub adv: Option<f64>,
    #[serde(default)]
    pub daily_vol: Option<f64>,
    /// Expected holding period for borrow, calendar days.
    #[serde(default)]
    pub holding_days: f64,
    /// True when the sell opens or adds to a short.
    #[serde(default)]
    pub opens_short: bool,
    #[serde(default)]
    pub params: CostParams,
}

fn default_side() -> String {
    "buy".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub half_spread: f64,
    pub impact: f64,
    pub fees: f64,
    /// half_spread + impact + fees: one side, fraction of notional.
    pub per_side: f64,
    pub borrow: f64,
    /// 2 · per_side + borrow, fraction of notional.
    pub round_trip: f64,
    /// round_trip · notional, account currency.
    pub round_trip_usd: f64,
    pub participation: f64,
    /// Participation above `max_participation`: the trade is too big for the
    /// market and the square-root law is being extrapolated.
    pub over_participation: bool,
    pub half_spread_from_quote: bool,
}

fn pos(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

pub fn estimate(r: &CostRequest) -> Result<Cost, String> {
    if !pos(r.price) {
        return Err("price must be positive and finite".into());
    }
    if !pos(r.quantity) {
        return Err("quantity must be positive and finite".into());
    }
    let p = &r.params;
    let (half_spread, from_quote) = match (r.bid, r.ask) {
        (Some(b), Some(a)) if pos(b) && pos(a) && a >= b => {
            let mid = 0.5 * (a + b);
            ((a - b) / (2.0 * mid), true)
        }
        (Some(b), Some(a)) if pos(b) && pos(a) => {
            return Err(format!("crossed quote: bid {b} > ask {a}"));
        }
        _ => (p.default_half_spread_bps.max(0.0) / 1e4, false),
    };
    let vol = r
        .daily_vol
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(p.default_daily_vol);
    let participation = match r.adv {
        Some(v) if pos(v) => r.quantity / v,
        _ => p.max_participation,
    };
    let impact = p.impact_k.max(0.0) * vol * participation.sqrt();
    let fees = p.fee_bps.max(0.0) / 1e4;
    let per_side = half_spread + impact + fees;
    let short = r.opens_short && r.side.eq_ignore_ascii_case("sell");
    let borrow = if short {
        p.borrow_rate_annual.max(0.0) * r.holding_days.max(0.0) / 365.0
    } else {
        0.0
    };
    let round_trip = 2.0 * per_side + borrow;
    Ok(Cost {
        half_spread,
        impact,
        fees,
        per_side,
        borrow,
        round_trip,
        round_trip_usd: round_trip * r.price * r.quantity,
        participation,
        over_participation: participation > p.max_participation,
        half_spread_from_quote: from_quote,
    })
}

/// An option trade: what it costs, also in points of volatility (GraphAlpha plan SR4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionCostRequest {
    pub bid: f64,
    pub ask: f64,
    /// $ per share for one point of volatility.
    pub vega: f64,
    /// Forecast yearly volatility, as a fraction.
    pub sigma: f64,
    /// One-way cost of trading the underlying when hedging, as a fraction.
    #[serde(default)]
    pub hedge_cost: f64,
    /// Years between hedges; 0 when the position is not hedged.
    #[serde(default)]
    pub hedge_every: f64,
    /// Short gamma: an option sold.
    pub sold: bool,
    /// Fee per contract and side, $.
    #[serde(default)]
    pub fee: f64,
    #[serde(default = "hundred")]
    pub multiplier: f64,
}

fn hundred() -> f64 {
    100.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionCost {
    /// Half the spread and the fee for one contract, one side, $.
    pub per_side_usd: f64,
    /// The same as a fraction of the midpoint.
    pub per_side: f64,
    /// Buying at the ask and selling at the bid, with both fees, $.
    pub round_trip_usd: f64,
    /// Volatility at which the hedged position earns nothing.
    pub breakeven_vol: f64,
    pub half_spread_points: f64,
    pub hedge_points: f64,
    pub total_points: f64,
}

/// Break-even volatility with hedging costs: σ̂ = σ√(1 ± (λ/σ)·√(8/(πΔt))), + short gamma, − long
/// (Leland 1985; Sinclair, *Volatility Trading*, ch. 6). No two-sided quote, no vega or no volatility
/// left after costs: an error, so no trade.
pub fn option_cost(r: &OptionCostRequest) -> Result<OptionCost, String> {
    if !(pos(r.bid) && pos(r.ask) && r.ask > r.bid) {
        return Err("an option needs a bid and a higher ask".into());
    }
    if !(pos(r.vega) && pos(r.sigma) && pos(r.multiplier)) {
        return Err("vega and volatility must be positive".into());
    }
    if !(r.hedge_cost.is_finite() && r.hedge_cost >= 0.0 && r.hedge_every.is_finite() && r.hedge_every >= 0.0 && r.fee.is_finite() && r.fee >= 0.0) {
        return Err("costs must not be negative".into());
    }
    let half = 0.5 * (r.ask - r.bid) + r.fee / r.multiplier;
    let breakeven = if r.hedge_every > 0.0 {
        let k = r.hedge_cost / r.sigma * (8.0 / (std::f64::consts::PI * r.hedge_every)).sqrt();
        let inner = if r.sold { 1.0 + k } else { 1.0 - k };
        if inner <= 0.0 {
            return Err("hedging costs more than the option can earn".into());
        }
        r.sigma * inner.sqrt()
    } else {
        r.sigma
    };
    let half_spread_points = half / r.vega;
    let hedge_points = 100.0 * (breakeven - r.sigma).abs();
    Ok(OptionCost {
        per_side_usd: half * r.multiplier,
        per_side: half / (0.5 * (r.bid + r.ask)),
        round_trip_usd: 2.0 * half * r.multiplier,
        breakeven_vol: breakeven,
        half_spread_points,
        hedge_points,
        total_points: half_spread_points + hedge_points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(q: f64, adv: Option<f64>) -> CostRequest {
        CostRequest {
            price: 100.0,
            quantity: q,
            side: "buy".into(),
            bid: Some(99.95),
            ask: Some(100.05),
            adv,
            daily_vol: Some(0.02),
            holding_days: 5.0,
            opens_short: false,
            params: CostParams::default(),
        }
    }

    #[test]
    fn square_root_law_quadruple_size_doubles_impact() {
        let a = estimate(&req(10_000.0, Some(1e6))).unwrap();
        let b = estimate(&req(40_000.0, Some(1e6))).unwrap();
        assert!((b.impact / a.impact - 2.0).abs() < 1e-12);
        // k·σ·√(1%) = 1 · 0.02 · 0.1 = 20 bps.
        assert!((a.impact - 0.002).abs() < 1e-15);
        // Half-spread from the quote: 0.10 / (2 · 100) = 5 bps.
        assert!((a.half_spread - 0.0005).abs() < 1e-15 && a.half_spread_from_quote);
        assert!((a.round_trip - 2.0 * (0.0005 + 0.002 + 0.00005)).abs() < 1e-15);
    }

    #[test]
    fn missing_adv_is_charged_at_the_worst_allowed_participation() {
        let known = estimate(&req(1_000.0, Some(1e6))).unwrap();
        let unknown = estimate(&req(1_000.0, None)).unwrap();
        assert!(unknown.impact > known.impact);
        assert_eq!(
            unknown.participation,
            CostParams::default().max_participation
        );
    }

    #[test]
    fn shorts_pay_borrow_and_crossed_or_bad_inputs_fail() {
        let mut r = req(100.0, Some(1e6));
        r.side = "sell".into();
        r.opens_short = true;
        r.holding_days = 365.0;
        let c = estimate(&r).unwrap();
        assert!((c.borrow - 0.0025).abs() < 1e-15);
        r.bid = Some(100.10);
        assert!(estimate(&r).is_err());
        assert!(estimate(&req(f64::NAN, None)).is_err());
        assert!(estimate(&req(0.0, None)).is_err());
    }

    fn opt() -> OptionCostRequest {
        OptionCostRequest { bid: 2.00, ask: 2.10, vega: 0.10, sigma: 0.15, hedge_cost: 5e-4, hedge_every: 1.0 / 252.0, sold: true, fee: 0.0, multiplier: 100.0 }
    }

    #[test]
    fn break_even_volatility_of_a_hedged_option() {
        // σ 15%, λ 5 bp: 15.62% short and 14.35% long, hedged daily; 15.28% and 14.71% weekly.
        for (days, sold, want) in [(1.0, true, 0.1562), (1.0, false, 0.1435), (5.0, true, 0.1528), (5.0, false, 0.1471)] {
            let c = option_cost(&OptionCostRequest { hedge_every: days / 252.0, sold, ..opt() }).unwrap();
            assert!((c.breakeven_vol - want).abs() < 6e-5, "{} {}", c.breakeven_vol, want);
        }
        assert!(option_cost(&OptionCostRequest { hedge_cost: 0.02, sold: false, ..opt() }).is_err());
    }

    #[test]
    fn an_option_round_trip_pays_the_spread() {
        let c = option_cost(&opt()).unwrap();
        assert!((c.round_trip_usd - 10.0).abs() < 1e-9 && (c.half_spread_points - 0.5).abs() < 1e-12);
        let c = option_cost(&OptionCostRequest { fee: 0.65, hedge_every: 0.0, ..opt() }).unwrap();
        assert!((c.round_trip_usd - 11.3).abs() < 1e-9 && c.hedge_points == 0.0);
        assert!(option_cost(&OptionCostRequest { bid: 0.0, ..opt() }).is_err());
        assert!(option_cost(&OptionCostRequest { vega: 0.0, ..opt() }).is_err());
    }
}
