//! Alpha layer: how signals become one score per instrument, how much each
//! source is trusted, how confident a score really is, and when a strategy has
//! earned more autonomy. Pure functions with a JSON interface, like `risk`, so
//! every decision can be stored and replayed.

pub mod calibration;
pub mod combine;
pub mod promotion;
pub mod selection;
pub mod skill;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::Deserialize;

fn parse<T: serde::de::DeserializeOwned>(what: &str, s: &str) -> PyResult<T> {
    serde_json::from_str(s).map_err(|e| PyValueError::new_err(format!("invalid {what}: {e}")))
}

fn dump<T: serde::Serialize>(v: &T) -> PyResult<String> {
    serde_json::to_string(v)
        .map_err(|e| PyValueError::new_err(format!("cannot serialise result: {e}")))
}

/// {"components": [{source, score, weight}]} → Combined
#[pyfunction]
pub fn alpha_combine_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        components: Vec<combine::Component>,
    }
    let r: R = parse("combine request", request)?;
    dump(&combine::combine(&r.components))
}

/// {"state": SkillState, "observations": [[x, y], ...], "half_life": h} → SkillState
#[pyfunction]
pub fn alpha_skill_update_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        #[serde(default)]
        state: skill::SkillState,
        observations: Vec<(f64, f64)>,
        half_life: f64,
    }
    let r: R = parse("skill update", request)?;
    let s = r
        .observations
        .iter()
        .fold(r.state, |s, (x, y)| skill::update(&s, *x, *y, r.half_life));
    dump(&s)
}

/// {"state": SkillState, "prior_ic": f, "prior_n": f} → Skill
#[pyfunction]
pub fn alpha_skill_posterior_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        #[serde(default)]
        state: skill::SkillState,
        prior_ic: f64,
        prior_n: f64,
    }
    let r: R = parse("skill posterior", request)?;
    dump(&skill::posterior(&r.state, r.prior_ic, r.prior_n))
}

/// {"buckets": [{wins, n}], "params": CalibParams, "scores": [s...]} → {curve, win_probs}
#[pyfunction]
pub fn alpha_calibrate_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        #[serde(default)]
        buckets: Vec<calibration::Bucket>,
        #[serde(default)]
        params: calibration::CalibParams,
        #[serde(default)]
        scores: Vec<f64>,
    }
    let r: R = parse("calibration request", request)?;
    let c = calibration::curve(&r.buckets, &r.params);
    let probs: Vec<f64> = r
        .scores
        .iter()
        .map(|s| calibration::win_prob(*s, &c, r.params.p_cap))
        .collect();
    dump(&serde_json::json!({"curve": c, "win_probs": probs}))
}

/// {"probs": [...], "outcomes": [bool...], "n_bins": k} → Metrics
#[pyfunction]
pub fn alpha_calibration_metrics_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        probs: Vec<f64>,
        outcomes: Vec<bool>,
        #[serde(default = "ten")]
        n_bins: usize,
    }
    fn ten() -> usize {
        10
    }
    let r: R = parse("calibration metrics", request)?;
    if r.probs.len() != r.outcomes.len() {
        return Err(PyValueError::new_err("probs and outcomes differ in length"));
    }
    dump(&calibration::metrics(&r.probs, &r.outcomes, r.n_bins))
}

/// Bucket index for a score, or None for a zero / non-finite score.
#[pyfunction]
pub fn alpha_bin_of(score: f64, n_bins: usize) -> Option<usize> {
    calibration::bin_of(score, n_bins)
}

/// {"returns": [...], "n_trials": N, "var_trials": V?} → {stats, psr, dsr, expected_max_sharpe, min_track_record}
#[pyfunction]
pub fn alpha_sharpe_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        returns: Vec<f64>,
        #[serde(default = "one")]
        n_trials: usize,
        #[serde(default)]
        var_trials: Option<f64>,
        #[serde(default = "conf")]
        confidence: f64,
    }
    fn one() -> usize {
        1
    }
    fn conf() -> f64 {
        0.95
    }
    let r: R = parse("sharpe request", request)?;
    let Some(s) = selection::sharpe_stats(&r.returns) else {
        return dump(
            &serde_json::json!({"stats": null, "reason": "fewer than 3 returns or zero dispersion"}),
        );
    };
    let (d, emax) = selection::dsr(&s, r.n_trials.max(1), r.var_trials);
    let trl = selection::min_track_record(&s, emax, r.confidence);
    dump(&serde_json::json!({
        "stats": s,
        "psr": selection::psr(s.sharpe, 0.0, s.n, s.skew, s.kurtosis),
        "dsr": d,
        "expected_max_sharpe": emax,
        "min_track_record": if trl.is_finite() { Some(trl) } else { None },
    }))
}

/// {"n", "k", "label_horizon", "embargo_pct"} → [Fold]
#[pyfunction]
pub fn alpha_purged_kfold_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        n: usize,
        k: usize,
        #[serde(default)]
        label_horizon: usize,
        #[serde(default)]
        embargo_pct: f64,
    }
    let r: R = parse("purged k-fold request", request)?;
    dump(&selection::purged_kfold(
        r.n,
        r.k,
        r.label_horizon,
        r.embargo_pct,
    ))
}

/// PromotionRequest → PromotionDecision
#[pyfunction]
pub fn alpha_promotion_json(request: &str) -> PyResult<String> {
    let r: promotion::PromotionRequest = parse("promotion request", request)?;
    dump(&promotion::decide(&r))
}
