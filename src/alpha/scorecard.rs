//! A report card for every forecast (GraphAlpha plan FR1; Diebold, *Forecasting*, ch. 10–11).
//!
//! - Bias, slope and intercept: y = a + b·f + e (Mincer & Zarnowitz 1969), a = 0 and b = 1 for a good forecast. A forecast of
//!   `h` sessions made every session shares h − 1 of them with its neighbour, so the errors are corrected for h − 1 lags.
//! - Loss against "no change" (0) and against the base rate (the mean of what was known by then); a ratio under 1 is better.
//! - Is the difference in loss real? Diebold & Mariano (1995) with the factor of Harvey, Leybourne & Newbold (1997),
//!   √((n + 1 − 2h + h(h − 1)/n)/n), against Student's t with n − 1 degrees of freedom.
//! - A forecast of the whole distribution: u = F(y) is even on (0, 1) and its neighbours are unrelated (Diebold, Gunther &
//!   Tay 1998). For h > 1 each h-th u forms a series of its own, and each is tested at α/h (Bonferroni).
//!
//! A good card gives no weight: weight comes from proven skill alone.

use super::ols;
use crate::risk::stats::norm_ppf;
use serde::{Deserialize, Serialize};
use statrs::distribution::{Binomial, ChiSquared, ContinuousCDF, DiscreteCDF, StudentsT};

/// Fewer separate results than this say nothing about a forecast.
pub const ENOUGH: usize = 100;
const ALPHA: f64 = 0.05;
const BARS: usize = 20;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Compared {
    /// Mean difference in loss, first less second: below 0 the first is better.
    pub difference: f64,
    pub t: f64,
    pub p: f64,
}

/// Two-sided test that two series of losses are the same on average. None when they are equal throughout.
pub fn diebold_mariano(first: &[f64], second: &[f64], h: usize) -> Result<Option<Compared>, String> {
    let n = first.len();
    if n != second.len() || h == 0 || n < 2 * h + 2 {
        return Err("two series of losses of one length, longer than twice the horizon, are needed".into());
    }
    let d: Vec<f64> = first.iter().zip(second).map(|(a, b)| a - b).collect();
    if d.iter().any(|v| !v.is_finite()) {
        return Err("a loss is not a number".into());
    }
    let nf = n as f64;
    let m = d.iter().sum::<f64>() / nf;
    let cov = |k: usize| (k..n).map(|t| (d[t] - m) * (d[t - k] - m)).sum::<f64>() / nf;
    let v0 = cov(0);
    if v0 <= 1e-28 * (1.0 + m * m) {
        return Ok(None);
    }
    let lags = |falling: bool| v0 + 2.0 * (1..h).map(|k| cov(k) * if falling { 1.0 - k as f64 / h as f64 } else { 1.0 }).sum::<f64>();
    let v = if lags(false) > 0.0 { lags(false) } else { lags(true) };
    let hf = h as f64;
    let small = ((nf + 1.0 - 2.0 * hf + hf * (hf - 1.0) / nf) / nf).sqrt();
    let t = m / (v / nf).sqrt() * small;
    let p = 2.0 * StudentsT::new(0.0, 1.0, nf - 1.0).map_err(|e| e.to_string())?.cdf(-t.abs());
    Ok(Some(Compared { difference: m, t, p }))
}

#[derive(Debug, Clone, Deserialize)]
pub struct PointRequest {
    /// Forecast and outcome in the order of time, one each session.
    pub forecast: Vec<f64>,
    pub outcome: Vec<f64>,
    pub horizon: usize,
    /// A figure that cannot be below zero (a variance): "no change" is then the last finished outcome, not 0.
    #[serde(default)]
    pub level: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub estimate: f64,
    pub se: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PointCard {
    pub n: usize,
    pub separate: usize,
    pub enough: bool,
    pub bias: Line,
    pub intercept: Line,
    pub slope: Option<Line>,
    pub against_no_change: Option<f64>,
    pub against_base_rate: Option<f64>,
    pub no_change: Option<Compared>,
    pub base_rate: Option<Compared>,
    /// What is wrong, in words that the page explains. Empty is not praise: it says that no fault was found.
    pub faults: Vec<&'static str>,
}

pub fn point(r: &PointRequest) -> Result<PointCard, String> {
    let (n, h) = (r.forecast.len(), r.horizon);
    if n != r.outcome.len() || h == 0 {
        return Err("one outcome for each forecast and a horizon of at least one session are needed".into());
    }
    if r.forecast.iter().chain(&r.outcome).any(|v| !v.is_finite()) {
        return Err("a forecast or an outcome is not a number".into());
    }
    if n < 2 * h + 2 {
        return Err(format!("{n} forecasts are too few for a horizon of {h}"));
    }
    let err: Vec<f64> = r.outcome.iter().zip(&r.forecast).map(|(y, f)| y - f).collect();
    let bias = err.iter().sum::<f64>() / n as f64;
    let ones = vec![vec![1.0]; n];
    let centred: Vec<f64> = err.iter().map(|e| e - bias).collect();
    let bias = Line { estimate: bias, se: ols::overlapping_variance(&ones, &centred, h)?[0][0].sqrt() };
    let x: Vec<Vec<f64>> = r.forecast.iter().map(|f| vec![1.0, *f]).collect();
    let (mut intercept, mut slope) = (Line { estimate: bias.estimate, se: bias.se }, None);
    if let Ok(w) = ols::fit(&x, &r.outcome) {
        let e: Vec<f64> = x.iter().zip(&r.outcome).map(|(a, y)| y - ols::predict(a, &w)).collect();
        let v = ols::overlapping_variance(&x, &e, h)?;
        intercept = Line { estimate: w[0], se: v[0][0].sqrt() };
        slope = Some(Line { estimate: w[1], se: v[1][1].sqrt() });
    }
    // Only what was finished when the forecast was made: the outcome of forecast t is known at t + h.
    let first = h.max(1);
    let (mut mean, mut still, mut sum) = (Vec::new(), Vec::new(), 0.0);
    for t in 0..n {
        if t >= h {
            sum += r.outcome[t - h];
        }
        mean.push(if t >= h { sum / (t - h + 1) as f64 } else { 0.0 });
        still.push(if r.level && t >= h { r.outcome[t - h] } else { 0.0 });
    }
    let sq = |f: &[f64]| -> Vec<f64> { (first..n).map(|t| (r.outcome[t] - f[t]).powi(2)).collect() };
    let (own, base, zero) = (sq(&r.forecast), sq(&mean), sq(&still));
    let ratio = |b: &[f64]| { let d: f64 = b.iter().sum(); (d > 0.0).then(|| own.iter().sum::<f64>() / d) };
    let (no_change, base_rate) = (diebold_mariano(&own, &zero, h).unwrap_or(None), diebold_mariano(&own, &base, h).unwrap_or(None));
    let separate = n / h;
    let enough = separate >= ENOUGH;
    let z = norm_ppf(1.0 - ALPHA / 2.0);
    let mut faults = Vec::new();
    if enough {
        if bias.estimate.abs() > z * bias.se {
            faults.push(if bias.estimate > 0.0 { "too low" } else { "too high" });
        }
        if let Some(s) = &slope {
            if s.estimate + z * s.se < 1.0 {
                faults.push("exaggerates");
            } else if s.estimate - z * s.se > 1.0 {
                faults.push("too timid");
            }
        }
        let beats = |c: &Option<Compared>| c.as_ref().is_some_and(|c| c.t < 0.0 && c.p < 2.0 * ALPHA); // one-sided
        if !(beats(&no_change) && beats(&base_rate)) {
            faults.push("not shown to beat the simplest answer");
        }
    }
    Ok(PointCard { n, separate, enough, bias, intercept, slope, against_no_change: ratio(&zero), against_base_rate: ratio(&base), no_change, base_rate, faults })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ShareRequest {
    /// u = F(y): where each outcome fell in the distribution that was forecast.
    pub shares: Vec<f64>,
    pub horizon: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShareCard {
    pub n: usize,
    pub separate: usize,
    pub enough: bool,
    /// Share of the outcomes in each of 20 bars; even is .05.
    pub bars: Vec<f64>,
    /// 95% of the bars of a right forecast stand between these two.
    pub low: f64,
    pub high: f64,
    /// Smallest chance, over the separate series, that an even distribution gives bars this uneven (χ², 19 degrees).
    pub p_even: f64,
    /// Outcomes in the outer 1%, half of it at each end.
    pub outer: f64,
    /// Largest correlation of u, and of (u − ½)², with the value before it.
    pub level_link: f64,
    pub size_link: f64,
    pub faults: Vec<&'static str>,
}

pub fn shares(r: &ShareRequest) -> Result<ShareCard, String> {
    let (n, h) = (r.shares.len(), r.horizon);
    if h == 0 || n < 20 * h {
        return Err(format!("{n} results are too few for a horizon of {h}"));
    }
    if r.shares.iter().any(|u| !(0.0..=1.0).contains(u)) {
        return Err("a share lies between 0 and 1".into());
    }
    let bar = |u: f64| ((u * BARS as f64) as usize).min(BARS - 1);
    let mut all = [0usize; BARS];
    r.shares.iter().for_each(|u| all[bar(*u)] += 1);
    let m = n / h; // of each separate series
    let level = ALPHA / h as f64;
    let chi = ChiSquared::new(BARS as f64 - 1.0).map_err(|e| e.to_string())?;
    let outer = |u: f64| !(0.005..=0.995).contains(&u);
    let (mut p_even, mut fat, mut thin, mut links) = (1.0f64, false, false, (0.0f64, 0.0f64));
    for s in 0..h {
        let v: Vec<f64> = r.shares.iter().skip(s).step_by(h).copied().collect();
        let k = v.len() as f64;
        let mut c = [0.0; BARS];
        v.iter().for_each(|u| c[bar(*u)] += 1.0);
        let e = k / BARS as f64;
        p_even = p_even.min(1.0 - chi.cdf(c.iter().map(|o| (o - e).powi(2) / e).sum()));
        // The outer 1%, and not the outer bars: a Student-t of the same spread puts *fewer* results beyond 1.6 deviations.
        let x = v.iter().filter(|u| outer(**u)).count() as u64;
        let b = Binomial::new(0.01, v.len() as u64).map_err(|e| e.to_string())?;
        fat |= x > 0 && 1.0 - b.cdf(x - 1) < level / 2.0;
        thin |= b.cdf(x) < level / 2.0;
        let sq: Vec<f64> = v.iter().map(|u| (u - 0.5).powi(2)).collect();
        for (a, slot) in [(link(&v), &mut links.0), (link(&sq), &mut links.1)] {
            if a.abs() > slot.abs() {
                *slot = a;
            }
        }
    }
    let half = norm_ppf(0.975) * (0.05 * 0.95 / n as f64 * h as f64).sqrt();
    let wide = norm_ppf(1.0 - level / 2.0) / (m as f64).sqrt();
    let enough = m >= ENOUGH;
    let mut faults = Vec::new();
    if enough {
        if fat {
            faults.push("tails too thin");
        }
        if thin {
            faults.push("tails too fat");
        }
        if p_even < level && !fat && !thin {
            faults.push("wrong shape");
        }
        if links.1.abs() > wide {
            faults.push("clusters");
        }
        if links.0.abs() > wide {
            faults.push("yesterday's error repeats");
        }
    }
    Ok(ShareCard {
        n, separate: m, enough, bars: all.iter().map(|c| *c as f64 / n as f64).collect(), low: (0.05 - half).max(0.0), high: 0.05 + half, p_even,
        outer: r.shares.iter().filter(|u| outer(**u)).count() as f64 / n as f64, level_link: links.0, size_link: links.1, faults,
    })
}

fn link(v: &[f64]) -> f64 {
    let m = v.iter().sum::<f64>() / v.len() as f64;
    let d: f64 = v.iter().map(|a| (a - m).powi(2)).sum();
    if d > 0.0 { v.windows(2).map(|w| (w[0] - m) * (w[1] - m)).sum::<f64>() / d } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::black_scholes::norm_cdf;
    use rand::{rngs::StdRng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal, StudentT};

    fn noise(g: &mut StdRng, n: usize) -> Vec<f64> {
        (0..n).map(|_| StandardNormal.sample(g)).collect()
    }

    #[test]
    fn two_equal_five_day_forecasts_are_called_different_five_percent_of_the_time() {
        // Plan FR1: 5% ± 1.5 over 4,000 runs (standard error .34 points). Without the correction it is near 29%.
        let (mut g, runs, h, n) = (StdRng::seed_from_u64(7), 4_000, 5, 600);
        let (mut hits, mut naive) = (0, 0);
        for _ in 0..runs {
            let (e, a, b) = (noise(&mut g, n + h), noise(&mut g, n + h), noise(&mut g, n + h));
            let sum = |v: &[f64], t: usize| v[t..t + h].iter().sum::<f64>();
            let y: Vec<f64> = (0..n).map(|t| sum(&e, t)).collect();
            let loss = |f: &[f64]| -> Vec<f64> { (0..n).map(|t| (y[t] - 0.3 * sum(f, t)).powi(2)).collect() };
            let (x, z) = (loss(&a), loss(&b));
            hits += usize::from(diebold_mariano(&x, &z, h).unwrap().unwrap().p < 0.05);
            naive += usize::from(diebold_mariano(&x, &z, 1).unwrap().unwrap().p < 0.05);
        }
        let (rate, naive) = (hits as f64 / runs as f64, naive as f64 / runs as f64);
        assert!((rate - 0.05).abs() < 0.015, "{rate}");
        assert!(naive > 0.2, "{naive}");
    }

    #[test]
    fn the_slope_of_a_forecast_that_exaggerates_is_found() {
        let mut g = StdRng::seed_from_u64(3);
        let f = noise(&mut g, 20_000);
        let e = noise(&mut g, 20_000);
        let y: Vec<f64> = f.iter().zip(&e).map(|(f, e)| 0.1 + 0.7 * f + e).collect();
        let c = point(&PointRequest { forecast: f, outcome: y, horizon: 1, level: false }).unwrap();
        let s = c.slope.as_ref().unwrap();
        assert!((s.estimate - 0.7).abs() < 0.02 && (s.se - 20_000f64.sqrt().recip()).abs() < 3e-4, "{s:?}");
        assert!(c.faults.contains(&"exaggerates") && c.faults.contains(&"too low") && c.against_no_change.unwrap() < 1.0);
    }

    #[test]
    fn a_right_forecast_has_no_fault_and_a_short_record_says_nothing() {
        let mut g = StdRng::seed_from_u64(11);
        let mut wrong = 0;
        for _ in 0..200 {
            let (f, e) = (noise(&mut g, 600), noise(&mut g, 600));
            let y: Vec<f64> = f.iter().zip(&e).map(|(f, e)| f + e).collect();
            wrong += usize::from(!point(&PointRequest { forecast: f, outcome: y, horizon: 1, level: false }).unwrap().faults.is_empty());
        }
        // Bias and slope at 5% each: about 9.8% of 200, with a standard error of 2.1 points.
        assert!(wrong <= 33, "{wrong}");
        let c = point(&PointRequest { forecast: noise(&mut g, 300), outcome: noise(&mut g, 300), horizon: 5, level: false }).unwrap();
        assert!(!c.enough && c.faults.is_empty() && c.separate == 60);
    }

    #[test]
    fn a_normal_forecast_of_student_t_data_has_tails_too_thin() {
        // Plan FR1: in 95% of runs with 2,000 days; four degrees of freedom, scaled to spread 1.
        let (mut g, t4) = (StdRng::seed_from_u64(5), StudentT::new(4.0).unwrap());
        let (mut found, mut false_alarm) = (0, 0);
        for _ in 0..400 {
            let t: Vec<f64> = (0..2_000).map(|_| norm_cdf(t4.sample(&mut g) / 2f64.sqrt())).collect();
            found += usize::from(shares(&ShareRequest { shares: t, horizon: 1 }).unwrap().faults.contains(&"tails too thin"));
            let n: Vec<f64> = noise(&mut g, 2_000).iter().map(|x| norm_cdf(*x)).collect();
            false_alarm += usize::from(shares(&ShareRequest { shares: n, horizon: 1 }).unwrap().faults.contains(&"tails too thin"));
        }
        assert!(found >= 380, "{found} of 400");
        assert!(false_alarm <= 22, "{false_alarm} of 400"); // 2.5% and three standard errors
    }

    #[test]
    fn clusters_are_seen_and_overlap_is_not_taken_for_them() {
        let mut g = StdRng::seed_from_u64(9);
        let e = noise(&mut g, 4_000);
        let mut s = 1.0f64;
        let wild: Vec<f64> = e.iter().map(|x| { let y = s * x; s = (0.1 + 0.85 * s * s + 0.1 * y * y).sqrt(); norm_cdf(y / 1.4) }).collect();
        assert!(shares(&ShareRequest { shares: wild, horizon: 1 }).unwrap().faults.contains(&"clusters"));
        let mut alarms = 0;
        for _ in 0..200 {
            let e = noise(&mut g, 2_004);
            let u: Vec<f64> = (0..2_000).map(|t| norm_cdf(e[t..t + 5].iter().sum::<f64>() / 5f64.sqrt())).collect();
            alarms += usize::from(shares(&ShareRequest { shares: u, horizon: 5 }).unwrap().faults.iter().any(|f| *f == "clusters" || f.starts_with("yesterday")));
        }
        assert!(alarms <= 29, "{alarms} of 200"); // two tests at 5%: 9.8% and two standard errors
    }
}
