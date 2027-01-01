//! One option contract, one price, one set of Greeks (GraphAlpha plan BR3, HR6).
//!
//! The gate, the implied volatility, the chain and the screens all price through `price` and
//! `greeks`, with the same tree, so the same option has the same delta everywhere.
//!
//! - Continuous yield q: Merton (1973), S·e^(−qT).
//! - Cash dividends D_i at t_i ∈ (0, T]: the tree is built on S* = S − Σ D_i·e^(−r·t_i), and the present
//!   value of the dividends still to come is added back at each node before exercise is tested (Hull,
//!   *Options, Futures and Other Derivatives*, 14.12 and 21.3). σ is the volatility of S*.
//! - American exercise: Leisen–Reimer tree with Richardson extrapolation (`american`).
//!
//! Units: delta per $1, gamma per $1², vega per volatility point, rho per 1% rate, theta per calendar
//! day: the change of the price when one day passes and nothing else moves.

use crate::american::{lr_tree, AmericanResult};
use crate::black_scholes::{price_call_internal, price_put_internal};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Tree steps (and twice as many for the extrapolation). Error below 0.001 on a $100 stock.
pub const STEPS: usize = 101;
const DAY: f64 = 1.0 / 365.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contract {
    pub spot: f64,
    pub strike: f64,
    /// Years to expiry (calendar days / 365).
    pub tau: f64,
    /// Continuously compounded rate for that maturity.
    pub rate: f64,
    pub sigma: f64,
    /// "call" or "put"
    pub right: crate::risk::types::Right,
    #[serde(default = "yes")]
    pub american: bool,
    #[serde(default)]
    pub dividend_yield: f64,
    /// (years from now, cash per share), sorted by time.
    #[serde(default)]
    pub dividends: Vec<(f64, f64)>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Greeks {
    pub price: f64,
    pub delta: f64,
    pub gamma: f64,
    pub theta: f64,
    pub vega: f64,
    pub rho: f64,
    pub early_exercise_premium: f64,
}

impl Contract {
    pub fn is_call(&self) -> bool {
        self.right == crate::risk::types::Right::Call
    }

    pub fn intrinsic(&self) -> f64 {
        self.payoff(self.spot)
    }

    pub fn payoff(&self, s: f64) -> f64 {
        if self.is_call() {
            (s - self.strike).max(0.0)
        } else {
            (self.strike - s).max(0.0)
        }
    }

    /// Dividends that fall within the life of the option.
    fn due(&self) -> impl Iterator<Item = &(f64, f64)> {
        self.dividends
            .iter()
            .filter(|(t, _)| *t > 0.0 && *t <= self.tau)
    }

    /// Present value of the dividends before expiry.
    pub fn pv_dividends(&self) -> f64 {
        self.due().map(|(t, d)| d * (-self.rate * t).exp()).sum()
    }

    /// The same contract `days` later at the same market price. A dividend that goes ex in between has left
    /// the price. None when it has expired.
    pub fn after(&self, days: f64) -> Option<Contract> {
        let dt = days * DAY;
        if self.tau <= dt {
            return None;
        }
        let mut x = self.clone();
        x.tau -= dt;
        x.spot -= self.dividends.iter().filter(|(t, _)| *t > 0.0 && *t <= dt).map(|(_, d)| d).sum::<f64>();
        x.dividends.iter_mut().for_each(|d| d.0 -= dt);
        Some(x)
    }

    pub fn check(&self) -> Result<(), String> {
        let pos = |x: f64| x.is_finite() && x > 0.0;
        if !(pos(self.spot) && pos(self.strike) && pos(self.tau) && pos(self.sigma)) {
            return Err("spot, strike, time and volatility must be positive".into());
        }
        if !(self.rate.is_finite() && self.rate.abs() < 0.25) {
            return Err("the rate must be within ±25%".into());
        }
        if !(self.dividend_yield.is_finite() && (0.0..0.25).contains(&self.dividend_yield)) {
            return Err("the dividend yield must be from 0 to 25%".into());
        }
        let mut before = f64::NEG_INFINITY;
        for (t, d) in &self.dividends {
            if !(t.is_finite() && d.is_finite() && *d >= 0.0) {
                return Err("dividends must be finite and not negative".into());
            }
            if *t < before {
                return Err("dividends must be sorted by date".into());
            }
            before = *t;
        }
        if self.pv_dividends() >= self.spot {
            return Err("the dividends are worth more than the stock".into());
        }
        Ok(())
    }
}

/// σ → 0: the stock follows its forward; an American option takes the best moment to exercise.
fn certain(c: &Contract) -> AmericanResult {
    let star = c.spot - c.pv_dividends();
    let n = if c.american { 200 } else { 1 };
    let mut best = (f64::NEG_INFINITY, 0.0);
    for i in (0..=n).rev() {
        let t = c.tau * i as f64 / n as f64;
        if !c.american && i != n {
            continue;
        }
        let left: f64 = if i == n {
            0.0
        } else {
            c.due()
                .filter(|(x, _)| *x >= t)
                .map(|(x, d)| d * (-c.rate * (x - t)).exp())
                .sum()
        };
        let grow = ((c.rate - c.dividend_yield) * t).exp();
        let v = (-c.rate * t).exp() * c.payoff(star * grow + left);
        if v > best.0 {
            let slope = (-c.dividend_yield * t).exp() * if c.is_call() { 1.0 } else { -1.0 };
            best = (v, if v > 0.0 { slope } else { 0.0 });
        }
    }
    AmericanResult {
        price: best.0.max(0.0),
        delta: best.1,
        gamma: 0.0,
        early_exercise_premium: 0.0,
    }
}

fn tree(c: &Contract, steps: usize) -> AmericanResult {
    let n = if steps.is_multiple_of(2) {
        steps + 1
    } else {
        steps
    };
    let star = c.spot - c.pv_dividends();
    let due: Vec<_> = c.due().collect();
    // Value at step i of the dividends still to come. A dividend on the day itself still counts:
    // the holder can exercise just before the stock goes ex.
    let left: Vec<f64> = (0..n)
        .map(|i| {
            let t = c.tau * i as f64 / n as f64;
            due.iter()
                .filter(|(x, _)| *x >= t)
                .map(|(x, d)| d * (-c.rate * (x - t)).exp())
                .sum()
        })
        .collect();
    let r = lr_tree(
        star,
        c.strike,
        c.tau,
        c.rate,
        c.sigma,
        c.dividend_yield,
        c.is_call(),
        n,
        &left,
    );
    if r.price.is_finite() && r.delta.is_finite() && r.gamma.is_finite() {
        r
    } else {
        certain(c)
    }
}

fn european(c: &Contract) -> f64 {
    let s = (c.spot - c.pv_dividends()) * (-c.dividend_yield * c.tau).exp();
    if c.is_call() {
        price_call_internal(s, c.strike, c.tau, c.rate, c.sigma)
    } else {
        price_put_internal(s, c.strike, c.tau, c.rate, c.sigma)
    }
}

/// Price, delta and gamma. The caller has run `check`.
pub fn value(c: &Contract, steps: usize) -> AmericanResult {
    if !c.american {
        let s = (c.spot - c.pv_dividends()) * (-c.dividend_yield * c.tau).exp();
        let sd = c.sigma * c.tau.sqrt();
        let d1 = ((s / c.strike).ln() + (c.rate + 0.5 * c.sigma * c.sigma) * c.tau) / sd;
        let adj = (-c.dividend_yield * c.tau).exp();
        let nd = crate::black_scholes::norm_cdf(d1);
        return AmericanResult {
            price: european(c).max(0.0),
            delta: adj * if c.is_call() { nd } else { nd - 1.0 },
            gamma: adj * adj * crate::black_scholes::norm_pdf(d1) / (s * sd),
            early_exercise_premium: 0.0,
        };
    }
    let coarse = tree(c, steps);
    let fine = tree(c, 2 * steps);
    let price = (2.0 * fine.price - coarse.price).max(c.intrinsic());
    AmericanResult {
        price,
        delta: fine.delta,
        gamma: fine.gamma,
        early_exercise_premium: (price - (fine.price - fine.early_exercise_premium)).max(0.0),
    }
}

pub fn price(c: &Contract) -> f64 {
    value(c, STEPS).price
}

pub fn greeks(c: &Contract) -> Result<Greeks, String> {
    c.check()?;
    let v = value(c, STEPS);
    let with = |f: &dyn Fn(&mut Contract)| {
        let mut x = c.clone();
        f(&mut x);
        price(&x)
    };
    let h = 0.005_f64.min(0.5 * c.sigma);
    let vega = (with(&|x| x.sigma += h) - with(&|x| x.sigma -= h)) / (2.0 * h) / 100.0;
    let rho = with(&|x| x.rate += 0.0005) - with(&|x| x.rate -= 0.0005);
    let later = c.after(1.0).map_or_else(|| c.intrinsic(), |x| price(&x));
    Ok(Greeks {
        price: v.price,
        delta: v.delta,
        gamma: v.gamma,
        theta: later - v.price,
        vega,
        rho: rho * 10.0,
        early_exercise_premium: v.early_exercise_premium,
    })
}

pub const VOL_LO: f64 = 0.01;
pub const VOL_HI: f64 = 5.0;

/// The volatility at which the contract costs `target` (GraphAlpha plan HR4; Hull 15.11).
///
/// Bracketed search on [1%, 500%], at most 100 steps, to 1e-8 of the spot. An error with the
/// reason when no volatility gives the price; never a guess. `c.sigma` is ignored.
pub fn implied_vol(c: &Contract, target: f64) -> Result<f64, String> {
    let mut x = c.clone();
    x.sigma = 0.2;
    x.check()?;
    if !(target.is_finite() && target > 0.0) {
        return Err("no price".into());
    }
    let pv_k = c.strike * (-c.rate * c.tau).exp();
    let fwd = (c.spot - c.pv_dividends()) * (-c.dividend_yield * c.tau).exp();
    let (low, high) = match (c.american, c.is_call()) {
        (true, true) => ((c.spot - c.strike).max(fwd - pv_k).max(0.0), c.spot),
        (true, false) => ((c.strike - c.spot).max(pv_k - fwd).max(0.0), c.strike),
        (false, true) => ((fwd - pv_k).max(0.0), fwd),
        (false, false) => ((pv_k - fwd).max(0.0), pv_k),
    };
    if target > high {
        return Err(format!("the price {target:.4} is above {high:.4}, the most it can be worth"));
    }
    if target < low {
        return Err(format!("the price {target:.4} is below {low:.4}, the least it can be worth"));
    }
    let tol = 1e-8 * c.spot;
    let mut f = |sigma: f64| {
        x.sigma = sigma;
        price(&x) - target
    };
    let (mut a, mut b) = (VOL_LO, VOL_HI);
    let (mut fa, mut fb) = (f(a), f(b));
    if fa > -tol {
        return Err("the price has no time value: its volatility cannot be read".into());
    }
    if fb < 0.0 {
        return Err("no volatility up to 500% gives this price".into());
    }
    let mut width = b - a;
    for i in 0..100 {
        // A secant step when it stays well inside, otherwise halve: the bracket always shrinks.
        let mut m = b - fb * (b - a) / (fb - fa);
        if i % 3 == 2 || !(m > a && m < b) {
            m = 0.5 * (a + b);
        }
        let fm = f(m);
        if fm.abs() <= tol || b - a < 1e-12 {
            return Ok(m);
        }
        if fm < 0.0 {
            (a, fa) = (m, fm);
        } else {
            (b, fb) = (m, fm);
        }
        debug_assert!(b - a <= width);
        width = b - a;
    }
    Err("the search for the volatility did not end".into())
}

/// Ex-dates on which a short American call may be exercised: D > K(1 − e^(−r(t' − t))), with t' the
/// next ex-date or expiry (Hull 15.12), and the call is in the money after the dividend is taken off.
pub fn assignment_dates(c: &Contract) -> Vec<f64> {
    if !(c.american && c.is_call()) {
        return vec![];
    }
    let due: Vec<_> = c.due().copied().collect();
    due.iter()
        .enumerate()
        .filter(|(i, (t, d))| {
            let next = due.get(i + 1).map_or(c.tau, |x| x.0);
            *d > c.strike * (1.0 - (-c.rate * (next - t)).exp()) && c.spot > c.strike
        })
        .map(|(_, (t, _))| *t)
        .collect()
}

/// Continuous rate for `tau` years from a par curve (US Treasury: percent, paid twice a year).
///
/// The par yield is read between two published terms on a straight line, flat outside them, and
/// turned into r = 2·ln(1 + y/2) (Hull 4.2). For terms over a year a par yield is not quite a zero
/// rate; on the curves of the last years the difference is below 0.1 point up to 3 years.
pub fn curve_rate(curve: &[(f64, f64)], tau: f64) -> Result<f64, String> {
    if curve.is_empty() || !tau.is_finite() || curve.iter().any(|(t, y)| !(t.is_finite() && *t > 0.0 && y.is_finite() && y.abs() < 25.0)) {
        return Err("no usable interest-rate curve".into());
    }
    if curve.windows(2).any(|w| w[1].0 <= w[0].0) {
        return Err("the curve must be sorted by term".into());
    }
    let y = match curve.iter().position(|(t, _)| *t >= tau) {
        Some(0) => curve[0].1,
        None => curve[curve.len() - 1].1,
        Some(i) => {
            let ((a, ya), (b, yb)) = (curve[i - 1], curve[i]);
            ya + (yb - ya) * (tau - a) / (b - a)
        }
    } / 100.0;
    Ok(2.0 * (1.0 + y / 2.0).ln())
}

/// Continuous rate for `tau` years from [(years, percent)].
#[pyfunction]
pub fn option_curve_rate(curve: Vec<(f64, f64)>, tau: f64) -> PyResult<f64> {
    curve_rate(&curve, tau).map_err(PyValueError::new_err)
}

fn read<T: serde::de::DeserializeOwned>(s: &str) -> PyResult<T> {
    serde_json::from_str(s).map_err(|e| PyValueError::new_err(format!("invalid option request: {e}")))
}

fn write<T: Serialize>(v: &T) -> PyResult<String> {
    serde_json::to_string(v).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Greeks of each contract in the list, in order; null for one that cannot be priced. JSON in and out.
#[pyfunction]
pub fn option_greeks_json(py: Python<'_>, contracts: &str) -> PyResult<String> {
    let cs: Vec<Contract> = read(contracts)?;
    write(&py.allow_threads(|| cs.par_iter().map(|c| greeks(c).ok()).collect::<Vec<_>>()))
}

/// Volatility that gives `price`. ValueError with the reason when there is none.
#[pyfunction]
pub fn option_implied_vol_json(py: Python<'_>, contract: &str, price: f64) -> PyResult<f64> {
    let c: Contract = read(contract)?;
    py.allow_threads(|| implied_vol(&c, price)).map_err(PyValueError::new_err)
}

/// Years from now of the ex-dates on which the short call may be assigned. JSON in and out.
#[pyfunction]
pub fn option_assignment_json(contract: &str) -> PyResult<String> {
    let c: Contract = read(contract)?;
    c.check().map_err(PyValueError::new_err)?;
    write(&assignment_dates(&c))
}

#[derive(Deserialize)]
struct Leg {
    contract: Contract,
    /// Signed number of shares: contracts × multiplier, negative when short.
    quantity: f64,
    /// Price paid or received per share.
    premium: f64,
}

#[derive(Deserialize)]
struct GridRequest {
    legs: Vec<Leg>,
    spots: Vec<f64>,
    /// Days from today; at or after a leg's expiry it is worth its payoff.
    days: Vec<f64>,
}

/// Profit of a structure for each day (rows) and spot (columns). JSON in and out.
#[pyfunction]
pub fn option_profit_grid_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: GridRequest = read(request)?;
    if r.legs.len() * r.spots.len() * r.days.len() > 20_000 {
        return Err(PyValueError::new_err("the grid is too large"));
    }
    if !r.spots.iter().all(|s| s.is_finite() && *s > 0.0) || !r.days.iter().all(|d| d.is_finite() && *d >= 0.0) {
        return Err(PyValueError::new_err("spots must be positive and days not negative"));
    }
    for l in &r.legs {
        l.contract.check().map_err(PyValueError::new_err)?;
    }
    let one = |l: &Leg, s: f64, day: f64| {
        let mut c = l.contract.clone();
        c.tau -= day * DAY;
        c.dividends.iter_mut().for_each(|d| d.0 -= day * DAY);
        c.spot = s;
        let v = if c.tau <= 1e-9 || c.pv_dividends() >= s {
            c.intrinsic()
        } else {
            price(&c)
        };
        l.quantity * (v - l.premium)
    };
    let grid: Vec<Vec<f64>> = py.allow_threads(|| {
        r.days
            .par_iter()
            .map(|d| r.spots.iter().map(|s| r.legs.iter().map(|l| one(l, *s, *d)).sum()).collect())
            .collect()
    });
    write(&grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::american::price_american;
    use crate::risk::types::Right::{Call, Put};

    fn c(spot: f64, strike: f64, tau: f64, rate: f64, sigma: f64, right: crate::risk::types::Right) -> Contract {
        Contract { spot, strike, tau, rate, sigma, right, american: true, dividend_yield: 0.0, dividends: vec![] }
    }

    #[test]
    fn hull_cash_dividends() {
        // Hull, European call, two dividends of 0.50 in 2 and 5 months: 3.67.
        let mut x = c(40.0, 40.0, 0.5, 0.09, 0.30, Call);
        x.dividends = vec![(2.0 / 12.0, 0.5), (5.0 / 12.0, 0.5)];
        x.american = false;
        assert!((price(&x) - 3.67).abs() < 0.005, "{}", price(&x));
        // The same call, American: 3.72.
        x.american = true;
        assert!((price(&x) - 3.72).abs() < 0.005, "{}", price(&x));
        // The rule clears the first ex-date (.89 > .50) and flags the second (.30 < .50), if in the money.
        assert!(assignment_dates(&x).is_empty());
        x.spot = 41.0;
        assert_eq!(assignment_dates(&x), vec![5.0 / 12.0]);
        // American put, dividend 2.06 in 3.5 months: 4.21 (converged; 4.44 with five steps).
        let mut p = c(52.0, 50.0, 5.0 / 12.0, 0.10, 0.40, Put);
        p.dividends = vec![(3.5 / 12.0, 2.06)];
        assert!((price(&p) - 4.21).abs() < 0.02, "{}", price(&p));
    }

    #[test]
    fn without_dividends_it_is_todays_american_price_exactly() {
        for right in [Call, Put] {
            for k in [80.0, 100.0, 125.0] {
                let x = c(100.0, k, 0.4, 0.05, 0.25, right);
                let old = price_american(100.0, k, 0.4, 0.05, 0.25, 0.0, x.is_call(), STEPS);
                let new = value(&x, STEPS);
                assert_eq!((new.price, new.delta, new.gamma), (old.price.max(x.intrinsic()), old.delta, old.gamma));
            }
        }
    }

    #[test]
    fn a_dividend_yield_and_the_same_cash_agree_for_a_european() {
        // S − PV(D) = S·e^(−qT) gives the same price (Hull 17.3).
        let mut cash = c(100.0, 100.0, 1.0, 0.05, 0.2, Call);
        cash.american = false;
        cash.dividends = vec![(0.5, 2.0)];
        let mut y = cash.clone();
        y.dividends.clear();
        y.dividend_yield = -(1.0 - cash.pv_dividends() / 100.0).ln();
        assert!((price(&cash) - price(&y)).abs() < 1e-12);
    }

    #[test]
    fn hull_implied_volatilities() {
        // S = 21, K = 20, r = 10%, T = 0.25, call at 1.875: 23.5%.
        let mut x = c(21.0, 20.0, 0.25, 0.10, 0.2, Call);
        x.american = false;
        assert!((implied_vol(&x, 1.875).unwrap() - 0.235).abs() < 5e-4);
    }

    #[test]
    fn price_to_volatility_and_back() {
        for right in [Call, Put] {
            for k in [70.0, 90.0, 100.0, 115.0, 140.0] {
                for sigma in [0.08, 0.2, 0.6, 1.8] {
                    for tau in [0.02, 0.25, 2.0] {
                        let mut x = c(100.0, k, tau, 0.04, sigma, right);
                        x.dividends = vec![(0.01, 0.4), (0.3, 0.4)];
                        let p = price(&x);
                        let g = greeks(&x).unwrap();
                        if g.vega < 1e-3 || p - x.intrinsic() < 1e-4 {
                            continue;
                        }
                        let iv = implied_vol(&x, p).unwrap();
                        x.sigma = iv;
                        assert!((price(&x) - p).abs() < 1e-6, "{right:?} {k} {sigma} {tau}: {iv}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_price_that_no_volatility_gives_is_refused_with_the_reason() {
        let x = c(100.0, 90.0, 0.5, 0.04, 0.2, Call);
        for (p, word) in [(9.0, "below"), (101.0, "above"), (0.0, "no price"), (f64::NAN, "no price")] {
            assert!(implied_vol(&x, p).unwrap_err().contains(word));
        }
        let put = c(100.0, 130.0, 0.05, 0.04, 0.2, Put);
        assert!(implied_vol(&put, 30.0).unwrap_err().contains("no time value"));
    }

    #[test]
    fn greeks_obey_the_differential_equation_where_early_exercise_is_worthless() {
        // Θ + rSΔ + ½σ²S²Γ = rV (Black-Scholes-Merton); theta here is one day's change, so O(1/365).
        let x = c(100.0, 100.0, 0.75, 0.04, 0.25, Call);
        let g = greeks(&x).unwrap();
        let left = g.theta * 365.0 + 0.04 * 100.0 * g.delta + 0.5 * 0.0625 * 1e4 * g.gamma;
        assert!((left - 0.04 * g.price).abs() < 0.03, "{left}");
        // Vega = Γ·S²·σ·T, per point.
        assert!((g.vega - g.gamma * 1e4 * 0.25 * 0.75 / 100.0).abs() < 1e-3);
    }

    #[test]
    fn nearly_no_volatility_is_certain_and_finite() {
        for (k, right) in [(50.0, Call), (150.0, Call), (50.0, Put), (150.0, Put)] {
            let x = c(100.0, k, 0.05, 0.04, 0.01, right);
            let v = value(&x, STEPS);
            assert!(v.price.is_finite() && v.delta.is_finite(), "{k} {right:?}");
            assert!((v.price - certain(&x).price).abs() < 1e-3);
        }
    }

    #[test]
    fn bad_dividends_are_errors() {
        let mut x = c(100.0, 100.0, 1.0, 0.05, 0.2, Call);
        x.dividends = vec![(0.5, 1.0), (0.2, 1.0)];
        assert!(x.check().unwrap_err().contains("sorted"));
        x.dividends = vec![(0.5, 120.0)];
        assert!(x.check().unwrap_err().contains("more than the stock"));
    }

    #[test]
    fn five_hundred_steps_change_little() {
        for right in [Call, Put] {
            let mut x = c(100.0, 105.0, 0.5, 0.05, 0.3, right);
            x.dividends = vec![(0.2, 1.0)];
            assert!((price(&x) - value(&x, 801).price).abs() < 3e-3, "{} {}", price(&x), value(&x, 801).price);
        }
    }

    #[test]
    fn a_rate_between_two_terms() {
        let c = [(0.25, 4.0), (0.5, 5.0), (1.0, 4.0)];
        // Hull 4.2: 10% twice a year is 9.758% continuous.
        assert!((curve_rate(&[(1.0, 10.0)], 3.0).unwrap() - 0.09758).abs() < 5e-6);
        assert!((curve_rate(&c, 0.375).unwrap() - 2.0 * 1.0225_f64.ln()).abs() < 1e-15);
        assert_eq!(curve_rate(&c, 0.01), curve_rate(&c, 0.25));
        assert_eq!(curve_rate(&c, 5.0), curve_rate(&c, 1.0));
        assert!(curve_rate(&[], 1.0).is_err() && curve_rate(&[(1.0, 4.0), (0.5, 4.0)], 1.0).is_err());
    }
}
