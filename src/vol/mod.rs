//! Volatility: forecasts from prices, and what options imply. Pure functions; JSON in, JSON out.

pub mod cone;
pub mod forecast;
pub mod garch;
pub mod optim;
pub mod range;
pub mod strip;
pub mod svi;
pub mod tail;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

fn parse<T: serde::de::DeserializeOwned>(what: &str, s: &str) -> PyResult<T> {
    serde_json::from_str(s).map_err(|e| PyValueError::new_err(format!("invalid {what}: {e}")))
}

fn dump<T: serde::Serialize>(v: Result<T, String>) -> PyResult<String> {
    serde_json::to_string(&v.map_err(PyValueError::new_err)?).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Volatility of the coming sessions from daily bars (and implied volatility). JSON in, JSON out.
#[pyfunction]
pub fn vol_forecast_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let q: forecast::Request = parse("forecast request", request)?;
    dump(py.allow_threads(|| forecast::forecast(&q)))
}

/// (smallest, 25%, 50%, 75%, largest) annual volatility over windows of `sessions`; None when the series is too short.
#[pyfunction]
pub fn vol_cone(returns: Vec<f64>, sessions: usize) -> PyResult<Option<[f64; 5]>> {
    if returns.iter().any(|r| !r.is_finite()) {
        return Err(PyValueError::new_err("returns must be finite"));
    }
    Ok(cone::cone(&returns, sessions))
}

/// (volatility between two expiries, standard deviation of the event before them, expected absolute move).
#[pyfunction]
pub fn vol_event(near_vol: f64, near: f64, far_vol: f64, far: f64) -> PyResult<(Option<f64>, Option<f64>, Option<f64>)> {
    cone::event(near_vol, near, far_vol, far).map_err(PyValueError::new_err)
}

#[derive(serde::Deserialize)]
struct IndexRequest {
    expiries: Vec<strip::Expiry>,
    tau: f64,
}

/// Annual implied volatility over `tau` years from whole chains, by the published VIX rule. JSON in.
#[pyfunction]
pub fn vol_index_json(request: &str) -> PyResult<f64> {
    let q: IndexRequest = parse("index request", request)?;
    strip::index(&q.expiries, q.tau).map_err(PyValueError::new_err)
}

/// One volatility surface for all expiries, or an error saying why there is none. JSON in, JSON out.
#[pyfunction]
pub fn vol_surface_json(py: Python<'_>, expiries: &str) -> PyResult<String> {
    let q: Vec<svi::Expiry> = parse("expiries", expiries)?;
    dump(py.allow_threads(|| svi::fit(&q)))
}

/// Volatilities of a stored surface at (ln(K/F), years); None where it does not reach. A surface with an arbitrage is refused.
#[pyfunction]
pub fn vol_surface_at_json(surface: &str, points: Vec<(f64, f64)>) -> PyResult<Vec<Option<f64>>> {
    let s: svi::Surface = parse("surface", surface)?;
    if let Some(f) = svi::check(&s) {
        return Err(PyValueError::new_err(format!("the surface contains {f}")));
    }
    Ok(points.iter().map(|p| s.vol(p.0, p.1).ok()).collect())
}

/// Tail index of the last quoted puts. JSON out.
#[pyfunction]
pub fn vol_tail_fit_json(spot: f64, puts: Vec<(f64, f64)>) -> PyResult<String> {
    dump(tail::fit(spot, &puts))
}

/// Price of a far put over the price of a quoted one
#[pyfunction]
pub fn vol_tail_ratio(spot: f64, from: f64, to: f64, alpha: f64) -> PyResult<f64> {
    tail::ratio(spot, from, to, alpha).map_err(PyValueError::new_err)
}
