//! Does a price turn back, or only look like it? (GraphAlpha plan HMR4, O11.)
//!
//! The variance ratio VR(q) = var of q-day moves ÷ (q × var of one-day moves), overlapping and corrected for bias (Lo &
//! MacKinlay 1988), is below 1 when moves are undone. On short records it is below 1 for most random walks too, so the limit
//! is not a fixed number: the same record is drawn again 2,000 times with the sign of each day's move at random. That keeps
//! its length and the order of its calm and wild days and removes every link between days (Wu 1986; Kim 2006).

use rand::{rngs::StdRng, Rng, SeedableRng};
use serde::{Deserialize, Serialize};

pub const FEWEST: usize = 250;
pub const WALKS: usize = 2_000;

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    /// Daily moves of the logarithm of the price, oldest first.
    pub moves: Vec<f64>,
    #[serde(default = "month")]
    pub days: usize,
    /// Days in which half of a move is undone, if it is: what "turns back" is compared with for the likelihood ratio.
    #[serde(default = "month_f")]
    pub half_life: f64,
    #[serde(default)]
    pub seed: u64,
}

fn month() -> usize { 21 }
fn month_f() -> f64 { 21.0 }

#[derive(Debug, Clone, Serialize)]
pub struct Answer {
    /// "turns back", "goes on", "no sign of either", or "cannot tell" under 250 days.
    pub verdict: &'static str,
    pub ratio: Option<f64>,
    /// Where 5% of random walks with these calm and wild days lie below, and 5% above.
    pub low: Option<f64>,
    pub high: Option<f64>,
    /// Share of random walks with a ratio this low or lower, and this high or higher.
    pub p_back: Option<f64>,
    pub p_on: Option<f64>,
    /// How much likelier this ratio is if moves are undone with the given half-life than if nothing links the days.
    pub likelihood_ratio: Option<f64>,
}

/// VR(q) about a mean of zero drift, from sums of overlapping q-day moves.
fn ratio(x: &[f64], q: usize) -> f64 {
    let n = x.len();
    let one = x.iter().map(|v| v * v).sum::<f64>() / n as f64;
    let mut s: f64 = x[..q].iter().sum();
    let mut sum = s * s;
    for t in q..n {
        s += x[t] - x[t - q];
        sum += s * s;
    }
    let m = q as f64 * (n - q + 1) as f64;
    sum / m / one
}

pub fn judge(r: &Request) -> Result<Answer, String> {
    with(r, WALKS, true)
}

/// `walks` may be any number: the share (1 + k)/(walks + 1) is an exact test at each of them (Barnard 1963), only coarser.
fn with(r: &Request, count: usize, compare: bool) -> Result<Answer, String> {
    let n = r.moves.len();
    if r.days < 2 || !(r.half_life.is_finite() && r.half_life > 0.0) || r.moves.iter().any(|v| !v.is_finite()) {
        return Err("moves must be finite, over at least two days".into());
    }
    if n < FEWEST.max(5 * r.days) {
        return Ok(Answer { verdict: "cannot tell", ratio: None, low: None, high: None, p_back: None, p_on: None, likelihood_ratio: None });
    }
    let m = r.moves.iter().sum::<f64>() / n as f64;
    let x: Vec<f64> = r.moves.iter().map(|v| v - m).collect();
    if x.iter().all(|v| v.abs() < 1e-15) {
        return Err("the price never moves".into());
    }
    let seen = ratio(&x, r.days);
    let mut g = StdRng::seed_from_u64(r.seed);
    let keep = 0.5f64.powf(1.0 / r.half_life); // of a deviation, from one day to the next
    let (mut walks, mut turning) = (Vec::with_capacity(count), Vec::with_capacity(count));
    let centred = |v: &mut Vec<f64>| { let m = v.iter().sum::<f64>() / n as f64; v.iter_mut().for_each(|a| *a -= m); };
    for _ in 0..count {
        let mut w: Vec<f64> = x.iter().map(|v| if g.random::<bool>() { *v } else { -*v }).collect();
        if compare {
            // The same shocks, pulled back to a level: dₜ = keep·dₜ₋₁ + eₜ, and the move is dₜ − dₜ₋₁.
            let mut d = 0.0;
            let mut b: Vec<f64> = w.iter().map(|e| { let was = d; d = keep * d + e; d - was }).collect();
            centred(&mut b);
            turning.push(ratio(&b, r.days));
        }
        centred(&mut w);
        walks.push(ratio(&w, r.days));
    }
    walks.sort_by(f64::total_cmp);
    let share = |f: &dyn Fn(f64) -> bool| (1 + walks.iter().filter(|v| f(**v)).count()) as f64 / (count + 1) as f64;
    let (p_back, p_on) = (share(&|v| v <= seen), share(&|v| v >= seen));
    let verdict = if p_back < 0.05 { "turns back" } else if p_on < 0.05 { "goes on" } else { "no sign of either" };
    // Densities of the ratio under both, on the log scale, where they are close to normal.
    let density = |v: &[f64]| {
        if v.len() < 2 {
            return f64::NAN;
        }
        let l: Vec<f64> = v.iter().map(|a| a.ln()).collect();
        let m = l.iter().sum::<f64>() / l.len() as f64;
        let s = (l.iter().map(|a| (a - m).powi(2)).sum::<f64>() / (l.len() - 1) as f64).sqrt();
        -s.ln() - 0.5 * ((seen.ln() - m) / s).powi(2)
    };
    let lr = (density(&turning) - density(&walks)).exp();
    Ok(Answer { verdict, ratio: Some(seen), low: Some(walks[count / 20]), high: Some(walks[count - 1 - count / 20]), p_back: Some(p_back), p_on: Some(p_on), likelihood_ratio: (compare && lr.is_finite()).then_some(lr) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;
    use rand_distr::{Distribution, StandardNormal};

    fn walk(seed: u64, n: usize, pull: f64) -> Vec<f64> {
        // Calm and wild stretches: the daily spread itself moves slowly.
        let mut g = StdRng::seed_from_u64(seed);
        let (mut h, mut d) = (0.0f64, 0.0f64);
        (0..n).map(|_| {
            let (a, b): (f64, f64) = (StandardNormal.sample(&mut g), StandardNormal.sample(&mut g));
            h = 0.97 * h + 0.15 * a;
            let was = d;
            d = (1.0 - pull) * d + 0.01 * h.exp() * b;
            d - was
        }).collect()
    }

    fn called(n: usize, runs: u64, pull: f64) -> f64 {
        (0..runs).into_par_iter().filter(|s| with(&Request { moves: walk(50_000 + s, n, pull), days: 21, half_life: 21.0, seed: *s }, 399, false).unwrap().verdict == "turns back").count() as f64 / runs as f64
    }

    #[test]
    fn random_walks_are_called_turning_back_five_percent_of_the_time_250_days() {
        let p = called(250, 4_000, 0.0);
        assert!((p - 0.05).abs() < 0.01, "{p}"); // standard error .34 points
    }

    #[test]
    fn random_walks_are_called_turning_back_five_percent_of_the_time_1000_days() {
        let p = called(1_000, 4_000, 0.0);
        assert!((p - 0.05).abs() < 0.01, "{p}");
    }

    #[test]
    fn random_walks_are_called_turning_back_five_percent_of_the_time_3771_days() {
        let p = called(3_771, 2_000, 0.0);
        assert!((p - 0.05).abs() < 0.01, "{p}");
    }

    #[test]
    fn a_price_that_is_pulled_back_is_found_and_a_short_record_says_nothing() {
        let p = called(1_000, 200, 1.0 - 0.5f64.powf(1.0 / 5.0));
        assert!(p > 0.9, "{p}");
        let a = judge(&Request { moves: walk(1, 249, 0.1), days: 21, half_life: 21.0, seed: 0 }).unwrap();
        assert!(a.verdict == "cannot tell" && a.ratio.is_none() && a.likelihood_ratio.is_none());
        // A likelihood ratio is 1 on average when nothing links the days, and above 1 more often than not when moves are undone.
        let ratios = |pull: f64| -> Vec<f64> {
            (0..400u64).into_par_iter().map(|s| with(&Request { moves: walk(90_000 + s, 1_000, pull), days: 21, half_life: 21.0, seed: s }, 300, true).unwrap().likelihood_ratio.unwrap()).collect()
        };
        let (free, back) = (ratios(0.0), ratios(1.0 - 0.5f64.powf(1.0 / 21.0)));
        let mean = free.iter().sum::<f64>() / 400.0;
        let above = back.iter().filter(|v| **v > 1.0).count();
        assert!((mean - 1.0).abs() < 0.25 && above > 250, "{mean} {above}");
    }

    #[test]
    fn moves_that_alternate_or_repeat() {
        // +1, −1, …: every two-day move is zero. The same move in pairs: VR(2) = 1.5.
        assert!(ratio(&(0..400).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect::<Vec<_>>(), 2) < 1e-12);
        let pairs: Vec<f64> = (0..400).map(|i| if (i / 2) % 2 == 0 { 1.0 } else { -1.0 }).collect();
        assert!((ratio(&pairs, 2) - 1.0).abs() < 0.01); // ++−−: half of the two-day moves are 2, half are 0
    }
}
