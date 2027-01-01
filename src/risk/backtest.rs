//! Was yesterday's risk figure right? Scores of daily VaR and ES forecasts (GraphAlpha plan TFR2, HR2).
//!
//! - Coverage: Kupiec (1995), LR = −2 ln[(1−p)^(n−x)·p^x] + 2 ln[(1−x/n)^(n−x)·(x/n)^x] (Hull 22.8), limit 3.84.
//! - Independence: Christoffersen (1998): is a break more likely the day after a break? Limit 3.84.
//! - Size: Acerbi & Szekely (2014), Z₂ = 1 − Σ(Lₜ·1[Lₜ > VaRₜ]/ESₜ)/(n·p), p the level of VaR and ES alike.
//!   0 when right, negative when losses are larger or more frequent. −0.70 at 5% for 250 days at 97.5%.
//!
//! One year of scores is weak evidence: a pass never lowers a charge.

use serde::{Deserialize, Serialize};

pub const LR_LIMIT: f64 = 3.841_458_820_694_124;
pub const YEAR: usize = 250;
pub const Z2_BAD: f64 = -1.9;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Day {
    /// Loss of the book actually held (positive = money lost).
    pub loss: f64,
    pub var: f64,
    /// VaR and ES at the level of ES, for Z₂.
    pub var_es: f64,
    pub es: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub days: Vec<Day>,
    #[serde(default = "c99")]
    pub confidence: f64,
    #[serde(default = "c975")]
    pub es_level: f64,
}

fn c99() -> f64 { 0.99 }
fn c975() -> f64 { super::tail::ES_LEVEL }

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Score {
    pub n: usize,
    pub breaks: usize,
    pub coverage_lr: f64,
    pub cluster_lr: f64,
    pub z2: f64,
    /// "short" (fewer than 250 days), "ok", "watch" (6 breaks) or "bad" (10 breaks, or Z₂ below −1.9).
    pub verdict: &'static str,
    /// What the charge is multiplied by until a person has looked.
    pub charge: f64,
}

/// k·ln(x), with 0·ln 0 = 0.
fn kln(k: f64, x: f64) -> f64 {
    if k == 0.0 { 0.0 } else { k * x.ln() }
}

pub fn kupiec(breaks: usize, n: usize, p: f64) -> f64 {
    let (x, n) = (breaks as f64, n as f64);
    let l = |q: f64| kln(n - x, 1.0 - q) + kln(x, q);
    (2.0 * (l(x / n) - l(p))).max(0.0)
}

pub fn christoffersen(hit: &[bool]) -> f64 {
    let mut c = [[0.0_f64; 2]; 2];
    for w in hit.windows(2) {
        c[w[0] as usize][w[1] as usize] += 1.0;
    }
    let row = |r: [f64; 2]| kln(r[0], r[0] / (r[0] + r[1])) + kln(r[1], r[1] / (r[0] + r[1]));
    (2.0 * (row(c[0]) + row(c[1]) - row([c[0][0] + c[1][0], c[0][1] + c[1][1]]))).max(0.0)
}

pub fn z2(days: &[Day], level: f64) -> f64 {
    let s: f64 = days.iter().filter(|d| d.loss > d.var_es && d.es > 0.0).map(|d| d.loss / d.es).sum();
    1.0 - s / (days.len() as f64 * (1.0 - level))
}

/// The whole record for the tests, the last 250 days for the action.
pub fn score(q: &Request) -> Result<Score, String> {
    let d = &q.days;
    if !(q.confidence > 0.5 && q.confidence < 1.0 && q.es_level > 0.5 && q.es_level < 1.0) {
        return Err("the levels must be between 0.5 and 1".into());
    }
    if d.iter().any(|x| ![x.loss, x.var, x.var_es, x.es].iter().all(|v| v.is_finite()) || x.var < 0.0 || x.es < 0.0) {
        return Err("a forecast or result is missing".into());
    }
    if d.is_empty() {
        return Ok(Score { n: 0, breaks: 0, coverage_lr: 0.0, cluster_lr: 0.0, z2: 0.0, verdict: "short", charge: 1.0 });
    }
    let hit: Vec<bool> = d.iter().map(|x| x.loss > x.var).collect();
    let last = &d[d.len().saturating_sub(YEAR)..];
    let breaks = last.iter().filter(|x| x.loss > x.var).count();
    let z = z2(last, q.es_level);
    // Many breaks in a short record are no less alarming: only good news needs the full year.
    let bad = breaks >= 10 || (d.len() >= YEAR && z < Z2_BAD);
    let verdict = if bad { "bad" } else if breaks >= 6 { "watch" } else if d.len() < YEAR { "short" } else { "ok" };
    Ok(Score {
        n: d.len(),
        breaks,
        coverage_lr: kupiec(hit.iter().filter(|h| **h).count(), d.len(), 1.0 - q.confidence),
        cluster_lr: christoffersen(&hit),
        z2: z,
        verdict,
        charge: if bad { 1.5 } else { 1.0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::risk::stats::norm_ppf;

    fn rng(x: &mut u64) -> f64 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        ((*x >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    #[test]
    fn hull_and_the_plan() {
        // By hand, 12 breaks in 600 days: 2·[588·ln(.98/.99) + 12·ln 2]. SPY under the old rule: 1.57% of 5,032 days.
        assert!((kupiec(12, 600, 0.01) - 2.0 * (588.0 * (0.98_f64 / 0.99).ln() + 12.0 * 2.0_f64.ln())).abs() < 1e-9);
        assert!((kupiec(79, 5032, 0.01) - 14.1).abs() < 0.1);
        assert!((kupiec(0, 250, 0.01) + 500.0 * 0.99_f64.ln()).abs() < 1e-9);
        assert_eq!(christoffersen(&[false; 50]), 0.0);
        let mut h = vec![false; 500];
        h[100..105].fill(true);
        assert!(christoffersen(&h) > LR_LIMIT);
    }

    #[test]
    fn right_forecasts_fail_rarely() {
        // 4,000 years of normal days with the right forecast. Z₂ < −0.70 on 5% ± 1%; 6 breaks on about 4%.
        let (v, v2, e) = (norm_ppf(0.99), norm_ppf(0.975), 2.337_803);
        let mut x = 7_u64;
        let (mut z, mut six, mut bad, mut cov) = (0, 0, 0, 0);
        for _ in 0..4000 {
            let days: Vec<Day> = (0..YEAR).map(|_| Day { loss: norm_ppf(rng(&mut x)), var: v, var_es: v2, es: e }).collect();
            let s = score(&Request { days, confidence: 0.99, es_level: 0.975 }).unwrap();
            z += (s.z2 < -0.70) as u32;
            six += (s.breaks >= 6) as u32;
            bad += (s.verdict == "bad") as u32;
            cov += (s.coverage_lr > LR_LIMIT) as u32;
        }
        let f = |k: u32| k as f64 / 4000.0;
        assert!((f(z) - 0.05).abs() < 0.01, "{}", f(z));
        assert!((f(six) - 0.041).abs() < 0.012, "{}", f(six));
        assert!(f(bad) < 0.003 && f(cov) < 0.12);
    }

    #[test]
    fn coverage_test_rejects_five_percent_of_long_records() {
        let mut x = 11_u64;
        let k = (0..3000).filter(|_| {
            let b = (0..5000).filter(|_| rng(&mut x) < 0.01).count();
            kupiec(b, 5000, 0.01) > LR_LIMIT
        }).count();
        assert!((k as f64 / 3000.0 - 0.05).abs() < 0.013, "{k}");
    }

    #[test]
    fn the_action_follows_the_breaks() {
        let day = |loss: f64| Day { loss, var: 1.0, var_es: 0.9, es: 1.1 };
        let of = |b: usize, n: usize| score(&Request { days: (0..n).map(|i| day(if i < b { 1.05 } else { -1.0 })).collect(), confidence: 0.99, es_level: 0.975 }).unwrap();
        assert_eq!((of(2, 250).verdict, of(6, 250).verdict, of(10, 250).verdict), ("ok", "watch", "bad"));
        assert_eq!((of(0, 100).verdict, of(10, 100).charge), ("short", 1.5));
        assert!(of(2, 250).charge == 1.0);
    }
}
