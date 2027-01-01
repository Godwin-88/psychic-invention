//! Risk engine: pre-trade gateway, position sizing and reconciliation.
//!
//! Pure functions over plain data. Python calls them through JSON
//! (`risk_evaluate_json`, `risk_size_json`, `risk_reconcile_json`), so a
//! request can be stored and replayed to reproduce a decision exactly.

pub mod attribution;
pub mod backtest;
pub mod book;
pub mod breakers;
pub mod correlation;
pub mod costs;
pub mod factors;
pub mod gateway;
pub mod hedge;
pub mod hedge_band;
pub mod hmm;
pub mod open_orders;
pub mod payoff;
pub mod portfolio;
pub mod recon;
pub mod reversion;
pub mod scenario;
pub mod scenarios;
pub mod simulation;
pub mod sizing;
pub mod stats;
pub mod tail;
pub mod tails;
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

/// The book's risk as the gate measures it: VaR by method, scenario grid, stability. JSON in, JSON out.
#[pyfunction]
pub fn risk_report_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: book::ReportRequest = parse("report request", request)?;
    dump(&py.allow_threads(|| book::report(&r)))
}

/// Scores of past VaR and ES forecasts, and what to do about them. JSON in, JSON out.
#[pyfunction]
pub fn risk_backtest_json(request: &str) -> PyResult<String> {
    dump(&backtest::score(&parse("backtest request", request)?).map_err(PyValueError::new_err)?)
}

/// The best whole book under every limit, with its proof and the price of each limit. JSON in, JSON out.
#[pyfunction]
pub fn portfolio_book_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: portfolio::BookRequest = parse("book request", request)?;
    dump(&py.allow_threads(|| portfolio::book(&r)).map_err(PyValueError::new_err)?)
}

/// Growth-optimal stakes over scenarios, for payoffs that mean and variance do not describe. JSON in, JSON out.
#[pyfunction]
pub fn portfolio_growth_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: portfolio::GrowthRequest = parse("growth request", request)?;
    dump(&py.allow_threads(|| portfolio::growth(&r)).map_err(PyValueError::new_err)?)
}

/// Weights that take the same risk from every name.
#[pyfunction]
pub fn portfolio_equal_risk(py: Python<'_>, covariance: Vec<Vec<f64>>) -> PyResult<Vec<f64>> {
    py.allow_threads(|| portfolio::equal_risk(&covariance)).map_err(PyValueError::new_err)
}

/// (covariance, weight of the average correlation) of series[name][day]: shrunk, at today's volatilities, times scale².
#[pyfunction]
#[pyo3(signature = (series, vols=None, scale=1.0))]
pub fn portfolio_covariance(py: Python<'_>, series: Vec<Vec<f64>>, vols: Option<Vec<f64>>, scale: f64) -> PyResult<(Vec<Vec<f64>>, f64)> {
    py.allow_threads(|| correlation::scaled(&series.iter().map(|s| s.as_slice()).collect::<Vec<_>>(), vols.as_deref(), scale)).map_err(PyValueError::new_err)
}

/// Principal components of series[name][day]. JSON out.
#[pyfunction]
pub fn factors_pca_json(py: Python<'_>, series: Vec<Vec<f64>>) -> PyResult<String> {
    dump(&py.allow_threads(|| factors::pca(&series)).map_err(PyValueError::new_err)?)
}

/// Components of a new fit with the names and signs of the last one. JSON out.
#[pyfunction]
pub fn factors_matched_json(last: Vec<Vec<f64>>, new: Vec<Vec<f64>>, variances: Vec<f64>) -> PyResult<String> {
    dump(&factors::matched(&last, &new, &variances).map_err(PyValueError::new_err)?)
}

/// A return less what market and sector explain.
#[pyfunction]
#[pyo3(signature = (own, market, beta, sector=None, gamma=None, beta_sector=None))]
pub fn factors_relative(own: f64, market: f64, beta: f64, sector: Option<f64>, gamma: Option<f64>, beta_sector: Option<f64>) -> PyResult<f64> {
    factors::relative(own, market, sector, beta, gamma, beta_sector).map_err(PyValueError::new_err)
}

/// (weight in SPY, weight in each sector's fund) that take market and sector out of a book.
#[pyfunction]
pub fn factors_offsets(weight: Vec<f64>, beta: Vec<f64>, sector: Vec<Option<usize>>, gamma: Vec<Option<f64>>, beta_sector: Vec<f64>) -> PyResult<(f64, Vec<f64>)> {
    factors::offsets(&weight, &beta, &sector, &gamma, &beta_sector).map_err(PyValueError::new_err)
}

/// Does a price turn back, go on, or show neither? JSON in, JSON out.
#[pyfunction]
pub fn risk_reversion_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: reversion::Request = parse("reversion request", request)?;
    dump(&py.allow_threads(|| reversion::judge(&r)).map_err(PyValueError::new_err)?)
}

/// Market, sector and style exposures of each name. JSON in, JSON out.
#[pyfunction]
pub fn factors_exposures_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: factors::ExposureRequest = parse("exposure request", request)?;
    dump(&py.allow_threads(|| factors::exposures(&r)).map_err(PyValueError::new_err)?)
}

/// The variance of a book by cause and by name. JSON in, JSON out.
#[pyfunction]
pub fn factors_causes_json(request: &str) -> PyResult<String> {
    dump(&factors::causes(&parse("causes request", request)?).map_err(PyValueError::new_err)?)
}

/// Chances of a target and of a floor at a fraction of Kelly. JSON in, JSON out.
#[pyfunction]
pub fn risk_goals_json(request: &str) -> PyResult<String> {
    dump(&sizing::goals(&parse("goal request", request)?).map_err(PyValueError::new_err)?)
}

/// A breaker that may be checked after every bet: results in units of their known standard deviation. JSON out.
#[pyfunction]
pub fn risk_sequential_json(results: Vec<f64>, tau: f64, alpha: f64) -> PyResult<String> {
    dump(&breakers::sequential(&results, tau, alpha).map_err(PyValueError::new_err)?)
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

#[derive(serde::Deserialize)]
struct RegimeData {
    days: Vec<hmm::Day>,
    laws: Vec<hmm::Law>,
    floor: Vec<f64>,
    states: usize,
    #[serde(default)]
    block: usize,
    #[serde(default)]
    seed: u64,
}

/// Fit a hidden Markov model with a given number of states. JSON in, JSON out.
#[pyfunction]
pub fn regime_fit_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let q: RegimeData = parse("regime data", request)?;
    dump(&py.allow_threads(|| hmm::fit(&q.days, &q.laws, q.states, &q.floor, q.seed)).map_err(PyValueError::new_err)?)
}

/// How many states, up to `states`: the best score on blocks the fit had not seen, never more than BIC allows.
#[pyfunction]
pub fn regime_states_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let q: RegimeData = parse("regime data", request)?;
    if !(1..=4).contains(&q.states) {
        return Err(PyValueError::new_err("one to four states"));
    }
    dump(&py.allow_threads(|| hmm::choose(&q.days, &q.laws, &q.floor, q.states, q.block, q.seed)).map_err(PyValueError::new_err)?)
}

#[derive(serde::Deserialize)]
struct RegimeFilter {
    model: hmm::Model,
    days: Vec<hmm::Day>,
    /// Probabilities of the session before the first day; the start of the model without it.
    #[serde(default)]
    yesterday: Option<Vec<f64>>,
}

/// Probabilities of the states on each day, from the days up to it only. JSON in, JSON out.
#[pyfunction]
pub fn regime_filter_json(request: &str) -> PyResult<String> {
    let q: RegimeFilter = parse("regime request", request)?;
    q.model.check().map_err(PyValueError::new_err)?;
    let k = q.model.start.len();
    if q.days.iter().any(|d| d.len() != q.model.laws.len() || d.iter().flatten().any(|x| !x.is_finite())) {
        return Err(PyValueError::new_err("each day needs one finite value or a gap for every feature"));
    }
    if q.yesterday.as_ref().is_some_and(|y| y.len() != k || y.iter().any(|x| !(0.0..=1.0).contains(x)) || (y.iter().sum::<f64>() - 1.0).abs() > 1e-6) {
        return Err(PyValueError::new_err("yesterday's probabilities do not fit the model"));
    }
    let mut last = q.yesterday;
    let out: Vec<Vec<f64>> = q.days.iter().map(|d| {
        let p = q.model.step(last.as_deref(), d).0;
        last = Some(p.clone());
        p
    }).collect();
    dump(&out)
}

/// Days of re-drawn history number `path`: stationary blocks, the same for every asset.
#[pyfunction]
#[pyo3(signature = (n, length, mean_block, seed, path))]
pub fn scenario_days(n: usize, length: usize, mean_block: f64, seed: u64, path: usize) -> PyResult<Vec<u32>> {
    scenarios::one(n, length, mean_block, seed, path).map_err(PyValueError::new_err)
}

/// {"assets", "paths", "mean_block", "seed"} → [Fit]: do re-drawn histories look like the real one?
#[pyfunction]
pub fn scenario_fit_json(py: Python<'_>, request: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct R {
        assets: Vec<Vec<f64>>,
        paths: usize,
        mean_block: f64,
        seed: u64,
    }
    let r: R = parse("scenario request", request)?;
    dump(&py.allow_threads(|| scenarios::fits(&r.assets, r.paths, r.mean_block, r.seed)).map_err(PyValueError::new_err)?)
}

/// LuckRequest → Luck: the same trades without skill
#[pyfunction]
pub fn scenario_luck_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let r: scenarios::LuckRequest = parse("luck request", request)?;
    dump(&py.allow_threads(|| scenarios::luck(&r)).map_err(PyValueError::new_err)?)
}

/// {"returns", "periods_per_year", "years", "paths", "mean_block", "seed"} → [PlanRow]
#[pyfunction]
pub fn scenario_loss_plan_json(py: Python<'_>, request: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct R {
        returns: Vec<f64>,
        periods_per_year: f64,
        years: Vec<f64>,
        paths: usize,
        mean_block: f64,
        seed: u64,
    }
    let r: R = parse("loss plan request", request)?;
    dump(&py.allow_threads(|| scenarios::loss_plan(&r.returns, r.periods_per_year, &r.years, r.paths, r.mean_block, r.seed)).map_err(PyValueError::new_err)?)
}

/// Daily results → Panel: how fat the tails are
#[pyfunction]
pub fn tail_panel_json(returns: Vec<f64>) -> PyResult<String> {
    dump(&tails::panel(&returns).map_err(PyValueError::new_err)?)
}

/// Positions with options → what to trade, back to the edge of each band. JSON in, JSON out.
#[pyfunction]
pub fn hedge_advise_json(request: &str) -> PyResult<String> {
    dump(&hedge_band::advise(&parse("hedge position", request)?).map_err(PyValueError::new_err)?)
}

/// One sold call hedged on many invented paths: risk, cost and mean of a rule. JSON in, JSON out.
#[pyfunction]
pub fn hedge_simulate_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let w: hedge_band::World = parse("hedge world", request)?;
    dump(&py.allow_threads(|| hedge_band::simulate(&w)).map_err(PyValueError::new_err)?)
}

/// Delta with the slope of the smile; vega per 1.00 of volatility, slope per $1
#[pyfunction]
pub fn hedge_skew_delta(delta: f64, vega: f64, slope: f64) -> PyResult<f64> {
    hedge_band::skew_delta(delta, vega, slope).map_err(PyValueError::new_err)
}

/// Strike and number of index puts that keep a portfolio above its floor. JSON in, JSON out.
#[pyfunction]
pub fn hedge_insurance_json(request: &str) -> PyResult<String> {
    dump(&hedge_band::insurance(&parse("insurance request", request)?).map_err(PyValueError::new_err)?)
}

/// The least a put is worth when the company can fail
#[pyfunction]
pub fn option_ruin_floor(strike: f64, rate: f64, years: f64, spread: f64, recovery: f64) -> PyResult<f64> {
    hedge_band::ruin_floor(strike, rate, years, spread, recovery).map_err(PyValueError::new_err)
}

/// One day of one option position, split into its causes. JSON in, JSON out.
#[pyfunction]
pub fn attribution_split_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let d: attribution::Day = parse("day of a position", request)?;
    dump(&py.allow_threads(|| attribution::split(&d)).map_err(PyValueError::new_err)?)
}

// ── Event contracts (`digital`) ───────────────────────────────────────────────

/// Value of one event contract; slope = ∂σ/∂ln K; seconds as years of 31,536,000
#[pyfunction]
#[allow(clippy::too_many_arguments)]
pub fn digital_value(spot: f64, strike: f64, years: f64, sigma: f64, rate: f64, dividend: f64, slope: f64, up: bool) -> PyResult<f64> {
    crate::digital::value(spot, strike, years, sigma, rate, dividend, slope, up).map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn digital_deviations(spot: f64, strike: f64, years: f64, sigma: f64) -> PyResult<f64> {
    crate::digital::deviations(spot, strike, years, sigma).map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn digital_pair_profit(up_paid: f64, down_paid: f64, rate: f64, years: f64) -> PyResult<f64> {
    crate::digital::pair_profit(up_paid, down_paid, rate, years).map_err(PyValueError::new_err)
}

#[pyfunction]
pub fn digital_not_behind(n: usize, p: f64, price: f64) -> PyResult<f64> {
    crate::digital::not_behind(n, p, price).map_err(PyValueError::new_err)
}

#[derive(serde::Deserialize)]
struct Steps {
    prices: Vec<f64>,
    seconds: f64,
    every: usize,
}

/// Volatility of prices at equal steps: {prices, seconds, every} → {sigma, error, returns}
#[pyfunction]
pub fn digital_volatility_json(request: &str) -> PyResult<String> {
    let s: Steps = parse("price steps", request)?;
    dump(&crate::digital::volatility(&s.prices, s.seconds, s.every).map_err(PyValueError::new_err)?)
}

/// What resolved markets say about our prices and bets. JSON in, JSON out.
#[pyfunction]
pub fn digital_record_json(request: &str) -> PyResult<String> {
    let rows: Vec<crate::digital::Resolved> = parse("resolved markets", request)?;
    dump(&crate::digital::record(&rows).map_err(PyValueError::new_err)?)
}

/// How many contracts of one offer to take, and why not more. JSON in, JSON out.
#[pyfunction]
pub fn digital_stake_json(request: &str) -> PyResult<String> {
    dump(&crate::digital::stake(&parse("offer", request)?).map_err(PyValueError::new_err)?)
}
