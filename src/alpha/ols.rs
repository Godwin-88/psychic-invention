//! Least squares for the small regressions of this layer, by Householder turns of [X | y] (Golub & Van Loan § 5.3): the
//! normal equations XᵀX, which square the condition number, are never formed for the solution.

/// Columns of `x[row]` against `y`. A column that the others already explain is an error, not a wild coefficient.
pub fn fit(x: &[Vec<f64>], y: &[f64]) -> Result<Vec<f64>, String> {
    let (n, k) = (x.len(), x.first().map_or(0, Vec::len));
    if n != y.len() || k == 0 || n <= k || x.iter().any(|r| r.len() != k) {
        return Err(format!("{n} rows are too few, or not of one length, for {k} coefficients"));
    }
    if x.iter().flatten().chain(y).any(|v| !v.is_finite()) {
        return Err("a regression needs finite numbers".into());
    }
    let mut a: Vec<Vec<f64>> = (0..k).map(|j| x.iter().map(|r| r[j]).collect()).collect(); // by column
    let mut b = y.to_vec();
    let size: Vec<f64> = a.iter().map(|c| c.iter().map(|v| v * v).sum::<f64>().sqrt()).collect();
    let mut diag = vec![0.0; k];
    for j in 0..k {
        let norm = a[j][j..].iter().map(|v| v * v).sum::<f64>().sqrt();
        if norm <= 1e-10 * size[j] || norm == 0.0 {
            return Err(format!("column {j} says nothing that the others do not"));
        }
        let alpha = if a[j][j] > 0.0 { -norm } else { norm };
        let mut v = a[j][j..].to_vec();
        v[0] -= alpha;
        let vv: f64 = v.iter().map(|t| t * t).sum();
        let turn = |c: &mut [f64]| {
            let s = 2.0 * v.iter().zip(c.iter()).map(|(p, q)| p * q).sum::<f64>() / vv;
            c.iter_mut().zip(&v).for_each(|(q, p)| *q -= s * p);
        };
        for c in a.iter_mut().skip(j + 1) {
            turn(&mut c[j..]);
        }
        turn(&mut b[j..]);
        diag[j] = alpha;
    }
    let mut w = vec![0.0; k];
    for j in (0..k).rev() {
        let s: f64 = (j + 1..k).map(|m| a[m][j] * w[m]).sum();
        w[j] = (b[j] - s) / diag[j];
    }
    Ok(w)
}

pub fn predict(row: &[f64], w: &[f64]) -> f64 {
    row.iter().zip(w).map(|(a, b)| a * b).sum()
}

/// Variance of the coefficients when errors of `h` − 1 neighbours overlap: (XᵀX)⁻¹ S (XᵀX)⁻¹ with S summed over those lags
/// (Hansen & Hodrick 1980). Where that sum gives a negative variance, the falling weights of Newey & West (1987) take over.
pub fn overlapping_variance(x: &[Vec<f64>], e: &[f64], h: usize) -> Result<Vec<Vec<f64>>, String> {
    let (n, k) = (x.len(), x[0].len());
    let mut xtx = vec![vec![0.0; k]; k];
    for r in x {
        for i in 0..k {
            for j in 0..k {
                xtx[i][j] += r[i] * r[j];
            }
        }
    }
    let inv = inverse(&xtx)?;
    let build = |falling: bool| {
        let mut s = vec![vec![0.0; k]; k];
        for lag in 0..h.min(n) {
            let w = if falling { 1.0 - lag as f64 / h as f64 } else { 1.0 };
            for t in lag..n {
                for i in 0..k {
                    for j in 0..k {
                        let g = x[t][i] * e[t] * x[t - lag][j] * e[t - lag] * w;
                        s[i][j] += g;
                        if lag > 0 {
                            s[j][i] += g;
                        }
                    }
                }
            }
        }
        times(&times(&inv, &s), &inv)
    };
    let v = build(false);
    Ok(if (0..k).all(|i| v[i][i] > 0.0) { v } else { build(true) })
}

fn times(a: &[Vec<f64>], b: &[Vec<f64>]) -> Vec<Vec<f64>> {
    a.iter().map(|r| (0..b[0].len()).map(|j| r.iter().zip(b).map(|(x, c)| x * c[j]).sum()).collect()).collect()
}

pub fn inverse(m: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = m.len();
    let mut a: Vec<Vec<f64>> = m.iter().enumerate().map(|(i, r)| r.iter().copied().chain((0..n).map(|j| f64::from(u8::from(i == j)))).collect()).collect();
    for c in 0..n {
        let p = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap_or(c);
        if a[p][c].abs() < 1e-300 {
            return Err("the matrix has no inverse".into());
        }
        a.swap(c, p);
        let d = a[c][c];
        a[c].iter_mut().for_each(|v| *v /= d);
        for i in (0..n).filter(|&i| i != c) {
            let f = a[i][c];
            if f != 0.0 {
                let pivot = a[c].clone();
                a[i].iter_mut().zip(&pivot).for_each(|(v, p)| *v -= f * p);
            }
        }
    }
    Ok(a.into_iter().map(|r| r[n..].to_vec()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_found_exactly_and_a_repeated_column_is_refused() {
        let x: Vec<Vec<f64>> = (0..20).map(|i| vec![1.0, i as f64, (i * i) as f64]).collect();
        let y: Vec<f64> = x.iter().map(|r| 2.0 - 3.0 * r[1] + 0.5 * r[2]).collect();
        let w = fit(&x, &y).unwrap();
        assert!(w.iter().zip([2.0, -3.0, 0.5]).all(|(a, b)| (a - b).abs() < 1e-11), "{w:?}");
        let twice: Vec<Vec<f64>> = x.iter().map(|r| vec![r[0], r[1], 2.0 * r[1]]).collect();
        assert!(fit(&twice, &y).unwrap_err().contains("says nothing"));
        assert!(fit(&x[..3], &y[..3]).is_err());
    }

    #[test]
    fn with_one_step_it_is_whites_variance() {
        // One column of ones: the variance of a mean is Σe²/n².
        let x = vec![vec![1.0]; 4];
        let v = overlapping_variance(&x, &[1.0, -1.0, 2.0, -2.0], 1).unwrap();
        assert!((v[0][0] - 10.0 / 16.0).abs() < 1e-15);
    }
}
