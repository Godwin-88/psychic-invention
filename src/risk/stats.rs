//! Statistics used by the risk engine: normal quantile and delta-normal VaR.

use std::collections::BTreeMap;

/// Inverse standard normal CDF (Acklam's rational approximation refined by one
/// Halley step; absolute error below 1e-12 on (0, 1)).
#[allow(clippy::excessive_precision)]
pub fn norm_ppf(p: f64) -> f64 {
    if p.is_nan() || p <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    const A: [f64; 6] = [
        -3.969683028665376e+01,
        2.209460984245205e+02,
        -2.759285104469687e+02,
        1.383577518672690e+02,
        -3.066479806614716e+01,
        2.506628277459239e+00,
    ];
    const B: [f64; 5] = [
        -5.447609879822406e+01,
        1.615858368580409e+02,
        -1.556989798598866e+02,
        6.680131188771972e+01,
        -1.328068155288572e+01,
    ];
    const C: [f64; 6] = [
        -7.784894002430293e-03,
        -3.223964580411365e-01,
        -2.400758277161838e+00,
        -2.549732539343734e+00,
        4.374664141464968e+00,
        2.938163982698783e+00,
    ];
    const D: [f64; 4] = [
        7.784695709041462e-03,
        3.224671290700398e-01,
        2.445134137142996e+00,
        3.754408661907416e+00,
    ];
    const P_LOW: f64 = 0.02425;
    let x = if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - P_LOW {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    };
    // One Halley refinement against the exact CDF.
    let e = crate::black_scholes::norm_cdf(x) - p;
    let u = e * (2.0 * std::f64::consts::PI).sqrt() * (0.5 * x * x).exp();
    x - u / (1.0 + 0.5 * x * u)
}

fn mean(xs: &[f64]) -> f64 {
    xs.iter().sum::<f64>() / xs.len() as f64
}

/// Sample covariance (ddof = 1) of two equal-length series.
fn sample_cov(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len();
    if n < 2 {
        return 0.0;
    }
    let (ma, mb) = (mean(a), mean(b));
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - ma) * (y - mb))
        .sum::<f64>()
        / (n as f64 - 1.0)
}

/// Minimum number of daily returns before an underlying's own history is used.
pub const MIN_HISTORY: usize = 20;

/// Daily covariance matrix of `names`. Names with at least `MIN_HISTORY`
/// returns use their sample covariance over the common (most recent) window;
/// others get `fallback_vol²` on the diagonal and zero correlation.
pub fn covariance(
    names: &[&str],
    returns: &BTreeMap<String, Vec<f64>>,
    fallback_vol: f64,
) -> Vec<Vec<f64>> {
    let n = names.len();
    let mut cov = vec![vec![0.0; n]; n];
    for (i, row) in cov.iter_mut().enumerate() {
        row[i] = fallback_vol * fallback_vol;
    }
    let have: Vec<usize> = (0..n)
        .filter(|&i| {
            returns
                .get(names[i])
                .map(|r| r.len() >= MIN_HISTORY && r.iter().all(|x| x.is_finite()))
                .unwrap_or(false)
        })
        .collect();
    if have.is_empty() {
        return cov;
    }
    let len = have.iter().map(|&i| returns[names[i]].len()).min().unwrap();
    let tail = |i: usize| {
        let r = &returns[names[i]];
        &r[r.len() - len..]
    };
    for &i in &have {
        for &j in &have {
            cov[i][j] = sample_cov(tail(i), tail(j));
        }
    }
    cov
}

/// 1-day delta-normal VaR (a positive number) of $-delta exposures at `confidence`.
pub fn delta_normal_var(
    exposures: &BTreeMap<String, f64>,
    returns: &BTreeMap<String, Vec<f64>>,
    fallback_vol: f64,
    confidence: f64,
) -> f64 {
    let names: Vec<&str> = exposures
        .iter()
        .filter(|(_, v)| **v != 0.0)
        .map(|(k, _)| k.as_str())
        .collect();
    if names.is_empty() {
        return 0.0;
    }
    let w: Vec<f64> = names.iter().map(|n| exposures[*n]).collect();
    let cov = covariance(&names, returns, fallback_vol);
    let mut var = 0.0;
    for i in 0..w.len() {
        for j in 0..w.len() {
            var += w[i] * cov[i][j] * w[j];
        }
    }
    norm_ppf(confidence) * var.max(0.0).sqrt()
}

/// Fewest common daily returns before historical simulation is used.
pub const MIN_HS_HISTORY: usize = 100;

/// Historical-simulation 1-day VaR and expected shortfall (both positive) of a
/// book with $-delta and $-gamma exposures per underlying.
///
/// Each day's P&L is Σᵢ Δ$ᵢ·rᵢ + Γ$ᵢ·(rᵢ/0.01)², where Γ$ = ½·Γ·(1% of S)²·m:
/// the delta-gamma expansion, so short convexity shows up in the tail that a
/// delta-only model misses. Uses the most recent window that every name
/// shares; returns `None` if any exposed name has fewer than
/// `MIN_HS_HISTORY` returns (the caller then relies on the parametric model).
/// VaR is the k-th worst loss and ES the mean of the k worst, k = ⌈(1−c)·n⌉.
pub fn historical_var_es(
    delta: &BTreeMap<String, f64>,
    gamma: &BTreeMap<String, f64>,
    returns: &BTreeMap<String, Vec<f64>>,
    confidence: f64,
) -> Option<(f64, f64)> {
    let names: Vec<&String> = delta
        .keys()
        .chain(gamma.keys())
        .filter(|k| {
            delta.get(*k).copied().unwrap_or(0.0) != 0.0
                || gamma.get(*k).copied().unwrap_or(0.0) != 0.0
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if names.is_empty() {
        return Some((0.0, 0.0));
    }
    let mut len = usize::MAX;
    for n in &names {
        let r = returns.get(*n)?;
        if r.len() < MIN_HS_HISTORY || !r.iter().all(|x| x.is_finite()) {
            return None;
        }
        len = len.min(r.len());
    }
    let mut losses: Vec<f64> = (0..len)
        .map(|t| {
            -names
                .iter()
                .map(|n| {
                    let r = &returns[*n];
                    let x = r[r.len() - len + t];
                    delta.get(*n).copied().unwrap_or(0.0) * x
                        + gamma.get(*n).copied().unwrap_or(0.0) * (x / 0.01).powi(2)
                })
                .sum::<f64>()
        })
        .collect();
    losses.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let k = (((1.0 - confidence) * len as f64 - 1e-9).ceil() as usize).clamp(1, len);
    let var = losses[k - 1].max(0.0);
    let es = (losses[..k].iter().sum::<f64>() / k as f64).max(0.0);
    Some((var, es))
}

/// ((historical VaR, ES), delta-normal VaR) of the whole book when some names have too
/// short a history of their own.
///
/// Such a name takes the returns of a stand-in (SPY or its sector fund) scaled to
/// `fallback_vol` a day. It is charged twice, moving with the book and independent
/// of it (√(known² + Σ own²)), and the larger figure counts, so a name nobody knows can
/// never offset, or lower, the risk of the names we do know.
pub fn simulated_var(
    delta: &BTreeMap<String, f64>,
    gamma: &BTreeMap<String, f64>,
    returns: &BTreeMap<String, Vec<f64>>,
    proxies: &BTreeMap<String, Vec<f64>>,
    fallback_vol: f64,
    confidence: f64,
) -> (Option<(f64, f64)>, f64) {
    let scaled: BTreeMap<String, Vec<f64>> = proxies
        .iter()
        .filter_map(|(k, r)| {
            let sd = sample_cov(r, r).sqrt();
            (sd.is_finite() && sd > 0.0)
                .then(|| (k.clone(), r.iter().map(|x| x * fallback_vol / sd).collect()))
        })
        .collect();
    let mut joint = returns.clone();
    joint.extend(scaled.clone());
    let split = |m: &BTreeMap<String, f64>, own: bool| -> BTreeMap<String, f64> {
        m.iter()
            .filter(|(k, _)| scaled.contains_key(*k) == own)
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    };
    let known = historical_var_es(
        &split(delta, false),
        &split(gamma, false),
        returns,
        confidence,
    );
    let together = historical_var_es(delta, gamma, &joint, confidence);
    let mut own = (0.0, 0.0);
    for name in scaled.keys() {
        let one = |m: &BTreeMap<String, f64>| {
            BTreeMap::from([(name.clone(), m.get(name).copied().unwrap_or(0.0))])
        };
        if let Some((v, e)) = historical_var_es(&one(delta), &one(gamma), &joint, confidence) {
            own = (own.0 + v * v, own.1 + e * e);
        }
    }
    let hs = known.map(|(v, e)| {
        let apart = ((v * v + own.0).sqrt(), (e * e + own.1).sqrt());
        together.map_or(apart, |t| (t.0.max(apart.0), t.1.max(apart.1)))
    });
    let parametric = delta_normal_var(delta, &joint, fallback_vol, confidence)
        .max(delta_normal_var(delta, returns, fallback_vol, confidence));
    (hs, parametric)
}

/// Smallest eigenvalue of a symmetric matrix (cyclic Jacobi rotations, at most 100 sweeps).
///
/// Below zero no set of assets can have these correlations (Taleb, *Dynamic Hedging*, p. 457).
pub fn min_eigenvalue(m: &[Vec<f64>]) -> Result<f64, String> {
    let n = m.len();
    if n == 0 || m.iter().any(|r| r.len() != n || r.iter().any(|x| !x.is_finite())) {
        return Err("the matrix must be square and finite".into());
    }
    let mut a = m.to_vec();
    for i in 0..n {
        for j in 0..i {
            if (a[i][j] - a[j][i]).abs() > 1e-9 * (1.0 + a[i][j].abs()) {
                return Err("the matrix is not symmetric".into());
            }
        }
    }
    let scale: f64 = a.iter().flatten().map(|x| x * x).sum::<f64>().max(f64::MIN_POSITIVE);
    for _ in 0..100 {
        let off: f64 = (0..n).flat_map(|i| (0..i).map(move |j| (i, j))).map(|(i, j)| a[i][j] * a[i][j]).sum();
        if off <= 1e-30 * scale {
            return Ok((0..n).map(|i| a[i][i]).fold(f64::INFINITY, f64::min));
        }
        for p in 0..n {
            for q in p + 1..n {
                if a[p][q] == 0.0 {
                    continue;
                }
                let th = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = 1.0_f64.copysign(th) / (th.abs() + (th * th + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in a.iter_mut() {
                    let (x, y) = (row[p], row[q]);
                    row[p] = c * x - s * y;
                    row[q] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (a[p][k], a[q][k]);
                    a[p][k] = c * x - s * y;
                    a[q][k] = s * x + c * y;
                }
            }
        }
    }
    Err("the eigenvalues did not converge".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_sim_sees_fat_tails_and_short_gamma() {
        // Mostly calm days with a few crashes: Gaussian VaR understates the tail.
        let ret: Vec<f64> = (0..500)
            .map(|i| {
                if i % 100 == 0 {
                    -0.08
                } else if i % 2 == 0 {
                    0.005
                } else {
                    -0.005
                }
            })
            .collect();
        let mut h = BTreeMap::new();
        h.insert("A".to_string(), ret);
        let mut d = BTreeMap::new();
        d.insert("A".to_string(), 1e6);
        let g = BTreeMap::new();
        let (hs, es) = historical_var_es(&d, &g, &h, 0.99).unwrap();
        let normal = delta_normal_var(&d, &h, 0.03, 0.99);
        assert!(hs > normal, "hs {hs} normal {normal}");
        assert!((hs - 80_000.0).abs() < 1e-6 && (es - 80_000.0).abs() < 1e-6);
        // A delta-hedged short straddle: zero delta, negative gamma. Delta-only VaR is 0.
        let mut d0 = BTreeMap::new();
        d0.insert("A".to_string(), 0.0);
        let mut g0 = BTreeMap::new();
        g0.insert("A".to_string(), -5_000.0); // -$5k per 1% move squared
        let (v, _) = historical_var_es(&d0, &g0, &h, 0.99).unwrap();
        assert!((v - 5_000.0 * 64.0).abs() < 1e-6);
        assert_eq!(delta_normal_var(&d0, &h, 0.03, 0.99), 0.0);
        // Too little history: no historical estimate.
        let mut short = BTreeMap::new();
        short.insert("A".to_string(), vec![0.01; 50]);
        assert!(historical_var_es(&d, &g, &short, 0.99).is_none());
    }

    #[test]
    fn ppf_matches_known_quantiles() {
        assert!((norm_ppf(0.99) - 2.326_347_874_040_841).abs() < 1e-9);
        assert!((norm_ppf(0.975) - 1.959_963_984_540_054).abs() < 1e-9);
        assert!((norm_ppf(0.5)).abs() < 1e-12);
        assert!((norm_ppf(0.001) + 3.090_232_306_167_813).abs() < 1e-9);
        assert_eq!(norm_ppf(0.0), f64::NEG_INFINITY);
    }

    #[test]
    fn single_name_var_is_z_sigma_w() {
        let ret: Vec<f64> = (0..100)
            .map(|i| if i % 2 == 0 { 0.01 } else { -0.01 })
            .collect();
        let sd = sample_cov(&ret, &ret).sqrt();
        let mut h = BTreeMap::new();
        h.insert("A".to_string(), ret);
        let mut e = BTreeMap::new();
        e.insert("A".to_string(), 1_000_000.0);
        let v = delta_normal_var(&e, &h, 0.03, 0.99);
        assert!((v - norm_ppf(0.99) * sd * 1e6).abs() < 1e-6);
    }

    #[test]
    fn perfect_hedge_has_zero_var_and_fallback_is_independent() {
        let ret: Vec<f64> = (0..60)
            .map(|i| ((i * 7) % 11) as f64 / 100.0 - 0.05)
            .collect();
        let mut h = BTreeMap::new();
        h.insert("A".to_string(), ret.clone());
        h.insert("B".to_string(), ret);
        let mut e = BTreeMap::new();
        e.insert("A".to_string(), 1e6);
        e.insert("B".to_string(), -1e6);
        assert!(delta_normal_var(&e, &h, 0.03, 0.99) < 1e-6);
        // No history: independent names at the fallback vol → √2 diversification.
        let none = BTreeMap::new();
        let v = delta_normal_var(&e, &none, 0.02, 0.99);
        assert!((v - norm_ppf(0.99) * 0.02 * 1e6 * 2f64.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn an_unknown_name_never_lowers_the_risk_of_the_known_book() {
        let spy: Vec<f64> = (0..300)
            .map(|i| 0.01 * ((i * 37 % 101) as f64 / 50.0 - 1.0))
            .collect();
        let returns = BTreeMap::from([("SPY".to_string(), spy.clone())]);
        let proxies = BTreeMap::from([("NEW".to_string(), spy)]);
        let g = BTreeMap::new();
        let var = |new: f64| {
            let d = BTreeMap::from([("SPY".to_string(), 1e5), ("NEW".to_string(), new)]);
            let (hs, p) = simulated_var(&d, &g, &returns, &proxies, 0.03, 0.99);
            (hs.unwrap().0, p)
        };
        let base = var(0.0);
        for new in [100.0, -100.0, 20_000.0, -20_000.0] {
            let v = var(new);
            assert!(v.0 >= base.0 && v.1 >= base.1, "{new}: {v:?} vs {base:?}");
        }
        // Moving with the book, a long adds in full: 0.03/σ_SPY times its size.
        assert!(var(20_000.0).0 > var(-20_000.0).0);
    }
}

/// Split ratios checked by `probable_split`: forward k-for-1 and reverse 1-for-k.
pub const SPLIT_RATIOS: [f64; 9] = [1.5, 2.0, 3.0, 4.0, 5.0, 8.0, 10.0, 20.0, 50.0];

/// First daily simple return that looks like an unadjusted split or reverse split:
/// |r| ≥ 30% and the gross return 1 + r within 1% (relative) of 1/k or k for a
/// ratio k in `SPLIT_RATIOS`; a non-finite return or one ≤ −100% is flagged too.
/// Returns (index, r). A genuine move of exactly that size is possible, so a hit
/// means "check the corporate-action feed", and the gateway lets risk-reducing
/// orders through.
pub fn probable_split(returns: &[f64]) -> Option<(usize, f64)> {
    returns.iter().enumerate().find_map(|(i, &r)| {
        if !r.is_finite() || r <= -1.0 {
            return Some((i, r));
        }
        if r.abs() < 0.30 {
            return None;
        }
        let g = 1.0 + r;
        SPLIT_RATIOS
            .iter()
            .any(|&k| ((g * k) - 1.0).abs() <= 0.01 || ((g / k) - 1.0).abs() <= 0.01)
            .then_some((i, r))
    })
}

#[cfg(test)]
mod eigen_tests {
    use super::min_eigenvalue;

    #[test]
    fn impossible_correlations_have_a_negative_eigenvalue() {
        // Equal correlation ρ of n names: 1 − ρ and 1 + (n − 1)ρ.
        let eq = |n: usize, r: f64| (0..n).map(|i| (0..n).map(|j| if i == j { 1.0 } else { r }).collect()).collect::<Vec<Vec<f64>>>();
        assert!((min_eigenvalue(&eq(5, 0.3)).unwrap() - 0.7).abs() < 1e-12);
        assert!((min_eigenvalue(&eq(4, -0.5)).unwrap() + 0.5).abs() < 1e-12);
        // A with B .9, B with C .9, A with C −.9 cannot be.
        assert!(min_eigenvalue(&[vec![1.0, 0.9, -0.9], vec![0.9, 1.0, 0.9], vec![-0.9, 0.9, 1.0]]).unwrap() < -0.7);
        assert!(min_eigenvalue(&[vec![1.0, 0.2], vec![0.3, 1.0]]).is_err());
    }
}
