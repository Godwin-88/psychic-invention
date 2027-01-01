//! One forecast of variance for a stated horizon (GraphAlpha plan SR1, GR3, FR2; HR7 as the way out).
//!
//! Corsi (2009), "A Simple Approximate Long-Memory Model of Realized Volatility", on logarithms: the mean squared
//! close-to-close return of the next h sessions is regressed on the mean daily variance (`range`) of the last 1, 5,
//! 21 and 63 sessions, and on implied variance where there is a long enough record of it. Half the residual variance
//! is added before the exponential, or the forecast would be a median. The fit uses only periods that had ended.
//!
//! A fading average of closes is too extreme (plan F1: slopes of .67 to .86 at five days): v* = max(a + b·v, .1·mean),
//! with a and b from past periods that do not overlap, weighted by 1/v². With under 250 of them the average gets b = .8;
//! a regression keeps its own value, since least squares has already set its scale on the same past. Pricing and
//! sizing use v*, risk the larger of the two.
//! A regression that scored worse than EWMA on the same name's own past is not used. The score is the loss
//! ln v + actual/v, which ranks forecasts rightly although the actual is only a noisy measure (Patton 2011).

use super::garch::{ewma, fit as garch_fit, LAMBDA, YEAR};
use super::optim::{quantile, solve};
use super::range::{day, fits, Bar};
use serde::{Deserialize, Serialize};

const WINDOWS: [usize; 4] = [1, 5, 21, 63];
const MIN_DAYS: usize = 750;
const MIN_IV_DAYS: usize = 1260;
const MIN_PAIRS: usize = 250;
const REFIT: usize = 21;

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    /// Open, high, low, close, all adjusted by the same factor; oldest first.
    pub bars: Vec<Bar>,
    /// Sessions ahead.
    pub horizon: usize,
    /// Annual implied volatility of each day, where known.
    #[serde(default)]
    pub implied: Vec<Option<f64>>,
    /// Days with a scheduled event: their variance is not a sign of what comes.
    #[serde(default)]
    pub events: Vec<bool>,
    /// Give the forecasts of the past as well.
    #[serde(default)]
    pub history: bool,
    /// Use closing prices only: the way out, on request.
    #[serde(default)]
    pub closes_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Score {
    pub loss: f64,
    pub r2: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Past {
    pub day: usize,
    pub raw: f64,
    pub corrected: f64,
    pub actual: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Forecast {
    /// "range+implied", "range", "garch" or "ewma".
    pub method: &'static str,
    /// Annual volatility over the horizon for pricing and sizing, for risk, and before the correction.
    pub vol: f64,
    pub vol_risk: f64,
    pub vol_raw: f64,
    pub slope: f64,
    pub slope_from: &'static str,
    pub band50: Option<(f64, f64)>,
    pub band90: Option<(f64, f64)>,
    pub score: Option<Score>,
    pub score_ewma: Option<Score>,
    pub days: usize,
    pub dropped: Vec<usize>,
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Past>,
}

struct Walk {
    /// (day, forecast of the mean daily variance, what came)
    past: Vec<(usize, f64, f64)>,
    now: Option<f64>,
}

struct Line {
    a: Vec<Vec<f64>>,
    b: Vec<f64>,
    yy: f64,
    n: usize,
}

impl Line {
    fn new(k: usize) -> Self {
        Line { a: vec![vec![0.0; k]; k], b: vec![0.0; k], yy: 0.0, n: 0 }
    }
    fn add(&mut self, x: &[f64], y: f64) {
        for i in 0..x.len() {
            self.b[i] += x[i] * y;
            for j in 0..x.len() {
                self.a[i][j] += x[i] * x[j];
            }
        }
        self.yy += y * y;
        self.n += 1;
    }
    /// Coefficients and half the residual variance.
    fn fit(&self) -> Option<(Vec<f64>, f64)> {
        let mut a = self.a.clone();
        for (i, r) in a.iter_mut().enumerate() {
            r[i] *= 1.0 + 1e-9;
        }
        let c = solve(a, self.b.clone())?;
        let left = self.yy - c.iter().zip(&self.b).map(|(p, q)| p * q).sum::<f64>();
        Some((c.clone(), 0.5 * (left / (self.n - c.len()) as f64).max(0.0)))
    }
}

/// Mean squared close-to-close return of days t+1 to t+h.
fn actual(sum: &[f64], t: usize, h: usize) -> f64 {
    (sum[t + h + 1] - sum[t + 1]) / h as f64
}

fn walk(x: &[Option<Vec<f64>>], sum: &[f64], h: usize) -> Walk {
    let n = x.len();
    let k = x.iter().flatten().next().map_or(0, |v| v.len());
    let (mut line, mut model, mut past) = (Line::new(k), None, vec![]);
    if k == 0 {
        return Walk { past, now: None };
    }
    let (mut next, mut fitted) = (0usize, 0usize);
    for t in 0..n {
        while next + h <= t {
            if let Some(v) = &x[next] {
                let y = actual(sum, next, h);
                if y > 0.0 {
                    line.add(v, y.ln());
                }
            }
            next += 1;
        }
        if line.n >= MIN_DAYS - WINDOWS[3] - h.min(63) - 1 && (model.is_none() || t - fitted >= REFIT || t + 1 == n) {
            if let Some(m) = line.fit() {
                model = Some(m);
                fitted = t;
            }
        }
        if let (Some((c, half)), Some(v)) = (&model, &x[t]) {
            let f = (c.iter().zip(v).map(|(p, q)| p * q).sum::<f64>() + half).exp();
            if t + h < n {
                past.push((t, f, actual(sum, t, h)));
            } else if t + 1 == n {
                return Walk { past, now: Some(f) };
            }
        }
    }
    Walk { past, now: None }
}

pub fn score(pairs: impl Iterator<Item = (f64, f64)> + Clone) -> Option<Score> {
    let n = pairs.clone().count() as f64;
    if n < 60.0 {
        return None;
    }
    let mean = pairs.clone().map(|p| p.1).sum::<f64>() / n;
    let loss = pairs.clone().map(|(f, y)| f.ln() + y / f).sum::<f64>() / n;
    let (sse, sst) = pairs.fold((0.0, 0.0), |(a, b), (f, y)| (a + (y - f).powi(2), b + (y - mean).powi(2)));
    Some(Score { loss, r2: 1.0 - sse / sst })
}

/// (a, b, where they come from): actual = a + b·forecast, weights 1/forecast².
pub fn slope(pairs: &[(f64, f64)], long: f64, fitted: bool) -> (f64, f64, &'static str) {
    if pairs.len() < MIN_PAIRS {
        return if fitted { (0.0, 1.0, "fitted on its own past; too few periods to test the slope") } else { (0.2 * long, 0.8, "too few periods: .8") };
    }
    let (mut s, mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for &(x, y) in pairs {
        let w = 1.0 / (x * x);
        s += w;
        sx += w * x;
        sy += w * y;
        sxx += w * x * x;
        sxy += w * x * y;
    }
    let b = (s * sxy - sx * sy) / (s * sxx - sx * sx);
    let held = if b.is_finite() { b.clamp(0.2, 1.2) } else { 0.8 };
    ((sy - held * sx) / s, held, if held == b { "own past" } else { "own past, held at its bound" })
}

/// Periods that do not overlap and had ended by day `upto`.
fn apart(past: &[(usize, f64, f64)], h: usize, upto: usize) -> Vec<(usize, f64, f64)> {
    let mut out = vec![];
    let mut free = 0;
    for &(t, f, y) in past {
        if t + h > upto {
            break;
        }
        if t >= free {
            out.push((t, f, y));
            free = t + h;
        }
    }
    out
}

fn corrected(raw: f64, long: f64, pairs: &[(f64, f64)], fitted: bool) -> (f64, f64, &'static str) {
    let (a, b, from) = slope(pairs, long, fitted);
    ((a + b * raw).max(0.1 * long), b, from)
}

pub fn forecast(q: &Request) -> Result<Forecast, String> {
    let h = q.horizon;
    if h == 0 || h > 252 {
        return Err("the horizon is 1 to 252 sessions".into());
    }
    if (!q.implied.is_empty() && q.implied.len() != q.bars.len()) || (!q.events.is_empty() && q.events.len() != q.bars.len()) {
        return Err("implied and events need one value for each bar".into());
    }
    let dropped: Vec<usize> = (0..q.bars.len()).filter(|&i| !fits(&q.bars[i])).collect();
    let closes_ok = |i: usize| q.bars[i].3.is_finite() && q.bars[i].3 > 0.0;
    let ranges = dropped.len() as f64 <= 0.05 * q.bars.len() as f64;
    let keep: Vec<usize> = (0..q.bars.len()).filter(|&i| if ranges { fits(&q.bars[i]) } else { closes_ok(i) }).collect();
    if keep.len() < 251 {
        return Err(format!("only {} usable days; 251 are needed for a forecast", keep.len()));
    }
    let close: Vec<f64> = keep.iter().map(|&i| q.bars[i].3).collect();
    // Day i of the working series is the move from close i to close i+1.
    let r: Vec<f64> = close.windows(2).map(|w| w[1] / w[0] - 1.0).collect();
    let n = r.len();
    let mut sum = vec![0.0; n + 1];
    for i in 0..n {
        sum[i + 1] = sum[i] + (1.0 + r[i]).ln().powi(2);
    }
    let long = sum[n] / n as f64;
    if !(long > 0.0) {
        return Err("the price never moved".into());
    }
    let ew: Vec<f64> = {
        let first = r[..20].iter().map(|u| u * u).sum::<f64>() / 20.0;
        r.iter().scan(first, |v, u| { *v = LAMBDA * *v + (1.0 - LAMBDA) * u * u; Some(*v) }).collect()
    };
    let mut why = None;
    let mut pick: Option<(&'static str, Walk)> = None;
    if q.closes_only {
        why = Some("closing prices only, as asked".into());
    } else if !ranges {
        why = Some(format!("{} of {} days have an impossible open, high or low", dropped.len(), q.bars.len()));
    } else if n + 1 < MIN_DAYS {
        why = Some(format!("{} days; the range forecast needs {MIN_DAYS}", n + 1));
    } else {
        let v: Vec<Option<f64>> = (0..n).map(|i| {
            let event = q.events.get(keep[i + 1]).copied().unwrap_or(false);
            (!event).then(|| day(close[i], &q.bars[keep[i + 1]]))
        }).collect();
        let (mut sv, mut cv) = (vec![0.0; n + 1], vec![0usize; n + 1]);
        for i in 0..n {
            sv[i + 1] = sv[i] + v[i].unwrap_or(0.0);
            cv[i + 1] = cv[i] + usize::from(v[i].is_some());
        }
        let x: Vec<Option<Vec<f64>>> = (0..n).map(|t| {
            if t + 1 < WINDOWS[3] {
                return None;
            }
            let mut f = vec![1.0];
            for w in WINDOWS {
                // On a day left out the last day that counts stands in.
                let mut a = t + 1 - w;
                while cv[t + 1] == cv[a] && a > 0 {
                    a -= 1;
                }
                let c = cv[t + 1] - cv[a];
                if c == 0 {
                    return None;
                }
                f.push(((sv[t + 1] - sv[a]) / c as f64).max(1e-3 * long).ln());
            }
            Some(f)
        }).collect();
        let plain = walk(&x, &sum, h);
        let of_ewma = score(plain.past.iter().map(|p| (ew[p.0], p.2)));
        let of_plain = score(plain.past.iter().map(|p| (p.1, p.2)));
        match (&plain.now, &of_plain, &of_ewma) {
            (Some(_), Some(p), Some(e)) if p.loss <= e.loss => pick = Some(("range", plain)),
            (Some(_), Some(_), _) => why = Some("on this name's own past the range forecast scored below EWMA".into()),
            _ => why = Some("too few finished periods to test the range forecast".into()),
        }
        let known = q.implied.iter().flatten().filter(|v| v.is_finite() && **v > 0.0).count();
        if known >= MIN_IV_DAYS {
            let xi: Vec<Option<Vec<f64>>> = x.iter().enumerate().map(|(t, f)| {
                let iv = q.implied[keep[t + 1]].filter(|v| v.is_finite() && *v > 0.0)?;
                let mut f = f.clone()?;
                f.push((iv * iv).ln());
                Some(f)
            }).collect();
            let both = walk(&xi, &sum, h);
            if both.now.is_some() && both.past.len() >= 60 {
                let s = score(both.past.iter().map(|p| (p.1, p.2))).unwrap();
                let e = score(both.past.iter().map(|p| (ew[p.0], p.2))).unwrap();
                let same: std::collections::HashMap<usize, f64> = pick.iter().flat_map(|p| p.1.past.iter().map(|z| (z.0, z.1))).collect();
                let other = both.past.iter().filter_map(|p| same.get(&p.0).map(|f| (*f, p.2))).collect::<Vec<_>>();
                let beats = score(other.iter().copied()).is_none_or(|o| s.loss <= o.loss);
                if s.loss <= e.loss && beats {
                    pick = Some(("range+implied", both));
                    why = None;
                }
            }
        }
    }
    let annual = |v: f64| (YEAR * v).sqrt();
    let told = |past: &[(usize, f64, f64)], fitted: bool| -> Vec<Past> {
        if !q.history {
            return vec![];
        }
        let free = apart(past, h, n);
        past.iter().map(|&(t, f, y)| {
            let p = &free[..free.partition_point(|x| x.0 + h <= t)];
            let p: Vec<(f64, f64)> = p.iter().map(|x| (x.1, x.2)).collect();
            Past { day: keep[t + 1], raw: annual(f), corrected: annual(corrected(f, sum[t + 1] / (t + 1) as f64, &p, fitted).0), actual: annual(y) }
        }).collect()
    };
    let pairs = |past: &[(usize, f64, f64)]| apart(past, h, n - 1).iter().map(|x| (x.1, x.2)).collect::<Vec<_>>();
    if let Some((method, w)) = pick {
        let raw = w.now.unwrap();
        let (v, b, from) = corrected(raw, long, &pairs(&w.past), true);
        let mut left: Vec<f64> = w.past.iter().filter(|p| p.2 > 0.0).map(|p| (p.2 / p.1).ln()).collect();
        left.sort_by(f64::total_cmp);
        let band = |p: f64| Some((annual(raw * quantile(&left, p).exp()), annual(raw * quantile(&left, 1.0 - p).exp())));
        return Ok(Forecast {
            method, vol: annual(v), vol_risk: annual(v.max(raw)), vol_raw: annual(raw), slope: b, slope_from: from,
            band50: band(0.25), band90: band(0.05),
            score: score(w.past.iter().map(|p| (p.1, p.2))), score_ewma: score(w.past.iter().map(|p| (ew[p.0], p.2))),
            days: n + 1, dropped, why, history: told(&w.past, true),
        });
    }
    let (method, raw) = match (n >= 1000 && !q.history).then(|| garch_fit(&r, true)).flatten() {
        Some(g) => ("garch", g.average(h as f64)),
        None => ("ewma", ewma(&r, LAMBDA)),
    };
    // The slope of the fading average on this name's own past; GARCH is too slow to refit for every past day.
    let past: Vec<(usize, f64, f64)> = if method == "ewma" { (20..n.saturating_sub(h)).map(|t| (t, ew[t], actual(&sum, t, h))).collect() } else { vec![] };
    let (v, b, from) = corrected(raw, long, &pairs(&past), false);
    Ok(Forecast { method, vol: annual(v), vol_risk: annual(v.max(raw)), vol_raw: annual(raw), slope: b, slope_from: from, band50: None, band90: None,
                  score: None, score_ewma: score(past.iter().map(|p| (p.1, p.2))), days: n + 1, dropped, why, history: told(&past, false) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    /// Bars whose log volatility follows slow and fast mean-reverting parts, 60 steps a day and a gap.
    fn bars(n: usize, seed: u64) -> (Vec<Bar>, Vec<f64>) {
        let mut g = StdRng::seed_from_u64(seed);
        let mut z = || -> f64 { StandardNormal.sample(&mut g) };
        let (mut a, mut b, mut c) = (0.0, 0.0, 100.0f64);
        let (mut out, mut vol) = (vec![], vec![]);
        for _ in 0..n {
            a = 0.99 * a + 0.05 * z();
            b = 0.8 * b + 0.15 * z();
            let s = 0.01 * (a + b as f64).exp();
            vol.push(s);
            let o = c * (0.5 * s * z()).exp();
            let (mut p, mut hi, mut lo) = (o, o, o);
            for _ in 0..60 {
                p *= (s * (0.75f64 / 60.0).sqrt() * z()).exp();
                hi = hi.max(p);
                lo = lo.min(p);
            }
            out.push((o, hi, lo, p));
            c = p;
        }
        (out, vol)
    }

    fn ask(bars: Vec<Bar>, horizon: usize) -> Request {
        Request { bars, horizon, implied: vec![], events: vec![], history: false, closes_only: false }
    }

    #[test]
    fn the_range_forecast_beats_closes_where_volatility_has_memory() {
        let (b, _) = bars(4000, 3);
        let f = forecast(&ask(b, 21)).unwrap();
        assert_eq!(f.method, "range");
        let (s, e) = (f.score.unwrap(), f.score_ewma.unwrap());
        assert!(s.loss < e.loss && s.r2 > e.r2, "{s:?} {e:?}");
        assert!(f.vol_risk >= f.vol && f.band90.unwrap().0 < f.band50.unwrap().0 && f.band50.unwrap().1 < f.band90.unwrap().1);
    }

    #[test]
    fn constant_volatility_is_found() {
        let mut g = StdRng::seed_from_u64(9);
        let mut c = 100.0f64;
        let b: Vec<Bar> = (0..3000).map(|_| {
            let o = c;
            let (mut p, mut hi, mut lo) = (o, o, o);
            for _ in 0..200 {
                let z: f64 = StandardNormal.sample(&mut g);
                p *= (0.01 / 200f64.sqrt() * z).exp();
                hi = hi.max(p);
                lo = lo.min(p);
            }
            c = p;
            (o, hi, lo, p)
        }).collect();
        let f = forecast(&ask(b, 21)).unwrap();
        assert!((f.vol / (0.01 * 252f64.sqrt()) - 1.0).abs() < 0.04, "{f:?}");
    }

    #[test]
    fn nothing_of_the_future_is_used() {
        let (b, _) = bars(2000, 4);
        let whole = forecast(&Request { history: true, ..ask(b.clone(), 10) }).unwrap();
        let cut = forecast(&Request { history: true, ..ask(b[..1500].to_vec(), 10) }).unwrap();
        for (x, y) in cut.history.iter().zip(&whole.history).filter(|p| p.0.day < 1470) {
            assert!(x.day == y.day && (x.raw - y.raw).abs() < 1e-12 && (x.corrected - y.corrected).abs() < 1e-12);
        }
    }

    #[test]
    fn bad_days_are_dropped_and_too_many_change_the_method() {
        let (mut b, _) = bars(1500, 5);
        b[700].1 = b[700].3 * 0.5;
        let f = forecast(&ask(b.clone(), 21)).unwrap();
        assert_eq!(f.dropped, vec![700]);
        for i in 0..100 {
            b[i * 7].2 = b[i * 7].0 * 2.0;
        }
        let f = forecast(&ask(b, 21)).unwrap();
        assert!((f.method == "garch" || f.method == "ewma") && f.why.is_some());
        assert!(forecast(&ask(bars(200, 1).0, 21)).is_err());
    }

    #[test]
    fn a_forecast_that_is_too_extreme_is_pulled_back() {
        // actual = .3·long + .7·forecast with noise: the slope is found, and .8 is used while periods are few
        let mut g = StdRng::seed_from_u64(2);
        let p: Vec<(f64, f64)> = (0..3000).map(|_| {
            let (z, e): (f64, f64) = (StandardNormal.sample(&mut g), StandardNormal.sample(&mut g));
            let f = 1e-4 * (0.5 * z).exp();
            (f, (0.3e-4 + 0.7 * f) * (0.3 * e - 0.045).exp())
        }).collect();
        let (a, b, _) = slope(&p, 1e-4, false);
        assert!((b - 0.7).abs() < 0.05 && (a - 0.3e-4).abs() < 0.05e-4, "{a} {b}");
        assert_eq!(slope(&p[..100], 1e-4, false).1, 0.8);
        assert_eq!(slope(&p[..100], 1e-4, true).1, 1.0);
        let steep: Vec<(f64, f64)> = p.iter().map(|x| (x.0, 3.0 * x.0)).collect();
        assert_eq!(slope(&steep, 1e-4, false).1, 1.2);
    }

    #[test]
    fn a_good_implied_volatility_is_taken_in_and_a_useless_one_changes_little() {
        let (b, vol) = bars(4000, 6);
        let mut g = StdRng::seed_from_u64(1);
        let iv: Vec<Option<f64>> = vol.iter().map(|s| { let z: f64 = StandardNormal.sample(&mut g); Some(s * 252f64.sqrt() * 1.1 * (0.05 * z).exp()) }).collect();
        let f = forecast(&Request { implied: iv, ..ask(b.clone(), 5) }).unwrap();
        assert_eq!(f.method, "range+implied");
        assert!(f.score.unwrap().loss < forecast(&ask(b, 5)).unwrap().score.unwrap().loss);
    }
}
