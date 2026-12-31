//! Risk engine: pre-trade gateway, position sizing and reconciliation.
//!
//! Pure functions over plain data. Python calls them through JSON
//! (`risk_evaluate_json`, `risk_size_json`, `risk_reconcile_json`), so a
//! request can be stored and replayed to reproduce a decision exactly.

pub mod breakers;
pub mod costs;
pub mod gateway;
pub mod hedge;
pub mod open_orders;
pub mod payoff;
pub mod recon;
pub mod sizing;
pub mod stats;
pub mod topography;
pub mod types;
pub mod valuation;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

fn parse<T: serde::de::DeserializeOwned>(what: &str, s: &str) -> PyResult<T> {
    serde_json::from_str(s).map_err(|e| PyValueError::new_err(format!("invalid {what}: {e}")))
}

fn dump<T: serde::Serialize>(v: &T) -> PyResult<String> {
    serde_json::to_string(v)
        .map_err(|e| PyValueError::new_err(format!("cannot serialise result: {e}")))
}

/// Evaluate one order against every pre-trade check. JSON in, JSON out.
#[pyfunction]
pub fn risk_evaluate_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let req: types::EvaluateRequest = parse("risk request", request)?;
    let d = py.allow_threads(|| gateway::evaluate(&req));
    dump(&d)
}

/// Delta hedge per underlying, or of the whole book with one index. JSON in, JSON out.
#[pyfunction]
pub fn risk_hedge_json(request: &str) -> PyResult<String> {
    dump(&hedge::hedge(&parse("hedge request", request)?))
}

/// Maximum profit, maximum loss and break-evens of an option structure. JSON in, JSON out.
#[pyfunction]
pub fn risk_payoff_json(request: &str) -> PyResult<String> {
    let r: payoff::BoundsRequest = parse("payoff request", request)?;
    dump(&payoff::bounds(&r).map_err(PyValueError::new_err)?)
}

/// Shares held after a very large rise or fall, by underlying. JSON in, JSON out.
#[pyfunction]
pub fn risk_extremes_json(request: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Req {
        holdings: Vec<types::Holding>,
        quotes: std::collections::BTreeMap<String, types::Quote>,
    }
    let r: Req = parse("extremes request", request)?;
    let book = r.holdings.iter().map(|h| (&h.instrument, h.quantity));
    dump(&topography::extremes(book, &r.quotes))
}

/// Fractional-Kelly position size for a signal. JSON in, JSON out.
#[pyfunction]
pub fn risk_size_json(request: &str) -> PyResult<String> {
    let req: sizing::SizeRequest = parse("sizing request", request)?;
    dump(&sizing::size(&req))
}

/// Transaction cost of one trade (half-spread, square-root impact, fees, borrow).
#[pyfunction]
pub fn risk_cost_json(request: &str) -> PyResult<String> {
    let req: costs::CostRequest = parse("cost request", request)?;
    let c = costs::estimate(&req).map_err(PyValueError::new_err)?;
    dump(&c)
}

/// Cost of an option trade in dollars and in points of volatility. JSON in, JSON out.
#[pyfunction]
pub fn risk_option_cost_json(request: &str) -> PyResult<String> {
    let req: costs::OptionCostRequest = parse("option cost request", request)?;
    dump(&costs::option_cost(&req).map_err(PyValueError::new_err)?)
}

/// Smallest eigenvalue of a correlation matrix; below zero it cannot exist.
#[pyfunction]
pub fn risk_min_eigenvalue(matrix: Vec<Vec<f64>>) -> PyResult<f64> {
    stats::min_eigenvalue(&matrix).map_err(PyValueError::new_err)
}

/// Net worth at exit prices, and whether it can be relied on. JSON in, JSON out.
#[pyfunction]
pub fn risk_value_json(request: &str) -> PyResult<String> {
    let req: valuation::ValuationRequest = parse("valuation request", request)?;
    dump(&valuation::value(&req).map_err(PyValueError::new_err)?)
}

/// Whether the drawdown / daily-loss state should latch the kill switch.
#[pyfunction]
pub fn risk_portfolio_breaker_json(request: &str) -> PyResult<String> {
    let req: breakers::PortfolioBreakerRequest = parse("portfolio breaker request", request)?;
    dump(&breakers::portfolio(&req))
}

/// Whether a strategy's realised returns are significantly below its edge.
#[pyfunction]
pub fn risk_strategy_breaker_json(request: &str) -> PyResult<String> {
    let req: breakers::StrategyBreakerRequest = parse("strategy breaker request", request)?;
    dump(&breakers::strategy(&req))
}

/// First return that looks like an unadjusted split or a bad print, as
/// (index, return), or None (`stats::probable_split`). Takes the list
/// directly so NaN and infinities reach the check (JSON cannot carry them).
#[pyfunction]
pub fn risk_probable_split(returns: Vec<f64>) -> Option<(usize, f64)> {
    stats::probable_split(&returns)
}

/// Ledger-vs-broker position reconciliation. JSON in, JSON out.
#[pyfunction]
pub fn risk_reconcile_json(request: &str) -> PyResult<String> {
    let req: recon::ReconRequest = parse("reconciliation request", request)?;
    dump(&recon::reconcile(&req))
}

#[derive(serde::Deserialize)]
struct VarRequest {
    exposures: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    returns: std::collections::BTreeMap<String, Vec<f64>>,
    #[serde(default = "default_fallback_vol")]
    fallback_daily_vol: f64,
    #[serde(default = "default_confidence")]
    confidence: f64,
}

fn default_fallback_vol() -> f64 {
    0.03
}

fn default_confidence() -> f64 {
    0.99
}

/// 1-day delta-normal VaR of $ exposures by underlying (the gateway's VaR model).
#[pyfunction]
pub fn risk_portfolio_var_json(request: &str) -> PyResult<f64> {
    let r: VarRequest = parse("VaR request", request)?;
    if !(r.confidence > 0.0 && r.confidence < 1.0) {
        return Err(PyValueError::new_err("confidence must be in (0, 1)"));
    }
    Ok(stats::delta_normal_var(
        &r.exposures,
        &r.returns,
        r.fallback_daily_vol,
        r.confidence,
    ))
}

#[derive(serde::Deserialize)]
struct HistVarRequest {
    delta: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    gamma: std::collections::BTreeMap<String, f64>,
    returns: std::collections::BTreeMap<String, Vec<f64>>,
    #[serde(default = "default_confidence")]
    confidence: f64,
}

/// Delta-gamma historical-simulation 1-day (VaR, ES); `None` if history is too short.
#[pyfunction]
pub fn risk_historical_var_json(request: &str) -> PyResult<Option<(f64, f64)>> {
    let r: HistVarRequest = parse("historical VaR request", request)?;
    if !(r.confidence > 0.0 && r.confidence < 1.0) {
        return Err(PyValueError::new_err("confidence must be in (0, 1)"));
    }
    Ok(stats::historical_var_es(
        &r.delta,
        &r.gamma,
        &r.returns,
        r.confidence,
    ))
}

/// Inverse standard normal CDF.
#[pyfunction]
pub fn norm_ppf(p: f64) -> f64 {
    stats::norm_ppf(p)
}

/// JSON of the default `RiskLimits`, so Python can show and override them.
#[pyfunction]
pub fn risk_default_limits_json() -> PyResult<String> {
    dump(&types::RiskLimits::default())
}
