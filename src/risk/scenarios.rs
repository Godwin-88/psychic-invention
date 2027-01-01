//! Other histories that could have happened (plan QMR3, TDR10, TUR4).
//!
//! Stationary bootstrap (Politis & Romano 1994): blocks of days of random length, geometric with a mean of 63
//! sessions, drawn with wrap-around. The same days are used for every asset, so correlation between assets
//! survives; inside a block the order of the days survives, and with it calm and nervous times. It still
//! understates the worst drawdown, so the real one is always shown beside it.
//!
//! Used for three questions:
//! - *Luck.* The same positions against re-drawn markets: what the trades give without any timing skill.
//! - *Range.* A figure of a backtest is one draw; here are 1,000.
//! - *Loss plan.* The median and the 90% point of the worst loss and of the time to recover, before the loss.

use crate::alpha::record::drawdown;
use rand::{rngs::StdRng, Rng, SeedableRng};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub const MEAN_BLOCK: f64 = 63.0;
pub const PATHS: usize = 1000;
const MOST: usize = 50_000_000; // days drawn in one request

/// Days of one history of `length` sessions out of `n`.
pub fn days(rng: &mut StdRng, n: usize, length: usize, mean_block: f64) -> Vec<u32> {
    let p = 1.0 / mean_block;
    let mut at = 0;
    (0..length)
        .map(|i| {
            at = if i == 0 || rng.random::<f64>() < p { rng.random_range(0..n) } else { (at + 1) % n };
            at as u32
        })
        .collect()
}

fn rng(seed: u64, path: usize) -> StdRng {
    // one stream for each path, so that the order of the threads changes nothing
    StdRng::seed_from_u64(seed ^ (path as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

fn check(n: usize, length: usize, paths: usize, mean_block: f64) -> Result<(), String> {
    if n < 2 || length == 0 || paths == 0 || !(mean_block >= 1.0 && mean_block.is_finite()) {
        return Err("a history needs at least 2 days to draw from, a length, a number of paths and blocks of a day or more".into());
    }
    if paths.saturating_mul(length) > MOST {
        return Err(format!("{paths} histories of {length} days are too many for one request"));
    }
    Ok(())
}

pub fn one(n: usize, length: usize, mean_block: f64, seed: u64, path: usize) -> Result<Vec<u32>, String> {
    check(n, length, 1, mean_block)?;
    Ok(days(&mut rng(seed, path), n, length, mean_block))
}

fn quantile(sorted: &[f64], p: f64) -> f64 {
    let x = p * (sorted.len() - 1) as f64;
    let (i, f) = (x.floor() as usize, x.fract());
    sorted[i] + f * (sorted[(i + 1).min(sorted.len() - 1)] - sorted[i])
}

fn sorted(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v
}

fn median(v: Vec<f64>) -> f64 {
    quantile(&sorted(v), 0.5)
}

// ── is the generator honest? ─────────────────────────────────────────────────
fn abs_autocorrelation(r: &[f64]) -> f64 {
    let a: Vec<f64> = r.iter().map(|x| x.abs()).collect();
    let m = a.iter().sum::<f64>() / a.len() as f64;
    let v: f64 = a.iter().map(|x| (x - m).powi(2)).sum();
    if v > 0.0 {
        a.windows(2).map(|w| (w[0] - m) * (w[1] - m)).sum::<f64>() / v
    } else {
        0.0
    }
}

/// Two-sample Kolmogorov-Smirnov: (distance, probability of one as large by chance).
pub fn ks(a: &[f64], b: &[f64]) -> (f64, f64) {
    let (a, b) = (sorted(a.to_vec()), sorted(b.to_vec()));
    let (na, nb) = (a.len() as f64, b.len() as f64);
    let (mut i, mut j, mut d) = (0, 0, 0.0f64);
    while i < a.len() && j < b.len() {
        let x = a[i].min(b[j]);
        while i < a.len() && a[i] <= x {
            i += 1;
        }
        while j < b.len() && b[j] <= x {
            j += 1;
        }
        d = d.max((i as f64 / na - j as f64 / nb).abs());
    }
    let en = (na * nb / (na + nb)).sqrt();
    let l = (en + 0.12 + 0.11 / en) * d;
    let p: f64 = (1..=100).map(|k| (if k % 2 == 1 { 2.0 } else { -2.0 }) * (-2.0 * (k * k) as f64 * l * l).exp()).sum();
    (d, if l < 0.2 { 1.0 } else { p.clamp(0.0, 1.0) })
}

/// The loss over `h` days that is exceeded once in a hundred times, as a positive number.
fn rare_loss(r: &[f64], h: usize) -> Vec<f64> {
    let mut sum: f64 = r[..h].iter().map(|x| x.ln_1p()).sum();
    let mut out = vec![sum.exp_m1()];
    for i in h..r.len() {
        sum += r[i].ln_1p() - r[i - h].ln_1p();
        out.push(sum.exp_m1());
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct Fit {
    pub ks_p: f64,
    pub memory_real: f64,
    pub memory_drawn: f64,
    pub loss21_real: f64,
    pub loss21_drawn: f64,
    pub worst_real: f64,
    pub worst_drawn: f64,
    pub accepted: bool,
}

/// Each asset's re-drawn histories against its own past: same distribution, same memory of nervous days
/// (within .05), same 21-day 1% loss (within a tenth).
pub fn fits(assets: &[Vec<f64>], paths: usize, mean_block: f64, seed: u64) -> Result<Vec<Fit>, String> {
    let n = assets.first().map(|a| a.len()).unwrap_or(0);
    if n < 252 || assets.iter().any(|a| a.len() != n || a.iter().any(|x| !x.is_finite() || *x <= -1.0)) {
        return Err("each asset needs the same 252 days or more of returns".into());
    }
    check(n, n * assets.len(), paths, mean_block)?;
    let draws: Vec<Vec<u32>> = (0..paths).into_par_iter().map(|p| days(&mut rng(seed, p), n, n, mean_block)).collect();
    Ok(assets
        .par_iter()
        .map(|a| {
            let each: Vec<(f64, f64, Vec<f64>, f64)> = draws
                .iter()
                .map(|d| {
                    let r: Vec<f64> = d.iter().map(|&i| a[i as usize]).collect();
                    (ks(a, &r).1, abs_autocorrelation(&r), rare_loss(&r, 21), drawdown(&r).depth)
                })
                .collect();
            let (real, memory) = (-quantile(&sorted(rare_loss(a, 21)), 0.01), abs_autocorrelation(a));
            let drawn = -quantile(&sorted(each.iter().flat_map(|e| e.2.iter().copied()).collect()), 0.01);
            let ks_p = median(each.iter().map(|e| e.0).collect());
            let m = each.iter().map(|e| e.1).sum::<f64>() / paths as f64;
            Fit {
                accepted: ks_p > 0.05 && (m - memory).abs() <= 0.05 && (drawn - real).abs() <= 0.10 * real.abs(),
                ks_p,
                memory_real: memory,
                memory_drawn: m,
                loss21_real: real,
                loss21_drawn: drawn,
                worst_real: drawdown(a).depth,
                worst_drawn: median(each.iter().map(|e| e.3).collect()),
            }
        })
        .collect())
}

// ── luck ─────────────────────────────────────────────────────────────────────
#[derive(Debug, Clone, Deserialize)]
pub struct LuckRequest {
    /// What was held over each period, by asset: shares of the capital. Or:
    #[serde(default)]
    pub weights: Vec<Vec<f64>>,
    /// Return of each asset over the same periods.
    #[serde(default)]
    pub assets: Vec<Vec<f64>>,
    /// Without positions: the record itself, whose own mean is then taken out.
    pub returns: Vec<f64>,
    pub periods_per_year: f64,
    #[serde(default = "paths")]
    pub paths: usize,
    #[serde(default = "block")]
    pub mean_block: f64,
    #[serde(default)]
    pub seed: u64,
}
fn paths() -> usize {
    PATHS
}
fn block() -> f64 {
    MEAN_BLOCK
}

#[derive(Debug, Clone, Serialize)]
pub struct Luck {
    /// 5% and 95% points of the curve of 1 at each period.
    pub low: Vec<f64>,
    pub high: Vec<f64>,
    /// Chance that the same trades without timing skill give this Sharpe ratio or more.
    pub p_value: f64,
    pub sharpe_low: f64,
    pub sharpe_high: f64,
    pub end_low: f64,
    pub end_high: f64,
    pub seed: u64,
}

fn ratio(r: &[f64]) -> f64 {
    let n = r.len() as f64;
    let m = r.iter().sum::<f64>() / n;
    let v = r.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0);
    if v > 0.0 { m / v.sqrt() } else { 0.0 }
}

pub fn luck(q: &LuckRequest) -> Result<Luck, String> {
    let n = q.returns.len();
    check(n, n, q.paths, q.mean_block)?;
    let bad = |v: &Vec<f64>| v.len() != n || v.iter().any(|x| !x.is_finite());
    if q.returns.iter().any(|x| !x.is_finite()) || q.weights.len() != q.assets.len() || q.weights.iter().any(bad) || q.assets.iter().any(bad) {
        return Err("positions and returns need the same periods, without gaps".into());
    }
    let mean = q.returns.iter().sum::<f64>() / n as f64;
    // Costs and everything else that the positions do not explain stay as they were.
    let rest: Vec<f64> = (0..n).map(|t| q.returns[t] - q.weights.iter().zip(&q.assets).map(|(w, r)| w[t] * r[t]).sum::<f64>()).collect();
    let curves: Vec<(Vec<f64>, f64)> = (0..q.paths)
        .into_par_iter()
        .map(|p| {
            let d = days(&mut rng(q.seed, p), n, n, q.mean_block);
            let r: Vec<f64> = (0..n)
                .map(|t| {
                    let i = d[t] as usize;
                    if q.weights.is_empty() {
                        q.returns[i] - mean
                    } else {
                        rest[t] + q.weights.iter().zip(&q.assets).map(|(w, a)| w[t] * a[i]).sum::<f64>()
                    }
                })
                .collect();
            let s = ratio(&r);
            let mut level = 1.0;
            (r.iter().map(|x| { level *= 1.0 + x.max(-1.0); level }).collect(), s)
        })
        .collect();
    let bands: Vec<(f64, f64)> = (0..n)
        .into_par_iter()
        .map(|t| {
            let v = sorted(curves.iter().map(|c| c.0[t]).collect());
            (quantile(&v, 0.05), quantile(&v, 0.95))
        })
        .collect();
    let s = sorted(curves.iter().map(|c| c.1).collect());
    let real = ratio(&q.returns);
    let year = q.periods_per_year.sqrt();
    Ok(Luck {
        p_value: (1 + s.iter().filter(|x| **x >= real).count()) as f64 / (q.paths + 1) as f64,
        sharpe_low: quantile(&s, 0.05) * year,
        sharpe_high: quantile(&s, 0.95) * year,
        end_low: bands[n - 1].0,
        end_high: bands[n - 1].1,
        low: bands.iter().map(|b| b.0).collect(),
        high: bands.iter().map(|b| b.1).collect(),
        seed: q.seed,
    })
}

// ── the loss plan ────────────────────────────────────────────────────────────
#[derive(Debug, Clone, Serialize)]
pub struct PlanRow {
    pub years: f64,
    pub loss_median: f64,
    pub loss_p90: f64,
    /// Longest time below an earlier peak, in years; a fall that has not ended counts as long as it lasted.
    pub under_median: f64,
    pub under_p90: f64,
}

/// Worst loss and longest time under water of re-drawn histories of this record over each horizon.
pub fn loss_plan(returns: &[f64], periods_per_year: f64, years: &[f64], paths: usize, mean_block: f64, seed: u64) -> Result<Vec<PlanRow>, String> {
    if returns.iter().any(|x| !x.is_finite() || *x <= -1.0) || !(periods_per_year > 0.0) {
        return Err("returns must be numbers above −100%".into());
    }
    years
        .iter()
        .map(|&y| {
            let len = (y * periods_per_year).round() as usize;
            check(returns.len(), len, paths, mean_block)?;
            let d: Vec<(f64, f64)> = (0..paths)
                .into_par_iter()
                .map(|p| {
                    let r: Vec<f64> = days(&mut rng(seed, p), returns.len(), len, mean_block).iter().map(|&i| returns[i as usize]).collect();
                    let d = drawdown(&r);
                    (d.depth, d.longest as f64 / periods_per_year)
                })
                .collect();
            let (a, b) = (sorted(d.iter().map(|x| x.0).collect()), sorted(d.iter().map(|x| x.1).collect()));
            Ok(PlanRow { years: y, loss_median: quantile(&a, 0.5), loss_p90: quantile(&a, 0.9), under_median: quantile(&b, 0.5), under_p90: quantile(&b, 0.9) })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_distr::StandardNormal;

    /// Returns with calm and nervous times (GARCH-like) and a little drift.
    fn market(rng: &mut StdRng, n: usize) -> Vec<f64> {
        let mut v = 1e-4f64;
        (0..n)
            .map(|_| {
                let r = v.sqrt() * rng.sample::<f64, _>(StandardNormal);
                v = 2e-6 + 0.10 * r * r + 0.88 * v;
                0.0003 + r.max(-0.5)
            })
            .collect()
    }

    #[test]
    fn blocks_have_the_right_length_and_every_day_the_same_chance() {
        let mut g = StdRng::seed_from_u64(1);
        let d = days(&mut g, 1000, 400_000, 63.0);
        let breaks = d.windows(2).filter(|w| w[1] != (w[0] + 1) % 1000).count() as f64;
        // expected 400,000/63·(1 − 1/1000) = 6,343; standard deviation √ ≈ 79, 4 of them
        assert!((breaks - 6343.0).abs() < 320.0, "{breaks}");
        let first = d.iter().filter(|x| **x < 500).count() as f64 / 4e5;
        // about 6,343 independent blocks: standard error at most .5/√6343 · √2 ≈ .009
        assert!((first - 0.5).abs() < 0.036, "{first}");
        assert_eq!(one(1000, 300, 63.0, 7, 3).unwrap(), one(1000, 300, 63.0, 7, 3).unwrap());
        assert_ne!(one(1000, 300, 63.0, 7, 3).unwrap(), one(1000, 300, 63.0, 7, 4).unwrap());
        assert!(one(1, 10, 63.0, 0, 0).is_err() && one(10, 10, 0.5, 0, 0).is_err());
    }

    #[test]
    fn blocks_keep_the_memory_of_nervous_days_and_single_days_lose_it() {
        let a = market(&mut StdRng::seed_from_u64(8), 5000);
        let f = &fits(&[a.clone()], 100, 63.0, 1).unwrap()[0];
        assert!(f.accepted, "{f:?}");
        let g = &fits(&[a], 100, 1.0, 1).unwrap()[0];
        assert!(!g.accepted && g.memory_drawn.abs() < 0.02, "{g:?}");
    }

    #[test]
    fn a_trader_without_skill_reaches_five_percent_five_percent_of_the_time() {
        // Random long/short positions held 5 days, 1,000 traders, 200 histories each: 5% ± 1.4% (2 standard errors,
        // as the plan states; the seed is fixed).
        let hits: usize = (0..1000usize)
            .into_par_iter()
            .map(|k| {
                let mut g = StdRng::seed_from_u64(1000 + k as u64);
                let a = market(&mut g, 504);
                let w: Vec<f64> = (0..101).flat_map(|_| [if g.random::<bool>() { 1.0 } else { -1.0 }; 5]).take(504).collect();
                let r = w.iter().zip(&a).map(|(x, y)| x * y).collect();
                let l = luck(&LuckRequest { weights: vec![w], assets: vec![a], returns: r, periods_per_year: 252.0, paths: 200, mean_block: 63.0, seed: k as u64 }).unwrap();
                (l.p_value <= 0.05) as usize
            })
            .sum();
        assert!((36..=64).contains(&hits), "{hits} of 1000");
    }

    #[test]
    fn a_record_without_skill_lies_inside_its_band_nine_days_in_ten() {
        // 800 records of 2 years. Days of one record are dependent, about one to two independent looks each: the
        // measured standard error of the mean is .8%; the plan asks for 90% ± 2%.
        let inside: f64 = (0..800usize)
            .into_par_iter()
            .map(|k| {
                let mut g = StdRng::seed_from_u64(77 + k as u64);
                let w: Vec<f64> = (0..101).flat_map(|_| [if g.random::<bool>() { 1.0 } else { -1.0 }; 5]).take(504).collect();
                let a: Vec<f64> = (0..504).map(|_| 0.01 * g.sample::<f64, _>(StandardNormal)).collect();
                let r: Vec<f64> = w.iter().zip(&a).map(|(x, y)| x * y).collect();
                let l = luck(&LuckRequest { weights: vec![w], assets: vec![a], returns: r.clone(), periods_per_year: 252.0, paths: 200, mean_block: 63.0, seed: k as u64 }).unwrap();
                let mut level = 1.0;
                r.iter().enumerate().filter(|(t, x)| { level *= 1.0 + **x; level >= l.low[*t] && level <= l.high[*t] }).count() as f64 / 504.0
            })
            .sum::<f64>()
            / 800.0;
        assert!((inside - 0.90).abs() < 0.02, "{inside}");
    }

    #[test]
    fn a_trader_who_knows_tomorrow_is_told_apart() {
        let mut g = StdRng::seed_from_u64(3);
        let a = market(&mut g, 504);
        let w: Vec<f64> = a.iter().map(|x| if g.random::<f64>() < 0.6 { x.signum() } else { -x.signum() }).collect();
        let r = w.iter().zip(&a).map(|(x, y)| x * y).collect();
        let l = luck(&LuckRequest { weights: vec![w], assets: vec![a], returns: r, periods_per_year: 252.0, paths: 500, mean_block: 63.0, seed: 1 }).unwrap();
        assert!(l.p_value < 0.01, "{}", l.p_value);
    }

    #[test]
    fn a_longer_wait_shows_a_worse_loss() {
        // By Lévy's identity the worst fall of a driftless walk has the law of max|B|, with median 1.149·σ√T
        // (from (4/π)·exp(−π²/8x²) = ½). Daily steps miss .583 of a step at each end (Broadie, Glasserman & Kou 1997).
        // The histories share one sample of 5,000 days: its own memory moves the median by about a tenth.
        let mut g = StdRng::seed_from_u64(6);
        let m = 0.01;
        let mut r: Vec<f64> = (0..5000).map(|_| m * g.sample::<f64, _>(StandardNormal)).collect();
        let mean = r.iter().sum::<f64>() / 5000.0;
        r.iter_mut().for_each(|x| *x -= mean);
        let p = loss_plan(&r, 252.0, &[1.0, 3.0, 10.0], 1000, 63.0, 1).unwrap();
        let want = 1.0 - (-0.01 * (1.149 * 252f64.sqrt() - 2.0 * 0.583)).exp();
        assert!((p[0].loss_median / want - 1.0).abs() < 0.1, "{:?} {want}", p[0]);
        assert!(p.windows(2).all(|w| w[1].loss_median > w[0].loss_median && w[1].under_median > w[0].under_median));
        assert!(p.iter().all(|x| x.loss_p90 > x.loss_median && x.under_p90 > x.under_median));
        assert!(loss_plan(&[0.1, f64::NAN], 252.0, &[1.0], 10, 63.0, 1).is_err());
    }
}
