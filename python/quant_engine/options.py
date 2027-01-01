"""One option contract: Greeks, implied volatility, quote tests, assignment, cost and profit.

Everything is computed in Rust (`src/option.rs`, `src/quotes.rs`, `src/risk/costs.rs`), with one tree, so
the same contract has the same delta wherever it is asked for. Units: delta per $1, gamma per $1², vega per
volatility point, rho per 1% rate, theta per calendar day. Times are in years of 365 days.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

from quant_engine._native import _core

Dividends = Sequence[Tuple[float, float]]  # (years from now, cash per share), sorted


@dataclass(frozen=True)
class Contract:
    spot: float
    strike: float
    tau: float
    rate: float
    right: str  # "call" or "put"
    sigma: float = 0.2  # not used by `implied_vol`
    dividend_yield: float = 0.0
    dividends: Dividends = ()
    american: bool = True

    def to_dict(self) -> Dict[str, Any]:
        return {
            "spot": float(self.spot), "strike": float(self.strike), "tau": float(self.tau), "rate": float(self.rate),
            "sigma": float(self.sigma), "right": self.right, "american": self.american,
            "dividend_yield": float(self.dividend_yield), "dividends": [[float(t), float(d)] for t, d in self.dividends],
        }


def _dump(x: Any) -> str:
    return json.dumps(x, allow_nan=False)  # NaN is an error here, not a price later


def greeks(contracts: Sequence[Contract]) -> List[Optional[Dict[str, float]]]:
    """price, delta, gamma, theta, vega, rho, early_exercise_premium; None where a contract cannot be priced."""
    return json.loads(_core.option_greeks_json(_dump([c.to_dict() for c in contracts])))


def implied_vol(contract: Contract, price: float) -> float:
    """The volatility that gives `price`; ValueError with the reason when none does."""
    return _core.option_implied_vol_json(_dump(contract.to_dict()), float(price))


def curve_rate(curve: Sequence[Tuple[float, float]], tau: float) -> float:
    """Continuous rate for `tau` years from a par curve [(years, percent)], sorted by term."""
    return _core.option_curve_rate([(float(t), float(y)) for t, y in curve], float(tau))


def assignment_dates(contract: Contract) -> List[float]:
    """Years from now of the ex-dates on which a short call may be exercised against its seller."""
    return json.loads(_core.option_assignment_json(_dump(contract.to_dict())))


def check_chain(chain: Mapping[str, Any]) -> Dict[str, Dict[str, Any]]:
    """`iv`, `iv_bid`, `iv_ask`, `greeks` and `problem` by symbol.

    `chain`: spot, spot_slack, lag_s (seconds between the quotes, 0 for one moment), american, dividend_yield and expiries, each with tau, rate, dividends and rows
    (symbol, strike, right, bid, ask).
    """
    return json.loads(_core.option_check_chain_json(_dump(chain)))


def profit_grid(legs: Sequence[Tuple[Contract, float, float]], spots: Sequence[float], days: Sequence[float]) -> List[List[float]]:
    """Profit by day (rows) and spot (columns). A leg is (contract, signed shares, premium per share)."""
    req = {"legs": [{"contract": c.to_dict(), "quantity": q, "premium": p} for c, q, p in legs], "spots": list(spots), "days": list(days)}
    return json.loads(_core.option_profit_grid_json(_dump(req)))


def cost(bid: float, ask: float, vega: float, sigma: float, sold: bool, hedge_cost: float = 0.0, hedge_every: float = 0.0,
         fee: float = 0.0, multiplier: float = 100.0) -> Dict[str, float]:
    """What a trade costs in dollars and in points of volatility; ValueError when it cannot be traded."""
    return json.loads(_core.risk_option_cost_json(_dump({"bid": bid, "ask": ask, "vega": vega, "sigma": sigma, "sold": sold,
                                                         "hedge_cost": hedge_cost, "hedge_every": hedge_every, "fee": fee, "multiplier": multiplier})))


def min_eigenvalue(matrix: Sequence[Sequence[float]]) -> float:
    """Below zero, no set of assets can have these correlations."""
    return _core.risk_min_eigenvalue([list(map(float, r)) for r in matrix])


def svj_call(S: float, K: float, T: float, r: float, q: float, v0: float, kappa: float, theta: float, xi: float, rho: float,
             jumps: float, alpha: float, delta: float) -> float:
    """Call price with stochastic volatility and jumps (Bates 1996), `jumps` a year of mean `alpha` and spread `delta` in log price."""
    return _core.price_svj_call(S, K, T, r, q, v0, kappa, theta, xi, rho, jumps, alpha, delta)


def svj_fit(smiles) -> dict:
    """The jump model fitted to [{tau, points: [(ln(K/F), volatility)]}]: {model: its parameters, error: a volatility}."""
    return json.loads(_core.svj_fit_json(json.dumps([{"tau": float(s["tau"]), "points": [[float(k), float(v)] for k, v in s["points"]]} for s in smiles], allow_nan=False)))


def view_price_of_risk(p_up: float, years: float, vol: float, r: float, q: float = 0.0):
    """(drift a year, market price of risk) that a probability of a rise over `years` implies."""
    return _core.view_risk_price(float(p_up), float(years), float(vol), float(r), float(q))


def view_worth(right: str, S: float, K: float, T: float, r: float, q: float, vol: float, price_of_risk: float) -> float:
    """Present value of the payoff to someone with this view; 0 gives the Black-Scholes price."""
    return _core.view_worth(right.upper().startswith("C"), float(S), float(K), float(T), float(r), float(q), float(vol), float(price_of_risk))


__all__ = ["Contract", "assignment_dates", "check_chain", "cost", "curve_rate", "greeks", "implied_vol", "min_eigenvalue", "profit_grid", "svj_call", "svj_fit", "view_price_of_risk", "view_worth"]
