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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvenSource {
    pub source: String,
    /// Forecast in standard deviations of its own past forecasts.
    pub z: f64,
    /// Proven information coefficient (`edge::skill_weight`); 0: unproven, and left out.
    pub ic: f64,
    /// Effective number of independent results behind it.
    pub n: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeighRequest {
    pub sources: Vec<ProvenSource>,
    /// Correlation of the sources' forecasts, and the days each pair shares; both may be left out.
    #[serde(default)]
    pub correlation: Option<Vec<Vec<f64>>>,
    #[serde(default)]
    pub shared_days: f64,
    /// The edge at these weights (≥ 0, one for each source) in place of the best ones; a skill may then be below 0.
    #[serde(default)]
    pub weights: Option<Vec<f64>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Weighed {
    pub sources: Vec<String>,
    /// Σ|w| = 1
    pub weights: Vec<f64>,
    /// Combined forecast in standard deviations.
    pub z: f64,
    /// Information coefficient of the combination.
    pub ic: f64,
    /// Expected result in standard deviations of the outcome: ic·z.
    pub edge: f64,
    pub win_prob: f64,
}

/// Correlation assumed between two sources that were never measured together.
const ALIKE: f64 = 0.9;
/// Shared days at which a measured correlation counts half.
const SHARED: f64 = 250.0;
/// Independent results at which the best weights count half against equal ones (Diebold 2017 ch. 12).
const EQUAL: f64 = 1000.0;

/// Weights of proven sources (plan DR6, FR3). With standardised forecasts z, skills IC and correlation R the best linear
/// combination is w ∝ R⁻¹·IC (Grinold & Kahn ch. 11; Downey ch. 6: independent evidence multiplies odds). R moves towards
/// .9 between all until it is measured, and w moves towards equal weights, k = 1000/(1000 + n) with n the least tested
/// source, since the best weights must be estimated too. For any weights the combination s = wᵀz/√(wᵀRw) has skill
/// c = wᵀIC/√(wᵀRw), edge e = c·s and P(win) = Φ(e/√(1 − c²)); at the best weights that is ICᵀR⁻¹z.
pub fn weigh(r: &WeighRequest) -> Result<Weighed, String> {
    let k = r.sources.len();
    if r.sources.iter().any(|s| !(s.z.is_finite() && s.ic.abs() < 1.0 && s.n.is_finite() && s.n >= 0.0)) || !(r.shared_days.is_finite() && r.shared_days >= 0.0) {
        return Err("a source needs a forecast, a skill below 1 and its number of results".into());
    }
    if r.correlation.as_ref().is_some_and(|m| m.len() != k || m.iter().any(|x| x.len() != k || x.iter().any(|v| !(v.abs() <= 1.0 + 1e-9)))) {
        return Err("the correlation matrix does not fit the sources".into());
    }
    if r.weights.as_ref().is_some_and(|w| w.len() != k || w.iter().any(|x| !(x.is_finite() && *x >= 0.0))) {
        return Err("each source needs one weight of 0 or more".into());
    }
    let on: Vec<usize> = (0..k).filter(|i| r.weights.as_ref().map_or(r.sources[*i].ic > 0.0, |w| w[*i] > 0.0)).collect();
    let n = on.len();
    if n == 0 {
        return Ok(Weighed { sources: vec![], weights: vec![], z: 0.0, ic: 0.0, edge: 0.0, win_prob: 0.5 });
    }
    let ic: Vec<f64> = on.iter().map(|i| r.sources[*i].ic).collect();
    let alike = |i: usize, j: usize| if i == j { 1.0 } else { ALIKE };
    let build = |known: f64| -> Vec<Vec<f64>> {
        (0..n).map(|i| (0..n).map(|j| {
            let m = r.correlation.as_ref().map_or(alike(i, j), |m| if i == j { 1.0 } else { 0.5 * (m[on[i]][on[j]] + m[on[j]][on[i]]) });
            known * m + (1.0 - known) * alike(i, j)
        }).collect()).collect()
    };
    let mut m = build(r.shared_days / (r.shared_days + SHARED));
    if !crate::risk::stats::min_eigenvalue(&m).is_ok_and(|e| e > 1e-6) {
        m = build(0.0);
    }
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let l = crate::risk::portfolio::cholesky(&m)?;
    let mut w = ic.clone(); // R⁻¹·IC by two triangular solves
    for i in 0..n {
        w[i] = (w[i] - dot(&l[i][..i], &w[..i])) / l[i][i];
    }
    for i in (0..n).rev() {
        w[i] = (w[i] - (i + 1..n).map(|j| l[j][i] * w[j]).sum::<f64>()) / l[i][i];
    }
    let size: f64 = w.iter().map(|x| x.abs()).sum();
    let least = on.iter().map(|i| r.sources[*i].n).fold(f64::INFINITY, f64::min);
    let even = EQUAL / (EQUAL + least);
    w.iter_mut().for_each(|x| *x = (1.0 - even) * *x / size + even / n as f64);
    if let Some(given) = &r.weights {
        w = on.iter().map(|i| given[*i]).collect();
    }
    let size: f64 = w.iter().map(|x| x.abs()).sum();
    w.iter_mut().for_each(|x| *x /= size);
    let sd = m.iter().zip(&w).map(|(row, x)| x * dot(row, &w)).sum::<f64>().sqrt();
    let (skill, z) = (dot(&w, &ic) / sd, on.iter().zip(&w).map(|(i, x)| x * r.sources[*i].z).sum::<f64>() / sd);
    if skill.abs() >= 1.0 {
        return Err("the combined skill is not below 1: the correlations cannot be right".into());
    }
    let edge = skill * z;
    Ok(Weighed { sources: on.iter().map(|i| r.sources[*i].source.clone()).collect(), weights: w, z, ic: skill, edge, win_prob: crate::black_scholes::norm_cdf(edge / (1.0 - skill * skill).sqrt()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proven(rho: f64, k: usize, days: f64, n: f64) -> Weighed {
        let sources = (0..k).map(|i| ProvenSource { source: format!("s{i}"), z: 1.0, ic: 0.05, n }).collect();
        let correlation = Some((0..k).map(|i| (0..k).map(|j| if i == j { 1.0 } else { rho }).collect()).collect());
        weigh(&WeighRequest { sources, correlation, shared_days: days, weights: None }).unwrap()
    }

    #[test]
    fn independent_evidence_adds_and_repeated_evidence_does_not() {
        // Plan DR6: one source .520, three independent .560, three at .9 .521.
        let p = |rho, k| proven(rho, k, 1e12, 1e12).win_prob;
        assert!((p(0.0, 1) - 0.520).abs() < 5e-4 && (p(0.0, 3) - 0.560).abs() < 5e-4 && (p(0.9, 3) - 0.521).abs() < 5e-4);
        assert!((p(1.0, 2) - p(0.0, 1)).abs() < 1.5e-3); // the same source twice
        assert!((proven(0.0, 3, 0.0, 1e12).win_prob - 0.521).abs() < 5e-4); // never measured together: taken as alike
    }

    #[test]
    fn at_given_weights_copies_add_nothing_and_opposition_counts() {
        let edge = |rho: f64, z: [f64; 2], w: [f64; 2]| {
            let sources = z.iter().map(|z| ProvenSource { source: "s".into(), z: *z, ic: 0.1, n: 100.0 }).collect();
            weigh(&WeighRequest { sources, correlation: Some(vec![vec![1.0, rho], vec![rho, 1.0]]), shared_days: 1e12, weights: Some(w.to_vec()) }).unwrap().edge
        };
        assert!((edge(0.0, [1.0, 1.0], [0.5, 0.5]) - 0.2).abs() < 1e-9); // ICᵀR⁻¹z = .1 + .1
        assert!((edge(0.999, [1.0, 1.0], [0.5, 0.5]) - 0.1).abs() < 1e-3);
        assert!(edge(0.0, [1.0, -1.0], [0.5, 0.5]).abs() < 1e-12 && (edge(0.0, [1.0, -1.0], [1.0, 0.0]) - 0.1).abs() < 1e-12);
    }

    #[test]
    fn little_evidence_means_equal_weights_and_no_proof_no_bet() {
        let s = |ic: f64, n: f64| ProvenSource { source: "s".into(), z: 1.0, ic, n };
        let at = |n| weigh(&WeighRequest { sources: vec![s(0.06, n), s(0.02, n)], correlation: Some(vec![vec![1.0, 0.0], vec![0.0, 1.0]]), shared_days: 1e12, weights: None }).unwrap().weights[0];
        assert!((at(0.0) - 0.5).abs() < 1e-12 && (at(1000.0) - 0.625).abs() < 1e-9 && (at(1e12) - 0.75).abs() < 1e-6);
        let none = weigh(&WeighRequest { sources: vec![s(0.0, 500.0)], correlation: None, shared_days: 0.0, weights: None }).unwrap();
        assert!(none.edge == 0.0 && none.win_prob == 0.5 && none.weights.is_empty());
        assert!(weigh(&WeighRequest { sources: vec![s(f64::NAN, 1.0)], correlation: None, shared_days: 0.0, weights: None }).is_err());
    }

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
