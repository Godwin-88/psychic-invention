"""
Alpha layer: forecast combination, source skill, calibrated confidence and
strategy promotion. Every number comes from the Rust core
(`quant_engine._core.alpha_*_json`); this module gives typed inputs and plain
dict outputs, and every request is JSON-ready so it can be stored and replayed.

    from quant_engine import alpha
    alpha.combine([("quant", 0.6, 0.05), ("kg", -0.2, 0.03)])
    state = alpha.skill_update(None, [(0.4, 0.012), (-0.2, -0.004)], half_life=60)
    alpha.skill_posterior(state, prior_ic=0.0, prior_n=50)
    alpha.calibrate(buckets, scores=[0.3])           # → win probabilities
    alpha.promotion({"strategy": "momentum", "current": "paper", "requested": "live",
                     "returns": [...], "n_trials": 40})

Theory and references are in the Rust doc comments (src/alpha/*.rs): Bates &
Granger (1969), Grinold & Kahn ch. 6 and 10, Downey *Think Bayes* ch. 4–5,
Murphy (1973), Bailey & López de Prado (2012, 2014), López de Prado *AFML*
ch. 7 and 14, Sutton & Barto §2.5.
"""

from __future__ import annotations

import json
import math
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple, Union

from quant_engine._native import _core

Component = Union[Tuple[str, float, float], Mapping[str, Any]]


def _call(fn, payload: Mapping[str, Any]) -> Any:
    return json.loads(fn(json.dumps(payload, allow_nan=True)))


def combine(components: Iterable[Component]) -> Dict[str, Any]:
    """Skill-weighted combination of (source, score, weight) forecasts."""
    comps = []
    for c in components:
        if isinstance(c, Mapping):
            comps.append(
                {
                    "source": str(c["source"]),
                    "score": float(c["score"]),
                    "weight": float(c["weight"]),
                }
            )
        else:
            s, z, w = c
            comps.append({"source": str(s), "score": float(z), "weight": float(w)})
    return _call(_core.alpha_combine_json, {"components": comps})


def skill_update(
    state: Optional[Mapping[str, Any]],
    observations: Sequence[Tuple[float, float]],
    half_life: float,
) -> Dict[str, Any]:
    """Fold (score, forward return) observations into a source's skill state."""
    return _call(
        _core.alpha_skill_update_json,
        {
            "state": dict(state or {}),
            "observations": [[float(x), float(y)] for x, y in observations],
            "half_life": float(half_life),
        },
    )


def skill_posterior(
    state: Optional[Mapping[str, Any]], prior_ic: float, prior_n: float
) -> Dict[str, Any]:
    """IC estimate shrunk toward the prior; `weight` = max(IC_post, 0)."""
    return _call(
        _core.alpha_skill_posterior_json,
        {
            "state": dict(state or {}),
            "prior_ic": float(prior_ic),
            "prior_n": float(prior_n),
        },
    )


def calibrate(
    buckets: Sequence[Mapping[str, float]],
    scores: Sequence[float] = (),
    **params: float,
) -> Dict[str, Any]:
    """Calibrated win-probability curve and P(win) for each score.

    `buckets[k]` = {"wins", "n"} for |score| bin k; params: payoff_odds,
    max_win_prob, prior_n, n_bins, p_cap.
    """
    return _call(
        _core.alpha_calibrate_json,
        {
            "buckets": [dict(b) for b in buckets],
            "scores": [float(s) for s in scores],
            "params": params,
        },
    )


def bin_of(score: float, n_bins: int = 5) -> Optional[int]:
    return _core.alpha_bin_of(float(score), int(n_bins))


def calibration_metrics(
    probs: Sequence[float], outcomes: Sequence[bool], n_bins: int = 10
) -> Dict[str, Any]:
    """Brier score, Murphy decomposition, ECE and reliability table."""
    return _call(
        _core.alpha_calibration_metrics_json,
        {
            "probs": [float(p) for p in probs],
            "outcomes": [bool(o) for o in outcomes],
            "n_bins": int(n_bins),
        },
    )


def sharpe(
    returns: Sequence[float],
    n_trials: int = 1,
    var_trials: Optional[float] = None,
    confidence: float = 0.95,
) -> Dict[str, Any]:
    """Sharpe stats, PSR(0), deflated Sharpe and minimum track record length."""
    return _call(
        _core.alpha_sharpe_json,
        {
            "returns": [float(r) for r in returns],
            "n_trials": int(n_trials),
            "var_trials": var_trials,
            "confidence": float(confidence),
        },
    )


def record(returns: Sequence[float], periods_per_year: float) -> Dict[str, Any]:
    """Performance with its error: Sharpe ratio at the true sampling frequency, hit rate, runs, drawdown depth and length."""
    return _call(_core.alpha_record_json, {"returns": [float(r) for r in returns], "periods_per_year": float(periods_per_year)})


def search(variants: Sequence[Mapping[str, Any]], periods_per_year: float, **more: Any) -> Dict[str, Any]:
    """Judge a finished search: what luck gives, overfitting on many paths, the middle of the good region."""
    return _call(_core.alpha_search_json, {"variants": [{"params": [float(x) for x in v.get("params", ())], "returns": [float(x) for x in v["returns"]]}
                                                        for v in variants], "periods_per_year": float(periods_per_year), **more})


def search_allowed(trials: int, years: float, target: Optional[float] = None, params: int = 0, independent: float = 0.0) -> Dict[str, Any]:
    """Before a search starts: `refused` lists why it may not."""
    return _call(_core.alpha_search_allowed_json, {"trials": int(trials), "years": float(years), "target": target, "params": int(params),
                                                   "independent": float(independent)})


def purged_kfold(
    n: int, k: int, label_horizon: int = 0, embargo_pct: float = 0.0
) -> List[Dict[str, List[int]]]:
    return _call(
        _core.alpha_purged_kfold_json,
        {
            "n": int(n),
            "k": int(k),
            "label_horizon": int(label_horizon),
            "embargo_pct": float(embargo_pct),
        },
    )


def promotion(request: Mapping[str, Any]) -> Dict[str, Any]:
    """Decide a shadow → paper → live promotion. Demotion is always approved."""
    return _call(_core.alpha_promotion_json, dict(request))


def rare_loss(returns: Sequence[float]) -> Dict[str, Any]:
    """Whether a record has rare large losses, the loss it has not had yet, and its
    mean profit with the loss tail fitted (None: no mean, or no fit)."""
    return _call(_core.alpha_rare_loss_json, {"returns": [float(x) for x in returns]})


def _num(x: Optional[float]) -> Optional[float]:
    """A finite float, or None: JSON has no NaN, and the engine refuses a missing number."""
    x = None if x is None else float(x)
    return x if x is not None and math.isfinite(x) else None


def evidence(
    observations: Sequence[Mapping[str, Any]], as_of: int, half_life: float, horizon: int
) -> Dict[str, Any]:
    """What scored forecasts are worth once overlap and correlation are counted.

    Each observation has session (trading-session number), ticker, x (score), y
    (forward return) and optionally sigma (volatility over the horizon). Returns
    `information` (IC) and `timing` (edge per unit of volatility, drift removed),
    each with estimate, n_eff, n_obs, n_sessions and rho.
    """
    return _call(
        _core.alpha_evidence_json,
        {
            "observations": [dict(o) for o in observations],
            "as_of": int(as_of),
            "half_life": float(half_life),
            "horizon": int(horizon),
        },
    )


def skill_weight(
    ic: float, n: float, prior_ic: float = 0.0, prior_n: float = 625.0, min_prob: float = 0.95
) -> Dict[str, Any]:
    """Posterior IC, P(IC > 0) and the weight: 0 until P(IC > 0) >= `min_prob`."""
    return _call(
        _core.alpha_skill_weight_json,
        {
            "ic": float(ic),
            "n": float(n),
            "prior_ic": float(prior_ic),
            "prior_n": float(prior_n),
            "min_prob": float(min_prob),
        },
    )


def edge(
    n: float,
    z_bar: float,
    sigma: Optional[float],
    cost: Optional[float],
    tau: float,
    kelly_multiplier: float = 0.5,
    risk_weight: Optional[float] = None,
) -> Dict[str, Any]:
    """Confidence, expected net edge and Kelly fraction of equity. Missing input: no bet."""
    return _call(
        _core.alpha_edge_json,
        {
            "n": _num(n),
            "z_bar": _num(z_bar),
            "sigma": _num(sigma),
            "cost": _num(cost),
            "tau": float(tau),
            "kelly_multiplier": float(kelly_multiplier),
            "risk_weight": None if risk_weight is None else float(risk_weight),
        }
    )


def weigh(sources: Iterable[Mapping[str, Any]], correlation: Optional[Sequence[Sequence[float]]] = None, shared_days: float = 0.0,
          weights: Optional[Sequence[float]] = None) -> Dict[str, Any]:
    """Weights of proven sources (source, z, ic, n) and what their combination is worth: edge in standard deviations of the
    outcome and P(win). Sources with ic 0 are left out; without one there is no edge. With `weights`
    the edge at those, and nothing is left out but a weight of 0."""
    return _call(_core.alpha_weigh_json, {"sources": [dict(s) for s in sources], "correlation": correlation, "shared_days": float(shared_days), "weights": None if weights is None else [float(w) for w in weights]})


__all__ = [
    "weigh",
    "bin_of",
    "calibrate",
    "edge",
    "evidence",
    "skill_weight",
    "calibration_metrics",
    "combine",
    "promotion",
    "rare_loss",
    "purged_kfold",
    "record",
    "search",
    "search_allowed",
    "sharpe",
    "skill_posterior",
    "skill_update",
]


def remainder(observations: Sequence[Mapping[str, Any]], controls: Sequence[Sequence[float]], as_of: int, half_life: float, horizon: int) -> Dict[str, Any]:
    """Skill of what `controls` (one row for each observation) leave of a source's scores."""
    return _call(_core.alpha_remainder_json, {"observations": [dict(o) for o in observations], "controls": [[float(v) for v in r] for r in controls],
                                              "as_of": int(as_of), "half_life": float(half_life), "horizon": int(horizon)})


def alike(a: Sequence[float], b: Sequence[float]) -> Optional[Tuple[float, float, float]]:
    """(correlation, lower, upper 95% limit); None under 60 pairs or for a series that never moves."""
    return _core.alpha_alike([float(x) for x in a], [float(x) for x in b])


def breadth(names: float, rho: float, horizon: float) -> float:
    """Independent results a year: (252/h)·m/(1 + (m − 1)ρ)."""
    return _core.alpha_breadth(float(names), float(rho), float(horizon))


def needed(ic: float, prior_n: float, level: float) -> Optional[float]:
    """Independent results before a skill of `ic` is believed with probability `level`; None for a skill of 0 or less."""
    return _core.alpha_needed(float(ic), float(prior_n), float(level))


def sessions_until(needed: float, rate: float, half_life: float) -> Optional[float]:
    """Sessions from the start of a record until it is worth `needed` independent results, when each session brings `rate` of them and
    evidence halves every `half_life` sessions; None when it never is."""
    return _core.alpha_sessions_until(float(needed), float(rate), float(half_life))


def point_card(forecast: Sequence[float], outcome: Sequence[float], horizon: int, level: bool = False) -> Dict[str, Any]:
    """Bias, slope, loss against the simplest answers, and the faults found, of a forecast of a value."""
    return _call(_core.alpha_point_card_json, {"forecast": [float(x) for x in forecast], "outcome": [float(x) for x in outcome], "horizon": int(horizon), "level": bool(level)})


def share_card(shares: Sequence[float], horizon: int) -> Dict[str, Any]:
    """The same for a forecast of a distribution: `shares` are F(y), where each outcome fell in it."""
    return _call(_core.alpha_share_card_json, {"shares": [float(x) for x in shares], "horizon": int(horizon)})


def compare_losses(first: Sequence[float], second: Sequence[float], horizon: int) -> Optional[Dict[str, float]]:
    """Diebold-Mariano with the small-sample factor; below 0 the first is better."""
    return json.loads(_core.alpha_compare_losses_json([float(x) for x in first], [float(x) for x in second], int(horizon)))


def direction(called: Sequence[bool], came: Sequence[bool]) -> Dict[str, Any]:
    """A source's calls of up and down against always up, the same as last time and the base rate."""
    return _call(_core.alpha_direction_json, {"called": [bool(x) for x in called], "came": [bool(x) for x in came]})


def run_chance(trials: int, run: int, chance: float) -> float:
    """Chance of at least one run of `run` or more successes in `trials` independent trials."""
    return _core.alpha_run_chance(int(trials), int(run), float(chance))


def model_card(request: Mapping[str, Any]) -> Dict[str, Any]:
    """May this model record forecasts? Judged on ordered folds against equal weights and linear regression."""
    return _call(_core.alpha_model_card_json, request)


def speed(scores: Sequence[Sequence[Optional[float]]], returns: Sequence[Sequence[Optional[float]]], cost: float, folds: int = 5) -> Dict[str, Any]:
    """Six ways to slow a signal down, and the one worth trading after costs."""
    return _call(_core.alpha_speed_json, {"scores": [[_num(x) for x in d] for d in scores], "returns": [[_num(x) for x in d] for d in returns], "cost": float(cost), "folds": int(folds)})


def surprise(hours: Sequence[Mapping[str, float]], weeks: float, prior_rate: float, prior_weeks: float = 1.0) -> Optional[Dict[str, Any]]:
    """Chance of so many articles or more; None under 8 weeks of the name's own record."""
    return _call(_core.alpha_surprise_json, {"hours": [dict(h) for h in hours], "weeks": float(weeks), "prior_rate": float(prior_rate), "prior_weeks": float(prior_weeks)})


def fit(rows: Sequence[Sequence[float]], y: Sequence[float]) -> List[float]:
    """Least squares: one coefficient for each column of `rows`."""
    return _core.alpha_fit([[float(v) for v in r] for r in rows], [float(v) for v in y])


def formula_inputs(text: str) -> Dict[str, int]:
    """Inputs of a formula and how many days back each is asked for. ValueError says why it is not computable."""
    return _core.formula_inputs(text)


def formula_value(text: str, inputs: Mapping[str, Sequence[float]]) -> float:
    """A formula's value now; each input is its history, oldest first. Unknown inputs are an error, never 0."""
    return _core.formula_value(text, {k: [float(x) for x in v] for k, v in inputs.items()})


def behaviour(returns, market: Sequence[float], funds, sector: Sequence[Optional[int]], start: int, vols=(), horizon: int = 5) -> List[Dict[str, Any]]:
    """Reversal, momentum and jump of each name from day `start` on, on returns less market and sector; `returns[name][day]`, None where not known."""
    return _call(_core.alpha_behaviour_json, {"returns": [[_num(x) for x in v] for v in returns], "market": [float(x) for x in market], "funds": [[float(x) for x in v] for v in funds],
                                              "sector": list(sector), "vols": [[_num(x) for x in v] for v in vols], "from": int(start), "horizon": int(horizon)})


def mean_correlation(series) -> float:
    """Mean correlation of all pairs of `series[name][day]`."""
    return _core.alpha_mean_correlation([[float(x) for x in v] for v in series])
