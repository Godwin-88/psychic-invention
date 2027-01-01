//! Correlations the gate may rely on (GraphAlpha plan FPR1, QMR5, TDR8).
//!
//! - `shrunk`: Ledoit & Wolf, "Honey, I shrunk the sample covariance matrix" (2004): the sample matrix S is
//!   pulled toward one with its variances and the average correlation, Σ = δF + (1 − δ)S,
//!   δ = clip((π̂ − ρ̂)/γ̂/T, 0, 1), then rescaled to today's volatilities. Positive definite.
//! - `uncertain`: a correlation from n days is known within tanh(atanh ρ ± 1.96/√(n − 3)) (Fisher 1921).
//!   Each pair takes the end that hurts: the variance of the worst case, never below the estimate.
//! - `failing`: two stresses with volatility × 1.5 (Taleb, *Dynamic Hedging*, ch. 15 and p. 457): what is held on
//!   the same side moves together, and hedges come loose.

use std::collections::BTreeMap;

/// Hedges that come loose are never credited with more than this correlation.
pub const LOOSE: f64 = 0.5;
pub const STRESS_VOL: f64 = 1.5;
const ROLL: usize = 60;

type Matrix = Vec<Vec<f64>>;

/// Every pair of names once; a book is then a list of dollars.
pub struct Pairs {
    pub names: Vec<String>,
    /// Daily volatility of each name today.
    pub vol: Vec<f64>,
    /// Correlation of each pair; for a name without a history of its own, None.
    sample: Vec<Vec<Option<f64>>>,
    shrunk: Matrix,
    /// 1.96 standard errors of a correlation on Fisher's scale.
    error: f64,
    /// Lowest correlation over any 60 days of the record.
    lowest: Matrix,
}

fn centred(x: &[f64]) -> Vec<f64> {
    let m = x.iter().sum::<f64>() / x.len() as f64;
    x.iter().map(|v| v - m).collect()
}

pub fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let (a, b) = (centred(a), centred(b));
    let d = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f64>();
    let v = d(&a, &a) * d(&b, &b);
    if v > 0.0 { (d(&a, &b) / v.sqrt()).clamp(-1.0, 1.0) } else { 0.0 }
}

/// Ledoit and Wolf's matrix and the weight δ of the average correlation. Series of one length, oldest first.
pub fn shrink(series: &[&[f64]]) -> Result<(Vec<Vec<f64>>, f64), String> {
    let n = series.len();
    let t = series.first().map_or(0, |s| s.len());
    if n == 0 || t < 2 || series.iter().any(|s| s.len() != t || s.iter().any(|x| !x.is_finite())) {
        return Err("the series must be finite and on the same dates".into());
    }
    let x: Vec<Vec<f64>> = series.iter().map(|s| centred(s)).collect();
    let tf = t as f64;
    let s: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| x[i].iter().zip(&x[j]).map(|(a, b)| a * b).sum::<f64>() / tf).collect()).collect();
    if (0..n).any(|i| s[i][i] <= 0.0) {
        return Err("a series does not move".into());
    }
    if n == 1 {
        return Ok((s, 0.0));
    }
    let sd: Vec<f64> = (0..n).map(|i| s[i][i].sqrt()).collect();
    let pairs = (n * (n - 1)) as f64;
    let rbar = (0..n).flat_map(|i| (0..n).filter(move |j| *j != i).map(move |j| (i, j))).map(|(i, j)| s[i][j] / (sd[i] * sd[j])).sum::<f64>() / pairs;
    let f = |i: usize, j: usize| if i == j { s[i][i] } else { rbar * sd[i] * sd[j] };
    let (mut pi, mut rho, mut gamma) = (0.0, 0.0, 0.0);
    for i in 0..n {
        for j in 0..n {
            let p = (0..t).map(|k| (x[i][k] * x[j][k] - s[i][j]).powi(2)).sum::<f64>() / tf;
            pi += p;
            gamma += (f(i, j) - s[i][j]).powi(2);
            if i == j {
                rho += p;
            } else {
                // θ: how the error of a variance goes with the error of the covariance.
                let th = |a: usize| (0..t).map(|k| (x[a][k].powi(2) - s[a][a]) * (x[i][k] * x[j][k] - s[i][j])).sum::<f64>() / tf;
                rho += 0.5 * rbar * (sd[j] / sd[i] * th(i) + sd[i] / sd[j] * th(j));
            }
        }
    }
    let d = if gamma > 0.0 { ((pi - rho) / gamma / tf).clamp(0.0, 1.0) } else { 0.0 };
    Ok(((0..n).map(|i| (0..n).map(|j| d * f(i, j) + (1.0 - d) * s[i][j]).collect()).collect(), d))
}

/// The covariance for the optimiser (plan FPR1): Ledoit and Wolf's matrix, each row and column rescaled from the volatility of
/// the record to today's forecast, Σᵢⱼ·(σᵢ/sᵢ)(σⱼ/sⱼ), times `scale`² for what an optimiser's own books turn out to be riskier.
pub fn scaled(series: &[&[f64]], vols: Option<&[f64]>, scale: f64) -> Result<(Matrix, f64), String> {
    let (m, d) = shrink(series)?;
    let n = m.len();
    if !(scale.is_finite() && scale > 0.0) || vols.is_some_and(|v| v.len() != n || v.iter().any(|x| !(x.is_finite() && *x > 0.0))) {
        return Err("each name needs a volatility above 0, and the scale too".into());
    }
    let k: Vec<f64> = (0..n).map(|i| scale * vols.map_or(1.0, |v| v[i] / m[i][i].sqrt())).collect();
    Ok(((0..n).map(|i| (0..n).map(|j| m[i][j] * k[i] * k[j]).collect()).collect(), d))
}

impl Pairs {
    /// `returns` by name on common dates and today's daily volatility; names without a history are unknown.
    pub fn new<'a>(names: impl IntoIterator<Item = &'a String>, vols: &BTreeMap<String, f64>, returns: &BTreeMap<String, Vec<f64>>, fallback: f64, min: usize) -> Pairs {
        let names: Vec<String> = names.into_iter().cloned().collect();
        let own = |k: &String| returns.get(k).filter(|r| r.len() >= min.max(4) && r.iter().all(|x| x.is_finite()));
        let n = names.iter().filter_map(own).map(|r| r.len()).min().unwrap_or(0);
        let rows: Vec<Option<&[f64]>> = names.iter().map(|k| own(k).map(|r| &r[r.len() - n..])).collect();
        let known: Vec<usize> = (0..names.len()).filter(|i| rows[*i].is_some()).collect();
        let m = shrink(&known.iter().map(|i| rows[*i].unwrap()).collect::<Vec<_>>()).ok().map(|x| x.0);
        let size = names.len();
        let mut p = Pairs {
            vol: names.iter().map(|k| vols.get(k).copied().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(fallback)).collect(),
            sample: vec![vec![None; size]; size],
            shrunk: vec![vec![0.0; size]; size],
            lowest: vec![vec![0.0; size]; size],
            error: 1.96 / ((n.max(4) - 3) as f64).sqrt(),
            names,
        };
        for (a, &i) in known.iter().enumerate() {
            for (b, &j) in known.iter().enumerate().take(a) {
                // A record that does not move says nothing about the pair: it stays unknown.
                let Some(m) = &m else { continue };
                let (x, y) = (rows[i].unwrap(), rows[j].unwrap());
                let r = correlation(x, y);
                let low = (ROLL..=n).map(|e| correlation(&x[e - ROLL..e], &y[e - ROLL..e])).fold(r, f64::min);
                for (i, j) in [(i, j), (j, i)] {
                    p.sample[i][j] = Some(r);
                    p.shrunk[i][j] = m[a][b] / (m[a][a] * m[b][b]).sqrt();
                    p.lowest[i][j] = low;
                }
            }
        }
        p
    }

    /// Shrunk correlation matrix, for a simulation. Unknown pairs count as independent.
    pub fn matrix(&self) -> Matrix {
        let mut m = self.shrunk.clone();
        (0..m.len()).for_each(|i| m[i][i] = 1.0);
        m
    }

    /// Standard deviation in dollars when a pair has correlation `rho(i, j, same side)`.
    fn sd(&self, w: &BTreeMap<String, f64>, rho: impl Fn(usize, usize, bool) -> f64) -> f64 {
        let x: Vec<f64> = self.names.iter().zip(&self.vol).map(|(k, v)| w.get(k).copied().unwrap_or(0.0) * v).collect();
        let mut var = 0.0;
        for i in 0..x.len() {
            var += x[i] * x[i];
            for j in 0..i {
                let c = x[i] * x[j];
                if c != 0.0 {
                    var += 2.0 * c * rho(i, j, c > 0.0);
                }
            }
        }
        var.max(0.0).sqrt()
    }

    /// Standard deviation in dollars with shrunk correlations; unknown names count as independent.
    pub fn shrunk(&self, w: &BTreeMap<String, f64>) -> f64 {
        self.sd(w, |i, j, _| self.shrunk[i][j])
    }

    /// The same when every correlation is as bad as the sample allows. No history: no credit for a hedge.
    pub fn uncertain(&self, w: &BTreeMap<String, f64>) -> f64 {
        self.sd(w, |i, j, same| match self.sample[i][j] {
            Some(r) => (r.clamp(-0.999_999, 0.999_999).atanh() + if same { self.error } else { -self.error }).tanh(),
            None => if same { 1.0 } else { 0.0 },
        })
    }

    /// (held on one side move together, hedges come loose), volatility × 1.5.
    pub fn failing(&self, w: &BTreeMap<String, f64>) -> (f64, f64) {
        let together = self.sd(w, |i, j, same| match self.sample[i][j] {
            Some(r) => if same { 0.5 * (1.0 + r) } else { r },
            None => if same { 1.0 } else { 0.0 },
        });
        let loose = self.sd(w, |i, j, same| match self.sample[i][j] {
            Some(r) => if same { r } else { self.lowest[i][j].min(LOOSE) },
            None => if same { 1.0 } else { 0.0 },
        });
        (STRESS_VOL * together, STRESS_VOL * loose)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::risk::stats::min_eigenvalue;

    /// Uniform noise, the same on every run.
    fn noise(seed: u64, n: usize) -> Vec<f64> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) as f64 / (1u64 << 53) as f64 - 0.5 }).collect()
    }

    fn mix(r: f64, a: &[f64], b: &[f64]) -> Vec<f64> {
        a.iter().zip(b).map(|(x, y)| r * x + (1.0 - r * r).sqrt() * y).collect()
    }

    fn pairs(vol: f64, returns: &[(&str, Vec<f64>)]) -> Pairs {
        let names: Vec<String> = ["A", "B"].iter().map(|s| s.to_string()).collect();
        let vols = names.iter().map(|k| (k.clone(), vol)).collect();
        Pairs::new(&names, &vols, &returns.iter().map(|(k, r)| (k.to_string(), r.clone())).collect(), vol, 250)
    }

    fn book(a: f64, b: f64) -> BTreeMap<String, f64> {
        BTreeMap::from([("A".to_string(), a), ("B".to_string(), b)])
    }

    fn pair(r: f64, n: usize) -> Pairs {
        // Two series with exactly this sample correlation.
        let (a, b) = (centred(&noise(1, n)), centred(&noise(2, n)));
        let d = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f64>();
        let k = d(&a, &b) / d(&a, &a);
        let e: Vec<f64> = b.iter().zip(&a).map(|(y, x)| y - k * x).collect();
        let s = (d(&a, &a) / d(&e, &e)).sqrt();
        let e: Vec<f64> = e.iter().map(|x| x * s).collect();
        pairs(1.0, &[("A", a.clone()), ("B", mix(r, &a, &e))])
    }

    #[test]
    fn shrinkage_is_positive_definite_even_with_more_names_than_days() {
        let m = noise(99, 30);
        let x: Vec<Vec<f64>> = (0..40).map(|i| mix(0.6, &m, &noise(i + 3, 30))).collect();
        let (s, d) = shrink(&x.iter().map(|v| v.as_slice()).collect::<Vec<_>>()).unwrap();
        assert!(d > 0.0 && d <= 1.0 && min_eigenvalue(&s).unwrap() > 0.0, "{d}");
        // Variances stay the sample's; with many days and two names nothing is shrunk (F = S).
        let v = centred(&x[0]).iter().map(|a| a * a).sum::<f64>() / 30.0;
        assert!((s[0][0] - v).abs() < 1e-15);
        let two = [noise(5, 300), mix(0.5, &noise(5, 300), &noise(6, 300))];
        let (s, _) = shrink(&[&two[0], &two[1]]).unwrap();
        assert!((s[0][1] / (s[0][0] * s[1][1]).sqrt() - correlation(&two[0], &two[1])).abs() < 1e-12);
        assert!(shrink(&[&two[0], &two[1][1..]]).is_err());
    }

    #[test]
    fn a_hedge_is_credited_with_the_low_end_of_its_correlation() {
        let (b, hedged) = (pair(0.9, 253), book(1.0, -1.0));
        let low = (0.9_f64.atanh() - 1.96 / 250.0_f64.sqrt()).tanh();
        assert!((b.uncertain(&hedged) - (2.0 - 2.0 * low).sqrt()).abs() < 1e-9);
        assert!((b.shrunk(&hedged) - 0.2_f64.sqrt()).abs() < 1e-9 && b.uncertain(&hedged) > b.shrunk(&hedged));
        // Nobody knows the other side: a long against it is not reduced at all.
        let u = pairs(1.0, &[("A", noise(1, 253))]);
        assert!((u.uncertain(&hedged) - 2.0_f64.sqrt()).abs() < 1e-12);
        assert!((u.uncertain(&book(1.0, 1.0)) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn a_hedged_pair_that_comes_loose() {
        // Taleb's pair at .97: risk √.06 of one side. At .5 it is √(1/.06) = 4.08 times as large, and × 1.5.
        let (b, hedged) = (pair(0.97, 500), book(1.0, -1.0));
        let (_, loose) = b.failing(&hedged);
        assert!((b.shrunk(&hedged) - 0.06_f64.sqrt()).abs() < 1e-9);
        assert!((loose - 1.5).abs() < 1e-9, "{loose}");
        // Two longs at .2 move at .6.
        let (together, _) = pair(0.2, 500).failing(&book(1.0, 1.0));
        assert!((together - 1.5 * 3.2_f64.sqrt()).abs() < 1e-9);
        // One position only gets the volatility.
        let one = pairs(0.01, &[("A", noise(1, 300))]);
        assert!((one.failing(&book(2.0, 0.0)).0 - 0.03).abs() < 1e-15 && (one.uncertain(&book(2.0, 0.0)) - 0.02).abs() < 1e-15);
    }
}
