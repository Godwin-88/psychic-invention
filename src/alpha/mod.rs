//! Alpha layer: how signals become one score per instrument, how much each
//! source is trusted, how confident a score really is, and when a strategy has
//! earned more autonomy. Pure functions with a JSON interface, like `risk`, so
//! every decision can be stored and replayed.

pub mod admission;
pub mod behaviour;
pub mod calibration;
pub mod combine;
pub mod counts;
pub mod edge;
pub mod evidence;
pub mod ols;
pub mod promotion;
pub mod record;
pub mod scorecard;
pub mod search;
pub mod selection;
pub mod skill;
pub mod smooth;
pub mod tail;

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

/// {"returns": [...]} → {applies, imagined_loss, plug_in_mean} (see `tail`)
#[pyfunction]
pub fn alpha_rare_loss_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Req {
        returns: Vec<f64>,
    }
    let r: Req = parse("rare-loss request", request)?;
    dump(&serde_json::json!({
        "applies": tail::rare_losses(&r.returns),
        "imagined_loss": tail::imagined_loss(&r.returns, None),
        "plug_in_mean": tail::plug_in_mean(&r.returns),
    }))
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

/// Weights of proven sources and the edge of their combination. JSON in, JSON out.
#[pyfunction]
pub fn alpha_weigh_json(request: &str) -> PyResult<String> {
    dump(&combine::weigh(&parse("weigh request", request)?).map_err(PyValueError::new_err)?)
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

/// {"returns", "periods_per_year"} → Record: performance with its error
#[pyfunction]
pub fn alpha_record_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        returns: Vec<f64>,
        periods_per_year: f64,
    }
    let r: R = parse("record request", request)?;
    dump(&record::figures(&r.returns, r.periods_per_year).map_err(PyValueError::new_err)?)
}

/// SearchRequest → SearchResult
#[pyfunction]
pub fn alpha_search_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: search::SearchRequest = parse("search request", request)?;
    dump(&py.allow_threads(|| search::judge(&r)).map_err(PyValueError::new_err)?)
}

/// Before a search: {"trials", "years", "target"?, "params", "independent"} → {luck, years_needed, refused}
#[pyfunction]
pub fn alpha_search_allowed_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        trials: usize,
        years: f64,
        #[serde(default)]
        target: Option<f64>,
        #[serde(default)]
        params: usize,
        #[serde(default)]
        independent: f64,
    }
    let r: R = parse("search plan", request)?;
    let refused = search::allowed(r.trials, r.years, r.target, r.params, r.independent).map_err(PyValueError::new_err)?;
    dump(&serde_json::json!({
        "luck": search::luck(r.trials, r.years).map_err(PyValueError::new_err)?,
        "years_needed": search::years_needed(r.trials, search::MAX_LUCK),
        "refused": refused,
    }))
}

/// PromotionRequest → PromotionDecision
#[pyfunction]
pub fn alpha_promotion_json(request: &str) -> PyResult<String> {
    let r: promotion::PromotionRequest = parse("promotion request", request)?;
    dump(&promotion::decide(&r))
}

#[derive(Deserialize)]
struct EvidenceReq {
    observations: Vec<evidence::Obs>,
    as_of: i64,
    half_life: f64,
    horizon: u32,
}

/// {"observations": [{session, ticker, x, y, sigma?}], as_of, half_life, horizon}
/// → {"information": Evidence, "timing": Evidence}
#[pyfunction]
pub fn alpha_evidence_json(request: &str) -> PyResult<String> {
    let r: EvidenceReq = parse("evidence request", request)?;
    let info = evidence::information(&r.observations, r.as_of, r.half_life, r.horizon)
        .map_err(PyValueError::new_err)?;
    let timing = evidence::timing(&r.observations, r.as_of, r.half_life, r.horizon)
        .map_err(PyValueError::new_err)?;
    dump(&serde_json::json!({"information": info, "timing": timing}))
}

/// Skill of what the controls leave of a score. {"observations", "controls": [[...]], as_of, half_life, horizon} → Evidence
#[pyfunction]
pub fn alpha_remainder_json(py: Python<'_>, request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        observations: Vec<evidence::Obs>,
        controls: Vec<Vec<f64>>,
        as_of: i64,
        half_life: f64,
        horizon: u32,
    }
    let r: R = parse("remainder request", request)?;
    dump(&py.allow_threads(|| evidence::remainder(&r.observations, &r.controls, r.as_of, r.half_life, r.horizon)).map_err(PyValueError::new_err)?)
}

/// (correlation, lower limit, upper limit), or None under 60 pairs.
#[pyfunction]
pub fn alpha_alike(a: Vec<f64>, b: Vec<f64>) -> Option<(f64, f64, f64)> {
    evidence::alike(&a, &b)
}

/// Independent results a year of `names` names a day, held `horizon` sessions, with a mean correlation `rho`.
#[pyfunction]
pub fn alpha_breadth(names: f64, rho: f64, horizon: f64) -> f64 {
    evidence::breadth(names, rho, horizon)
}

/// Sessions until a record that fades is worth `needed` independent results; None when it never is.
#[pyfunction]
pub fn alpha_sessions_until(needed: f64, rate: f64, half_life: f64) -> Option<f64> {
    evidence::sessions_until(needed, rate, half_life)
}

/// Independent results needed before a skill of `ic` is believed.
#[pyfunction]
pub fn alpha_needed(ic: f64, prior_n: f64, level: f64) -> Option<f64> {
    evidence::needed(ic, prior_n, level)
}

/// Report card of a forecast of a value. JSON in, JSON out.
#[pyfunction]
pub fn alpha_point_card_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: scorecard::PointRequest = parse("report card request", request)?;
    dump(&py.allow_threads(|| scorecard::point(&r)).map_err(PyValueError::new_err)?)
}

/// Report card of a forecast of a distribution. JSON in, JSON out.
#[pyfunction]
pub fn alpha_share_card_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: scorecard::ShareRequest = parse("report card request", request)?;
    dump(&py.allow_threads(|| scorecard::shares(&r)).map_err(PyValueError::new_err)?)
}

/// Are two series of losses different on average? {"difference", "t", "p"}, or null when they are equal throughout.
#[pyfunction]
pub fn alpha_compare_losses_json(first: Vec<f64>, second: Vec<f64>, horizon: usize) -> PyResult<String> {
    dump(&scorecard::diebold_mariano(&first, &second, horizon).map_err(PyValueError::new_err)?)
}

/// Does a source beat always up, the same as last time and the base rate? JSON in, JSON out.
#[pyfunction]
pub fn alpha_direction_json(request: &str) -> PyResult<String> {
    dump(&admission::direction(&parse("direction request", request)?).map_err(PyValueError::new_err)?)
}

/// May a model record forecasts? JSON in, JSON out.
#[pyfunction]
pub fn alpha_model_card_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: admission::ModelRequest = parse("model card request", request)?;
    dump(&py.allow_threads(|| admission::model(&r)).map_err(PyValueError::new_err)?)
}

/// How slowly should a source be traded? JSON in, JSON out.
#[pyfunction]
pub fn alpha_speed_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: smooth::Request = parse("speed request", request)?;
    dump(&py.allow_threads(|| smooth::choose(&r)).map_err(PyValueError::new_err)?)
}

/// Reversal, momentum and jump of each name and day, on returns less market and sector. JSON in, JSON out.
#[pyfunction]
pub fn alpha_behaviour_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: behaviour::Request = parse("price signal request", request)?;
    dump(&py.allow_threads(|| behaviour::panel(&r)).map_err(PyValueError::new_err)?)
}

/// Mean correlation of series[name][day].
#[pyfunction]
pub fn alpha_mean_correlation(py: Python<'_>, series: Vec<Vec<f64>>) -> PyResult<f64> {
    py.allow_threads(|| behaviour::mean_correlation(&series)).map_err(PyValueError::new_err)
}

/// How unusual is today's number of articles? JSON in; null under 8 weeks of record.
#[pyfunction]
pub fn alpha_surprise_json(request: &str) -> PyResult<String> {
    dump(&counts::surprise(&parse("count request", request)?).map_err(PyValueError::new_err)?)
}

/// Least squares: one coefficient for each column of `rows`.
#[pyfunction]
pub fn alpha_fit(py: Python<'_>, rows: Vec<Vec<f64>>, y: Vec<f64>) -> PyResult<Vec<f64>> {
    py.allow_threads(|| ols::fit(&rows, &y)).map_err(PyValueError::new_err)
}

/// {"ic", "n", "prior_ic", "prior_n", "min_prob"} → SkillWeight
#[pyfunction]
pub fn alpha_skill_weight_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct R {
        ic: f64,
        n: f64,
        prior_ic: f64,
        prior_n: f64,
        min_prob: f64,
    }
    let r: R = parse("skill weight", request)?;
    dump(
        &edge::skill_weight(r.ic, r.n, r.prior_ic, r.prior_n, r.min_prob)
            .map_err(PyValueError::new_err)?,
    )
}

/// EdgeRequest → Edge
#[pyfunction]
pub fn alpha_edge_json(request: &str) -> PyResult<String> {
    let r: edge::EdgeRequest = parse("edge request", request)?;
    dump(&edge::decide(&r))
}

/// Chance of at least one run of `k` successes in `n` trials of chance `p`
#[pyfunction]
pub fn alpha_run_chance(n: usize, k: usize, p: f64) -> PyResult<f64> {
    record::run_chance(n, k, p).map_err(PyValueError::new_err)
}
