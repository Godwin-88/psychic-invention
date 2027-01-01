//! One day of an option book under fat tails, price and volatility drawn together (GraphAlpha plan TFR3).
//!
//! Z = √(ν/χ²_ν)·√((ν − 2)/ν)·L·ε with ν = 4: multivariate Student-t, each factor with variance 1
//! (Glasserman, *Monte Carlo Methods in Financial Engineering*, 9.3; McNeil, Frey & Embrechts, 3.2).
//! One χ² for all factors: a wild day is wild everywhere. Every option is repriced in full one day ahead on a
//! fine grid of price and volatility, and read from it by interpolation.
//!
//! A second opinion beside the filtered history: it sees volatility itself move, and has no asymmetry.
//! The seed is part of the request, and the generator is this file's own, so a decision replays exactly.

use super::scenario::{Kind, Line, Under};
use super::stats::norm_ppf;
use crate::option;
use rayon::prelude::*;
use serde::Serialize;

pub const PATHS: usize = 100_000;
pub const NU: f64 = 4.0;
/// Correlation of a name's return with the change of its volatility (SPY and VIX, 2006–2026).
pub const LEVERAGE: f64 = -0.75;
/// Daily standard deviation of 30-day at-the-money volatility at a level of 20%, in points.
pub const VOL_MOVE: f64 = 1.2;
const STEPS: usize = 51;

/// Splitmix64 (Steele, Lea & Flood 2014).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (((z ^ (z >> 31)) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
}

/// Cholesky factor; an error when the matrix is not positive definite.
pub fn cholesky(m: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = m.len();
    let mut l = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let s: f64 = m[i][j] - (0..j).map(|k| l[i][k] * l[j][k]).sum::<f64>();
            if i == j {
                if s <= 1e-12 {
                    return Err("these correlations cannot exist together".into());
                }
                l[i][i] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    Ok(l)
}

/// Draws of (price, volatility) in standard deviations: `out[name][path]`.
pub struct Draws {
    pub price: Vec<Vec<f64>>,
    pub vol: Vec<Vec<f64>>,
}

pub fn draw(corr: &[Vec<f64>], nu: f64, seed: u64) -> Result<Draws, String> {
    if !(nu > 2.0 && nu.is_finite()) {
        return Err("a Student-t needs more than two degrees of freedom to have a variance".into());
    }
    let (n, l) = (corr.len(), cholesky(corr)?);
    let half = (nu / 2.0).round();
    if (half * 2.0 - nu).abs() > 1e-12 {
        return Err("the degrees of freedom must be an even number".into());
    }
    let own = (1.0 - LEVERAGE * LEVERAGE).sqrt();
    const BLOCK: usize = 5_000;
    // Blocks with seeds of their own: the same numbers on any number of threads.
    let parts: Vec<Vec<f64>> = (0..PATHS / BLOCK)
        .into_par_iter()
        .map(|b| {
            let mut r = Rng(seed ^ (b as u64 + 1).wrapping_mul(0xD1B5_4A32_D192_ED03));
            let mut out = Vec::with_capacity(BLOCK * 2 * n);
            let mut e = vec![0.0; n];
            for _ in 0..BLOCK {
                // χ² with an even number of degrees is a sum of exponentials.
                let chi: f64 = (0..half as usize).map(|_| -2.0 * r.next().ln()).sum();
                let scale = (nu / chi).sqrt() * ((nu - 2.0) / nu).sqrt();
                e.iter_mut().for_each(|x| *x = norm_ppf(r.next()));
                for (i, row) in l.iter().enumerate() {
                    let z: f64 = row[..=i].iter().zip(&e).map(|(a, b)| a * b).sum();
                    let v = LEVERAGE * z + own * norm_ppf(r.next());
                    out.push(z * scale);
                    out.push(v * scale);
                }
            }
            out
        })
        .collect();
    let take = |k: usize| parts.iter().flat_map(|p| p.iter().skip(k).step_by(2 * n).copied()).collect();
    Ok(Draws { price: (0..n).map(|i| take(2 * i)).collect(), vol: (0..n).map(|i| take(2 * i + 1)).collect() })
}

/// Nodes in standard deviations: dense in the middle, out to ±`reach`.
fn nodes(half: i32, reach: f64) -> Vec<f64> {
    let k = 3.0_f64;
    (-half..=half).map(|i| reach * (k * i as f64 / half as f64).sinh() / k.sinh()).collect()
}

/// Profit of one unit of an instrument on every path.
pub fn profits(l: &Line, u: &Under, price: &[f64], vol: &[f64], days: f64) -> Vec<f64> {
    let m = l.multiplier;
    let c = match &l.kind {
        Kind::Share(p) => return price.iter().map(|z| m * p * (u.sd * z).max(-1.0)).collect(),
        Kind::Option(c) => c,
    };
    let (zs, zv) = (nodes(32, 20.0), nodes(8, 20.0));
    let sv = super::scenario::shock(VOL_MOVE, l.days(), u.atm) / 100.0;
    let base = option::value(c, STEPS).price;
    let table: Vec<f64> = zs
        .par_iter()
        .flat_map_iter(|s| {
            zv.iter().map(move |v| {
                let mut n = c.clone();
                n.spot = c.spot * (1.0 + u.sd * s).max(0.01);
                n.sigma = (c.sigma + sv * v).max(0.01);
                if n.pv_dividends() >= 0.5 * n.spot {
                    n.dividends.clear();
                }
                let p = n.payoff(n.spot);
                let n = if days > 0.0 { n.after(days) } else { Some(n) };
                n.map_or(p, |n| option::value(&n, STEPS).price) - base
            })
        })
        .collect();
    let find = |x: &[f64], z: f64| {
        let z = z.clamp(x[0], x[x.len() - 1]);
        let i = x.partition_point(|a| *a <= z).clamp(1, x.len() - 1);
        (i - 1, (z - x[i - 1]) / (x[i] - x[i - 1]))
    };
    let w = zv.len();
    price
        .iter()
        .zip(vol)
        .map(|(s, v)| {
            let ((i, a), (j, b)) = (find(&zs, *s), find(&zv, *v));
            let t = |i: usize, j: usize| table[i * w + j];
            m * ((1.0 - a) * ((1.0 - b) * t(i, j) + b * t(i, j + 1)) + a * ((1.0 - b) * t(i + 1, j) + b * t(i + 1, j + 1)))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Tail {
    pub var: f64,
    pub es: f64,
    /// Standard errors.
    pub var_se: f64,
    pub es_se: f64,
}

/// VaR and ES of simulated profits with their standard errors: the quantile's from the order statistics one
/// binomial standard deviation either side, ES's from the spread within the tail (Glasserman 9.1).
pub fn tail(profit: &[f64], confidence: f64, es_level: f64) -> Tail {
    let mut l: Vec<f64> = profit.iter().map(|x| -x).collect();
    l.sort_by(|a, b| b.total_cmp(a));
    let n = l.len() as f64;
    let k = |c: f64| (((1.0 - c) * n - 1e-9).ceil() as usize).clamp(1, l.len());
    let (a, b) = (k(confidence), k(es_level));
    let d = ((n * confidence * (1.0 - confidence)).sqrt().round() as usize).max(1);
    let es = l[..b].iter().sum::<f64>() / b as f64;
    let inside = l[..b].iter().map(|x| (x - es).powi(2)).sum::<f64>() / b as f64;
    Tail {
        var: l[a - 1].max(0.0),
        es: es.max(0.0),
        var_se: 0.5 * (l[(a - 1).saturating_sub(d)] - l[(a - 1 + d).min(l.len() - 1)]),
        es_se: ((inside + es_level * (es - l[b - 1]).powi(2)) / b as f64).sqrt(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::scenario::tests::opt;
    use super::*;
    use crate::option::Contract;
    use crate::risk::types::Right;

    #[test]
    fn one_asset_has_the_known_tail() {
        // t₄ with volatility 1.2%: VaR₉₉ = 1.2·3.7469/√2 = 3.179%, ES₉₉ = 4.430%.
        let d = draw(&[vec![1.0]], NU, 1).unwrap();
        let l = Line { und: "A".into(), multiplier: 1.0, kind: Kind::Share(100.0) };
        let u = Under { sd: 0.012, atm: 0.2, single: false };
        let t = tail(&profits(&l, &u, &d.price[0], &d.vol[0], 1.0), 0.99, 0.99);
        assert!((t.var - 3.179).abs() < 3.0 * t.var_se && (t.es - 4.430).abs() < 3.0 * t.es_se, "{t:?}");
        assert!(t.var_se / t.var < 0.013 && t.es_se / t.es < 0.02);
        let c = super::super::correlation::correlation(&d.price[0], &d.vol[0]);
        assert!((c + 0.75).abs() < 0.02, "{c}");
        assert!(draw(&[vec![1.0]], 2.0, 1).is_err() && draw(&[vec![1.0, 1.0], vec![1.0, 1.0]], 4.0, 1).is_err());
    }

    #[test]
    fn a_short_straddle_loses_more_when_volatility_moves_too() {
        // Plan 11.4, by another program: 1.37 and ES 1.61; time stands still in those figures. The average of four
        // draws has a standard error of .01. If only the price moves the answer is known: the two-sided 1% point of
        // t₄, 4.604/√2 deviations, moves the price to 104.10 or 95.90, where the straddle has gained 1.20 or 1.05.
        let u = Under { sd: 0.2 / 252.0_f64.sqrt(), atm: 0.2, single: false };
        let (mut with, mut without) = ((0.0, 0.0), 0.0);
        for seed in 24..28 {
            let d = draw(&[vec![1.0]], NU, seed).unwrap();
            let still = vec![0.0; PATHS];
            let loss = |v: &[f64]| {
                let p: Vec<Vec<f64>> = [Right::Call, Right::Put].iter().map(|r| profits(&opt(*r, 100.0, 30.0, 0.2), &u, &d.price[0], v, 0.0)).collect();
                tail(&(0..PATHS).map(|i| -(p[0][i] + p[1][i]) / 100.0).collect::<Vec<_>>(), 0.99, 0.975)
            };
            let t = loss(&d.vol[0]);
            with = (with.0 + t.var / 4.0, with.1 + t.es / 4.0);
            without += loss(&still).var / 4.0;
        }
        assert!((with.0 - 1.37).abs() < 0.03 && (with.1 - 1.61).abs() < 0.04, "{with:?}");
        let at = |x: f64| [Right::Call, Right::Put].iter().map(|r| match opt(*r, 100.0, 30.0, 0.2).kind {
            Kind::Option(c) => option::price(&Contract { spot: x, ..c }),
            _ => 0.0,
        }).sum::<f64>();
        let move_ = 100.0 * u.sd * 4.604 / 2.0_f64.sqrt();
        let (up, down) = (at(100.0 + move_) - at(100.0), at(100.0 - move_) - at(100.0));
        assert!(without > down && without < up && (without - 0.5 * (up + down)).abs() < 0.03, "{down} {without} {up}");
    }

    #[test]
    fn the_same_seed_gives_the_same_day() {
        let m = vec![vec![1.0, 0.5], vec![0.5, 1.0]];
        let (a, b) = (draw(&m, NU, 3).unwrap(), draw(&m, NU, 3).unwrap());
        assert!(a.price == b.price && a.vol == b.vol && a.price != draw(&m, NU, 4).unwrap().price);
        assert!((super::super::correlation::correlation(&a.price[0], &a.price[1]) - 0.5).abs() < 0.03);
    }
}
