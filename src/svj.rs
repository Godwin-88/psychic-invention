//! Stochastic volatility with jumps, and what an option is worth to someone with a view (plan GR6, BR8).
//!
//! **Two models for one price.** Bates (1996): Heston's variance and lognormal jumps in the price, λ_J a year, of mean α and
//! standard deviation δ in log price. The characteristic function of the log return over the forward is Heston's times
//! exp{T·λ_J[e^(iuα − u²δ²/2) − 1 − iu(e^(α + δ²/2) − 1)]} (Gatheral, *The Volatility Surface* (5.13)), priced by Lewis (2000):
//!
//!   C = S·e^(−qT) − √(SK)·e^(−(r+q)T/2)/π · ∫₀^∞ Re[e^(iuk)·φ(u − i/2)]/(u² + ¼) du,   k = ln(S/K) + (r − q)T.
//!
//! A price that only one model gives carries the difference between models as a cost.
//!
//! **One market price of risk.** λ = (μ − r)/σ is the same for every claim on one source of risk (Baxter & Rennie § 4.4; Hull
//! § 28.1), so one view on the stock prices all its options: with drift μ, E_P[payoff] is the Black-Scholes formula at drift
//! μ − q, and the edge is e^(−rT)·E_P[payoff] − price. λ = 0 gives the Black-Scholes price and no edge.

use crate::black_scholes::norm_cdf;
use crate::heston::{cf_heston_impl, integrate_panels, validate_heston_domain};
use crate::vol::optim::least_squares;
use num_complex::Complex;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};
use statrs::distribution::{ContinuousCDF, Normal};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Svj {
    pub v0: f64,
    pub kappa: f64,
    pub theta: f64,
    pub xi: f64,
    pub rho: f64,
    pub jumps: f64,
    pub alpha: f64,
    pub delta: f64,
}

pub fn call(s: f64, k: f64, t: f64, r: f64, q: f64, m: &Svj) -> Result<f64, String> {
    validate_heston_domain(m.v0, m.kappa, m.theta, m.xi, m.rho).map_err(|e| e.to_string())?;
    let fine = s > 0.0 && k > 0.0 && m.jumps >= 0.0 && m.delta >= 0.0 && [s, k, t, r, q, m.v0, m.kappa, m.theta, m.xi, m.rho, m.jumps, m.alpha, m.delta].iter().all(|x| x.is_finite());
    if !fine {
        return Err("spot and strike must be positive, jumps not negative, and every parameter a number".into());
    }
    if t <= 0.0 {
        return Ok((s - k).max(0.0));
    }
    let (i, one) = (Complex::<f64>::i(), Complex::new(1.0, 0.0));
    let x = (s / k).ln() + (r - q) * t;
    let mean = (m.alpha + 0.5 * m.delta * m.delta).exp_m1();
    let f = |u: f64| {
        let z = Complex::new(u, -0.5);
        let jump = (i * z * m.alpha - z * z * 0.5 * m.delta * m.delta).exp() - one - i * z * mean;
        ((i * u * x).exp() * cf_heston_impl(z, 1.0, m.v0, 0.0, m.kappa, m.theta, m.xi, m.rho, t) * (jump * t * m.jumps).exp()).re / (u * u + 0.25)
    };
    let sum = integrate_panels(f, 0.0, (200.0 / t.sqrt()).clamp(200.0, 2000.0), 64, 1e-11);
    let (spot, strike) = (s * (-q * t).exp(), k * (-r * t).exp());
    let c = spot - (spot * strike).sqrt() / PI * sum;
    if !c.is_finite() {
        return Err("the integral did not settle".into());
    }
    Ok(c.clamp((spot - strike).max(0.0), spot))
}

/// Drift μ a year (dividends included) that gives P(S_h > S₀) = p: p = N((μ − q − σ²/2)√h/σ); and λ = (μ − r)/σ.
pub fn market_price_of_risk(p: f64, years: f64, vol: f64, r: f64, q: f64) -> Result<(f64, f64), String> {
    if !(p > 0.0 && p < 1.0 && years > 0.0 && vol > 0.0 && [years, vol, r, q].iter().all(|x| x.is_finite())) {
        return Err("needs a probability inside (0, 1), a time and a volatility above 0".into());
    }
    let mu = q + 0.5 * vol * vol + vol * Normal::standard().inverse_cdf(p) / years.sqrt();
    Ok((mu, (mu - r) / vol))
}

/// e^(−rT)·E_P[payoff] of one option when the stock drifts at μ = r + λσ.
pub fn worth(call: bool, s: f64, k: f64, t: f64, r: f64, q: f64, vol: f64, lambda: f64) -> Result<f64, String> {
    if !(s > 0.0 && k > 0.0 && t >= 0.0 && vol > 0.0 && [s, k, t, r, q, vol, lambda].iter().all(|x| x.is_finite())) {
        return Err("spot, strike and volatility must be positive numbers".into());
    }
    let forward = s * ((r + lambda * vol - q) * t).exp();
    let sign = if call { 1.0 } else { -1.0 };
    let sd = vol * t.sqrt();
    if sd == 0.0 {
        return Ok((sign * (s - k)).max(0.0));
    }
    let d1 = (forward / k).ln() / sd + 0.5 * sd;
    Ok((-r * t).exp() * sign * (forward * norm_cdf(sign * d1) - k * norm_cdf(sign * (d1 - sd))))
}

/// Undiscounted calls on a forward of 1 at ln(K/F) = k. The same integral by the trapezoid rule: its integrand is analytic
/// up to ±i/2, so a step h errs by about e^(−π/h), 1.5·10⁻⁷ here, and every strike uses the same values of φ.
fn calls(ks: &[f64], t: f64, m: &Svj, top: f64) -> Vec<f64> {
    const H: f64 = 0.2;
    let (i, one) = (Complex::<f64>::i(), Complex::new(1.0, 0.0));
    let mean = (m.alpha + 0.5 * m.delta * m.delta).exp_m1();
    let mut sums = vec![0.0; ks.len()];
    for n in 0..=(top / H).ceil() as usize {
        let u = n as f64 * H;
        let z = Complex::new(u, -0.5);
        let jump = (i * z * m.alpha - z * z * 0.5 * m.delta * m.delta).exp() - one - i * z * mean;
        let f = cf_heston_impl(z, 1.0, m.v0, 0.0, m.kappa, m.theta, m.xi, m.rho, t) * (jump * t * m.jumps).exp() * (if n == 0 { 0.5 } else { 1.0 } / (u * u + 0.25));
        for (s, k) in sums.iter_mut().zip(ks) {
            let (sin, cos) = (-u * k).sin_cos();
            *s += f.re * cos - f.im * sin;
        }
    }
    ks.iter().zip(sums).map(|(k, s)| (1.0 - (k / 2.0).exp() / PI * H * s).clamp((1.0 - k.exp()).max(0.0), 1.0)).collect()
}

/// Volatilities of one expiry: (ln(K/F), volatility).
#[derive(Debug, Deserialize)]
pub struct Smile {
    pub tau: f64,
    pub points: Vec<(f64, f64)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Fitted {
    pub model: Svj,
    /// Root mean square distance to the given volatilities, as a volatility.
    pub error: f64,
}

/// The jump model for given volatilities: least squares on prices over vega, which is the distance in volatility. The
/// parameters are weakly determined (Gatheral, ch. 3), so each is held loosely to where it starts; the prices are what counts.
pub fn fit(q: &[Smile]) -> Result<Fitted, String> {
    let m: usize = q.iter().map(|s| s.points.len()).sum();
    let fine = |s: &Smile| s.tau > 0.0 && s.tau.is_finite() && s.points.iter().all(|(k, v)| k.is_finite() && *v > 0.0 && v.is_finite());
    if m < 8 || m > 400 || !q.iter().all(fine) {
        return Err("needs 8 to 400 volatilities above 0, each with a time above 0".into());
    }
    let near = |s: &Smile| s.points.iter().min_by(|a, b| a.0.abs().total_cmp(&b.0.abs())).map_or(0.2, |p| p.1);
    let (first, last) = (q.iter().min_by(|a, b| a.tau.total_cmp(&b.tau)).unwrap(), q.iter().max_by(|a, b| a.tau.total_cmp(&b.tau)).unwrap());
    let (v0, far) = (near(first).powi(2), near(last).powi(2));
    let read = |x: &[f64]| Svj {
        v0: v0 * x[0].clamp(-4.0, 4.0).exp(),
        kappa: 2.0 * x[1].clamp(-4.0, 3.0).exp(),
        theta: far * x[2].clamp(-4.0, 4.0).exp(),
        xi: 0.4 * x[3].clamp(-6.0, 2.5).exp(),
        rho: 0.999 * x[4].tanh(),
        jumps: 0.2 * x[5].clamp(-6.0, 4.0).exp(),
        alpha: x[6].clamp(-0.6, 0.6),
        delta: 0.1 * x[7].clamp(-4.0, 1.5).exp(),
    };
    // (time, upper end of the integral, strikes, prices, vegas)
    let work: Vec<(f64, f64, Vec<f64>, Vec<f64>, Vec<f64>)> = q.iter().filter(|s| !s.points.is_empty()).map(|s| {
        let low = s.points.iter().map(|p| p.1).fold(f64::MAX, f64::min);
        let ks: Vec<f64> = s.points.iter().map(|p| p.0).collect();
        let price = s.points.iter().map(|(k, v)| worth(true, 1.0, k.exp(), s.tau, 0.0, 0.0, *v, 0.0).unwrap_or(f64::NAN)).collect();
        let vega = s.points.iter().map(|(k, v)| {
            let sd = v * s.tau.sqrt();
            ((-0.5 * (-k / sd + 0.5 * sd).powi(2)).exp() / (2.0 * PI).sqrt() * s.tau.sqrt()).max(1e-3 * s.tau.sqrt())
        }).collect();
        (s.tau, (14.0 / (low * s.tau.sqrt())).clamp(60.0, 1500.0), ks, price, vega)
    }).collect();
    let fill = |x: &[f64], out: &mut [f64], hold: f64| {
        let (p, mut n) = (read(x), 0);
        for (t, top, ks, price, vega) in &work {
            for (j, c) in calls(ks, *t, &p, *top).into_iter().enumerate() {
                let e = (c - price[j]) / vega[j];
                out[n] = if e.is_finite() { e } else { 10.0 };
                n += 1;
            }
        }
        for (j, v) in x.iter().enumerate() {
            out[n + j] = hold * (v - START[j]);
        }
    };
    const START: [f64; 8] = [0.0, 0.0, 0.0, 0.0, -0.87, 0.0, -0.1, 0.0]; // ρ −.7, a jump of −10% once in five years
    let hold = 1e-4 * (m as f64).sqrt();
    let size = m + 8;
    let (x, _) = least_squares(|x, out| fill(x, out, hold), |_| vec![0..size], &START, size, 40, 1e-5);
    let mut out = vec![0.0; size];
    fill(&x, &mut out, 0.0);
    let error = (out[..m].iter().map(|e| e * e).sum::<f64>() / m as f64).sqrt();
    if !error.is_finite() {
        return Err("the jump model found no prices".into());
    }
    Ok(Fitted { model: read(&x), error })
}

/// The jump model fitted to [{tau, points: [[ln(K/F), volatility]]}]. JSON in, {model, error} out.
#[pyfunction]
pub fn svj_fit_json(py: Python<'_>, smiles: &str) -> PyResult<String> {
    let q: Vec<Smile> = serde_json::from_str(smiles).map_err(|e| PyValueError::new_err(format!("smiles: {e}")))?;
    let got = py.allow_threads(|| fit(&q)).map_err(PyValueError::new_err)?;
    serde_json::to_string(&got).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Bates (1996) call price.
#[pyfunction]
#[pyo3(signature = (s, k, t, r, q, v0, kappa, theta, xi, rho, jumps, alpha, delta))]
#[allow(clippy::too_many_arguments)]
pub fn price_svj_call(s: f64, k: f64, t: f64, r: f64, q: f64, v0: f64, kappa: f64, theta: f64, xi: f64, rho: f64, jumps: f64, alpha: f64, delta: f64) -> PyResult<f64> {
    call(s, k, t, r, q, &Svj { v0, kappa, theta, xi, rho, jumps, alpha, delta }).map_err(PyValueError::new_err)
}

/// P(up over `years`) → (drift μ a year, market price of risk λ)
#[pyfunction]
pub fn view_risk_price(p: f64, years: f64, vol: f64, r: f64, q: f64) -> PyResult<(f64, f64)> {
    market_price_of_risk(p, years, vol, r, q).map_err(PyValueError::new_err)
}

/// Present value of an option to someone who holds the view λ.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
pub fn view_worth(call: bool, s: f64, k: f64, t: f64, r: f64, q: f64, vol: f64, lambda: f64) -> PyResult<f64> {
    worth(call, s, k, t, r, q, vol, lambda).map_err(PyValueError::new_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heston::price_heston_call_checked;

    const HESTON: Svj = Svj { v0: 0.0174, kappa: 1.3253, theta: 0.0354, xi: 0.3877, rho: -0.7165, jumps: 0.0, alpha: 0.0, delta: 0.0 };

    fn black(s: f64, k: f64, t: f64, r: f64, vol: f64) -> f64 {
        worth(true, s, k, t, r, 0.0, vol, 0.0).unwrap()
    }
    fn implied(price: f64, k: f64, t: f64) -> f64 {
        let (mut lo, mut hi) = (1e-4, 3.0);
        for _ in 0..200 {
            let m = 0.5 * (lo + hi);
            if black(1.0, k, t, 0.0, m) < price { lo = m } else { hi = m }
        }
        lo
    }
    /// ∂σ²/∂k at the money
    fn skew(m: &Svj, t: f64) -> f64 {
        let h = 0.05 * t.sqrt(); // a quarter of a standard deviation at 20%
        let v = |k: f64| implied(call(1.0, k.exp(), t, 0.0, 0.0, m).unwrap(), k.exp(), t).powi(2);
        (v(h) - v(-h)) / (2.0 * h)
    }

    #[test]
    fn without_jumps_it_is_heston_and_without_moving_variance_it_is_merton() {
        for k in [80.0, 100.0, 125.0] {
            let h = price_heston_call_checked(100.0, k, HESTON.v0, 0.03, HESTON.kappa, HESTON.theta, HESTON.xi, HESTON.rho, 0.5, 0.01, false).unwrap();
            assert!((call(100.0, k, 0.5, 0.03, 0.01, &HESTON).unwrap() - h).abs() < 1e-6);
            // Merton (1976): a sum of Black-Scholes prices over the number of jumps
            let m = Svj { v0: 0.04, kappa: 1.0, theta: 0.04, xi: 1e-5, rho: 0.0, jumps: 0.5, alpha: -0.15, delta: 0.05 };
            let (t, r) = (0.5, 0.03);
            let mean = (m.alpha + 0.5 * m.delta * m.delta).exp_m1();
            let rate = m.jumps * (1.0 + mean) * t;
            let (mut p, mut want) = ((-rate).exp(), 0.0);
            for n in 0..40 {
                let nf = n as f64;
                let vol = (0.04 + nf * m.delta * m.delta / t).sqrt();
                let rn = r - m.jumps * mean + nf * (1.0 + mean).ln() / t;
                want += p * black(100.0, k, t, rn, vol);
                p *= rate / (nf + 1.0);
            }
            assert!((call(100.0, k, t, r, 0.0, &m).unwrap() - want).abs() < 1e-6, "{k}");
        }
    }

    #[test]
    fn jumps_make_the_short_skew() {
        // Gatheral (5.8): as T → 0 the skew of variance at the money is 2·λ_J·(e^(α + δ²/2) − 1): −.135 and −.133 in his table 5.3.
        for (alpha, delta, want) in [(-0.07, 0.0, -0.135), (-0.07, 0.05, -0.133)] {
            let m = Svj { v0: 0.04, kappa: 1.0, theta: 0.04, xi: 1e-5, rho: 0.0, jumps: 1.0, alpha, delta };
            let exact = 2.0 * (alpha + 0.5 * delta * delta).exp_m1();
            assert!((exact - want).abs() < 5e-4, "{exact}");
            // The error of the limit falls with √T (factor .30 to .46 by Merton's series, worked out apart from this code).
            for t in [0.04f64, 0.01, 0.0016] {
                let off = (skew(&m, t) - exact) / t.sqrt();
                assert!(off > 0.25 && off < 0.5, "{t} {off}");
            }
        }
        // His fits to the index on 15 September 2005 (tables 3.2 and 5.5), at 21 sessions. The figures were worked out by a
        // separate program: jumps do not steepen the skew at the money but the one below it, where the market had it.
        let jumps = Svj { v0: 0.0158, kappa: 0.5394, theta: 0.0439, xi: 0.3038, rho: -0.6974, jumps: 0.1308, alpha: -0.1151, delta: 0.0967 };
        let t: f64 = 21.0 / 252.0;
        let below = |m: &Svj| {
            let (k, v) = (-0.26 * t.sqrt(), |k: f64| implied(call(1.0, k.exp(), t, 0.0, 0.0, m).unwrap(), k.exp(), t).powi(2));
            (v(0.0) - v(k)) / -k
        };
        for (got, want) in [(skew(&HESTON, t), -0.1337), (skew(&jumps, t), -0.1270), (below(&HESTON), -0.1320), (below(&jumps), -0.1658)] {
            assert!((got - want).abs() < 5e-4, "{got} {want}");
        }
    }

    /// Gatheral, table 5.5.
    const INDEX: Svj = Svj { v0: 0.0158, kappa: 0.5394, theta: 0.0439, xi: 0.3038, rho: -0.6974, jumps: 0.1308, alpha: -0.1151, delta: 0.0967 };

    fn smiles(vol: impl Fn(f64, f64) -> f64) -> Vec<Smile> {
        [21.0, 63.0, 126.0].iter().map(|d| {
            let tau: f64 = d / 252.0;
            Smile { tau, points: (-8..=4).map(|i| { let k = i as f64 * 0.05 * tau.sqrt(); (k, vol(k, tau)) }).collect() }
        }).collect()
    }

    #[test]
    fn the_shared_integral_agrees_with_the_careful_one() {
        for t in [5.0 / 252.0, 0.25, 1.0] {
            let ks: Vec<f64> = (-4..=4).map(|i| i as f64 * 0.1 * f64::sqrt(t)).collect();
            for (k, c) in ks.iter().zip(calls(&ks, t, &INDEX, (14.0 / (0.1 * f64::sqrt(t))).clamp(60.0, 1500.0))) {
                assert!((c - call(1.0, k.exp(), t, 0.0, 0.0, &INDEX).unwrap()).abs() < 1e-6, "{t} {k}");
            }
        }
    }

    #[test]
    fn a_fit_finds_the_prices_it_was_made_from() {
        let got = fit(&smiles(|k, t| implied(call(1.0, k.exp(), t, 0.0, 0.0, &INDEX).unwrap(), k.exp(), t))).unwrap();
        assert!(got.error < 5e-4, "{got:?}"); // a twentieth of a volatility point
        let (t, k) = (42.0f64 / 252.0, -0.05f64); // a place between the quotes: the models agree within .1 point
        let v = |m: &Svj| implied(call(1.0, k.exp(), t, 0.0, 0.0, m).unwrap(), k.exp(), t);
        assert!((v(&got.model) - v(&INDEX)).abs() < 1e-3, "{} {}", v(&got.model), v(&INDEX));
        // One volatility everywhere: no jump and no moving variance is needed to agree with Black and Scholes.
        let flat = fit(&smiles(|_, _| 0.2)).unwrap();
        assert!(flat.error < 2e-3, "{flat:?}");
        assert!(fit(&[]).is_err() && fit(&smiles(|_, _| -0.2)).is_err());
    }

    #[test]
    fn one_view_prices_every_option() {
        // λ = 0 is the plain price: Hull § 15.9, example 15.6: 4.76 and .81 (S 42, K 40, r 10%, σ 20%, six months).
        assert!((worth(true, 42.0, 40.0, 0.5, 0.1, 0.0, 0.2, 0.0).unwrap() - 4.76).abs() < 0.005);
        assert!((worth(false, 42.0, 40.0, 0.5, 0.1, 0.0, 0.2, 0.0).unwrap() - 0.81).abs() < 0.005);
        // A bullish view makes calls worth more and puts worth less than they cost: long calls and short puts agree.
        let (_, l) = market_price_of_risk(0.55, 5.0 / 252.0, 0.2, 0.04, 0.01).unwrap();
        assert!(l > 0.0);
        assert!(worth(true, 100.0, 105.0, 0.1, 0.04, 0.01, 0.2, l).unwrap() > worth(true, 100.0, 105.0, 0.1, 0.04, 0.01, 0.2, 0.0).unwrap());
        assert!(worth(false, 100.0, 95.0, 0.1, 0.04, 0.01, 0.2, l).unwrap() < worth(false, 100.0, 95.0, 0.1, 0.04, 0.01, 0.2, 0.0).unwrap());
        // Five-day P(win) of .52, .55, .60 is a Sharpe ratio of about .4, .9 and 1.8 a year (r = q = 0, σ²/2 is small).
        for (p, want) in [(0.52, 0.4), (0.55, 0.9), (0.60, 1.8)] {
            assert!((market_price_of_risk(p, 5.0 / 252.0, 0.1, 0.0, 0.0).unwrap().1 - want).abs() < 0.1);
        }
        assert!(market_price_of_risk(1.0, 0.1, 0.2, 0.0, 0.0).is_err() && market_price_of_risk(0.5, 0.1, 0.0, 0.0, 0.0).is_err());
    }
}
