//! Promotion of a strategy between shadow → paper → live: a pure, replayable
//! decision from the strategy's realised signal returns.
//!
//! Gates (López de Prado, AFML ch. 14; Bailey & López de Prado 2014):
//! - to `paper`: at least `min_obs_paper` resolved signals and PSR(0) ≥ `min_psr_paper`;
//! - to `live`: at least `min_obs_live` signals, DSR ≥ `min_dsr` given every
//!   trial ever run (the hypothesis log's count), at least `min_fold_positive`
//!   of purged k-fold test blocks with positive mean, and the observed track
//!   record at least the minimum track record length at `min_dsr` confidence.
//!
//! Demotion (to a lower status) is always approved: it only reduces risk.
//! Missing or non-finite data rejects (fail closed).

use super::selection::{dsr, min_track_record, psr, purged_kfold, sharpe_stats};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromotionThresholds {
    pub min_obs_paper: usize,
    pub min_psr_paper: f64,
    pub min_obs_live: usize,
    pub min_dsr: f64,
    pub k_folds: usize,
    pub label_horizon: usize,
    pub embargo_pct: f64,
    pub min_fold_positive: f64,
}

impl Default for PromotionThresholds {
    fn default() -> Self {
        PromotionThresholds {
            min_obs_paper: 30,
            min_psr_paper: 0.90,
            min_obs_live: 60,
            min_dsr: 0.95,
            k_folds: 5,
            label_horizon: 5,
            embargo_pct: 0.01,
            min_fold_positive: 0.6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromotionRequest {
    pub strategy: String,
    pub current: String,
    pub requested: String,
    pub returns: Vec<f64>,
    pub n_trials: usize,
    #[serde(default)]
    pub var_trials: Option<f64>,
    #[serde(default)]
    pub thresholds: PromotionThresholds,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub passed: bool,
    pub value: f64,
    pub limit: f64,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromotionDecision {
    pub strategy: String,
    pub current: String,
    pub requested: String,
    pub approved: bool,
    pub reason: String,
    pub checks: Vec<Check>,
    pub sharpe: Option<f64>,
    pub psr: Option<f64>,
    pub dsr: Option<f64>,
    pub expected_max_sharpe: Option<f64>,
    pub min_track_record: Option<f64>,
}

pub fn rank(status: &str) -> Option<u8> {
    match status {
        "shadow" => Some(0),
        "paper" => Some(1),
        "live" => Some(2),
        _ => None,
    }
}

fn check(name: &str, passed: bool, value: f64, limit: f64, detail: String) -> Check {
    Check {
        name: name.into(),
        passed,
        value,
        limit,
        detail,
    }
}

pub fn decide(req: &PromotionRequest) -> PromotionDecision {
    let t = &req.thresholds;
    let mut d = PromotionDecision {
        strategy: req.strategy.clone(),
        current: req.current.clone(),
        requested: req.requested.clone(),
        approved: false,
        reason: String::new(),
        checks: vec![],
        sharpe: None,
        psr: None,
        dsr: None,
        expected_max_sharpe: None,
        min_track_record: None,
    };
    let (Some(cur), Some(want)) = (rank(&req.current), rank(&req.requested)) else {
        d.reason = "unknown status (expected shadow, paper or live)".into();
        return d;
    };
    if want <= cur {
        d.approved = true;
        d.reason = if want < cur {
            "demotion reduces risk".into()
        } else {
            "no change".into()
        };
        return d;
    }
    if want > cur + 1 {
        d.reason = "promote one step at a time".into();
        return d;
    }
    let finite: Vec<f64> = req
        .returns
        .iter()
        .copied()
        .filter(|x| x.is_finite())
        .collect();
    if finite.len() != req.returns.len() {
        d.reason = "non-finite returns in the track record".into();
        return d;
    }
    let n = finite.len();
    let Some(s) = sharpe_stats(&finite) else {
        d.reason = format!("track record too short or flat ({n} returns)");
        return d;
    };
    let p0 = psr(s.sharpe, 0.0, s.n, s.skew, s.kurtosis);
    d.sharpe = Some(s.sharpe);
    d.psr = Some(p0);
    if want == 1 {
        d.checks.push(check(
            "observations",
            n >= t.min_obs_paper,
            n as f64,
            t.min_obs_paper as f64,
            format!("{n} resolved signals"),
        ));
        d.checks.push(check(
            "psr",
            p0 >= t.min_psr_paper,
            p0,
            t.min_psr_paper,
            format!("P(true Sharpe > 0) = {p0:.3}"),
        ));
    } else {
        let trials = req.n_trials.max(1);
        let (ds, emax) = dsr(&s, trials, req.var_trials);
        let trl = min_track_record(&s, emax, t.min_dsr);
        d.dsr = Some(ds);
        d.expected_max_sharpe = Some(emax);
        d.min_track_record = Some(trl);
        let folds = purged_kfold(n, t.k_folds, t.label_horizon, t.embargo_pct);
        let pos = folds
            .iter()
            .filter(|f| f.test.iter().map(|&i| finite[i]).sum::<f64>() > 0.0)
            .count();
        let frac = if folds.is_empty() {
            0.0
        } else {
            pos as f64 / folds.len() as f64
        };
        d.checks.push(check(
            "observations",
            n >= t.min_obs_live,
            n as f64,
            t.min_obs_live as f64,
            format!("{n} resolved signals"),
        ));
        d.checks.push(check(
            "dsr",
            ds >= t.min_dsr,
            ds,
            t.min_dsr,
            format!("deflated over {trials} trial(s); E[max SR] = {emax:.4}"),
        ));
        d.checks.push(check(
            "fold_consistency",
            frac >= t.min_fold_positive,
            frac,
            t.min_fold_positive,
            format!("{pos}/{} purged folds positive", folds.len()),
        ));
        d.checks.push(check(
            "track_record_length",
            (n as f64) >= trl,
            n as f64,
            trl,
            format!("needs {trl:.0} observations at this Sharpe"),
        ));
    }
    let failed: Vec<&str> = d
        .checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.name.as_str())
        .collect();
    d.approved = failed.is_empty();
    d.reason = if d.approved {
        "all promotion checks passed".into()
    } else {
        format!("failed: {}", failed.join(", "))
    };
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(cur: &str, want: &str, returns: Vec<f64>, trials: usize) -> PromotionRequest {
        PromotionRequest {
            strategy: "s".into(),
            current: cur.into(),
            requested: want.into(),
            returns,
            n_trials: trials,
            var_trials: None,
            thresholds: Default::default(),
        }
    }

    fn series(n: usize, mu: f64) -> Vec<f64> {
        (0..n)
            .map(|i| mu + 0.01 * ((i * 7919 % 211) as f64 / 105.0 - 1.0))
            .collect()
    }

    #[test]
    fn demotion_always_allowed_and_skipping_refused() {
        assert!(decide(&req("live", "shadow", vec![], 1)).approved);
        assert!(!decide(&req("shadow", "live", series(500, 0.01), 1)).approved);
    }

    #[test]
    fn strong_record_promotes_and_many_trials_deflate_it_away() {
        let r = series(250, 0.0015);
        assert!(decide(&req("shadow", "paper", r.clone(), 1)).approved);
        let one = decide(&req("paper", "live", r.clone(), 1));
        let many = decide(&req("paper", "live", r, 100_000));
        assert!(one.dsr.unwrap() > many.dsr.unwrap());
        assert!(!many.approved, "{:?}", many.reason);
    }

    #[test]
    fn fails_closed() {
        assert!(!decide(&req("shadow", "paper", vec![0.01, f64::NAN, 0.02], 1)).approved);
        assert!(!decide(&req("shadow", "paper", vec![0.01], 1)).approved);
        assert!(!decide(&req("shadow", "gold", series(100, 0.01), 1)).approved);
    }
}
