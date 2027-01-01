"""The option book: when to hedge and how far, what a day's result came from, insurance, and prices of far puts.

Everything is computed in Rust (`src/risk/hedge_band.rs`, `src/risk/attribution.rs`, `src/vol/tail.rs`); sources and units are
stated there. Shares, dollars, years of 365 days, volatility as a fraction (0.2), costs as a fraction of the value, one way.
"""

from __future__ import annotations

import json
from typing import Any, Dict, Mapping, Optional, Sequence, Tuple

from quant_engine._native import _core

from .options import Contract


def _ask(call, request: Mapping[str, Any]) -> Dict[str, Any]:
    return json.loads(call(json.dumps(request, allow_nan=False)))


def advise(symbol: str, net_delta: float, gamma: float, spot: float, cost: float, volatility: float, years: float, equity: float,
           rate: float = 0.0, target: float = 0.0, risk_aversion: float = 10.0, correction: Optional[Mapping[str, float]] = None) -> Dict[str, Any]:
    """band, bands (risk aversion 3, as set, 30), trade (signed, back to the edge), cost, risk_removed, reason. `correction`: learned
    `width` and `centre` of the band (`learning.act`); None is theory."""
    return _ask(_core.hedge_advise_json, {
        "symbol": symbol, "net_delta": float(net_delta), "target": float(target), "gamma": float(gamma), "spot": float(spot), "cost": float(cost),
        "volatility": float(volatility), "years": float(years), "rate": float(rate), "equity": float(equity), "risk_aversion": float(risk_aversion),
        "correction": dict(correction) if correction else None})


def simulate(spot: float, strike: float, years: float, implied: float, realised: float, steps: int, paths: int = 10_000, seed: int = 0,
             rate: float = 0.0, drift: float = 0.0, cost: float = 0.0, rule: str = "delta", risk_aversion: Optional[float] = None) -> Dict[str, Any]:
    """One sold call hedged by `rule` ("delta", "stop_loss", "band" with a risk aversion per $1 on one share)."""
    if rule == "band" and risk_aversion is None:
        raise ValueError("the band needs a risk aversion")
    return _ask(_core.hedge_simulate_json, {
        "spot": float(spot), "strike": float(strike), "years": float(years), "rate": float(rate), "drift": float(drift), "implied": float(implied),
        "realised": float(realised), "cost": float(cost), "steps": int(steps), "paths": int(paths), "seed": int(seed),
        "rule": {"band": float(risk_aversion)} if rule == "band" else rule})


def skew_delta(delta: float, vega_point: float, slope: float) -> float:
    """Delta with the slope of the smile. `vega_point` per volatility point, as `options.greeks` gives it; `slope` per $1."""
    return _core.hedge_skew_delta(float(delta), 100.0 * float(vega_point), float(slope))


def insurance(value: float, beta: float, index: float, floor: float, years: float, rate: float, index_yield: float = 0.0,
              portfolio_yield: float = 0.0, multiplier: float = 100.0) -> Dict[str, float]:
    """strike and contracts of index puts that hold `value` above `floor` (Hull 16.1)."""
    return _ask(_core.hedge_insurance_json, {
        "value": float(value), "beta": float(beta), "index": float(index), "floor": float(floor), "years": float(years), "rate": float(rate),
        "index_yield": float(index_yield), "portfolio_yield": float(portfolio_yield), "multiplier": float(multiplier)})


def ruin_floor(strike: float, rate: float, years: float, spread: float, recovery: float = 0.4) -> float:
    return _core.option_ruin_floor(float(strike), float(rate), float(years), float(spread), float(recovery))


def split(start: Contract, spot: float, sigma: float, days: float, units: float, marks: Optional[Tuple[float, float]] = None) -> Dict[str, Any]:
    """delta, gamma, vega, theta, unexplained, actual; `exact` (time, price, volatility) and `quotes`; `large`; greeks at the start."""
    return _ask(_core.attribution_split_json, {
        "start": start.to_dict(), "spot": float(spot), "sigma": float(sigma), "days": float(days), "units": float(units),
        "from": float(marks[0]) if marks else None, "to": float(marks[1]) if marks else None})


def tail_fit(spot: float, puts: Sequence[Tuple[float, float]]) -> Dict[str, Any]:
    """alpha, miss, at_the_edge from (strike, price) of the last usable puts."""
    return json.loads(_core.vol_tail_fit_json(float(spot), [(float(k), float(p)) for k, p in puts]))


def tail_ratio(spot: float, quoted: float, far: float, alpha: float) -> float:
    return _core.vol_tail_ratio(float(spot), float(quoted), float(far), float(alpha))


__all__ = ["advise", "insurance", "ruin_floor", "simulate", "skew_delta", "split", "tail_fit", "tail_ratio"]
