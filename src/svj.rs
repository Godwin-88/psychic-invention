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
use num_complex::Complex;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use statrs::distribution::{ContinuousCDF, Normal};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy)]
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
