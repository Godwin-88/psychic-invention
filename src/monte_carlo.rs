use pyo3::prelude::*;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use rand_distr::StandardNormal;
use rayon::prelude::*;

/// Paths simulated per parallel chunk. Each chunk gets its own RNG stream,
/// derived deterministically from the seed, so results are reproducible
/// regardless of thread scheduling.
const CHUNK: usize = 16_384;

/// Result of a Monte Carlo valuation.
#[derive(Debug, Clone, Copy)]
pub struct McResult {
    pub price: f64,
    pub std_error: f64,
    pub paths: usize,
}

/// European option under GBM with antithetic variates.
///
/// Each draw z produces the pair (z, −z); the pair average is one i.i.d.
/// sample, so the standard error is computed over pairs (not over raw paths,
/// which would understate it).
#[allow(clippy::too_many_arguments)]
pub fn price_european_mc(
    s: f64,
    k: f64,
    tau: f64,
    r: f64,
    sigma: f64,
    q: f64,
    sims: usize,
    is_call: bool,
    seed: u64,
) -> McResult {
    let pairs = sims.div_ceil(2).max(1);
    let drift = (r - q - 0.5 * sigma * sigma) * tau;
    let vol = sigma * tau.sqrt();
    let payoff = |st: f64| if is_call { (st - k).max(0.0) } else { (k - st).max(0.0) };

    let n_chunks = pairs.div_ceil(CHUNK);
    let (sum, sum_sq) = (0..n_chunks)
        .into_par_iter()
        .map(|c| {
            // SplitMix-style stream separation per chunk.
            let mut rng = StdRng::seed_from_u64(seed ^ (c as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let n = CHUNK.min(pairs - c * CHUNK);
            let mut acc = 0.0;
            let mut acc_sq = 0.0;
            for _ in 0..n {
                let z: f64 = rng.sample(StandardNormal);
                let up = payoff(s * (drift + vol * z).exp());
                let dn = payoff(s * (drift - vol * z).exp());
                let x = 0.5 * (up + dn);
                acc += x;
                acc_sq += x * x;
            }
            (acc, acc_sq)
        })
        .reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));

    let n = pairs as f64;
    let mean = sum / n;
    let var = if pairs > 1 { (sum_sq - n * mean * mean).max(0.0) / (n - 1.0) } else { 0.0 };
    let df = (-r * tau).exp();
    McResult {
        price: df * mean,
        std_error: df * (var / n).sqrt(),
        paths: 2 * pairs,
    }
}

/// Point `i` of the base-2 van der Corput sequence (the first dimension of Sobol's), with Owen's nested random scrambling by the
/// hash of Laine & Karras (2011). Any 2^m points starting at 0 hit each interval of width 2^−m once; the seed only moves them
/// inside, so results stay unbiased and a second seed gives an independent error.
pub fn even_point(i: u32, seed: u32) -> f64 {
    // The scramble works on bits from the highest down; with the index unreversed they stand the other way round already.
    let mut x = i.wrapping_add(seed);
    x ^= x.wrapping_mul(0x6c50_b47c);
    x ^= x.wrapping_mul(0xb82f_1e52);
    x ^= x.wrapping_mul(0xc7af_e638);
    x ^= x.wrapping_mul(0x8d22_f6e6);
    (x.reverse_bits() as f64 + 0.5) / 4_294_967_296.0
}

/// European option under GBM on 2^`power` evenly spread points: one normal draw each, error about 1/n instead of 1/√n.
/// For a pricer that needs simulation; where the engine has a closed form, that is used (plan QMR6).
#[allow(clippy::too_many_arguments)]
pub fn price_european_even(s: f64, k: f64, tau: f64, r: f64, sigma: f64, q: f64, power: u32, is_call: bool, seed: u32) -> f64 {
    let n = 1u32 << power;
    let (drift, vol) = ((r - q - 0.5 * sigma * sigma) * tau, sigma * tau.sqrt());
    let sum: f64 = (0..n)
        .map(|i| {
            let st = s * (drift + vol * crate::risk::stats::norm_ppf(even_point(i, seed))).exp();
            if is_call { (st - k).max(0.0) } else { (k - st).max(0.0) }
        })
        .sum();
    (-r * tau).exp() * sum / n as f64
}

fn validate(s: f64, k: f64, tau: f64, r: f64, sigma: f64, q: f64, sims: usize) -> PyResult<()> {
    crate::black_scholes::validate_inputs(s, k, tau, r, sigma, q)?;
    if sims == 0 || sims > 50_000_000 {
        return Err(pyo3::exceptions::PyValueError::new_err(
            "sims must be between 1 and 50,000,000",
        ));
    }
    Ok(())
}

fn resolve_seed(seed: Option<u64>) -> u64 {
    seed.unwrap_or_else(|| rand::rng().random())
}

/// Monte Carlo price of a European call (antithetic GBM). Pass `seed` for
/// reproducible results.
#[pyfunction]
#[pyo3(signature = (s, k, tau, r, sigma, sims, seed=None, q=0.0))]
#[allow(clippy::too_many_arguments)]
pub fn price_call_mc(
    py: Python<'_>,
    s: f64,
    k: f64,
    tau: f64,
    r: f64,
    sigma: f64,
    sims: usize,
    seed: Option<u64>,
    q: f64,
) -> PyResult<f64> {
    validate(s, k, tau, r, sigma, q, sims)?;
    let seed = resolve_seed(seed);
    Ok(py.allow_threads(|| price_european_mc(s, k, tau, r, sigma, q, sims, true, seed)).price)
}

/// Monte Carlo price of a European put, simulated directly (not via parity,
/// so its error is independent of the call's).
#[pyfunction]
#[pyo3(signature = (s, k, tau, r, sigma, sims, seed=None, q=0.0))]
#[allow(clippy::too_many_arguments)]
pub fn price_put_mc(
    py: Python<'_>,
    s: f64,
    k: f64,
    tau: f64,
    r: f64,
    sigma: f64,
    sims: usize,
    seed: Option<u64>,
    q: f64,
) -> PyResult<f64> {
    validate(s, k, tau, r, sigma, q, sims)?;
    let seed = resolve_seed(seed);
    Ok(py.allow_threads(|| price_european_mc(s, k, tau, r, sigma, q, sims, false, seed)).price)
}

/// Monte Carlo price with its standard error: returns (price, std_error, paths).
/// A 95% confidence interval is price ± 1.96·std_error.
#[pyfunction]
#[pyo3(signature = (s, k, tau, r, sigma, sims, is_call=true, seed=None, q=0.0))]
#[allow(clippy::too_many_arguments)]
pub fn price_mc_with_error(
    py: Python<'_>,
    s: f64,
    k: f64,
    tau: f64,
    r: f64,
    sigma: f64,
    sims: usize,
    is_call: bool,
    seed: Option<u64>,
    q: f64,
) -> PyResult<(f64, f64, usize)> {
    validate(s, k, tau, r, sigma, q, sims)?;
    let seed = resolve_seed(seed);
    let res = py.allow_threads(|| price_european_mc(s, k, tau, r, sigma, q, sims, is_call, seed));
    Ok((res.price, res.std_error, res.paths))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::black_scholes::{price_call_internal, price_put_internal};

    #[test]
    fn mc_is_reproducible_with_seed() {
        let a = price_european_mc(100.0, 100.0, 1.0, 0.05, 0.2, 0.0, 100_000, true, 7);
        let b = price_european_mc(100.0, 100.0, 1.0, 0.05, 0.2, 0.0, 100_000, true, 7);
        assert_eq!(a.price, b.price);
    }

    #[test]
    fn mc_matches_black_scholes_within_four_standard_errors() {
        for &(k, is_call) in &[(80.0, true), (100.0, true), (120.0, false), (100.0, false)] {
            let res = price_european_mc(100.0, k, 1.0, 0.05, 0.2, 0.0, 400_000, is_call, 42);
            let bs = if is_call {
                price_call_internal(100.0, k, 1.0, 0.05, 0.2)
            } else {
                price_put_internal(100.0, k, 1.0, 0.05, 0.2)
            };
            assert!(res.std_error > 0.0);
            assert!((res.price - bs).abs() < 4.0 * res.std_error, "K={k}: {} vs {bs} (se {})", res.price, res.std_error);
        }
    }

    #[test]
    fn mc_with_dividend_matches_merton() {
        let q = 0.03;
        let res = price_european_mc(100.0, 100.0, 1.0, 0.05, 0.2, q, 400_000, true, 3);
        let bs = price_call_internal(100.0 * (-q as f64).exp(), 100.0, 1.0, 0.05, 0.2);
        assert!((res.price - bs).abs() < 4.0 * res.std_error);
    }
}

/// European price on 2^power evenly spread, scrambled points (power 1 to 24).
#[pyfunction]
#[pyo3(signature = (s, k, tau, r, sigma, power=12, is_call=true, seed=0, q=0.0))]
#[allow(clippy::too_many_arguments)]
pub fn price_even(py: Python<'_>, s: f64, k: f64, tau: f64, r: f64, sigma: f64, power: u32, is_call: bool, seed: u32, q: f64) -> PyResult<f64> {
    validate(s, k, tau, r, sigma, q, 1)?;
    if !(1..=24).contains(&power) {
        return Err(pyo3::exceptions::PyValueError::new_err("power must be between 1 and 24"));
    }
    Ok(py.allow_threads(|| price_european_even(s, k, tau, r, sigma, q, power, is_call, seed)))
}

#[cfg(test)]
mod even_tests {
    use super::*;

    #[test]
    fn each_small_interval_holds_one_point() {
        for seed in [0u32, 1, 77, 0xdead_beef] {
            for power in [1u32, 5, 12] {
                let n = 1usize << power;
                let mut seen = vec![0; n];
                (0..n as u32).for_each(|i| seen[(even_point(i, seed) * n as f64) as usize] += 1);
                assert!(seen.iter().all(|c| *c == 1), "{seed} {power}");
            }
        }
    }

    /// Hull's example (42, 40, 10%, 20%, half a year: 4.76) at 4,096 points: .0007 against .052 for random draws, 77 times smaller.
    #[test]
    fn hull_s_call_at_4096_points() {
        let (s, k, t, r, v) = (42.0, 40.0, 0.5, 0.10, 0.20);
        let exact = crate::black_scholes::price_call_internal(s, k, t, r, v);
        assert!((exact - 4.76).abs() < 0.005);
        let rms = |f: &dyn Fn(u32) -> f64| ((0..64).map(|i| (f(i * 7919 + 1) - exact).powi(2)).sum::<f64>() / 64.0).sqrt();
        let even = rms(&|i| price_european_even(s, k, t, r, v, 0.0, 12, true, i));
        let random = rms(&|i| {
            let mut g = StdRng::seed_from_u64(i as u64);
            (-r * t as f64).exp() * (0..4096).map(|_| { let z: f64 = g.sample(StandardNormal); (s * ((r - 0.5 * v * v) * t + v * (t as f64).sqrt() * z).exp() - k).max(0.0) }).sum::<f64>() / 4096.0
        });
        // 64 seeds know a root mean square to 9%: room of three such errors around .052 and .0007.
        assert!((random - 0.060).abs() < 0.025, "{random}");
        assert!(even < 0.0012 && random / even > 40.0, "{even} {random}");
    }
}
