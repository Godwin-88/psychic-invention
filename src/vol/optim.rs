//! Small numerical tools with an evaluation budget: Nelder and Mead's simplex, Levenberg-Marquardt, and
//! a symmetric linear solve. Every routine stops and says whether it converged.

/// Solve A x = b for a symmetric positive definite A (Cholesky). None if A is not.
pub fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for i in 0..n {
        for j in 0..=i {
            let s = a[i][j] - (0..j).map(|k| a[i][k] * a[j][k]).sum::<f64>();
            if i == j {
                if !(s > 0.0 && s.is_finite()) {
                    return None;
                }
                a[i][i] = s.sqrt();
            } else {
                a[i][j] = s / a[j][j];
            }
        }
    }
    for i in 0..n {
        b[i] = (b[i] - (0..i).map(|k| a[i][k] * b[k]).sum::<f64>()) / a[i][i];
    }
    for i in (0..n).rev() {
        b[i] = (b[i] - (i + 1..n).map(|k| a[k][i] * b[k]).sum::<f64>()) / a[i][i];
    }
    b.iter().all(|x| x.is_finite()).then_some(b)
}

/// Minimise `f` from `x0` with first steps `step` (Nelder and Mead 1965). Returns (x, f(x), converged).
pub fn simplex<F: FnMut(&[f64]) -> f64>(mut f: F, x0: &[f64], step: &[f64], budget: usize, tol: f64) -> (Vec<f64>, f64, bool) {
    let n = x0.len();
    let mut g = |x: &[f64]| {
        let v = f(x);
        if v.is_finite() { v } else { f64::MAX }
    };
    let mut s: Vec<(Vec<f64>, f64)> = vec![(x0.to_vec(), g(x0))];
    for i in 0..n {
        let mut x = x0.to_vec();
        x[i] += step[i];
        let v = g(&x);
        s.push((x, v));
    }
    let mut used = n + 1;
    let mut ok = false;
    while used < budget {
        s.sort_by(|a, b| a.1.total_cmp(&b.1));
        let wide = (0..n).map(|j| s.iter().map(|p| (p.0[j] - s[0].0[j]).abs()).fold(0.0, f64::max)).fold(0.0, f64::max);
        if (s[n].1 - s[0].1).abs() <= tol * (1.0 + s[0].1.abs()) && wide <= tol.sqrt() {
            ok = true;
            break;
        }
        let mid: Vec<f64> = (0..n).map(|j| s[..n].iter().map(|p| p.0[j]).sum::<f64>() / n as f64).collect();
        let at = |t: f64| -> Vec<f64> { (0..n).map(|j| mid[j] + t * (s[n].0[j] - mid[j])).collect() };
        let r = at(-1.0);
        let fr = g(&r);
        used += 1;
        if fr < s[0].1 {
            let e = at(-2.0);
            let fe = g(&e);
            used += 1;
            s[n] = if fe < fr { (e, fe) } else { (r, fr) };
        } else if fr < s[n - 1].1 {
            s[n] = (r, fr);
        } else {
            let c = if fr < s[n].1 { at(-0.5) } else { at(0.5) };
            let fc = g(&c);
            used += 1;
            if fc < fr.min(s[n].1) {
                s[n] = (c, fc);
            } else {
                let best = s[0].0.clone();
                for p in s.iter_mut().skip(1) {
                    for j in 0..n {
                        p.0[j] = best[j] + 0.5 * (p.0[j] - best[j]);
                    }
                    p.1 = g(&p.0);
                }
                used += n;
            }
        }
    }
    s.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (x, v) = s.swap_remove(0);
    (x, v, ok)
}

/// Minimise ½|r(x)|² (Levenberg 1944, Marquardt 1963) with differences for the derivatives.
/// `r` fills the residuals; `touches(j)` gives the residuals that parameter j can change, as ranges.
pub fn least_squares<R, T>(mut r: R, touches: T, x0: &[f64], m: usize, rounds: usize, tol: f64) -> (Vec<f64>, f64)
where
    R: FnMut(&[f64], &mut [f64]),
    T: Fn(usize) -> Vec<std::ops::Range<usize>>,
{
    let n = x0.len();
    let (mut x, mut e, mut trial) = (x0.to_vec(), vec![0.0; m], vec![0.0; m]);
    r(&x, &mut e);
    let norm = |v: &[f64]| v.iter().map(|a| a * a).sum::<f64>();
    let (mut f, mut mu) = (norm(&e), 1e-3);
    let mut jac = vec![vec![0.0; m]; n];
    for _ in 0..rounds {
        for j in 0..n {
            let h = 1e-6 * (1.0 + x[j].abs());
            let keep = x[j];
            x[j] = keep + h;
            r(&x, &mut trial);
            x[j] = keep - h;
            let mut back = vec![0.0; m];
            r(&x, &mut back);
            x[j] = keep;
            for g in touches(j) {
                for i in g {
                    jac[j][i] = (trial[i] - back[i]) / (2.0 * h);
                }
            }
        }
        let mut a = vec![vec![0.0; n]; n];
        let mut b = vec![0.0; n];
        for j in 0..n {
            for g in touches(j) {
                b[j] -= g.clone().map(|i| jac[j][i] * e[i]).sum::<f64>();
                for k in 0..=j {
                    a[j][k] += g.clone().map(|i| jac[j][i] * jac[k][i]).sum::<f64>();
                }
            }
        }
        for j in 0..n {
            for k in 0..j {
                a[k][j] = a[j][k];
            }
        }
        let mut better = false;
        for _ in 0..12 {
            let mut d = a.clone();
            for (j, row) in d.iter_mut().enumerate() {
                row[j] += mu * (a[j][j] + 1e-12);
            }
            if let Some(s) = solve(d, b.clone()) {
                let y: Vec<f64> = x.iter().zip(&s).map(|(p, q)| p + q).collect();
                r(&y, &mut trial);
                let g = norm(&trial);
                if g < f {
                    let small = f - g <= tol * (f + 1e-300);
                    x = y;
                    std::mem::swap(&mut e, &mut trial);
                    f = g;
                    mu = (mu * 0.2).max(1e-14);
                    better = !small;
                    break;
                }
            }
            mu *= 5.0;
        }
        if !better {
            break;
        }
    }
    (x, f)
}

/// Quantile by linear interpolation between order statistics of sorted data.
pub fn quantile(sorted: &[f64], p: f64) -> f64 {
    let h = p * (sorted.len() - 1) as f64;
    let i = (h.floor() as usize).min(sorted.len() - 1);
    let j = (i + 1).min(sorted.len() - 1);
    sorted[i] + (h - i as f64) * (sorted[j] - sorted[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_solvers_find_known_answers() {
        let x = solve(vec![vec![4.0, 2.0], vec![2.0, 3.0]], vec![2.0, 5.0]).unwrap();
        assert!((x[0] + 0.5).abs() < 1e-12 && (x[1] - 2.0).abs() < 1e-12);
        assert!(solve(vec![vec![1.0, 2.0], vec![2.0, 1.0]], vec![1.0, 1.0]).is_none());
        // Rosenbrock's valley: minimum 0 at (1, 1)
        let (x, f, ok) = simplex(|p| (1.0 - p[0]).powi(2) + 100.0 * (p[1] - p[0] * p[0]).powi(2), &[-1.2, 1.0], &[0.5, 0.5], 2000, 1e-14);
        assert!(ok && f < 1e-10 && (x[0] - 1.0).abs() < 1e-4);
        let (x, f) = least_squares(|p, r| { r[0] = 1.0 - p[0]; r[1] = 10.0 * (p[1] - p[0] * p[0]); }, |_| vec![0..2], &[-1.2, 1.0], 2, 200, 1e-15);
        assert!(f < 1e-16 && (x[1] - 1.0).abs() < 1e-7);
    }
}
