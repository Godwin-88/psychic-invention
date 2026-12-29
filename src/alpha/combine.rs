//! Forecast combination: one score per instrument from many sources.
//!
//! Bates & Granger (1969), "The Combination of Forecasts"; Grinold & Kahn,
//! *Active Portfolio Management* ch. 10 ("forecasting rule of thumb": a
//! forecast's weight is proportional to its information coefficient). Each
//! source s gives a score z_s ∈ [−1, 1] and a non-negative weight w_s (its
//! measured skill, see `skill`). The combined score is the weighted mean
//!
//!   z = Σ w_s z_s / Σ w_s,
//!
//! and the agreement is a = |Σ w_s z_s| / Σ w_s |z_s| ∈ [0, 1]: 1 when every
//! weighted source points the same way, 0 when they cancel. Properties
//! (tested): a single source returns itself; equal and opposite sources give
//! z = 0, so no bet; scaling every weight leaves z unchanged; |z| ≤ max |z_s|.
//! Sources with zero or non-finite weight or score carry no information and
//! are dropped, so an all-unproven set of sources gives z = 0.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Component {
    pub source: String,
    pub score: f64,
    pub weight: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contribution {
    pub source: String,
    pub score: f64,
    pub weight: f64,
    /// Share of the combined score: w_s z_s / Σ w.
    pub contribution: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Combined {
    pub score: f64,
    pub agreement: f64,
    pub gross_weight: f64,
    pub n_sources: usize,
    pub contributions: Vec<Contribution>,
    pub dropped: Vec<String>,
    pub reason: String,
}

pub fn combine(components: &[Component]) -> Combined {
    let mut used = Vec::new();
    let mut dropped = Vec::new();
    for c in components {
        if c.score.is_finite() && c.weight.is_finite() && c.weight > 0.0 && c.score != 0.0 {
            used.push((c.source.clone(), c.score.clamp(-1.0, 1.0), c.weight));
        } else {
            dropped.push(c.source.clone());
        }
    }
    let w: f64 = used.iter().map(|u| u.2).sum();
    if used.is_empty() || w <= 0.0 {
        return Combined {
            score: 0.0,
            agreement: 0.0,
            gross_weight: 0.0,
            n_sources: 0,
            contributions: vec![],
            dropped,
            reason: "no source with positive weight and a non-zero score".into(),
        };
    }
    let net: f64 = used.iter().map(|u| u.1 * u.2).sum();
    let gross: f64 = used.iter().map(|u| u.1.abs() * u.2).sum();
    let score = (net / w).clamp(-1.0, 1.0);
    let agreement = if gross > 0.0 {
        (net.abs() / gross).min(1.0)
    } else {
        0.0
    };
    let contributions = used
        .iter()
        .map(|(s, z, wt)| Contribution {
            source: s.clone(),
            score: *z,
            weight: *wt,
            contribution: z * wt / w,
        })
        .collect::<Vec<_>>();
    Combined {
        score,
        agreement,
        gross_weight: w,
        n_sources: contributions.len(),
        reason: format!(
            "{} source(s), agreement {:.2}",
            contributions.len(),
            agreement
        ),
        contributions,
        dropped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str, z: f64, w: f64) -> Component {
        Component {
            source: s.into(),
            score: z,
            weight: w,
        }
    }

    #[test]
    fn single_source_is_itself() {
        let r = combine(&[c("a", 0.4, 0.07)]);
        assert!((r.score - 0.4).abs() < 1e-15);
        assert_eq!(r.agreement, 1.0);
    }

    #[test]
    fn equal_and_opposite_cancel_to_no_bet() {
        let r = combine(&[c("a", 0.6, 0.05), c("b", -0.6, 0.05)]);
        assert_eq!(r.score, 0.0);
        assert_eq!(r.agreement, 0.0);
    }

    #[test]
    fn scale_invariant_in_weights_and_bounded() {
        let a = combine(&[c("a", 0.9, 1.0), c("b", -0.2, 3.0), c("c", 0.5, 2.0)]);
        let b = combine(&[c("a", 0.9, 10.0), c("b", -0.2, 30.0), c("c", 0.5, 20.0)]);
        assert!((a.score - b.score).abs() < 1e-15);
        assert!(a.score.abs() <= 0.9);
        let sum: f64 = a.contributions.iter().map(|x| x.contribution).sum();
        assert!((sum - a.score).abs() < 1e-15);
    }

    #[test]
    fn unproven_sources_carry_no_information() {
        let r = combine(&[c("llm", 0.9, 0.0), c("nan", f64::NAN, 1.0)]);
        assert_eq!(r.score, 0.0);
        assert_eq!(r.dropped, vec!["llm".to_string(), "nan".to_string()]);
    }
}
