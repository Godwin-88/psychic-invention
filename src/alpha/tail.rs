//! Track records with rare large losses (option selling and its look-alikes).
//!
//! Such a record looks best just before its first disaster, so the sample mean and
//! its t-test are too kind (Taleb, *Statistical Consequences of Fat Tails*, ch. 8–9,
//! 15). Two corrections:
//! - one loss that has not happened yet is added before judging it: the size exceeded
//!   by 5% of losses above L, x₉₅ = L·0.05^(−1/α̂), with the Hill index
//!   α̂ = (k + 10)/(Σ ln(xᵢ/L) + 10/3) drawn towards 3 (our own names) and at least 1.2;
//! - the expected profit uses the mean of a generalised Pareto tail fitted above the
//!   median loss, u + β/(1 − ξ), not the losses that happened to occur.

/// The worst loss is over 5 times the average gain: judge it as a premium seller.
pub fn rare_losses(r: &[f64]) -> bool {
    let gains: Vec<f64> = r.iter().copied().filter(|x| *x > 0.0).collect();
    let worst = r.iter().copied().fold(0.0, f64::min);
    !gains.is_empty() && -worst > 5.0 * gains.iter().sum::<f64>() / gains.len() as f64
}

fn losses(r: &[f64]) -> Vec<f64> {
    let mut l: Vec<f64> = r.iter().filter(|x| **x < 0.0).map(|x| -x).collect();
    l.sort_by(f64::total_cmp);
    l
}

fn median(sorted: &[f64]) -> Option<f64> {
    let n = sorted.len();
    (n > 0).then(|| 0.5 * (sorted[(n - 1) / 2] + sorted[n / 2]))
}

/// The loss that has not happened, as a positive number. `threshold` defaults to the
/// median loss. None when the record holds no loss: its tail is unknown.
pub fn imagined_loss(r: &[f64], threshold: Option<f64>) -> Option<f64> {
    let l = losses(r);
    let u = threshold.or_else(|| median(&l)).filter(|u| *u > 0.0)?;
    let above: Vec<f64> = l.into_iter().filter(|x| *x > u).collect();
    let logs: f64 = above.iter().map(|x| (x / u).ln()).sum();
    let a = ((above.len() as f64 + 10.0) / (logs + 10.0 / 3.0)).max(1.2);
    Some(u * 0.05f64.powf(-1.0 / a))
}

/// (ξ, β) of a generalised Pareto fit to excesses, by profile likelihood in θ = ξ/β
/// (Grimshaw 1993): ξ(θ) = mean ln(1 + θy). Grid then golden section, 300 evaluations.
pub fn fit_gpd(y: &[f64]) -> Option<(f64, f64)> {
    let n = y.len() as f64;
    let top = y.iter().copied().fold(0.0, f64::max);
    let mean = y.iter().sum::<f64>() / n;
    if y.len() < 10 || !(top.is_finite() && top > 0.0) || y.iter().any(|x| *x < 0.0) {
        return None;
    }
    let xi = |t: f64| y.iter().map(|v| (t * v).ln_1p()).sum::<f64>() / n;
    let ll = |t: f64| {
        if t.abs() * mean < 1e-9 {
            return -mean.ln() - 1.0;
        }
        let x = xi(t);
        // ξ < −0.5 has no regular maximum: the likelihood runs off to infinity there.
        if x < -0.5 {
            f64::NEG_INFINITY
        } else {
            -(x / t).ln() - x - 1.0
        }
    };
    // θ > −1/max(y); u maps (−1, ∞) onto it.
    let theta = |i: f64| (i.exp() - 1.0 + 1e-9) / top;
    let grid: Vec<f64> = (0..=200).map(|i| -12.0 + i as f64 * 0.12).collect();
    let best =
        (0..grid.len()).max_by(|a, b| ll(theta(grid[*a])).total_cmp(&ll(theta(grid[*b]))))?;
    let (mut a, mut b) = (
        grid[best.saturating_sub(1)],
        grid[(best + 1).min(grid.len() - 1)],
    );
    let g = 0.618_033_988_749_894_8;
    for _ in 0..50 {
        let (c, d) = (b - g * (b - a), a + g * (b - a));
        if ll(theta(c)) > ll(theta(d)) {
            b = d
        } else {
            a = c
        }
    }
    let t = theta(0.5 * (a + b));
    if t.abs() * mean < 1e-9 {
        return Some((0.0, mean));
    }
    let x = xi(t);
    Some((x, x / t))
}

/// Mean profit with the tail above the median loss replaced by its fitted mean.
/// None (no trade) when the fit fails or the tail has no mean (ξ ≥ 1).
pub fn plug_in_mean(r: &[f64]) -> Option<f64> {
    let l = losses(r);
    let u = median(&l)?;
    let excess: Vec<f64> = l.iter().filter(|x| **x > u).map(|x| x - u).collect();
    let (xi, beta) = fit_gpd(&excess)?;
    if xi >= 1.0 {
        return None;
    }
    let body: f64 = r.iter().filter(|x| **x >= -u).sum();
    Some((body - excess.len() as f64 * (u + beta / (1.0 - xi))) / r.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpha::selection::{psr, sharpe_stats};

    struct Rng(u64);
    impl Rng {
        fn u(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64 + 1e-17
        }
    }

    /// Premium seller with no edge: 10% of trades lose 2·U^(−1/2.5), the rest win w.
    fn seller(g: &mut Rng, n: usize) -> Vec<f64> {
        let w = 0.1 * (2.0 * 2.5 / 1.5) / 0.9;
        (0..n)
            .map(|_| {
                if g.u() < 0.1 {
                    -2.0 * g.u().powf(-0.4)
                } else {
                    w
                }
            })
            .collect()
    }

    fn passes(r: &[f64]) -> bool {
        sharpe_stats(r).is_some_and(|s| psr(s.sharpe, 0.0, s.n, s.skew, s.kurtosis) > 0.95)
    }

    /// The plan's table (11.4), 20,000 records a cell: one standard error is ≤ 0.25 points.
    #[test]
    fn false_approvals_of_a_seller_without_edge() {
        let mut g = Rng(1);
        let runs = 20_000;
        for (n, t_test, plain, known) in [(60, 0.140, 0.023, 0.0), (250, 0.102, 0.057, 0.027)] {
            let mut c = [0usize; 4];
            for _ in 0..runs {
                let r = seller(&mut g, n);
                let s = sharpe_stats(&r);
                c[0] += s.is_some_and(|s| s.sharpe * (n as f64).sqrt() > 1.645) as usize;
                c[1] += passes(&r) as usize;
                for (i, l) in [(2, Some(2.0)), (3, None)] {
                    let x = imagined_loss(&r, l).unwrap_or(2.0 * 0.05f64.powf(-1.0 / 3.0));
                    let mut q = r.clone();
                    q.push(-x);
                    c[i] += passes(&q) as usize;
                }
            }
            let p = c.map(|x| x as f64 / runs as f64);
            for (got, want) in p.iter().zip([t_test, plain, known]) {
                assert!((got - want).abs() < 0.01, "n {n}: {p:?}");
            }
            assert!(p[3] < 0.05, "median threshold, n {n}: {p:?}");
        }
    }

    #[test]
    fn pareto_tail_is_recovered_and_its_mean_used() {
        let mut g = Rng(3);
        // Excesses of a Pareto above u: ξ = 1/α = 0.4, β = ξ·u.
        let y: Vec<f64> = (0..20_000).map(|_| 2.0 * g.u().powf(-0.4) - 2.0).collect();
        let (xi, beta) = fit_gpd(&y).unwrap();
        // se(ξ) = (1 + ξ)/√n = 0.01: four of them.
        assert!(
            (xi - 0.4).abs() < 0.04 && (beta - 0.8).abs() < 0.05,
            "{xi} {beta}"
        );
        // No edge: the plug-in mean is near zero (se ≈ 0.35·√(1/20000) for the counts, plus the tail's).
        assert!(plug_in_mean(&seller(&mut g, 20_000)).unwrap().abs() < 0.06);
        // α = 0.8: the mean does not exist, so there is no trade.
        let wild: Vec<f64> = (0..5_000)
            .map(|i| if i % 5 == 0 { -g.u().powf(-1.25) } else { 9.0 })
            .collect();
        assert_eq!(plug_in_mean(&wild), None);
    }

    #[test]
    fn symmetric_records_are_not_treated_as_premium_selling() {
        let mut g = Rng(9);
        let r: Vec<f64> = (0..250).map(|_| g.u() - 0.5).collect();
        assert!(!rare_losses(&r));
        assert!(rare_losses(&[1.0, 1.0, 1.0, -6.0]));
        assert_eq!(imagined_loss(&[1.0; 50], None), None);
    }
}
