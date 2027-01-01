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
///
/// ρ_ij is ρ̄ plus (1 − ρ̄) for the same instrument, so a pair of sessions needs only the sum of each and the sum over the
/// instruments they share: 200 names over two years are 100,000 rows, and pairs of rows would be 50 million.
pub fn quadratic(p: &Prepared, c: &[f64], horizon: u32) -> f64 {
    let h = horizon as f64;
    let mut days: Vec<(i64, f64, BTreeMap<&str, f64>)> = Vec::new();
    for (o, c) in p.obs.iter().zip(c) {
        if days.last().is_none_or(|d| d.0 != o.session) {
            days.push((o.session, 0.0, BTreeMap::new()));
        }
        if let Some(d) = days.last_mut() {
            d.1 += c;
            *d.2.entry(&o.ticker).or_insert(0.0) += c;
        }
    }
    let pair = |a: &(i64, f64, BTreeMap<&str, f64>), b: &(i64, f64, BTreeMap<&str, f64>)| {
        p.rho * a.1 * b.1 + (1.0 - p.rho) * a.2.iter().filter_map(|(k, v)| b.2.get(k).map(|w| v * w)).sum::<f64>()
    };
    let mut v = 0.0;
    for i in 0..days.len() {
        v += pair(&days[i], &days[i]);
        for j in (0..i).rev() {
            let d = (days[i].0 - days[j].0) as f64;
            if d >= h {
                break;
            }
            v += 2.0 * (1.0 - d / h) * pair(&days[i], &days[j]);
        }
    }
    v
}

/// What is left of a score that known things explain in part (GraphAlpha plan TUR2): the residual of a least-squares fit of
/// the scores on `controls` (one row for each observation: the name's market and sector slopes, its 12-month momentum, its
/// 5-day reversal), and the skill of that remainder.
pub fn remainder(obs: &[Obs], controls: &[Vec<f64>], as_of: i64, half_life: f64, horizon: u32) -> Result<Evidence, String> {
    if controls.len() != obs.len() {
        return Err("one row of controls for each observation is needed".into());
    }
    check(as_of, half_life, horizon, obs)?;
    let rows: Vec<Vec<f64>> = controls.iter().map(|r| std::iter::once(1.0).chain(r.iter().copied()).collect()).collect();
    let w = super::ols::fit(&rows, &obs.iter().map(|o| o.x).collect::<Vec<_>>())?;
    let left: Vec<Obs> = obs.iter().zip(&rows).map(|(o, r)| Obs { x: o.x - super::ols::predict(r, &w), ..o.clone() }).collect();
    // A source that is nothing but its controls leaves rounding only: no remainder, no skill.
    let size = |v: &[Obs]| v.iter().map(|o| o.x * o.x).sum::<f64>();
    if size(&left) <= 1e-18 * size(obs) {
        return Ok(Evidence { n_obs: obs.len(), ..Default::default() });
    }
    information(&left, as_of, half_life, horizon)
}

/// Correlation of two series with its 95% limits from Fisher's z, whose standard error is 1/√(n − 3). None under 60 pairs.
pub fn alike(a: &[f64], b: &[f64]) -> Option<(f64, f64, f64)> {
    let n = a.len();
    if n != b.len() || n < 60 {
        return None;
    }
    let m = |v: &[f64]| v.iter().sum::<f64>() / n as f64;
    let (ma, mb) = (m(a), m(b));
    let s = |x: &[f64], mx: f64, y: &[f64], my: f64| x.iter().zip(y).map(|(x, y)| (x - mx) * (y - my)).sum::<f64>();
    let d = (s(a, ma, a, ma) * s(b, mb, b, mb)).sqrt();
    if !(d > 0.0) {
        return None;
    }
    let r = (s(a, ma, b, mb) / d).clamp(-1.0, 1.0);
    let (z, e) = (r.clamp(-1.0 + 1e-15, 1.0 - 1e-15).atanh(), 1.959_963_984_540_054 / (n as f64 - 3.0).sqrt());
    Some((r, (z - e).tanh(), (z + e).tanh()))
}

/// Independent results in `years` years of `m` names a day held `h` sessions: (252/h)·m/(1 + (m − 1)·ρ̄) (plan QMR1).
pub fn breadth(names: f64, rho: f64, horizon: f64) -> f64 {
    252.0 / horizon * names / (1.0 + (names - 1.0) * rho.max(0.0))
}

/// Sessions from the start of a record until it is worth `needed` independent results, when each session brings `rate` of them
/// and evidence halves every `half_life` sessions. With w = 2^(−age/H) the record is worth rate·(Σw)²/Σw² = rate·(2H/ln 2)·
/// (1 − q)/(1 + q), q = 2^(−t/H) (Kish 1965). That never passes rate·2H/ln 2, so the answer may be none: old results fade as
/// fast as new ones come.
pub fn sessions_until(needed: f64, rate: f64, half_life: f64) -> Option<f64> {
    if !(needed > 0.0 && rate > 0.0 && half_life > 0.0 && needed.is_finite() && rate.is_finite() && half_life.is_finite()) {
        return None;
    }
    let x = needed * std::f64::consts::LN_2 / (2.0 * half_life * rate);
    (x < 1.0).then(|| half_life * ((1.0 + x) / (1.0 - x)).log2())
}

/// Independent results needed before an information coefficient of `ic` is believed with probability `level`, if the record
/// shows it as it is: the posterior mean over its error, (n·ic/(n + n₀))·√(n + n₀) ≥ z, solved for n.
pub fn needed(ic: f64, prior_n: f64, level: f64) -> Option<f64> {
    let z = crate::risk::stats::norm_ppf(level);
    if !(ic > 0.0 && ic < 1.0 && prior_n >= 0.0 && level > 0.5 && level < 1.0) {
        return None;
    }
    let k = (z / ic).powi(2);
    Some((k + (k * k + 4.0 * k * prior_n).sqrt()) / 2.0)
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
    fn by_session_is_the_same_as_pair_by_pair() {
        let mut g = StdRng::seed_from_u64(8);
        let obs = no_skill(&mut g, 40, 6, 5, 0.8, 0.3);
        let p = prepare(&obs, 40, 100.0);
        let c: Vec<f64> = (0..p.obs.len()).map(|_| g.sample(StandardNormal)).collect();
        let mut slow = 0.0;
        for i in 0..c.len() {
            for j in 0..c.len() {
                let d = (p.obs[i].session - p.obs[j].session).abs() as f64;
                let r = if p.obs[i].ticker == p.obs[j].ticker { 1.0 } else { p.rho };
                slow += c[i] * c[j] * (1.0 - d / 5.0).max(0.0) * r;
            }
        }
        assert!((quadratic(&p, &c, 5) - slow).abs() < 1e-9 * slow.abs().max(1.0));
    }

    #[test]
    fn the_plans_tables_of_evidence_are_reproduced() {
        // Plan 8.4: 1,526 results for an IC of .05 and 569 for .10; 12,623, 7,342 and 3,538 for .015, .02 and .03.
        for (ic, n) in [(0.05, 1_526.0), (0.10, 569.0), (0.015, 12_623.0), (0.02, 7_342.0), (0.03, 3_538.0)] {
            let got = needed(ic, 625.0, 0.95).unwrap();
            assert!((got / n - 1.0).abs() < 0.002, "{ic}: {got}");
        }
        for (m, rho, a_year) in [(5.0, 0.44, 91.0), (50.0, 0.30, 160.0), (50.0, 0.05, 758.0)] {
            assert!((breadth(m, rho, 5.0) / a_year - 1.0).abs() < 0.04, "{m}: {}", breadth(m, rho, 5.0)); // ρ̄ is printed with two digits
        }
        assert!((breadth(5.0, 1.0, 5.0) - 50.4).abs() < 1e-9 && breadth(5.0, -0.2, 5.0) == 252.0 && needed(0.0, 625.0, 0.95).is_none());
    }

    #[test]
    fn a_record_that_fades_has_a_ceiling() {
        // Against the sum itself, day by day; and without fading it is needed/rate.
        let (rate, h) = (8.0, 252.0);
        let worth = |t: usize| { let w = |p: f64| (0..t).map(|a| 0.5f64.powf(a as f64 / h).powf(p)).sum::<f64>(); rate * w(1.0).powi(2) / w(2.0) };
        let t = sessions_until(3_538.0, rate, h).unwrap();
        assert!((worth(t.round() as usize) / 3_538.0 - 1.0).abs() < 0.003, "{t}");
        assert!(sessions_until(12_623.0, rate, h).is_none() && worth(20_000) < 12_623.0);
        assert!((sessions_until(1_000.0, 10.0, 1e9).unwrap() - 100.0).abs() < 1e-3);
        assert!(sessions_until(0.0, 1.0, 1.0).is_none() && sessions_until(1.0, 0.0, 1.0).is_none());
    }

    #[test]
    fn momentum_in_disguise_has_no_skill_of_its_own() {
        // Plan TUR2: momentum plus noise; only momentum forecasts. The remainder's skill is within one error of zero, on average.
        let (mut raw, mut left, mut off) = (0.0, 0.0, 0.0);
        let runs = 40;
        for s in 0..runs {
            let mut g = StdRng::seed_from_u64(s);
            let (mut obs, mut controls) = (vec![], vec![]);
            for t in 0..120 {
                for k in 0..30 {
                    let (m, e, y): (f64, f64, f64) = (g.sample(StandardNormal), g.sample(StandardNormal), g.sample(StandardNormal));
                    obs.push(ob(t, &format!("N{k}"), m + 0.5 * e, 0.1 * m + y));
                    controls.push(vec![m]);
                }
            }
            raw += information(&obs, 120, 1e9, 1).unwrap().estimate / runs as f64;
            let r = remainder(&obs, &controls, 120, 1e9, 1).unwrap();
            left += r.estimate / runs as f64;
            off += r.estimate.powi(2) * r.n_eff / runs as f64;
            assert!(remainder(&obs, &obs.iter().map(|o| vec![o.x]).collect::<Vec<_>>(), 120, 1e9, 1).unwrap().estimate == 0.0);
        }
        // 3,600 results in each run: an error of .0167, and .0026 for the average of 40.
        assert!(raw > 0.08 && left.abs() < 0.0079 && (off - 1.0).abs() < 0.68, "{raw} {left} {off}");
    }

    #[test]
    fn likeness_has_its_limits() {
        let a: Vec<f64> = (0..103).map(|i| (i as f64 * 0.7).sin()).collect();
        let b: Vec<f64> = (0..103).map(|i| (i as f64 * 0.7).sin() + (i as f64 * 1.9).cos()).collect();
        let (r, low, high) = alike(&a, &b).unwrap();
        assert!(low < r && r < high && ((high.atanh() - low.atanh()) / 2.0 - 0.1959964).abs() < 1e-6);
        assert!(alike(&a[..59], &b[..59]).is_none() && alike(&a, &[1.0; 103]).is_none());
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
