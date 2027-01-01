//! What a decision was worth, in dollars: the change in net value after its cost, less (γ/2)·change².
//!
//! Sutton & Barto, *Reinforcement Learning*, § 3.2: the reward says what we want, never how to get it, so there is no
//! bonus for activity, forecasts or "good behaviour". γ = 10/equity, as in the hedging rule (Sinclair ch. 4; half
//! Kelly would be 2/equity). The rewards of a history add to its profit less the penalty, to the cent.

use serde::Serialize;

pub const RISK_AVERSION: f64 = 10.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rewards {
    pub rewards: Vec<f64>,
    pub total: f64,
    pub profit: f64,
    pub penalty: f64,
}

/// `changes`: change in net value over each step before costs; `costs` ≥ 0 of the step's own trades.
pub fn rewards(changes: &[f64], costs: &[f64], equity: f64, risk_aversion: f64) -> Result<Rewards, String> {
    if changes.len() != costs.len() || changes.iter().any(|x| !x.is_finite()) || costs.iter().any(|c| !(c.is_finite() && *c >= 0.0)) {
        return Err("each step needs its change and its cost (not negative)".into());
    }
    if !(equity.is_finite() && equity > 0.0 && risk_aversion.is_finite() && risk_aversion >= 0.0) {
        return Err("equity must be positive and risk aversion not negative".into());
    }
    let g = risk_aversion / equity;
    let net: Vec<f64> = changes.iter().zip(costs).map(|(d, c)| d - c).collect();
    let rewards: Vec<f64> = net.iter().map(|x| x - 0.5 * g * x * x).collect();
    Ok(Rewards { total: rewards.iter().sum(), profit: net.iter().sum(), penalty: net.iter().map(|x| 0.5 * g * x * x).sum(), rewards })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewards_add_to_the_profit_less_the_penalty() {
        let r = rewards(&[100.0, -50.0, 0.0], &[1.0, 0.0, 2.5], 10_000.0, 10.0).unwrap();
        assert!((r.profit - 46.5).abs() < 1e-12);
        assert!((r.penalty - 0.0005 * (99.0f64.powi(2) + 2500.0 + 6.25)).abs() < 1e-12);
        assert!((r.total - (r.profit - r.penalty)).abs() < 1e-12);
        assert_eq!(rewards(&[0.0], &[0.0], 1.0, 10.0).unwrap().total, 0.0, "doing nothing earns nothing");
        assert!(rewards(&[1.0], &[-1.0], 1.0, 10.0).is_err() && rewards(&[1.0], &[], 1.0, 10.0).is_err());
        assert!(rewards(&[1.0], &[0.0], 0.0, 10.0).is_err());
    }
}
