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
use super::tail::{imagined_loss, plug_in_mean, rare_losses};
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
    /// 2: a record with rare large losses also meets `RareLoss` below. Older requests
    /// have no version and replay under the rule they were decided by.
    #[serde(default)]
    pub rules: u32,
    #[serde(default)]
    pub sells_options: bool,
    /// Number of returns when this step was first passed; the second pass uses the later ones.
    #[serde(default)]
    pub first_pass_at: Option<usize>,
}

/// Extra tests for option sellers and records that look like them (`alpha::tail`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RareLoss {
    pub imagined_loss: Option<f64>,
    pub plug_in_mean: Option<f64>,
    /// Everything but the second pass is met: count later trades from here.
    pub first_pass: bool,
}

/// Fewest trades for a record with rare large losses.
const MIN_OBS_RARE: usize = 250;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rare_loss: Option<RareLoss>,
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
        rare_loss: None,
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
    let rare = req.rules >= 2 && (req.sells_options || rare_losses(&finite));
    let mut finite = finite;
    if rare {
        finite.drain(..req.first_pass_at.unwrap_or(0).min(finite.len()));
        let imagined = imagined_loss(&finite, None);
        let mean = plug_in_mean(&finite);
        d.checks.push(check(
            "rare_loss_observations",
            finite.len() >= MIN_OBS_RARE,
            finite.len() as f64,
            MIN_OBS_RARE as f64,
            format!(
                "{} trades{}",
                finite.len(),
                if req.first_pass_at.is_some() {
                    " since the first pass"
                } else {
                    ""
                }
            ),
        ));
        d.checks.push(check(
            "tail_mean",
            mean.is_some_and(|m| m > 0.0),
            mean.unwrap_or(-1.0),
            0.0,
            match mean {
                Some(m) => format!("mean profit {m:+.5} with the loss tail fitted"),
                None => "the loss tail cannot be fitted or has no mean".into(),
            },
        ));
        finite.extend(imagined.map(|x| -x));
        d.rare_loss = Some(RareLoss {
            imagined_loss: imagined,
            plug_in_mean: mean,
            first_pass: false,
        });
    }
    let finite = finite;
    let n = finite.len()
        - d.rare_loss
            .as_ref()
            .map_or(0, |x| x.imagined_loss.is_some() as usize);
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
    if let (Some(x), true) = (d.rare_loss.as_mut(), req.first_pass_at.is_none()) {
        x.first_pass = d.checks.iter().all(|c| c.passed);
        d.checks.push(check(
            "second_pass",
            false,
            0.0,
            1.0,
            "rare large losses: the same tests must pass again on trades made after the first pass"
                .into(),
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
            rules: 2,
            sells_options: false,
            first_pass_at: None,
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

    #[test]
    fn a_premium_seller_needs_250_trades_a_fitted_tail_and_two_passes() {
        // 9 gains of .01, then a loss from .012 to .06: a real edge.
        let seller = |n: usize| -> Vec<f64> {
            (0..n)
                .map(|i| {
                    if i % 10 == 9 {
                        -0.012 * (1.0 + (i / 10 % 17) as f64 / 4.0)
                    } else {
                        0.01
                    }
                })
                .collect()
        };
        let mut r = req("shadow", "paper", seller(400), 1);
        r.sells_options = true;
        let d = decide(&r);
        assert!(
            !d.approved && d.rare_loss.as_ref().unwrap().first_pass,
            "{d:?}"
        );
        r.first_pass_at = Some(400);
        r.returns = seller(500);
        assert!(decide(&r).reason.contains("rare_loss_observations"));
        r.returns = seller(800);
        assert!(decide(&r).approved, "{:?}", decide(&r));
        // Without the flag, or under the old rules, a plain record is decided as before.
        let plain = req("shadow", "paper", series(250, 0.0015), 1);
        let old = PromotionRequest {
            rules: 0,
            ..plain.clone()
        };
        assert_eq!(decide(&plain), decide(&old));
    }
}
