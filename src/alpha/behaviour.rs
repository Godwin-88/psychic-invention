//! Three price signals, each on the return less market and sector (GraphAlpha plan SR7, QMR1; Sinclair, *Volatility
//! Trading*, ch. 6; Jegadeesh 1990; Jegadeesh & Titman 1993). **Their definitions are frozen**: the years 2011–2026 have been
//! looked at, so a change made because of them would be fitted to them.
//!
//! For day t and name i, with β and γ from the 250 days up to t, each moved one third of the way to 1, and the daily
//! remainder e = r − β·r_SPY − γ·(r_sector − β_sector·r_SPY):
//!
//! - reversal: −Σ₅ e / (s·√5), s the standard deviation of the last 60 remainders;
//! - momentum: Σ e from day −252 to day −21, over s₂₃₁·√231 of the same days;
//! - jump: z = eₜ / the volatility forecast made the day before; when |z| > 4, sign(z)·min(|z|, 8)/8, for 5 sessions.
//!
//! Reversal and momentum are ranked among the names of the day, scaled to mean 0 and spread 1, cut at ±3 and divided by 3.
//! What is known at the close of t can be traded from the close of t + 1, so that is where the outcome starts.

use crate::risk::factors::{exposures, relative, ExposureRequest};
use serde::{Deserialize, Serialize};

pub const WINDOW: usize = 252;
pub const SLOPE_DAYS: usize = 250;
const SKIP: usize = 21;
const WEEK: usize = 5;
const SPREAD_DAYS: usize = 60;
const JUMP: f64 = 4.0;
/// Names a day needs before a rank among them says anything.
pub const FEWEST_NAMES: usize = 10;

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    /// Daily returns of each name, returns[name][day]; none: not traded or not known.
    pub returns: Vec<Vec<Option<f64>>>,
    pub market: Vec<f64>,
    /// Returns of each sector's fund, and the fund of each name.
    pub funds: Vec<Vec<f64>>,
    pub sector: Vec<Option<usize>>,
    /// Forecast of the daily volatility made at each close for the next day; none: not known.
    #[serde(default)]
    pub vols: Vec<Vec<Option<f64>>>,
    /// First day to answer for; the days before it are history.
    pub from: usize,
    #[serde(default = "week")]
    pub horizon: usize,
}

fn week() -> usize { WEEK }

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub name: usize,
    pub beta: f64,
    pub gamma: Option<f64>,
    pub beta_sector: Option<f64>,
    /// Standard deviation of the remainder over the horizon.
    pub sigma: f64,
    /// Remainder of the day itself.
    pub left: f64,
    pub reversal: Option<f64>,
    pub momentum: Option<f64>,
    pub jump: Option<f64>,
    /// Return less market and sector over the horizon, from the next close; none while it is not over.
    pub outcome: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Day {
    pub day: usize,
    pub rows: Vec<Row>,
}

fn spread(v: &[f64]) -> f64 {
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len() - 1) as f64).sqrt()
}

/// Ranks (ties share theirs), mean 0 and spread 1, cut at ±3, over 3.
fn ranked(v: &[f64]) -> Vec<f64> {
    let n = v.len() as f64;
    let r: Vec<f64> = v.iter().map(|x| v.iter().filter(|y| *y < x).count() as f64 + 0.5 * (v.iter().filter(|y| *y == x).count() as f64 - 1.0)).collect();
    let m = (n - 1.0) / 2.0;
    let s = (r.iter().map(|x| (x - m).powi(2)).sum::<f64>() / n).sqrt();
    r.iter().map(|x| if s > 0.0 { ((x - m) / s).clamp(-3.0, 3.0) / 3.0 } else { 0.0 }).collect()
}

fn grown(v: &[f64]) -> f64 {
    v.iter().map(|r| 1.0 + r).product::<f64>() - 1.0
}

pub fn panel(r: &Request) -> Result<Vec<Day>, String> {
    let (m, n) = (r.returns.len(), r.market.len());
    if m == 0 || n <= WINDOW || r.sector.len() != m || r.returns.iter().any(|v| v.len() != n) || r.funds.iter().any(|v| v.len() != n) {
        return Err(format!("returns of one length, over {WINDOW} days, are needed for every name, the market and the funds"));
    }
    if !r.vols.is_empty() && (r.vols.len() != m || r.vols.iter().any(|v| v.len() != n)) {
        return Err("a volatility forecast, or none, is needed for each name and day".into());
    }
    if r.horizon == 0 || r.sector.iter().flatten().any(|s| *s >= r.funds.len()) {
        return Err("a name belongs to a fund that is not there, or the horizon is zero".into());
    }
    let bad = |v: &f64| !v.is_finite() || *v <= -1.0;
    if r.market.iter().any(bad) || r.funds.iter().flatten().any(bad) || r.returns.iter().flatten().flatten().any(bad) {
        return Err("a return is not a number above -100%".into());
    }
    let first = r.from.max(WINDOW - 1);
    (first..n).map(|t| day(r, t)).collect()
}

fn day(r: &Request, t: usize) -> Result<Day, String> {
    let n = r.market.len();
    let begin = t + 1 - WINDOW;
    let whole: Vec<(usize, Vec<f64>)> = r.returns.iter().enumerate()
        .filter_map(|(i, v)| v[begin..=t].iter().copied().collect::<Option<Vec<f64>>>().map(|v| (i, v)))
        .filter(|(_, v)| spread(&v[WINDOW - SPREAD_DAYS..]) > 1e-12).collect();
    if whole.len() < FEWEST_NAMES {
        return Ok(Day { day: t, rows: vec![] });
    }
    let recent = WINDOW - SLOPE_DAYS;
    let ex = exposures(&ExposureRequest {
        returns: whole.iter().map(|(_, v)| v[recent..].to_vec()).collect(),
        market: r.market[begin + recent..=t].to_vec(),
        funds: r.funds.iter().map(|f| f[begin + recent..=t].to_vec()).collect(),
        sector: whole.iter().map(|(i, _)| r.sector[*i]).collect(),
        styles: vec![],
    })?;
    let fund_beta = |s: usize| -> f64 {
        let (x, y) = (&r.market[begin + recent..=t], &r.funds[s][begin + recent..=t]);
        let (mx, my) = (x.iter().sum::<f64>() / x.len() as f64, y.iter().sum::<f64>() / y.len() as f64);
        x.iter().zip(y).map(|(a, b)| (a - mx) * (b - my)).sum::<f64>() / x.iter().map(|a| (a - mx).powi(2)).sum::<f64>()
    };
    let betas: Vec<f64> = (0..r.funds.len()).map(fund_beta).collect();
    let (mut rows, mut back, mut long) = (Vec::new(), Vec::new(), Vec::new());
    for (k, (i, v)) in whole.iter().enumerate() {
        let (beta, gamma, s) = (ex.market[k], ex.sector[k], r.sector[*i]);
        let bs = s.map(|s| betas[s]);
        let of = |own: f64, market: f64, fund: Option<f64>| relative(own, market, fund, beta, gamma, bs);
        let e: Vec<f64> = (0..WINDOW).map(|d| of(v[d], r.market[begin + d], s.map(|s| r.funds[s][begin + d]))).collect::<Result<_, _>>()?;
        let sd = spread(&e[WINDOW - SPREAD_DAYS..]);
        if sd <= 1e-9 {
            continue; // the name is the market or its own fund: nothing of its own is left
        }
        back.push(-e[WINDOW - WEEK..].iter().sum::<f64>() / (sd * (WEEK as f64).sqrt()));
        let old = &e[..WINDOW - SKIP];
        long.push(old.iter().sum::<f64>() / (spread(old) * (old.len() as f64).sqrt()));
        let jump = (!r.vols.is_empty()).then(|| {
            (0..WEEK).find_map(|ago| {
                let d = t - ago;
                let vol = r.vols[*i][d - 1].filter(|v| *v > 0.0)?;
                let z = e[WINDOW - 1 - ago] / vol;
                (z.abs() > JUMP).then(|| z.signum() * z.abs().min(2.0 * JUMP) / (2.0 * JUMP))
            })
        }).flatten();
        let (a, b) = (t + 2, t + 1 + r.horizon); // returns from the next close on
        let outcome = if b < n {
            match r.returns[*i][a..=b].iter().copied().collect::<Option<Vec<f64>>>() {
                Some(own) => Some(of(grown(&own), grown(&r.market[a..=b]), s.map(|s| grown(&r.funds[s][a..=b])))?),
                None => None,
            }
        } else {
            None
        };
        rows.push(Row { name: *i, beta, gamma, beta_sector: bs, sigma: sd * (r.horizon as f64).sqrt(), left: e[WINDOW - 1], reversal: None, momentum: None, jump, outcome });
    }
    if rows.len() < FEWEST_NAMES {
        return Ok(Day { day: t, rows: vec![] });
    }
    for (row, (a, b)) in rows.iter_mut().zip(ranked(&back).into_iter().zip(ranked(&long))) {
        (row.reversal, row.momentum) = (Some(a), Some(b));
    }
    Ok(Day { day: t, rows })
}

/// Mean correlation of the names' remainders over the same days: remainders[name][day]. Each pair counts once.
pub fn mean_correlation(v: &[Vec<f64>]) -> Result<f64, String> {
    let (m, n) = (v.len(), v.first().map_or(0, Vec::len));
    if m < 2 || n < 20 || v.iter().any(|x| x.len() != n || x.iter().any(|a| !a.is_finite())) {
        return Err("at least two names over the same 20 days are needed".into());
    }
    // Σ of all correlations = |Σ zᵢ|² with zᵢ of length 1, so no pair has to be visited.
    let mut sum = vec![0.0; n];
    let mut k = 0.0;
    for x in v {
        let mean = x.iter().sum::<f64>() / n as f64;
        let size = x.iter().map(|a| (a - mean).powi(2)).sum::<f64>().sqrt();
        if size > 0.0 {
            sum.iter_mut().zip(x).for_each(|(s, a)| *s += (a - mean) / size);
            k += 1.0;
        }
    }
    if k < 2.0 {
        return Err("fewer than two names move".into());
    }
    Ok((sum.iter().map(|s| s * s).sum::<f64>() - k) / (k * (k - 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    fn world(m: usize, n: usize, back: f64, seed: u64) -> Request {
        // A remainder of which the share `back` of each day is undone over the days after it.
        let mut g = StdRng::seed_from_u64(seed);
        let mut z = || -> f64 { StandardNormal.sample(&mut g) };
        let market: Vec<f64> = (0..n).map(|_| 0.01 * z()).collect();
        let funds: Vec<Vec<f64>> = (0..2).map(|_| market.iter().map(|x| 1.1 * x + 0.006 * z()).collect()).collect();
        let returns = (0..m).map(|i| {
            let mut level = 0.0;
            (0..n).map(|t| {
                let was = level;
                level = (1.0 - back) * level + 0.01 * z();
                Some(1.2 * market[t] + 0.8 * (funds[i % 2][t] - 1.1 * market[t]) + level - was)
            }).collect()
        }).collect();
        Request { returns, market, funds, sector: (0..m).map(|i| Some(i % 2)).collect(), vols: vec![], from: 0, horizon: 5 }
    }

    fn link(d: &[Day], f: impl Fn(&Row) -> Option<f64>) -> f64 {
        let v: Vec<(f64, f64)> = d.iter().flat_map(|d| &d.rows).filter_map(|r| Some((f(r)?, r.outcome? / r.sigma))).collect();
        let s = |f: &dyn Fn(&(f64, f64)) -> f64| v.iter().map(f).sum::<f64>();
        s(&|p| p.0 * p.1) / (s(&|p| p.0 * p.0) * s(&|p| p.1 * p.1)).sqrt()
    }

    #[test]
    fn what_is_undone_is_forecast_by_the_reversal_and_noise_by_nothing() {
        let d = panel(&world(20, 700, 0.05, 1)).unwrap();
        assert!(d.len() == 700 - WINDOW + 1 && d.iter().all(|d| d.rows.len() == 20));
        assert!(link(&d, |r| r.reversal) > 0.08, "{}", link(&d, |r| r.reversal));
        let d = panel(&world(20, 1_500, 0.0, 2)).unwrap();
        // 1,250 days of 20 names over 5 days: about 5,000 separate results, an error of .014.
        assert!(link(&d, |r| r.reversal).abs() < 0.043 && link(&d, |r| r.momentum).abs() < 0.043);
    }

    #[test]
    fn nothing_later_changes_a_score() {
        let mut r = world(12, 400, 0.02, 3);
        r.vols = vec![vec![Some(0.01); 400]; 12];
        r.from = 300;
        let before = panel(&r).unwrap();
        r.returns.iter_mut().for_each(|v| v[301..].iter_mut().for_each(|x| *x = Some(-0.3)));
        r.market[301..].iter_mut().for_each(|x| *x = 0.2);
        r.funds.iter_mut().for_each(|f| f[301..].iter_mut().for_each(|x| *x = -0.1));
        r.vols.iter_mut().for_each(|v| v[300..].iter_mut().for_each(|x| *x = Some(9.0)));
        let after = panel(&r).unwrap();
        for (a, b) in before[0].rows.iter().zip(&after[0].rows) {
            assert!(a.reversal == b.reversal && a.momentum == b.momentum && a.beta == b.beta && a.jump == b.jump && a.outcome != b.outcome);
        }
    }

    #[test]
    fn the_outcome_starts_at_the_next_close() {
        let mut r = world(12, 300, 0.0, 4);
        r.returns.iter_mut().for_each(|v| v[281..].iter_mut().for_each(|x| *x = Some(0.0)));
        r.market[281..].iter_mut().for_each(|x| *x = 0.0);
        r.funds.iter_mut().for_each(|f| f[281..].iter_mut().for_each(|x| *x = 0.0));
        r.returns[3][281] = Some(0.5); // the day after the score: cannot be earned
        r.returns[3][286] = Some(0.1); // the last day of five
        r.returns[3][287] = Some(0.7); // too late
        r.from = 280;
        let d = &panel(&r).unwrap()[0];
        assert!((d.rows[3].outcome.unwrap() - 0.1).abs() < 1e-12 && d.rows[4].outcome == Some(0.0));
    }

    #[test]
    fn a_jump_lasts_five_sessions() {
        let mut r = world(12, 320, 0.0, 5);
        r.vols = vec![vec![Some(0.011); 320]; 12];
        r.returns[2][290] = Some(r.returns[2][290].unwrap() + 0.07); // above 4 and below 8 deviations
        r.returns[5][290] = Some(r.returns[5][290].unwrap() - 0.20); // cut at 8
        r.from = 289;
        let d = panel(&r).unwrap();
        let at = |k: usize, i: usize| d[k].rows[i].jump;
        assert!(at(0, 2).is_none() && at(6, 2).is_none() && (1..=5).all(|k| at(k, 2).is_some_and(|v| v > 0.5 && v < 1.0) && at(k, 5) == Some(-1.0)), "{:?}", at(1, 2));
    }

    #[test]
    fn a_name_with_a_gap_is_left_out_and_few_names_are_not_ranked() {
        let mut r = world(12, 300, 0.0, 6);
        r.returns[7][200] = None;
        r.from = 299;
        let d = panel(&r).unwrap();
        assert!(d[0].rows.len() == 11 && d[0].rows.iter().all(|x| x.name != 7));
        r.returns.iter_mut().take(5).for_each(|v| v[250] = None);
        assert!(panel(&r).unwrap()[0].rows.is_empty());
        assert!(panel(&world(12, 252, 0.0, 6)).is_err());
    }

    #[test]
    fn mean_correlation_is_that_of_all_pairs() {
        let a: Vec<f64> = (0..50).map(|i| (i as f64).sin()).collect();
        let b: Vec<f64> = a.iter().map(|x| -2.0 * x + 1.0).collect();
        assert!((mean_correlation(&[a.clone(), b.clone()]).unwrap() + 1.0).abs() < 1e-12);
        assert!((mean_correlation(&[a.clone(), b, a]).unwrap() + 1.0 / 3.0).abs() < 1e-12);
    }
}
