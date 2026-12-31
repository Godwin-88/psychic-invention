//! Volatility from closing prices: EWMA and GARCH(1,1) (GraphAlpha plan HR7).
//!
//! Hull, *Options, Futures and Other Derivatives*, 22.2 to 22.6: σ²ₙ = ω + α u²ₙ₋₁ + β σ²ₙ₋₁, fitted by the
//! greatest Σ[−ln vᵢ − u²ᵢ/vᵢ] with the first variance set to the first squared return. Returns are simple
//! and daily, their mean is taken as zero. Expected average variance over T sessions (22.6) =
//! V_L + (1 − e^(−aT))/(aT)·[V(0) − V_L], a = −ln(α + β). Annual volatility uses 252 sessions.

use super::optim::simplex;
use serde::Serialize;

pub const LAMBDA: f64 = 0.94;
pub const YEAR: f64 = 252.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Garch {
    pub omega: f64,
    pub alpha: f64,
    pub beta: f64,
    pub log_likelihood: f64,
    /// The variance of the coming day.
    pub next: f64,
}

/// Variance of the coming day: vₙ = λ vₙ₋₁ + (1 − λ) u²ₙ₋₁, starting at the mean of the first 20.
pub fn ewma(returns: &[f64], lambda: f64) -> f64 {
    let k = returns.len().min(20);
    let first = returns[..k].iter().map(|u| u * u).sum::<f64>() / k as f64;
    returns.iter().fold(first, |v, u| lambda * v + (1.0 - lambda) * u * u)
}

fn walk(returns: &[f64], omega: f64, alpha: f64, beta: f64) -> (f64, f64) {
    let floor = 1e-14;
    let (mut v, mut sum) = ((returns[0] * returns[0]).max(floor), 0.0);
    for &u in &returns[1..] {
        let u2 = u * u;
        sum -= v.ln() + u2 / v;
        v = (omega + alpha * u2 + beta * v).max(floor);
    }
    (sum, v)
}

/// None if the search does not converge or the process has no finite long-run variance.
pub fn fit(returns: &[f64], target: bool) -> Option<Garch> {
    let n = returns.len();
    let mean2 = returns.iter().map(|u| u * u).sum::<f64>() / n as f64;
    if n < 100 || !(mean2 > 0.0) {
        return None;
    }
    // α = x·y, β = y·(1 − x) with y = α + β, both kept inside (0, 1); ω from the long-run variance or free.
    let inside = |z: f64| 1.0 / (1.0 + (-z).exp());
    let open = |p: f64| (p / (1.0 - p)).ln();
    let read = |p: &[f64]| {
        let (y, x) = (inside(p[0]), inside(p[1]));
        let long = if target { mean2 } else { mean2 * p[2].exp() };
        (long * (1.0 - y), y * x, y * (1.0 - x))
    };
    let mut best: Option<(Vec<f64>, f64, bool)> = None;
    for (y, x) in [(0.98, 0.08), (0.9, 0.1), (0.995, 0.04)] {
        let mut start = vec![open(y), open(x)];
        if !target {
            start.push(0.0);
        }
        let step = vec![0.5; start.len()];
        let r = simplex(|p| { let (o, a, b) = read(p); -walk(returns, o, a, b).0 }, &start, &step, 3000, 1e-12);
        if best.as_ref().is_none_or(|b| r.1 < b.1) {
            best = Some(r);
        }
    }
    let (p, f, ok) = best?;
    let (omega, alpha, beta) = read(&p);
    if !ok || alpha + beta >= 0.9999 {
        return None;
    }
    Some(Garch { omega, alpha, beta, log_likelihood: -f, next: walk(returns, omega, alpha, beta).1 })
}

impl Garch {
    pub fn long_run(&self) -> f64 {
        self.omega / (1.0 - self.alpha - self.beta)
    }

    /// Expected mean daily variance over the coming `days` sessions.
    pub fn average(&self, days: f64) -> f64 {
        let at = -(self.alpha + self.beta).ln() * days;
        self.long_run() + if at > 1e-12 { -(-at).exp_m1() / at } else { 1.0 } * (self.next - self.long_run())
    }
}

/// n Σ wₖ ηₖ² with wₖ = (n + 2)/(n − k): over 25 with 15 lags rejects "no pattern" at 5% (Hull 22.5).
pub fn ljung_box(x: &[f64], lags: usize) -> f64 {
    let n = x.len() as f64;
    let m = x.iter().sum::<f64>() / n;
    let var = x.iter().map(|a| (a - m).powi(2)).sum::<f64>();
    (1..=lags).map(|k| {
        let eta = x[k..].iter().zip(x).map(|(a, b)| (a - m) * (b - m)).sum::<f64>() / var;
        n * (n + 2.0) / (n - k as f64) * eta * eta
    }).sum()
}

/// u²/σ² day by day: what is left when the model is right has no pattern.
pub fn leftover(returns: &[f64], g: &Garch) -> Vec<f64> {
    let mut v = returns[0] * returns[0];
    returns[1..].iter().map(|u| { let z = u * u / v.max(1e-14); v = g.omega + g.alpha * u * u + g.beta * v; z }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    fn simulate(n: usize, omega: f64, a: f64, b: f64, seed: u64) -> Vec<f64> {
        let mut g = StdRng::seed_from_u64(seed);
        let mut v = omega / (1.0 - a - b);
        (0..n).map(|_| { let z: f64 = StandardNormal.sample(&mut g); let u = v.sqrt() * z; v = omega + a * u * u + b * v; u }).collect()
    }

    #[test]
    fn hull_22_1_and_22_2() {
        // 22.1: λ = .9, σ 1% a day, a move of 2% → 1.14%; 22.2: ω 2e-6, α .13, β .86, σ 1.6%, move 1% → 1.53%
        let v = 0.9 * 0.0001 + 0.1 * 0.0004;
        assert!((f64::sqrt(v) - 0.0114).abs() < 5e-5);
        let g = Garch { omega: 2e-6, alpha: 0.13, beta: 0.86, log_likelihood: 0.0, next: 2e-6 + 0.13 * 1e-4 + 0.86 * 0.000256 };
        assert!((g.long_run() - 0.0002).abs() < 1e-12 && (g.next.sqrt() - 0.0153).abs() < 5e-5);
    }

    #[test]
    fn hull_table_22_3_term_structure() {
        // S&P 500: ω .0000013465, α .083394, β .910116, current variance .0003 a day
        let g = Garch { omega: 0.0000013465, alpha: 0.083394, beta: 0.910116, log_likelihood: 0.0, next: 0.0003 };
        for (days, vol) in [(10.0, 27.36), (30.0, 27.10), (50.0, 26.87), (100.0, 26.35), (500.0, 24.32)] {
            let got = 100.0 * (YEAR * g.average(days)).sqrt();
            assert!((got - vol).abs() < 0.03, "{days}: {got}");
        }
        assert!((g.average(1e-9) - g.next).abs() < 1e-12 && (g.average(1e7) - g.long_run()).abs() < 1e-8);
    }

    #[test]
    fn known_parameters_are_recovered() {
        let r = simulate(20_000, 2e-6, 0.08, 0.90, 5);
        for target in [true, false] {
            let g = fit(&r, target).unwrap();
            // standard errors at this length are about .005 and .007; 4 of them
            assert!((g.alpha - 0.08).abs() < 0.02 && (g.beta - 0.90).abs() < 0.028, "{g:?}");
        }
        assert!(fit(&r, false).unwrap().log_likelihood >= fit(&r, true).unwrap().log_likelihood - 1e-6);
        let g = fit(&r, true).unwrap();
        let before = ljung_box(&r.iter().map(|u| u * u).collect::<Vec<_>>(), 15);
        assert!(before > 500.0 && ljung_box(&leftover(&r, &g), 15) < 25.0, "{before}");
    }

    #[test]
    fn ewma_of_constant_moves_is_that_move() {
        assert!((ewma(&[0.01; 300], LAMBDA) - 1e-4).abs() < 1e-16);
    }
}
