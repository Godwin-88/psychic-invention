//! Learning from decisions (plan SBR1, SBR2): the reward of a step, and the exact optimum of a small hedging
//! problem as the yardstick for anything that learns; the small corrections to theory that may be learned, and the five
//! gates between practice and money.

pub mod correct;
pub mod dp;
pub mod gates;
pub mod reward;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::Deserialize;

/// {"changes": [...], "costs": [...], "equity": E, "risk_aversion": 10} → {rewards, total, profit, penalty}
#[pyfunction]
pub fn rl_rewards_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Req {
        changes: Vec<f64>,
        costs: Vec<f64>,
        equity: f64,
        #[serde(default = "ten")]
        risk_aversion: f64,
    }
    fn ten() -> f64 {
        reward::RISK_AVERSION
    }
    let r: Req = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid reward request: {e}")))?;
    let out = reward::rewards(&r.changes, &r.costs, r.equity, r.risk_aversion).map_err(PyValueError::new_err)?;
    serde_json::to_string(&out).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// World → {none, full, band, optimum}: the expected score of each way to hedge
#[pyfunction]
pub fn rl_hedge_yardstick_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let w: dp::World = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid world: {e}")))?;
    let out = py.allow_threads(|| dp::yardstick(&w)).map_err(PyValueError::new_err)?;
    serde_json::to_string(&out).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Half width of the hedging band in shares per share of the option's stock (Whalley & Wilmott 1997)
#[pyfunction]
pub fn rl_hedge_band(spot: f64, gamma: f64, cost: f64, risk_aversion: f64, rate: f64, years: f64) -> PyResult<f64> {
    dp::band(spot, gamma, cost, risk_aversion, rate, years).map_err(PyValueError::new_err)
}

/// {"month": Month, "actions": [{width, centre}], "first": n, "count": n} → [[score of each action] of each month]
#[pyfunction]
pub fn rl_correct_hedge_json(py: Python<'_>, request: &str) -> PyResult<Vec<Vec<f64>>> {
    #[derive(Deserialize)]
    struct Req {
        month: correct::Month,
        actions: Vec<correct::Correction>,
        first: u64,
        count: usize,
    }
    let r: Req = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid request: {e}")))?;
    py.allow_threads(|| correct::months(&r.month, &r.actions, r.first, r.count)).map_err(PyValueError::new_err)
}

/// {"quote": Quote, "actions": [{first, moves, wait}], "first": n, "count": n} → [[score of each action] of each order]
#[pyfunction]
pub fn rl_correct_orders_json(py: Python<'_>, request: &str) -> PyResult<Vec<Vec<f64>>> {
    #[derive(Deserialize)]
    struct Req {
        quote: correct::Quote,
        actions: Vec<correct::Ladder>,
        first: u64,
        count: usize,
    }
    let r: Req = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid request: {e}")))?;
    py.allow_threads(|| correct::orders(&r.quote, &r.actions, r.first, r.count)).map_err(PyValueError::new_err)
}

/// One gate's evidence → passed, reason, n, needed, gain, error, bound
#[pyfunction]
pub fn rl_gate_json(request: &str) -> PyResult<String> {
    let r: gates::Request = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid gate request: {e}")))?;
    serde_json::to_string(&gates::decide(&r).map_err(PyValueError::new_err)?).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// [(reward, ratio)] → plain, weighted, effective
#[pyfunction]
pub fn rl_replayed_json(rows: Vec<(f64, f64)>) -> PyResult<String> {
    serde_json::to_string(&gates::replayed(&rows).map_err(PyValueError::new_err)?).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// {"rule": Rule, "state": {name: number or null}} → learned, action, reason
#[pyfunction]
pub fn rl_act_json(request: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct Req {
        rule: gates::Rule,
        state: std::collections::BTreeMap<String, Option<f64>>,
    }
    let r: Req = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid rule: {e}")))?;
    serde_json::to_string(&gates::act(&r.rule, &r.state).map_err(PyValueError::new_err)?).map_err(|e| PyValueError::new_err(e.to_string()))
}
