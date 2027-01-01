//! From practice to money in five gates (GraphAlpha plan SBR4; Sutton & Barto ch. 5).
//!
//! 1 simulator: at least 12 learners of at least 5,000 months each; the worst beats theory in worlds it has not seen, and
//!   the mean does so by one standard error.
//! 2 replay: our own records, corrected for the chance with which each action was chosen. For an episode with the ratio
//!   ρ = Π π(a|s)/b(a|s) the value is Σρr/Σρ (weighted importance sampling, § 5.5; the plain mean of ρr can have an
//!   infinite variance, example 5.5). Its information is (Σρ)²/Σρ² episodes (Kong 1992): at least 200. An action that the
//!   records could never have shown has no ratio: then the records cannot answer.
//! 3 shadow and 4 paper: at least 60 sessions, a day's result of the rule less that of theory; on paper at most 10% of the
//!   choices are trials. 5 live: after paper, by the owner, without trials.
//!
//! Gates 2 to 4 ask that the lower one-sided 90% bound of the gain is above zero, so a rule that equals theory passes in at
//! most one case of ten.

use crate::rl::correct;
use serde::{Deserialize, Serialize};
use statrs::distribution::{ContinuousCDF, StudentsT};
use std::collections::BTreeMap;

pub const SEEDS: usize = 12;
pub const MONTHS: usize = 5_000;
pub const EFFECTIVE: f64 = 200.0;
pub const SESSIONS: usize = 60;
pub const EXPLORING: f64 = 0.10;
const LEVEL: f64 = 0.90;

#[derive(Debug, Clone, Deserialize)]
pub struct Episode {
    pub reward: f64,
    /// Product over its choices of (chance under the rule)/(chance with which it was chosen), and the same for theory.
    pub rule: f64,
    pub theory: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "gate", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Score of each learner in unseen worlds, and of theory on the same months.
    Simulator { scores: Vec<f64>, theory: Vec<f64>, months: usize },
    /// `missing`: episodes in which the rule wants an action that the records could not have shown.
    Replay { episodes: Vec<Episode>, missing: usize },
    Shadow { gains: Vec<f64> },
    Paper { gains: Vec<f64>, exploring: f64 },
    Live { paper_passed: bool, owner: bool, loss_plan: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Decision {
    pub passed: bool,
    pub reason: String,
    pub n: usize,
    pub needed: usize,
    /// Gain over theory, its standard error, and the lower 90% bound.
    pub gain: Option<f64>,
    pub error: Option<f64>,
    pub bound: Option<f64>,
}

fn mean_error(x: &[f64]) -> (f64, f64) {
    let n = x.len() as f64;
    let m = x.iter().sum::<f64>() / n;
    (m, (x.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (n - 1.0) / n).sqrt())
}

fn finite(x: &[f64]) -> Result<(), String> {
    if x.iter().all(|v| v.is_finite()) { Ok(()) } else { Err("every result must be a number".into()) }
}

fn t_value(free: f64) -> f64 {
    StudentsT::new(0.0, 1.0, free).expect("degrees of freedom above 0").inverse_cdf(LEVEL)
}

fn judged(n: usize, needed: usize, gain: f64, error: f64, free: f64, what: &str) -> Decision {
    let bound = gain - t_value(free) * error;
    let passed = bound > 0.0;
    let reason = if passed { format!("better than theory over {n} {what}, with 90% certainty") } else { format!("not proven better than theory over {n} {what}") };
    Decision { passed, reason, n, needed, gain: Some(gain), error: Some(error), bound: Some(bound) }
}

fn short(n: usize, needed: usize, reason: String) -> Decision {
    Decision { passed: false, reason, n, needed, gain: None, error: None, bound: None }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Replayed {
    pub plain: f64,
    pub weighted: f64,
    pub effective: f64,
}

/// (reward, ratio) → both estimates and the number of episodes that they are worth.
pub fn replayed(rows: &[(f64, f64)]) -> Result<Replayed, String> {
    if rows.is_empty() || rows.iter().any(|(r, w)| !r.is_finite() || !w.is_finite() || *w < 0.0) {
        return Err("each episode needs its reward and a ratio that is not negative".into());
    }
    let (w, w2): (f64, f64) = rows.iter().fold((0.0, 0.0), |a, r| (a.0 + r.1, a.1 + r.1 * r.1));
    if w <= 0.0 {
        return Err("no record shows what the rule would do".into());
    }
    let s: f64 = rows.iter().map(|(r, w)| r * w).sum();
    Ok(Replayed { plain: s / rows.len() as f64, weighted: s / w, effective: w * w / w2 })
}

pub fn decide(r: &Request) -> Result<Decision, String> {
    Ok(match r {
        Request::Simulator { scores, theory, months } => {
            if scores.len() != theory.len() {
                return Err("each learner needs theory's score on the same months".into());
            }
            finite(scores)?;
            finite(theory)?;
            let n = scores.len();
            if n < SEEDS || *months < MONTHS {
                return Ok(short(n, SEEDS, format!("{n} learners of {months} months; {SEEDS} of {MONTHS} are needed")));
            }
            let gains: Vec<f64> = scores.iter().zip(theory).map(|(a, b)| a - b).collect();
            let (m, e) = mean_error(&gains);
            let worst = gains.iter().copied().fold(f64::INFINITY, f64::min);
            let passed = worst > 0.0 && m > e;
            let reason = if worst <= 0.0 { format!("the worst of {n} learners is not better than theory ({worst:+.4})") }
                else if m <= e { "the average gain is within one standard error".into() }
                else { format!("all {n} learners beat theory in worlds they had not seen") };
            Decision { passed, reason, n, needed: SEEDS, gain: Some(m), error: Some(e), bound: Some(worst) }
        }
        Request::Replay { episodes, missing } => {
            let n = episodes.len();
            if *missing > 0 {
                return Ok(short(0, EFFECTIVE as usize, format!("in {missing} records the rule wants something that was never tried")));
            }
            if n < 2 {
                return Ok(short(n, EFFECTIVE as usize, format!("{n} records with a result; {EFFECTIVE} effective ones are needed")));
            }
            let of = |f: fn(&Episode) -> f64| replayed(&episodes.iter().map(|e| (e.reward, f(e))).collect::<Vec<_>>());
            let (a, b) = match (of(|e| e.rule), of(|e| e.theory)) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(why), _) | (_, Err(why)) => { finite(&episodes.iter().flat_map(|e| [e.reward, e.rule, e.theory]).collect::<Vec<_>>())?; return Ok(short(0, EFFECTIVE as usize, why)) }
            };
            let eff = a.effective.min(b.effective);
            if eff < EFFECTIVE {
                return Ok(short(eff as usize, EFFECTIVE as usize, format!("the records are worth {eff:.0} of this rule's own; {EFFECTIVE} are needed")));
            }
            let nf = n as f64;
            let (wa, wb) = (episodes.iter().map(|e| e.rule).sum::<f64>() / nf, episodes.iter().map(|e| e.theory).sum::<f64>() / nf);
            // Linear part of the difference of two ratios (delta method).
            let part: Vec<f64> = episodes.iter().map(|e| e.rule * (e.reward - a.weighted) / wa - e.theory * (e.reward - b.weighted) / wb).collect();
            judged(eff as usize, EFFECTIVE as usize, a.weighted - b.weighted, mean_error(&part).1, eff - 1.0, "effective records")
        }
        Request::Shadow { gains } | Request::Paper { gains, .. } => {
            finite(gains)?;
            let n = gains.len();
            if let Request::Paper { exploring, .. } = r {
                if !(0.0..=EXPLORING + 1e-12).contains(exploring) {
                    return Ok(short(n, SESSIONS, format!("{:.0}% of the choices were trials; at most {:.0}% may be", 100.0 * exploring, 100.0 * EXPLORING)));
                }
            }
            if n < SESSIONS {
                return Ok(short(n, SESSIONS, format!("{n} sessions; {SESSIONS} are needed")));
            }
            let (m, e) = mean_error(gains);
            judged(n, SESSIONS, m, e, n as f64 - 1.0, "sessions")
        }
        Request::Live { paper_passed, owner, loss_plan } => {
            let why = if !paper_passed { "it has not passed on paper" } else if !loss_plan { "it has no loss plan" } else if !owner { "only the owner can let it act with real money" } else { "the owner let it act with real money" };
            Decision { passed: *paper_passed && *owner && *loss_plan, reason: why.into(), n: 0, needed: 0, gain: None, error: None, bound: None }
        }
    })
}

/// A learned rule as exported: constants for one use, and the range of inputs it was trained in.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "use", rename_all = "snake_case")]
pub enum Rule {
    HedgeBand { correction: correct::Correction, range: BTreeMap<String, [f64; 2]> },
    OptionOrder { correction: correct::Ladder, range: BTreeMap<String, [f64; 2]> },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Act {
    pub learned: bool,
    pub action: serde_json::Value,
    pub reason: String,
}

/// What the rule does in this state. Theory at once if an input is missing or outside the range of training.
pub fn act(rule: &Rule, state: &BTreeMap<String, Option<f64>>) -> Result<Act, String> {
    let (range, action, theory, ok) = match rule {
        Rule::HedgeBand { correction, range } => (range, serde_json::to_value(correction), serde_json::to_value(correct::Correction::THEORY), correction.allowed()),
        Rule::OptionOrder { correction, range } => (range, serde_json::to_value(correction), serde_json::to_value(correct::Ladder::THEORY), correction.allowed()),
    };
    if !ok {
        return Err("the rule goes beyond what a correction may do".into());
    }
    if range.is_empty() || range.values().any(|[a, b]| !(a.is_finite() && b.is_finite() && a <= b)) {
        return Err("a rule needs the range that it was trained in".into());
    }
    let text = |e: serde_json::Error| e.to_string();
    let (action, theory) = (action.map_err(text)?, theory.map_err(text)?);
    for (name, [low, high]) in range {
        let reason = match state.get(name).copied().flatten() {
            None => format!("{name} is not known"),
            Some(x) if !x.is_finite() || x < *low || x > *high => format!("{name} is {x:.4}, outside the {low} to {high} of its training"),
            _ => continue,
        };
        return Ok(Act { learned: false, action: theory, reason: format!("theory: {reason}") });
    }
    Ok(Act { learned: true, action, reason: "the learned correction".into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, Rng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    /// Sutton & Barto example 5.5: one state; "left" ends with 1 in 10% of cases and comes back otherwise; the rule always goes left,
    /// the records go left half the time. Its value is 1.
    #[test]
    fn example_5_5_weighted_is_exact_and_plain_is_not() {
        let mut plain = vec![];
        for seed in 0..3 {
            let mut g = StdRng::seed_from_u64(seed);
            let rows: Vec<(f64, f64)> = (0..200_000).map(|_| {
                let mut rho = 1.0;
                loop {
                    if g.random::<bool>() { return (0.0, 0.0); }
                    rho *= 2.0;
                    if g.random::<f64>() < 0.1 { return (1.0, rho); }
                }
            }).collect();
            let r = replayed(&rows).unwrap();
            assert!((r.weighted - 1.0).abs() < 1e-12);
            plain.push(r.plain);
        }
        println!("{plain:?}");
        assert!(plain.iter().any(|p| (p - 1.0).abs() > 0.02), "{plain:?}");
    }

    #[test]
    fn effective_number() {
        let even: Vec<_> = (0..300).map(|i| (i as f64, 2.0)).collect();
        assert!((replayed(&even).unwrap().effective - 300.0).abs() < 1e-9);
        let one: Vec<_> = (0..300).map(|i| (1.0, if i == 0 { 1.0 } else { 0.0 })).collect();
        assert!((replayed(&one).unwrap().effective - 1.0).abs() < 1e-12);
        assert!(replayed(&[(1.0, 0.0)]).is_err() && replayed(&[]).is_err());
    }

    /// 2,000 rules that equal theory: at most 10% pass each gate (plus 4 standard errors of 2,000 draws, .027).
    #[test]
    fn a_rule_that_equals_theory_is_rarely_promoted() {
        let mut g = StdRng::seed_from_u64(5);
        let mut n = [0; 2];
        for _ in 0..2000 {
            let gains: Vec<f64> = (0..60).map(|_| { let z: f64 = StandardNormal.sample(&mut g); z * 30.0 }).collect();
            n[0] += usize::from(decide(&Request::Shadow { gains }).unwrap().passed);
            // Two equal actions: theory tries the other in 30% of cases; the rule always takes it.
            let episodes = (0..800).map(|_| {
                let other = g.random::<f64>() < 0.3;
                let z: f64 = StandardNormal.sample(&mut g);
                Episode { reward: z, rule: if other { 1.0 / 0.3 } else { 0.0 }, theory: if other { 0.0 } else { 1.0 / 0.7 } }
            }).collect();
            n[1] += usize::from(decide(&Request::Replay { episodes, missing: 0 }).unwrap().passed);
        }
        println!("{n:?} of 2000");
        assert!(n.iter().all(|k| *k as f64 / 2000.0 < 0.127 && *k as f64 / 2000.0 > 0.07), "{n:?}");
        // Exactly equal: no gain, no promotion.
        assert!(!decide(&Request::Shadow { gains: vec![0.0; 100] }).unwrap().passed);
    }

    #[test]
    fn the_gates_ask_for_enough() {
        let good = |n: usize| (0..n).map(|i| 1.0 + 0.1 * (i % 3) as f64).collect::<Vec<_>>();
        assert!(!decide(&Request::Shadow { gains: good(59) }).unwrap().passed && decide(&Request::Shadow { gains: good(60) }).unwrap().passed);
        assert!(decide(&Request::Paper { gains: good(60), exploring: 0.10 }).unwrap().passed && !decide(&Request::Paper { gains: good(60), exploring: 0.11 }).unwrap().passed);
        let sim = |s: Vec<f64>, months| { let theory = vec![-0.652; s.len()]; decide(&Request::Simulator { scores: s, theory, months }).unwrap() };
        assert!(sim(vec![-0.636; 12], 5000).passed && !sim(vec![-0.636; 11], 5000).passed && !sim(vec![-0.636; 12], 4999).passed);
        let mut s = vec![-0.636; 12];
        s[3] = -0.653;
        assert!(!sim(s, 5000).passed, "one learner below theory is enough to refuse");
        let few = (0..300).map(|i| Episode { reward: 1.0, rule: if i < 150 { 2.0 } else { 0.0 }, theory: 1.0 }).collect::<Vec<_>>();
        let d = decide(&Request::Replay { episodes: few.clone(), missing: 0 }).unwrap();
        assert!(!d.passed && d.n == 150, "{d:?}");
        assert!(!decide(&Request::Replay { episodes: few, missing: 1 }).unwrap().passed);
        for (paper_passed, owner, loss_plan) in [(false, true, true), (true, false, true), (true, true, false)] {
            assert!(!decide(&Request::Live { paper_passed, owner, loss_plan }).unwrap().passed);
        }
        assert!(decide(&Request::Live { paper_passed: true, owner: true, loss_plan: true }).unwrap().passed);
    }

    #[test]
    fn outside_its_training_the_rule_is_theory() {
        let rule: Rule = serde_json::from_str(r#"{"use":"hedge_band","correction":{"width":1.4,"centre":0.1},"range":{"cost":[0.0005,0.003],"volatility":[0.1,0.6]}}"#).unwrap();
        let at = |c: Option<f64>, v: f64| act(&rule, &BTreeMap::from([("cost".into(), c), ("volatility".into(), Some(v))])).unwrap();
        assert!(at(Some(0.001), 0.2).learned && at(Some(0.001), 0.2).action["width"] == 1.4);
        for a in [at(None, 0.2), at(Some(0.01), 0.2), at(Some(0.001), 0.7), at(Some(f64::NAN), 0.2)] {
            assert!(!a.learned && a.action["width"] == 1.0 && a.action["centre"] == 0.0);
        }
        let wild: Rule = serde_json::from_str(r#"{"use":"hedge_band","correction":{"width":4,"centre":0},"range":{"cost":[0,1]}}"#).unwrap();
        assert!(act(&wild, &BTreeMap::new()).is_err());
        assert!(serde_json::from_str::<Rule>(r#"{"use":"direction","correction":{"side":1}}"#).is_err());
    }
}
