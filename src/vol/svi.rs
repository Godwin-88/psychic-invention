//! A volatility surface without arbitrage (GraphAlpha plan GR1).
//!
//! Gatheral, *The Volatility Surface*, (3.20): total variance w(k) = a + b{ρ(k − m) + √((k − m)² + s²)}, k = ln(K/F).
//! All expiries are fitted together. No butterfly: g(k) = (1 − k w′/2w)² − (w′²/4)(1/w + ¼) + w″/2 ≥ 0 (from (1.10)).
//! No calendar arbitrage: w does not fall with time at equal k. Wings: b(1 + |ρ|) ≤ 2. Few quotes: the three-number
//! surface of Gatheral and Jacquier (2014), which cannot arbitrage, written as SVI slices. A surface that fails its
//! last test or misses the quotes by more than a point is not returned.

use super::optim::{least_squares, solve};
use serde::{Deserialize, Serialize};
use std::ops::Range;

const GRID: usize = 201;
const TOL: f64 = 1e-4;
const MAX_ERROR: f64 = 0.01;
const MIN_STRIKES: usize = 8;
const MIN_TOTAL: usize = 20;
/// The surface is tested, and quotes are used, this many at-the-money standard deviations from the forward.
const REACH: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Svi {
    pub a: f64,
    pub b: f64,
    pub rho: f64,
    pub m: f64,
    pub s: f64,
}

impl Svi {
    pub fn w(&self, k: f64) -> f64 {
        let x = k - self.m;
        self.a + self.b * (self.rho * x + x.hypot(self.s))
    }

    /// Density of the price over the lognormal one with this strike's variance; below 0 a butterfly costs less than nothing.
    pub fn g(&self, k: f64) -> f64 {
        let x = k - self.m;
        let r = x.hypot(self.s);
        let (w, w1, w2) = (self.w(k), self.b * (self.rho + x / r), self.b * self.s * self.s / (r * r * r));
        if w <= 0.0 {
            return -1.0;
        }
        (1.0 - 0.5 * k * w1 / w).powi(2) - 0.25 * w1 * w1 * (1.0 / w + 0.25) + 0.5 * w2
    }

    fn wing(&self) -> f64 {
        self.b * (1.0 + self.rho.abs())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Expiry {
    pub tau: f64,
    pub forward: f64,
    /// (strike, annual volatility) of out-of-the-money options that passed their tests.
    pub points: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Slice {
    pub tau: f64,
    pub forward: f64,
    pub svi: Svi,
    pub strikes: usize,
    /// Root mean square error in volatility, and the smallest value of the butterfly test.
    pub error: f64,
    pub butterfly: f64,
    /// Lowest and highest quoted k: outside them the curve is a guess.
    pub low: f64,
    pub high: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Surface {
    pub method: String,
    pub slices: Vec<Slice>,
    pub left_out: Vec<(f64, String)>,
}

struct Data {
    tau: f64,
    forward: f64,
    k: Vec<f64>,
    v: Vec<f64>,
    grid: Vec<f64>,
}

fn level(d: &Data) -> f64 {
    let i = (0..d.k.len()).min_by(|&i, &j| d.k[i].abs().total_cmp(&d.k[j].abs())).unwrap();
    d.v[i] * d.v[i] * d.tau
}

fn grid(sd: f64) -> Vec<f64> {
    let half = (REACH * sd).min(1.0);
    (0..GRID).map(|i| half * (2.0 * i as f64 / (GRID - 1) as f64 - 1.0)).collect()
}

fn read(p: &[f64]) -> Svi {
    Svi { a: p[0], b: p[1].exp(), rho: 0.9999 * p[2].tanh(), m: p[3], s: 0.001 + p[4].exp() }
}

fn write(v: &Svi) -> [f64; 5] {
    [v.a, v.b.max(1e-8).ln(), (v.rho / 0.9999).clamp(-0.999, 0.999).atanh(), v.m, (v.s - 0.001).max(1e-6).ln()]
}

/// Best curve on a grid of (m, s): the other three numbers are then a linear regression (Zeliade 2009).
fn start(d: &Data) -> Svi {
    let sd = level(d).sqrt();
    let mut best = (f64::MAX, Svi { a: 0.5 * sd * sd, b: 0.5 * sd, rho: -0.3, m: 0.0, s: sd });
    for i in 0..13 {
        let m = sd * (i as f64 - 6.0) * 0.5;
        for j in 0..9 {
            let s = sd * 0.05 * 1.8f64.powi(j);
            let (mut a, mut b) = (vec![vec![0.0; 3]; 3], vec![0.0; 3]);
            for (k, v) in d.k.iter().zip(&d.v) {
                let (x, y, q) = (k - m, v * v * d.tau, 1.0 / (2.0 * v * d.tau));
                let f = [q, q * x, q * x.hypot(s)];
                for r in 0..3 {
                    b[r] += f[r] * q * y;
                    for c in 0..3 {
                        a[r][c] += f[r] * f[c];
                    }
                }
            }
            for (r, row) in a.iter_mut().enumerate() {
                row[r] *= 1.0 + 1e-10;
            }
            let Some(c) = solve(a, b) else { continue };
            if c[2] <= 0.0 || c[1].abs() >= 0.999 * c[2] {
                continue;
            }
            let v = Svi { a: c[0], b: c[2], rho: c[1] / c[2], m, s: s.max(0.0011) };
            let e = miss(&v, d);
            if e < best.0 {
                best = (e, v);
            }
        }
    }
    best.1
}

fn miss(v: &Svi, d: &Data) -> f64 {
    let sum: f64 = d.k.iter().zip(&d.v).map(|(k, x)| ((v.w(*k).max(0.0) / d.tau).sqrt() - x).powi(2)).sum();
    (sum / d.k.len() as f64).sqrt()
}

/// Fit the given expiries together. Residuals are in volatility points; penalties grow until the tests hold.
fn together(ds: &[Data], from: &[Svi]) -> Vec<Svi> {
    let n = ds.len();
    let mut own: Vec<Range<usize>> = vec![];
    let mut at = 0;
    for d in ds {
        own.push(at..at + d.k.len() + GRID + 1);
        at += d.k.len() + GRID + 1;
    }
    let cal: Vec<Range<usize>> = (1..n).map(|i| at + (i - 1) * GRID..at + i * GRID).collect();
    let size = at + (n - 1) * GRID;
    let mut x: Vec<f64> = from.iter().flat_map(write).collect();
    for weight in [0.1, 1.0, 10.0, 100.0, 1000.0] {
        let share = 100.0 * weight / (GRID as f64).sqrt();
        let fill = |p: &[f64], e: &mut [f64]| {
            let c: Vec<Svi> = p.chunks(5).map(read).collect();
            for (i, d) in ds.iter().enumerate() {
                let (e, q) = (&mut e[own[i].clone()], 100.0 / (d.k.len() as f64).sqrt());
                for (j, (k, v)) in d.k.iter().zip(&d.v).enumerate() {
                    e[j] = q * ((c[i].w(*k).max(0.0) / d.tau).sqrt() - v);
                }
                for (j, k) in d.grid.iter().enumerate() {
                    e[d.k.len() + j] = share * (5.0 * TOL - c[i].g(*k)).max(0.0);
                }
                e[d.k.len() + GRID] = 100.0 * weight * (c[i].wing() - 2.0).max(0.0);
            }
            for i in 1..n {
                let scale = level(&ds[i]);
                for (j, k) in ds[i].grid.iter().enumerate() {
                    e[cal[i - 1].start + j] = share * ((c[i - 1].w(*k) - c[i].w(*k)) / scale + 5.0 * TOL).max(0.0);
                }
            }
        };
        let touches = |j: usize| {
            let i = j / 5;
            let mut r = vec![own[i].clone()];
            if i > 0 {
                r.push(cal[i - 1].clone());
            }
            if i + 1 < n {
                r.push(cal[i].clone());
            }
            r
        };
        x = least_squares(fill, touches, &x, size, 150, 1e-12).0;
        let c: Vec<Svi> = x.chunks(5).map(read).collect();
        if weight >= 10.0 && faults(&c, ds).is_none() {
            break;
        }
    }
    x.chunks(5).map(read).collect()
}

/// Gatheral and Jacquier (2014): w = θ/2 (1 + ρφk + √((φk + ρ)² + 1 − ρ²)), φ = η θ^(−γ) (1 + θ)^(γ − 1),
/// free of arbitrage for η(1 + |ρ|) ≤ 2, 0 < γ ≤ ½ and θ rising with time.
fn stiff(ds: &[Data]) -> Vec<Svi> {
    let curves = |p: &[f64]| -> Vec<Svi> {
        let rho = 0.99 * p[0].tanh();
        let eta = 2.0 / (1.0 + rho.abs()) / (1.0 + (-p[1]).exp());
        let gamma = 0.5 / (1.0 + (-p[2]).exp());
        let mut th = 0.0;
        p[3..].iter().map(|q| {
            th += q.exp();
            let phi = eta * th.powf(-gamma) * (1.0 + th).powf(gamma - 1.0);
            let root = (1.0 - rho * rho).sqrt();
            Svi { a: 0.5 * th * (1.0 - rho * rho), b: 0.5 * th * phi, rho, m: -rho / phi, s: root / phi }
        }).collect()
    };
    let mut x = vec![-0.5, 0.0, 1.0];
    let mut last = 0.0;
    for d in ds {
        let w = level(d).max(last * 1.0001 + 1e-9);
        x.push((w - last).ln());
        last = w;
    }
    let m: usize = ds.iter().map(|d| d.k.len()).sum();
    let fill = |p: &[f64], e: &mut [f64]| {
        let mut at = 0;
        for (c, d) in curves(p).iter().zip(ds) {
            let q = 100.0 / (d.k.len() as f64).sqrt();
            for (k, v) in d.k.iter().zip(&d.v) {
                e[at] = q * ((c.w(*k).max(0.0) / d.tau).sqrt() - v);
                at += 1;
            }
        }
    };
    curves(&least_squares(fill, |_| vec![0..m], &x, m, 200, 1e-12).0)
}

fn faults(c: &[Svi], ds: &[Data]) -> Option<String> {
    for (v, d) in c.iter().zip(ds) {
        let low = d.grid.iter().map(|k| v.g(*k)).fold(f64::MAX, f64::min);
        if !(low >= -TOL) {
            return Some(format!("a butterfly arbitrage at {:.0} days ({low:.4})", d.tau * 365.0));
        }
        if v.wing() > 2.0 + TOL {
            return Some(format!("the wings are too steep at {:.0} days", d.tau * 365.0));
        }
    }
    for i in 1..c.len() {
        let low = ds[i].grid.iter().map(|k| c[i].w(*k) - c[i - 1].w(*k)).fold(f64::MAX, f64::min);
        if !(low >= -TOL * level(&ds[i])) {
            return Some(format!("a calendar arbitrage between {:.0} and {:.0} days", ds[i - 1].tau * 365.0, ds[i].tau * 365.0));
        }
    }
    None
}

pub fn fit(expiries: &[Expiry]) -> Result<Surface, String> {
    let mut all = vec![];
    for e in expiries {
        if !(e.tau > 0.0 && e.tau.is_finite() && e.forward > 0.0 && e.forward.is_finite()) {
            return Err("every expiry needs a time and a forward above 0".into());
        }
        let mut p: Vec<(f64, f64)> = e.points.iter().filter(|p| p.0 > 0.0 && p.0.is_finite() && p.1 > 0.0 && p.1 < 10.0).map(|p| ((p.0 / e.forward).ln(), p.1)).collect();
        p.sort_by(|a, b| a.0.total_cmp(&b.0));
        p.dedup_by(|a, b| a.0 == b.0);
        if !p.is_empty() {
            let mut d = Data { tau: e.tau, forward: e.forward, k: p.iter().map(|x| x.0).collect(), v: p.iter().map(|x| x.1).collect(), grid: vec![] };
            let sd = level(&d).sqrt();
            // A little wider than the final test, whose range comes from the fitted curve and not from one quote.
            d.grid = grid(1.1 * sd);
            // Beyond the tested range a quote of a cent says nothing about the curve.
            let inside: Vec<usize> = (0..d.k.len()).filter(|&i| d.k[i].abs() <= (REACH * sd).min(1.0)).collect();
            d.k = inside.iter().map(|&i| d.k[i]).collect();
            d.v = inside.iter().map(|&i| d.v[i]).collect();
            all.push(d);
        }
    }
    all.sort_by(|a, b| a.tau.total_cmp(&b.tau));
    if all.windows(2).any(|w| w[1].tau - w[0].tau < 1e-9) {
        return Err("two expiries have the same time".into());
    }
    if all.is_empty() {
        return Err("no quotes".into());
    }
    let full = all.iter().filter(|d| d.k.len() >= MIN_STRIKES);
    let enough = full.clone().count() >= 2 && full.map(|d| d.k.len()).sum::<usize>() >= MIN_TOTAL;
    let mut left_out = vec![];
    let (ds, curves, method) = if enough {
        let (ds, few): (Vec<Data>, Vec<Data>) = all.into_iter().partition(|d| d.k.len() >= MIN_STRIKES);
        left_out = few.iter().map(|d| (d.tau, format!("{} strikes; {MIN_STRIKES} are needed", d.k.len()))).collect();
        let from: Vec<Svi> = ds.iter().map(start).collect();
        let c = together(&ds, &from);
        (ds, c, "svi")
    } else {
        if all.iter().map(|d| d.k.len()).sum::<usize>() < 5 {
            return Err("under 5 good quotes".into());
        }
        let c = stiff(&all);
        (all, c, "ssvi")
    };
    let slices: Vec<Slice> = curves.iter().zip(&ds).map(|(v, d)| Slice {
        tau: d.tau, forward: d.forward, svi: *v, strikes: d.k.len(), error: miss(v, d),
        butterfly: d.grid.iter().map(|k| v.g(*k)).fold(f64::MAX, f64::min), low: d.k[0], high: d.k[d.k.len() - 1],
    }).collect();
    if let Some(s) = slices.iter().find(|s| !(s.error <= MAX_ERROR)) {
        return Err(format!("the fit misses the quotes at {:.0} days by {:.1} points", s.tau * 365.0, s.error * 100.0));
    }
    let s = Surface { method: method.into(), slices, left_out };
    match check(&s) {
        Some(f) => Err(format!("the best fit contains {f}")),
        None => Ok(s),
    }
}

/// Test a surface that came from elsewhere (a table, a file): None if it holds no arbitrage.
pub fn check(s: &Surface) -> Option<String> {
    let ds: Vec<Data> = s.slices.iter().map(|x| {
        let w = x.svi.w(0.0);
        Data { tau: x.tau, forward: x.forward, k: vec![0.0], v: vec![(w.max(0.0) / x.tau).sqrt()], grid: grid(w.max(0.0).sqrt()) }
    }).collect();
    if s.slices.is_empty() || ds.windows(2).any(|w| !(w[1].tau > w[0].tau)) || ds.iter().any(|d| !(d.v[0] > 0.0)) {
        return Some("no rising sequence of expiries".into());
    }
    faults(&s.slices.iter().map(|x| x.svi).collect::<Vec<_>>(), &ds)
}

impl Surface {
    /// Annual volatility at k = ln(K/F) and `tau`: total variance is linear in time at equal k. Nothing beyond the last expiry.
    pub fn vol(&self, k: f64, tau: f64) -> Result<f64, String> {
        let s = &self.slices;
        if !(tau > 0.0 && k.is_finite()) || s.is_empty() || tau > s[s.len() - 1].tau * (1.0 + 1e-9) {
            return Err("the surface does not reach that date".into());
        }
        let i = s.partition_point(|x| x.tau < tau).min(s.len() - 1);
        let (t1, w1) = if i == 0 { (0.0, 0.0) } else { (s[i - 1].tau, s[i - 1].svi.w(k)) };
        let w = w1 + (tau - t1) / (s[i].tau - t1) * (s[i].svi.w(k) - w1);
        if w > 0.0 { Ok((w / tau).sqrt()) } else { Err("no positive variance at that strike".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRUE: [(f64, Svi); 3] = [
        (0.08, Svi { a: 0.0004, b: 0.02, rho: -0.45, m: 0.01, s: 0.05 }),
        (0.25, Svi { a: 0.0015, b: 0.045, rho: -0.5, m: 0.02, s: 0.1 }),
        (0.5, Svi { a: 0.004, b: 0.07, rho: -0.5, m: 0.03, s: 0.15 }),
    ];

    fn quotes(n: usize, noise: f64) -> Vec<Expiry> {
        TRUE.iter().map(|(t, v)| Expiry { tau: *t, forward: 100.0, points: (0..n).map(|i| {
            let k = 6.0 * v.w(0.0).sqrt() * (i as f64 / (n - 1) as f64 - 0.6);
            (100.0 * k.exp(), (v.w(k) / t).sqrt() + if i % 2 == 0 { noise } else { -noise })
        }).collect() }).collect()
    }

    #[test]
    fn known_parameters_come_back() {
        let s = fit(&quotes(40, 0.0)).unwrap();
        assert_eq!(s.method, "svi");
        for (x, (_, v)) in s.slices.iter().zip(&TRUE) {
            let d = [x.svi.a - v.a, x.svi.b - v.b, x.svi.rho - v.rho, x.svi.m - v.m, x.svi.s - v.s];
            assert!(d.iter().all(|e| e.abs() < 1e-6), "{d:?}");
        }
        assert!(check(&s).is_none());
    }

    #[test]
    fn derivatives_in_the_butterfly_test_are_right() {
        let v = TRUE[1].1;
        for i in -20..=20 {
            let (k, h) = (i as f64 * 0.03, 1e-4);
            let (w, w1, w2) = (v.w(k), (v.w(k + h) - v.w(k - h)) / (2.0 * h), (v.w(k + h) - 2.0 * v.w(k) + v.w(k - h)) / (h * h));
            let g = (1.0 - 0.5 * k * w1 / w).powi(2) - 0.25 * w1 * w1 * (1.0 / w + 0.25) + 0.5 * w2;
            assert!((g - v.g(k)).abs() < 1e-5);
        }
    }

    #[test]
    fn the_density_adds_to_one() {
        // ∫ g(k) e^(−d₂²/2) / √(2πw) dk = 1 (Breeden and Litzenberger 1978)
        let v = TRUE[2].1;
        let h = 0.001;
        let sum: f64 = (-4000..=4000).map(|i| {
            let k = i as f64 * h;
            let w = v.w(k);
            let d2 = -k / w.sqrt() - 0.5 * w.sqrt();
            h * v.g(k) * (-0.5 * d2 * d2).exp() / (2.0 * std::f64::consts::PI * w).sqrt()
        }).sum();
        assert!((sum - 1.0).abs() < 1e-4, "{sum}");
    }

    #[test]
    fn planted_arbitrage_is_refused_or_repaired() {
        let good = fit(&quotes(40, 0.0)).unwrap();
        // Gatheral and Jacquier's example of a slice with a butterfly arbitrage (Axel Vogt)
        let mut s = good.clone();
        s.slices = vec![Slice { tau: 1.0, svi: Svi { a: -0.0410, b: 0.1331, rho: 0.3060, m: 0.3586, s: 0.4153 }, ..good.slices[0].clone() }];
        assert!(check(&s).unwrap().contains("butterfly"));
        let mut s = good.clone();
        let (a, b) = (s.slices[0].svi, s.slices[1].svi);
        s.slices[0].svi = b;
        s.slices[1].svi = a;
        assert!(check(&s).unwrap().contains("calendar"));
        // Quotes that demand a calendar arbitrage of several points: no surface
        let mut q = quotes(40, 0.0);
        for p in q[0].points.iter_mut() {
            p.1 *= 2.5;
        }
        assert!(fit(&q).is_err());
    }

    #[test]
    fn noise_does_not_bring_arbitrage() {
        let s = fit(&quotes(30, 0.004)).unwrap();
        assert!(check(&s).is_none() && s.slices.iter().all(|x| x.error < 0.005), "{s:?}");
    }

    #[test]
    fn few_quotes_use_the_stiff_form() {
        let s = fit(&quotes(6, 0.0)).unwrap();
        assert_eq!(s.method, "ssvi");
        assert!(check(&s).is_none());
        assert!(fit(&[Expiry { tau: 0.1, forward: 100.0, points: vec![(100.0, 0.2)] }]).is_err());
    }

    #[test]
    fn between_dates_variance_is_linear_and_nothing_lies_beyond() {
        let s = fit(&quotes(40, 0.0)).unwrap();
        let (a, b) = (TRUE[0].1.w(0.01), TRUE[1].1.w(0.01));
        let v = s.vol(0.01, 0.165).unwrap();
        assert!((v * v * 0.165 - 0.5 * (a + b)).abs() < 1e-7);
        assert!(s.vol(0.0, 0.6).is_err() && s.vol(0.0, 0.5).is_ok());
    }
}
