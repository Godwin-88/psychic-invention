//! Performance figures with their error (plan SR10) and beside luck (TDR10).
//!
//! The Sharpe ratio of n periods has standard error √((1 + ½SR²)/n) per period (Lo 2002; Sinclair, *Volatility
//! Trading*, ch. 9); both are brought to a year with √(periods per year) of the *true* sampling frequency.
//! After 1, 4 and 10 years a ratio of .5 is known to ±1.0, ±.5 and ±.32.
//!
//! Arcsine law (Lévy 1939; Taleb, *Dynamic Hedging*, ch. 14; Feller I, ch. III): the share of time a game without
//! skill spends in profit is most often near 0 or near 1. P(share ≤ x) = (2/π)·asin √x.
//!
//! Longest run of losses by luck: with n periods and a loss probability q, ln(n(1 − q))/ln(1/q) + γ/ln(1/q) − ½
//! (Schilling 1990, *The Longest Run of Heads*).

use super::selection::{sharpe_stats, EULER_GAMMA};
use serde::Serialize;

pub const ENOUGH: usize = 60;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drawdown {
    /// Largest fall from a peak, as a share of the peak.
    pub depth: f64,
    /// Positions in the curve (0 = start): the peak before the deepest point, the deepest point, the recovery.
    pub peak: usize,
    pub trough: usize,
    pub recovered: Option<usize>,
    /// Longest time below an earlier peak, in periods; also of a fall that still lasts.
    pub longest: usize,
}

/// Of the compounded curve. People give up on the length, not the depth (Chan ch. 3).
pub fn drawdown(returns: &[f64]) -> Drawdown {
    let (mut level, mut top, mut top_at) = (1.0, 1.0, 0usize);
    let mut d = Drawdown { depth: 0.0, peak: 0, trough: 0, recovered: Some(0), longest: 0 };
    for (i, r) in returns.iter().enumerate() {
        level *= 1.0 + r;
        if level >= top {
            if d.recovered.is_none() {
                d.recovered = Some(i + 1);
            }
            (top, top_at) = (level, i + 1);
        } else {
            d.longest = d.longest.max(i + 1 - top_at);
            if 1.0 - level / top > d.depth {
                (d.depth, d.peak, d.trough, d.recovered) = (1.0 - level / top, top_at, i + 1, None);
            }
        }
    }
    d
}

/// P(share of time in profit ≤ x) without skill.
pub fn arcsine(x: f64) -> f64 {
    std::f64::consts::FRAC_2_PI * x.clamp(0.0, 1.0).sqrt().asin()
}

/// Chance of at least one run of `k` or more successes in `n` independent trials of chance `p`: exact, by the length of the run
/// that is going on (Sinclair, *Volatility Trading* ch. 8: 8 wins in a row in 100 trades at 55% are no wonder).
pub fn run_chance(n: usize, k: usize, p: f64) -> Result<f64, String> {
    if k == 0 || n > 1_000_000 || k > 10_000 || !(0.0..=1.0).contains(&p) {
        return Err("a run of at least 1, up to a million trials and a chance in [0, 1]".into());
    }
    if k > n {
        return Ok(0.0);
    }
    let mut at = vec![0.0; k]; // at[j]: no run yet, the last j trials were successes
    at[0] = 1.0;
    let mut done = 0.0;
    for _ in 0..n {
        let open: f64 = at.iter().sum();
        done += at[k - 1] * p;
        for j in (1..k).rev() {
            at[j] = at[j - 1] * p;
        }
        at[0] = open * (1.0 - p);
    }
    Ok(done.clamp(0.0, 1.0))
}

pub fn longest_run_by_luck(n: usize, q: f64) -> f64 {
    if n == 0 || !(q > 0.0) {
        return 0.0;
    }
    if q >= 1.0 {
        return n as f64;
    }
    let l = (1.0 / q).ln();
    (((n as f64 * (1.0 - q)).ln() + EULER_GAMMA) / l - 0.5).clamp(0.0, n as f64)
}

#[derive(Debug, Clone, Serialize)]
pub struct Record {
    pub n: usize,
    pub years: f64,
    /// None under 60 periods: too few to say.
    pub sharpe: Option<f64>,
    pub sharpe_error: Option<f64>,
    /// Compounded growth a year; None for less than a year, where a yearly figure is a guess.
    pub annual_return: Option<f64>,
    pub total_return: f64,
    pub annual_vol: Option<f64>,
    pub hit_rate: Option<f64>,
    pub average_win: Option<f64>,
    pub average_loss: Option<f64>,
    pub longest_losing_run: usize,
    pub longest_losing_run_by_luck: f64,
    pub drawdown: Drawdown,
    pub skew: Option<f64>,
    pub worst: f64,
    pub worst_over_average_win: Option<f64>,
    /// Share of the periods at which the curve stood above its start.
    pub time_in_profit: f64,
    /// Chance that a game without skill stands above its start at least as long.
    pub time_in_profit_by_luck: f64,
}

pub fn figures(returns: &[f64], periods_per_year: f64) -> Result<Record, String> {
    if returns.is_empty() || returns.iter().any(|r| !r.is_finite() || *r < -1.0) {
        return Err("a record needs returns that are numbers and not below −100%".into());
    }
    if !(periods_per_year.is_finite() && periods_per_year > 0.0) {
        return Err("periods_per_year must be positive".into());
    }
    let n = returns.len();
    let years = n as f64 / periods_per_year;
    let stats = sharpe_stats(returns);
    let wins: Vec<f64> = returns.iter().copied().filter(|r| *r > 0.0).collect();
    let losses: Vec<f64> = returns.iter().copied().filter(|r| *r < 0.0).collect();
    let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let (mut run, mut longest, mut level, mut above) = (0, 0, 1.0, 0usize);
    for r in returns {
        run = if *r < 0.0 { run + 1 } else { 0 };
        longest = longest.max(run);
        level *= 1.0 + r;
        above += (level > 1.0) as usize;
    }
    let share = above as f64 / n as f64;
    let worst = returns.iter().copied().fold(f64::INFINITY, f64::min);
    let q = losses.len() as f64 / n as f64;
    let active = wins.len() + losses.len();
    let s = stats.as_ref().filter(|_| n >= ENOUGH);
    Ok(Record {
        n,
        years,
        sharpe: s.map(|s| s.sharpe * periods_per_year.sqrt()),
        sharpe_error: s.map(|s| ((1.0 + 0.5 * s.sharpe * s.sharpe) / n as f64 * periods_per_year).sqrt()),
        annual_return: (years >= 1.0 && level > 0.0).then(|| level.powf(1.0 / years) - 1.0),
        total_return: level - 1.0,
        annual_vol: stats.as_ref().map(|s| s.sd * periods_per_year.sqrt()),
        hit_rate: (active > 0).then(|| wins.len() as f64 / active as f64),
        average_win: mean(&wins),
        average_loss: mean(&losses),
        longest_losing_run: longest,
        longest_losing_run_by_luck: longest_run_by_luck(n, q),
        drawdown: drawdown(returns),
        skew: stats.as_ref().map(|s| s.skew),
        worst,
        worst_over_average_win: mean(&wins).map(|w| (-worst).max(0.0) / w),
        time_in_profit: share,
        time_in_profit_by_luck: 1.0 - arcsine(share),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_wins_in_a_row_are_luck_in_31_of_100_records() {
        assert!((run_chance(100, 8, 0.55).unwrap() - 0.31).abs() < 0.01, "{}", run_chance(100, 8, 0.55).unwrap());
        assert!((run_chance(3, 2, 0.5).unwrap() - 3.0 / 8.0).abs() < 1e-15);
        assert_eq!((run_chance(5, 6, 0.9).unwrap(), run_chance(5, 5, 1.0).unwrap(), run_chance(5, 1, 0.0).unwrap()), (0.0, 1.0, 0.0));
        assert!((run_chance(50, 1, 0.02).unwrap() - (1.0 - 0.98f64.powi(50))).abs() < 1e-12);
        assert!(run_chance(5, 0, 0.5).is_err() && run_chance(5, 2, f64::NAN).is_err());
    }

    use rand::{rngs::StdRng, Rng, SeedableRng};
    use rand_distr::StandardNormal;

    #[test]
    fn the_band_of_a_sharpe_ratio_of_a_half_after_1_4_and_10_years() {
        for (years, band) in [(1usize, 1.0), (4, 0.5), (10, 0.32)] {
            let n = 252 * years;
            // two values with exactly this mean and standard deviation
            let (sd, m) = (0.01, 0.5 * 0.01 / 252f64.sqrt());
            let k = sd * ((n - 1) as f64 / n as f64).sqrt();
            let r: Vec<f64> = (0..n).map(|i| m + if i % 2 == 0 { k } else { -k }).collect();
            let f = figures(&r, 252.0).unwrap();
            assert!((f.sharpe.unwrap() - 0.5).abs() < 1e-9);
            assert!((f.sharpe_error.unwrap() - band).abs() < 0.005, "{years}: {:?}", f.sharpe_error);
        }
    }

    #[test]
    fn sampling_every_five_days_gives_the_same_yearly_ratio() {
        // Independent days: sums of 5 have 5 times the mean and √5 times the deviation. 200,000 days: the standard
        // error of each ratio is .036, of their difference less; 4 of them allowed.
        let mut rng = StdRng::seed_from_u64(2);
        let d: Vec<f64> = (0..200_000).map(|_| 0.0006 + 0.01 * rng.sample::<f64, _>(StandardNormal)).collect();
        let w: Vec<f64> = d.chunks(5).map(|c| c.iter().sum()).collect();
        let a = figures(&d, 252.0).unwrap().sharpe.unwrap();
        let b = figures(&w, 252.0 / 5.0).unwrap().sharpe.unwrap();
        assert!((a - b).abs() < 0.14, "{a} {b}");
    }

    #[test]
    fn under_sixty_periods_there_is_no_ratio_and_bad_input_is_an_error() {
        let f = figures(&[0.01, -0.02, 0.01], 252.0).unwrap();
        assert!(f.sharpe.is_none() && f.sharpe_error.is_none() && f.annual_return.is_none() && f.n == 3);
        assert!(figures(&[], 252.0).is_err());
        assert!(figures(&[f64::NAN], 252.0).is_err());
        assert!(figures(&[-1.5], 252.0).is_err());
        assert!(figures(&[0.1], 0.0).is_err());
    }

    #[test]
    fn arcsine_law_37_percent_at_the_ends_and_11_in_the_middle() {
        // A year without skill: under one month or over eleven in profit, and between five and seven months.
        assert!((arcsine(1.0 / 12.0) + 1.0 - arcsine(11.0 / 12.0) - 0.37).abs() < 0.005);
        assert!((arcsine(7.0 / 12.0) - arcsine(5.0 / 12.0) - 0.11).abs() < 0.005);
        assert!((arcsine(0.5) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn drawdown_has_a_depth_and_a_length() {
        let d = drawdown(&[0.1, -0.5, 0.5, 0.4, -0.1, -0.1]);
        // 1.1 → .55 → .825 → 1.155 (new peak) → 1.0395 → .93555
        assert!((d.depth - 0.5).abs() < 1e-12);
        assert_eq!((d.peak, d.trough, d.recovered, d.longest), (1, 2, Some(4), 2));
        let open = drawdown(&[-0.1, 0.0, 0.0]);
        assert_eq!((open.recovered, open.longest), (None, 3));
        assert_eq!(drawdown(&[0.1, 0.1]).depth, 0.0);
    }

    #[test]
    fn the_longest_losing_run_by_luck_agrees_with_simulation() {
        // Schilling's formula is good to about .2 for these sizes; 4 standard errors are .1.
        let mut rng = StdRng::seed_from_u64(4);
        for (n, q) in [(250usize, 0.5), (1000, 0.45), (1000, 0.3)] {
            let mean = (0..4000)
                .map(|_| {
                    let (mut run, mut top) = (0, 0);
                    for _ in 0..n {
                        run = if rng.random::<f64>() < q { run + 1 } else { 0 };
                        top = top.max(run);
                    }
                    top as f64
                })
                .sum::<f64>()
                / 4000.0;
            let f = longest_run_by_luck(n, q);
            assert!((f - mean).abs() < 0.3, "{n} {q}: {f} {mean}");
        }
    }
}
