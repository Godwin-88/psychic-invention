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
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple, Union

from quant_engine import _core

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


__all__ = [
    "bin_of",
    "calibrate",
    "calibration_metrics",
    "combine",
    "promotion",
    "purged_kfold",
    "sharpe",
    "skill_posterior",
    "skill_update",
]
