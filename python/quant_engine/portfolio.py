"""The whole book at once, with its proof (`src/risk/portfolio.rs`), and what moves the names together (`src/risk/factors.rs`).

Every function raises ValueError when there is no proven answer. Whoever calls it opens nothing then."""

from __future__ import annotations

import json
from typing import Any, Dict, List, Mapping, Optional, Sequence

from quant_engine._native import _core


def _ask(call, request: Mapping[str, Any]) -> Dict[str, Any]:
    return json.loads(call(json.dumps({k: v for k, v in request.items() if v is not None}, allow_nan=False)))


def _table(x) -> List[List[float]]:
    return [[float(v) for v in row] for row in x]


def book(assets: Sequence[Mapping[str, Any]], covariance, kelly: float = 0.5, gross: Optional[float] = None, var_limit: Optional[float] = None,
         z: float = 2.326, exposures: Sequence[Mapping[str, Any]] = (), groups: Sequence[Mapping[str, Any]] = ()) -> Dict[str, Any]:
    """Weights that maximise mᵀw − ½(1/f)·wᵀΣw − cᵀ|w − w⁰| under every limit.

    assets: name, mean, cost, holding, cap, short, open, locked, lot. Mean, covariance and cost belong to the same period.
    The answer has weights, trades, value, the price of each limit, and the proof. `status` "restored": the holdings broke a
    limit, and the trades only mend that."""
    return _ask(_core.portfolio_book_json, {"assets": [dict(a) for a in assets], "covariance": _table(covariance), "kelly": kelly, "gross": gross,
                                            "var_limit": var_limit, "z": z, "exposures": [{**e, "coef": [float(x) for x in e["coef"]]} for e in exposures], "groups": [dict(g) for g in groups]})


def growth(returns, probabilities: Sequence[float], caps: Sequence[float], gross: Optional[float] = None, kelly: float = 0.5) -> Dict[str, Any]:
    """Stakes that maximise Σπⱼ·ln(1 + wᵀRⱼ), times the Kelly fraction. returns[scenario][name], per dollar at risk, after costs."""
    return _ask(_core.portfolio_growth_json, {"returns": _table(returns), "probabilities": [float(p) for p in probabilities],
                                              "caps": [float(c) for c in caps], "gross": gross, "kelly": kelly})


def covariance(returns, vols: Optional[Sequence[float]] = None, scale: float = 1.0) -> List[List[float]]:
    """Ledoit and Wolf's (2004) matrix of returns[name][day], joined by date, moved to the volatilities `vols`, times scale².
    The period is that of `vols` (of the returns without them)."""
    return _core.portfolio_covariance(_table(returns), None if vols is None else [float(v) for v in vols], float(scale))[0]


def equal_risk(covariance) -> List[float]:
    return _core.portfolio_equal_risk(_table(covariance))


def least_risk(covariance, cap: Optional[float] = None) -> Dict[str, Any]:
    """Fully invested, long only, least variance."""
    n = len(covariance)
    return book([{"name": str(i), "cap": cap} for i in range(n)], covariance, kelly=1.0,
                exposures=[{"name": "invested", "coef": [1.0] * n, "lower": 1.0, "upper": 1.0}])


def best_ratio(covariance, excess: Sequence[float]) -> List[float]:
    """Long-only weights with the highest ratio of excess return to risk: minimise yᵀΣy with excessᵀy = 1, w = y/Σy."""
    top = max(float(x) for x in excess)
    if not top > 0:
        raise ValueError("no asset earns more than cash")
    n = len(covariance)
    y = book([{"name": str(i)} for i in range(n)], covariance, kelly=1.0,
             exposures=[{"name": "excess", "coef": [float(x) / top for x in excess], "lower": 1.0, "upper": 1.0}])["weights"]
    return [v / sum(y) for v in y]


def components(series) -> Dict[str, Any]:
    """Principal components of series[name][day]: loadings[k][name], variances, scores[k][day]."""
    return json.loads(_core.factors_pca_json(_table(series)))


def exposures(returns, market: Sequence[float], funds=(), sector: Sequence[Optional[int]] = (), styles=()) -> Dict[str, Any]:
    """Market and sector slopes, moved a third towards 1, and ranked styles. returns[name][day], joined by date."""
    return _ask(_core.factors_exposures_json, {"returns": _table(returns), "market": [float(x) for x in market], "funds": _table(funds), "sector": list(sector), "styles": [list(s) for s in styles]})


def causes(weights: Sequence[float], covariance, loads, factor_covariance) -> Dict[str, Any]:
    """Share of the variance by factor (the last one: own risk) and by name, and the number of separate bets."""
    return _ask(_core.factors_causes_json, {"weights": [float(w) for w in weights], "covariance": _table(covariance), "loads": _table(loads), "factor_covariance": _table(factor_covariance)})


def goals(fraction: float, target: float, floor: float, sharpe: Optional[float] = None, years: Optional[float] = None) -> Dict[str, Any]:
    """Chance of reaching `target` before `floor`, and of ever falling to it, at this fraction of Kelly; and with half the edge."""
    return _ask(_core.risk_goals_json, {"fraction": fraction, "target": target, "floor": floor, "sharpe": sharpe, "years": years})


__all__ = ["best_ratio", "book", "causes", "components", "covariance", "equal_risk", "exposures", "goals", "growth", "least_risk", "net_forecast"]


def matched(last, new, variances: Sequence[float]) -> Dict[str, Any]:
    """Which factor of the last fit each component of a new one continues, and its sign; loadings over the same names."""
    return json.loads(_core.factors_matched_json(_table(last), _table(new), [float(v) for v in variances]))


def relative(own: float, market: float, beta: float, sector: Optional[float] = None, gamma: Optional[float] = None, beta_sector: Optional[float] = None) -> float:
    """A return less what market and sector explain: r - beta*m - gamma*(s - beta_sector*m)."""
    return _core.factors_relative(float(own), float(market), float(beta), sector, gamma, beta_sector)


def offsets(weight: Sequence[float], beta: Sequence[float], sector: Sequence[Optional[int]], gamma: Sequence[Optional[float]], beta_sector: Sequence[float]):
    """(weight in SPY, weights in the sector funds) that take market and sector out of a book."""
    return _core.factors_offsets([float(x) for x in weight], [float(x) for x in beta], list(sector), list(gamma), [float(x) for x in beta_sector])


def reversion(moves: Sequence[float], days: int = 21, half_life: float = 21.0, seed: int = 0) -> Dict[str, Any]:
    """Does a price turn back? Judged against random walks of the same length and the same calm and wild days."""
    return json.loads(_core.risk_reversion_json(json.dumps({"moves": [float(x) for x in moves], "days": days, "half_life": half_life, "seed": seed})))


def concentration(names: Sequence[str], links, risk: Sequence[float], shock: Optional[Sequence[float]] = None, passed_on: float = 0.5, starts: int = 20, seed: int = 0) -> Dict[str, Any]:
    """Groups of linked companies, the one that carries most of the book's risk, and how a shock would spread."""
    return json.loads(_core.graph_concentration_json(json.dumps({"names": list(names), "links": [list(x) for x in links], "risk": [float(x) for x in risk],
                                                                 "shock": None if shock is None else [float(x) for x in shock], "passed_on": passed_on, "starts": starts, "seed": seed})))


def neighbours(links, value: Sequence[Optional[float]]) -> List[Optional[float]]:
    """Weighted mean of a figure over the neighbours of each node; None without a known one."""
    return _core.graph_neighbours([tuple(x) for x in links], list(value))


def random_links(nodes: int, links, seed: int) -> List[tuple]:
    """As many links from each node, to nodes drawn at random: the control for `neighbours`."""
    return _core.graph_random_links(int(nodes), [tuple(x) for x in links], int(seed))


def net_forecast(net, weeks) -> List[float]:
    """Forecast of a graph network from its exported weights, one for each node (`src/graph/net.rs`). `weeks`: up to 12 pictures,
    the oldest first, each with `inputs` of every node and `links` {type: [(to, from, weight)]}."""
    return _core.graph_net_json(json.dumps({"net": dict(net), "weeks": [dict(w) for w in weeks]}, allow_nan=False))
