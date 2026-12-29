//! Reconciliation: compare the internal ledger with the broker's positions.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconRequest {
    /// Signed quantity per symbol in the internal ledger.
    pub ledger: BTreeMap<String, f64>,
    /// Signed quantity per symbol at the broker.
    pub broker: BTreeMap<String, f64>,
    /// Absolute quantity difference tolerated (rounding of fractional shares).
    #[serde(default = "default_abs_tol")]
    pub abs_tolerance: f64,
    /// Relative difference tolerated, as a fraction of the larger |quantity|.
    #[serde(default)]
    pub rel_tolerance: f64,
}

fn default_abs_tol() -> f64 {
    1e-6
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconBreak {
    pub symbol: String,
    pub ledger_qty: f64,
    pub broker_qty: f64,
    pub difference: f64,
    /// `missing_at_broker`, `missing_in_ledger` or `quantity_mismatch`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconResult {
    pub ok: bool,
    pub checked: usize,
    pub breaks: Vec<ReconBreak>,
}

pub fn reconcile(req: &ReconRequest) -> ReconResult {
    let symbols: BTreeSet<&String> = req.ledger.keys().chain(req.broker.keys()).collect();
    let mut breaks = Vec::new();
    for s in &symbols {
        let l = req.ledger.get(*s).copied().unwrap_or(0.0);
        let b = req.broker.get(*s).copied().unwrap_or(0.0);
        let diff = b - l;
        let tol = req
            .abs_tolerance
            .max(req.rel_tolerance * l.abs().max(b.abs()));
        let bad = !diff.is_finite() || diff.abs() > tol;
        if bad {
            let kind = if b.abs() <= req.abs_tolerance {
                "missing_at_broker"
            } else if l.abs() <= req.abs_tolerance {
                "missing_in_ledger"
            } else {
                "quantity_mismatch"
            };
            breaks.push(ReconBreak {
                symbol: (*s).clone(),
                ledger_qty: l,
                broker_qty: b,
                difference: diff,
                kind: kind.into(),
            });
        }
    }
    ReconResult {
        ok: breaks.is_empty(),
        checked: symbols.len(),
        breaks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(xs: &[(&str, f64)]) -> BTreeMap<String, f64> {
        xs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn classifies_breaks() {
        let r = reconcile(&ReconRequest {
            ledger: m(&[("AAPL", 10.0), ("SPY", 5.0), ("QQQ", 1.0)]),
            broker: m(&[("AAPL", 10.0000001), ("SPY", 4.0), ("TSLA", 3.0)]),
            abs_tolerance: 1e-6,
            rel_tolerance: 0.0,
        });
        assert!(!r.ok);
        assert_eq!(r.checked, 4);
        let kinds: Vec<(&str, &str)> = r
            .breaks
            .iter()
            .map(|b| (b.symbol.as_str(), b.kind.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("QQQ", "missing_at_broker"),
                ("SPY", "quantity_mismatch"),
                ("TSLA", "missing_in_ledger")
            ]
        );
    }

    #[test]
    fn relative_tolerance() {
        let r = reconcile(&ReconRequest {
            ledger: m(&[("BTC", 1.0)]),
            broker: m(&[("BTC", 0.999)]),
            abs_tolerance: 1e-6,
            rel_tolerance: 0.002,
        });
        assert!(r.ok);
    }
}
