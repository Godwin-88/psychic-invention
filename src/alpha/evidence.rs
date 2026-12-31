//! How much a set of overlapping, correlated forecasts is really worth.
//!
//! Forecasts made on consecutive sessions for an H-session horizon share most of
//! their return, scores persist from day to day, and instruments move together.
//! Counting rows as independent overstates the evidence many times over.
//!
//! Skill is measured as a weighted information coefficient (Grinold & Kahn ch. 6)
//!
//!   IC = Σ w x̃ ỹ / (Σw · s_x s_y),   w = 2^(−age/half-life), age in sessions.
//!
//! Under no skill the variance of the numerator *given the scores* is exact
//! (Bartlett 1946; the overlap term is that of Hansen & Hodrick 1980):
//!
//!   Var = s_y² ΣΣ w_i w_j x̃_i x̃_j · k(|t_i − t_j|) · ρ_ij,
//!   k(d) = max(0, 1 − d/H),  ρ_ij = 1 for the same instrument, else ρ̄,
//!
//! so n_eff = s_x²(Σw)² / ΣΣ(…). Limits (tested): independent scores on one
//! instrument give n sessions; a score that never moves gives about n/H;
//! perfectly correlated instruments with equal scores count once; repeating rows
//! changes nothing. ρ̄ is the pooled same-session correlation of the realised
//! returns, floored at 0, and is taken as 1 below `MIN_RHO_SESSIONS`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MIN_RHO_SESSIONS: usize = 20;

/// One scored forecast. `session` counts trading sessions; `y` is the forward return.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Obs {
    pub session: i64,
    pub ticker: String,
    pub x: f64,
    pub y: f64,
    /// Volatility of `y` over the horizon at forecast time (needed by `edge`).
    #[serde(default)]
    pub sigma: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// IC, or the mean edge per unit of volatility (see `timing`).
    pub estimate: f64,
    pub n_eff: f64,
    pub n_obs: usize,
    pub n_sessions: usize,
    pub rho: f64,
}

pub struct Prepared {
    pub obs: Vec<Obs>,
    pub w: Vec<f64>,
    pub rho: f64,
    pub n_sessions: usize,
}

pub fn check(as_of: i64, half_life: f64, horizon: u32, obs: &[Obs]) -> Result<(), String> {
    if !(half_life.is_finite() && half_life > 0.0) {
        return Err("half-life must be positive".into());
    }
    if horizon == 0 {
        return Err("horizon must be at least one session".into());
    }
    if obs.iter().any(|o| o.session > as_of) {
        return Err("an observation is dated after as_of".into());
    }
    if obs.iter().any(|o| !(o.x.is_finite() && o.y.is_finite())) {
        return Err("scores and returns must be finite".into());
    }
    Ok(())
}

/// Keep the first forecast per instrument and session, weight by age, estimate ρ̄.
pub fn prepare(obs: &[Obs], as_of: i64, half_life: f64) -> Prepared {
    let mut seen = BTreeSet::new();
    let mut kept: Vec<Obs> = obs
        .iter()
        .filter(|o| seen.insert((o.session, o.ticker.clone())))
        .cloned()
        .collect();
    kept.sort_by(|a, b| (a.session, &a.ticker).cmp(&(b.session, &b.ticker)));
    let w: Vec<f64> = kept
        .iter()
        .map(|o| 0.5f64.powf((as_of - o.session) as f64 / half_life))
        .collect();
    let n = kept.len() as f64;
    let my = kept.iter().map(|o| o.y).sum::<f64>() / n.max(1.0);
    let vy = kept.iter().map(|o| (o.y - my).powi(2)).sum::<f64>() / n.max(1.0);
    let mut by: BTreeMap<i64, Vec<f64>> = BTreeMap::new();
    for o in &kept {
        by.entry(o.session).or_default().push(o.y - my);
    }
    let (mut cross, mut pairs, mut days) = (0.0, 0.0, 0usize);
    for v in by.values().filter(|v| v.len() > 1) {
        let (s, ss) = (v.iter().sum::<f64>(), v.iter().map(|a| a * a).sum::<f64>());
        cross += s * s - ss;
        pairs += (v.len() * (v.len() - 1)) as f64;
        days += 1;
    }
    let rho = if days >= MIN_RHO_SESSIONS && vy > 0.0 {
        (cross / pairs / vy).clamp(0.0, 1.0)
    } else {
        1.0
    };
    Prepared {
        n_sessions: by.len(),
        obs: kept,
        w,
        rho,
    }
}

/// ΣΣ c_i c_j k(|t_i − t_j|) ρ_ij for observations sorted by session.
pub fn quadratic(p: &Prepared, c: &[f64], horizon: u32) -> f64 {
    let h = horizon as f64;
    let mut v = 0.0;
    for i in 0..c.len() {
        v += c[i] * c[i];
        for j in (0..i).rev() {
            let d = (p.obs[i].session - p.obs[j].session) as f64;
            if d >= h {
                break;
            }
            let r = if p.obs[i].ticker == p.obs[j].ticker {
                1.0
            } else {
                p.rho
            };
            v += 2.0 * c[i] * c[j] * (1.0 - d / h) * r;
        }
    }
    v
}

fn kish(w: &[f64]) -> f64 {
    let (s, ss) = (w.iter().sum::<f64>(), w.iter().map(|a| a * a).sum::<f64>());
    if ss > 0.0 {
        s * s / ss
    } else {
        0.0
    }
}

/// Information coefficient of the scores and what it is worth.
pub fn information(
    obs: &[Obs],
    as_of: i64,
    half_life: f64,
    horizon: u32,
) -> Result<Evidence, String> {
    check(as_of, half_life, horizon, obs)?;
    let p = prepare(obs, as_of, half_life);
    let mut out = Evidence {
        n_obs: p.obs.len(),
        n_sessions: p.n_sessions,
        rho: p.rho,
        ..Default::default()
    };
    let sw: f64 = p.w.iter().sum();
    if p.obs.len() < 2 || sw <= 0.0 {
        return Ok(out);
    }
    let mean =
        |f: &dyn Fn(&Obs) -> f64| p.obs.iter().zip(&p.w).map(|(o, w)| w * f(o)).sum::<f64>() / sw;
    let (mx, my) = (mean(&|o| o.x), mean(&|o| o.y));
    let vx = mean(&|o| (o.x - mx).powi(2));
    let vy = mean(&|o| (o.y - my).powi(2));
    // A constant score or a constant return (up to rounding) says nothing about skill.
    if vx <= 1e-24 * (1.0 + mx * mx) || vy <= 1e-24 * (1.0 + my * my) {
        return Ok(out);
    }
    out.estimate = (mean(&|o| (o.x - mx) * (o.y - my)) / (vx * vy).sqrt()).clamp(-1.0, 1.0);
    let c: Vec<f64> = p
        .obs
        .iter()
        .zip(&p.w)
        .map(|(o, w)| w * (o.x - mx))
        .collect();
    let cap = kish(&p.w);
    let v = quadratic(&p, &c, horizon);
    out.n_eff = if v > 0.0 {
        (vx * sw * sw / v).min(cap)
    } else {
        cap
    };
    Ok(out)
}

/// Edge per bet in units of its volatility, with each instrument's drift removed.
///
/// Only the side (sign of the score) is traded, so the model is
/// r/σ = μ_ticker + side·s + noise. The least-squares s with one mean per
/// instrument is Σ w ã z / Σ w ã², ã the side less its mean for that instrument,
/// z = r/σ. A source that is always long earns the drift, not a timing edge:
/// ã = 0, so it brings no evidence at all (n_eff = 0).
pub fn timing(obs: &[Obs], as_of: i64, half_life: f64, horizon: u32) -> Result<Evidence, String> {
    check(as_of, half_life, horizon, obs)?;
    let usable: Vec<Obs> = obs
        .iter()
        .filter(|o| o.x != 0.0 && o.sigma.is_some_and(|s| s.is_finite() && s > 0.0))
        .cloned()
        .collect();
    let p = prepare(&usable, as_of, half_life);
    let mut out = Evidence {
        n_obs: p.obs.len(),
        n_sessions: p.n_sessions,
        rho: p.rho,
        ..Default::default()
    };
    let mut side_mean: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for (o, w) in p.obs.iter().zip(&p.w) {
        let e = side_mean.entry(&o.ticker).or_default();
        e.0 += w * o.x.signum();
        e.1 += w;
    }
    let c: Vec<f64> = p
        .obs
        .iter()
        .zip(&p.w)
        .map(|(o, w)| {
            let (s, t) = side_mean[o.ticker.as_str()];
            w * (o.x.signum() - s / t)
        })
        .collect();
    let info: f64 = c.iter().zip(&p.w).map(|(c, w)| c * c / w).sum();
    if info <= 1e-9 * p.w.iter().sum::<f64>() {
        return Ok(out);
    }
    out.estimate = c
        .iter()
        .zip(&p.obs)
        .map(|(c, o)| c * o.y / o.sigma.unwrap_or(f64::INFINITY))
        .sum::<f64>()
        / info;
    let cap = kish(&p.w);
    let v = quadratic(&p, &c, horizon);
    out.n_eff = if v > 0.0 {
        (info * info / v).min(cap)
    } else {
        cap
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, Rng, SeedableRng};
    use rand_distr::StandardNormal;

    const HL: f64 = 1e9; // no decay

    fn ob(session: i64, ticker: &str, x: f64, y: f64) -> Obs {
        Obs {
            session,
            ticker: ticker.into(),
            x,
            y,
            sigma: Some(1.0),
        }
    }

    /// Zero-skill source: scores AR(1) with persistence `phi`, H-session forward returns
    /// of `m` instruments with pairwise correlation `rho`.
    fn no_skill(rng: &mut StdRng, t: usize, m: usize, h: usize, phi: f64, rho: f64) -> Vec<Obs> {
        let mut r = vec![vec![0.0; m]; t + h];
        for row in r.iter_mut() {
            let f: f64 = rng.sample(StandardNormal);
            for a in row.iter_mut() {
                let e: f64 = rng.sample(StandardNormal);
                *a = rho.sqrt() * f + (1.0 - rho).sqrt() * e;
            }
        }
        let mut out = Vec::new();
        for k in 0..m {
            let mut x: f64 = rng.sample(StandardNormal);
            for s in 0..t {
                let y: f64 = (1..=h).map(|d| r[s + d - 1][k]).sum();
                out.push(ob(s as i64, &format!("T{k}"), x, y));
                let e: f64 = rng.sample(StandardNormal);
                x = phi * x + (1.0 - phi * phi).sqrt() * e;
            }
        }
        out
    }

    #[test]
    fn repeating_every_row_78_times_changes_nothing() {
        let mut rng = StdRng::seed_from_u64(1);
        let a = no_skill(&mut rng, 60, 2, 5, 0.9, 0.5);
        let many: Vec<Obs> = (0..78).flat_map(|_| a.clone()).collect();
        assert_eq!(
            information(&a, 60, 252.0, 5).unwrap(),
            information(&many, 60, 252.0, 5).unwrap()
        );
        assert_eq!(
            timing(&a, 60, 252.0, 5).unwrap(),
            timing(&many, 60, 252.0, 5).unwrap()
        );
    }

    #[test]
    fn limits_of_the_effective_count() {
        // H = 1, one instrument: every session is independent.
        let mut rng = StdRng::seed_from_u64(2);
        let a = no_skill(&mut rng, 300, 1, 1, 0.0, 0.0);
        assert!((information(&a, 300, HL, 1).unwrap().n_eff - 300.0).abs() < 1e-9);
        // Two halves of opposite, constant score at H = 5: about n/H.
        let b: Vec<Obs> = (0..500)
            .map(|s| ob(s, "A", if s < 250 { 1.0 } else { -1.0 }, (s % 7) as f64))
            .collect();
        let n = information(&b, 500, HL, 5).unwrap().n_eff;
        assert!((n - 100.0).abs() < 3.0, "{n}");
        // Identical instruments with identical scores count once.
        let one = no_skill(&mut rng, 100, 1, 1, 0.0, 0.0);
        let two: Vec<Obs> = one
            .iter()
            .flat_map(|o| [ob(o.session, "A", o.x, o.y), ob(o.session, "B", o.x, o.y)])
            .collect();
        assert!((information(&two, 100, HL, 1).unwrap().n_eff - 100.0).abs() < 1e-6);
    }

    /// The live pattern: 5% test passes 5% of the time and the stated error is the true
    /// one. 2,000 draws: standard error of a 5% rate is 0.49 points, so ±1.5 points is
    /// three of them; the error of a standard deviation is 1.6%, tolerance 10%.
    #[test]
    fn a_source_without_skill_passes_a_five_percent_test_five_percent_of_the_time() {
        for (phi, m, rho) in [(0.0, 1, 0.0), (0.9, 1, 0.0), (0.98, 1, 0.0), (0.9, 5, 0.6)] {
            let mut rng = StdRng::seed_from_u64(11);
            let (mut hits, mut ics, mut var) = (0.0, vec![], 0.0);
            let n = 2000;
            for _ in 0..n {
                let e = information(&no_skill(&mut rng, 250, m, 5, phi, rho), 250, HL, 5).unwrap();
                if e.estimate * e.n_eff.sqrt() > 1.6449 {
                    hits += 1.0;
                }
                ics.push(e.estimate);
                var += 1.0 / e.n_eff / n as f64;
            }
            let sd = (ics.iter().map(|a| a * a).sum::<f64>() / n as f64).sqrt();
            let rate = hits / n as f64;
            assert!((rate - 0.05).abs() < 0.015, "phi {phi} m {m}: {rate}");
            assert!(
                (var.sqrt() / sd - 1.0).abs() < 0.10,
                "{} vs {sd}",
                var.sqrt()
            );
        }
    }

    #[test]
    fn always_long_brings_no_evidence_and_a_timer_is_measured() {
        let mut rng = StdRng::seed_from_u64(5);
        // Strong drift, always long: a profit, but no timing edge.
        let long: Vec<Obs> = (0..500)
            .map(|s| ob(s, "SPY", 0.5, 0.3 + rng.sample::<f64, _>(StandardNormal)))
            .collect();
        let e = timing(&long, 500, HL, 5).unwrap();
        assert_eq!((e.estimate, e.n_eff), (0.0, 0.0));
        // True edge 0.2 per bet on a drifting market: recovered within 4 standard errors.
        let t: Vec<Obs> = (0..4000)
            .map(|s| {
                let side = if rng.random::<bool>() { 1.0 } else { -1.0 };
                ob(
                    s,
                    "SPY",
                    side,
                    0.3 + 0.2 * side + rng.sample::<f64, _>(StandardNormal),
                )
            })
            .collect();
        let e = timing(&t, 4000, HL, 1).unwrap();
        assert!((e.estimate - 0.2).abs() < 4.0 / e.n_eff.sqrt(), "{e:?}");
        assert!((e.n_eff / 4000.0 - 1.0).abs() < 0.01);
    }

    #[test]
    fn old_evidence_halves_at_the_half_life_and_bad_input_is_an_error() {
        let a = [ob(0, "A", 1.0, 1.0), ob(252, "A", -1.0, -1.0)];
        let p = prepare(&a, 252, 252.0);
        assert!((p.w[0] - 0.5).abs() < 1e-15 && (p.w[1] - 1.0).abs() < 1e-15);
        assert!(information(&a, 100, 252.0, 5).is_err()); // dated in the future
        assert!(information(&a, 252, 0.0, 5).is_err());
        assert!(information(&a, 252, 252.0, 0).is_err());
        assert!(information(&[ob(0, "A", f64::NAN, 1.0)], 1, 252.0, 5).is_err());
        assert_eq!(information(&[], 0, 252.0, 5).unwrap().n_eff, 0.0);
    }
}
