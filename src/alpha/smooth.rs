//! Trade as slowly as the signal allows (GraphAlpha plan TUR1; Tulchinsky et al., *Finding Alphas*, ch. 7).
//!
//! Profit after cost = Σ wₜ₋₁·rₜ − c·Σ|wₜ − wₜ₋₁|. Smoothing lowers both parts. Six versions are tried: as it comes, falling
//! weights over 5, 10 or 20 sessions (α = 2/(N + 1)), and a dead band of 0.5% or 1% of equity around what is held.
//! The best on the years before each fold is judged on the fold itself. The change is made only if that is better than "as it
//! comes" by 1.645 standard errors: one error, as first planned, lets noise through in one case of six.

use serde::{Deserialize, Serialize};

pub const VERSIONS: [&str; 6] = ["none", "5 days", "10 days", "20 days", "band 0.5%", "band 1%"];
const SURE: f64 = 1.645;

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    /// scores[session][name]; none: no forecast for that name on that day, so nothing is held in it.
    pub scores: Vec<Vec<Option<f64>>>,
    /// Return of each name over the session *after* the score, less market and sector where the source is judged so.
    pub returns: Vec<Vec<Option<f64>>>,
    /// Cost of trading, as a fraction of the value traded (one way).
    pub cost: f64,
    #[serde(default = "five")]
    pub folds: usize,
}

fn five() -> usize { 5 }

#[derive(Debug, Clone, Serialize)]
pub struct Version {
    pub name: &'static str,
    /// Share of the book traded in a session.
    pub traded: f64,
    /// Yearly Sharpe ratio before and after costs.
    pub before: f64,
    pub after: f64,
    /// Profit before costs for each dollar traded: the cost that the version could bear.
    pub bears: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Answer {
    pub versions: Vec<Version>,
    pub chosen: &'static str,
    /// What the choosing was worth on days it had not seen, a session, with its standard error.
    pub gain: f64,
    pub gain_se: f64,
    /// The cost the chosen version can bear is under 1.5 times the cost it has.
    pub pays: bool,
    pub sessions: usize,
}

/// Book of gross value 1 from the scores of a day; a day without any score holds nothing.
fn target(s: &[Option<f64>]) -> Vec<f64> {
    let g: f64 = s.iter().flatten().map(|v| v.abs()).sum();
    s.iter().map(|v| if g > 0.0 { v.unwrap_or(0.0) / g } else { 0.0 }).collect()
}

/// Gross profit and value traded of each session, for one version.
fn run(r: &Request, v: usize) -> (Vec<f64>, Vec<f64>) {
    let m = r.scores.first().map_or(0, Vec::len);
    let (mut held, mut slow) = (vec![0.0; m], vec![0.0; m]);
    let (mut gross, mut traded) = (Vec::new(), Vec::new());
    for (t, (s, ret)) in r.scores.iter().zip(&r.returns).enumerate() {
        let want = target(s);
        let next: Vec<f64> = match v {
            1..=3 => {
                let a = 2.0 / ([5.0, 10.0, 20.0][v - 1] + 1.0);
                for (x, w) in slow.iter_mut().zip(&want) {
                    *x = if t == 0 { *w } else { a * w + (1.0 - a) * *x };
                }
                // Averaging lets opposite scores cancel, so the book would shrink: every version holds the same gross value.
                let g: f64 = slow.iter().map(|x| x.abs()).sum();
                slow.iter().map(|x| if g > 0.0 { x / g } else { 0.0 }).collect()
            }
            4 | 5 => {
                let band = if v == 4 { 0.005 } else { 0.01 };
                held.iter().zip(&want).map(|(h, w)| if (w - h).abs() > band { *w } else { *h }).collect()
            }
            _ => want,
        };
        traded.push(next.iter().zip(&held).map(|(a, b)| (a - b).abs()).sum());
        gross.push(next.iter().zip(ret).map(|(w, x)| w * x.unwrap_or(0.0)).sum());
        held = next;
    }
    (gross, traded)
}

fn mean(v: &[f64]) -> f64 { v.iter().sum::<f64>() / v.len().max(1) as f64 }

fn sharpe(v: &[f64]) -> f64 {
    let m = mean(v);
    let s = (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len().max(2) - 1) as f64).sqrt();
    if s > 0.0 { m / s * 252f64.sqrt() } else { 0.0 }
}

pub fn choose(r: &Request) -> Result<Answer, String> {
    let n = r.scores.len();
    let m = r.scores.first().map_or(0, Vec::len);
    if n != r.returns.len() || m == 0 || r.scores.iter().chain(&r.returns).any(|d| d.len() != m) {
        return Err("a score and a return for each name and session are needed".into());
    }
    if r.scores.iter().chain(&r.returns).flatten().flatten().any(|v| !v.is_finite()) || !(r.cost.is_finite() && r.cost >= 0.0) {
        return Err("scores, returns and a cost of zero or more must be finite".into());
    }
    if r.folds < 2 || n < 60 * (r.folds + 1) {
        return Err(format!("{n} sessions are too few for {} folds of at least 60", r.folds));
    }
    let all: Vec<(Vec<f64>, Vec<f64>)> = (0..VERSIONS.len()).map(|v| run(r, v)).collect();
    let net = |v: usize, a: usize, b: usize| -> Vec<f64> { (a..b).map(|t| all[v].0[t] - r.cost * all[v].1[t]).collect() };
    let best = |a: usize, b: usize| (0..VERSIONS.len()).map(|v| (v, mean(&net(v, a, b)))).fold((0, f64::NEG_INFINITY), |x, y| if y.1 > x.1 { y } else { x }).0;
    let size = n / (r.folds + 1);
    let mut d = Vec::new();
    for f in 1..=r.folds {
        let (from, to) = (f * size, if f == r.folds { n } else { (f + 1) * size });
        let v = best(0, from);
        d.extend(net(v, from, to).iter().zip(net(0, from, to)).map(|(a, b)| a - b));
    }
    let gain = mean(&d);
    // Profits of neighbouring days are close to unrelated, but what two versions hold differs for weeks: 20 lags (Newey & West).
    let lag = 20.min(d.len() / 4);
    let cov = |k: usize| (k..d.len()).map(|t| (d[t] - gain) * (d[t - k] - gain)).sum::<f64>() / d.len() as f64;
    let var = (cov(0) + 2.0 * (1..=lag).map(|k| (1.0 - k as f64 / (lag + 1) as f64) * cov(k)).sum::<f64>()).max(0.0);
    let gain_se = (var / d.len() as f64).sqrt();
    let chosen = if gain > SURE * gain_se && gain > 0.0 { best(0, n) } else { 0 };
    let versions: Vec<Version> = (0..VERSIONS.len()).map(|v| {
        let t = mean(&all[v].1);
        Version { name: VERSIONS[v], traded: t, before: sharpe(&all[v].0), after: sharpe(&net(v, 0, n)), bears: if t > 0.0 { mean(&all[v].0) / t } else { 0.0 } }
    }).collect();
    let pays = versions[chosen].bears >= 1.5 * r.cost && versions[chosen].bears > 0.0;
    Ok(Answer { chosen: VERSIONS[chosen], pays, versions, gain, gain_se, sessions: n })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    /// Scores that are a slow forecast (half-life `slow` days) under daily noise; `skill` of the slow part comes true.
    fn world(seed: u64, n: usize, skill: f64, cost: f64) -> Request {
        let mut g = StdRng::seed_from_u64(seed);
        let mut z = || -> f64 { StandardNormal.sample(&mut g) };
        let m = 20;
        let mut deep = vec![0.0; m];
        let (mut scores, mut returns) = (Vec::new(), Vec::new());
        for _ in 0..n {
            deep.iter_mut().for_each(|x| *x = 0.97 * *x + 0.243 * z());
            scores.push(deep.iter().map(|x| Some(x + 1.5 * z())).collect());
            returns.push(deep.iter().map(|x| Some(0.02 * (skill * x + z()))).collect());
        }
        Request { scores, returns, cost, folds: 5 }
    }

    #[test]
    fn a_slow_forecast_under_daily_noise_is_slowed_down() {
        let a = choose(&world(1, 2_000, 0.1, 0.0005)).unwrap();
        assert!(["10 days", "20 days"].contains(&a.chosen) && a.gain > 2.0 * a.gain_se, "{a:?}");
        assert!(a.versions[3].traded < 0.5 * a.versions[0].traded && a.versions[3].bears > 2.0 * a.versions[0].bears);
    }

    #[test]
    fn on_noise_nothing_is_called_better_in_95_percent_of_runs() {
        let called = (0..400).filter(|s| choose(&world(1_000 + s, 600, 0.0, 0.0)).unwrap().chosen != "none").count();
        assert!(called <= 33, "{called} of 400"); // 5% and three standard errors
    }

    #[test]
    fn a_dearer_market_never_makes_it_faster() {
        for s in 0..60 {
            let speed = |c: f64| { let a = choose(&world(s, 600, 0.05, c)).unwrap(); let i = VERSIONS.iter().position(|v| *v == a.chosen).unwrap(); a.versions[i].traded };
            let (one, two) = (speed(0.0005), speed(0.001));
            assert!(two <= one + 1e-12, "seed {s}: {one} then {two}");
        }
    }

    #[test]
    fn what_cannot_pay_is_marked_and_short_records_are_refused() {
        assert!(!choose(&world(2, 600, 0.0, 0.001)).unwrap().pays);
        assert!(choose(&world(2, 300, 0.0, 0.001)).unwrap_err().contains("too few"));
    }
}
