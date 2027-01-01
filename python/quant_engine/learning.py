"""The reward of a decision and the exact optimum of a small hedging problem (`src/rl/`)."""

from __future__ import annotations

import json
from typing import Any, Dict, Mapping, Sequence

from quant_engine import _core


def rewards(changes: Sequence[float], costs: Sequence[float], equity: float, risk_aversion: float = 10.0) -> Dict[str, Any]:
    """Change after cost, less (γ/2)·change² with γ = risk_aversion/equity, for each step; and the totals."""
    return json.loads(_core.rl_rewards_json(json.dumps({"changes": [float(x) for x in changes], "costs": [float(x) for x in costs],
                                                        "equity": float(equity), "risk_aversion": float(risk_aversion)}, allow_nan=False)))


def hedge_yardstick(world: Mapping[str, Any]) -> Dict[str, float]:
    """Expected score of no hedge, the full delta, the band, and the best there is, for one sold call."""
    return json.loads(_core.rl_hedge_yardstick_json(json.dumps(dict(world), allow_nan=False)))


def hedge_band(spot: float, gamma: float, cost: float, risk_aversion: float, rate: float = 0.0, years: float = 0.0) -> float:
    return _core.rl_hedge_band(float(spot), float(gamma), float(cost), float(risk_aversion), float(rate), float(years))


__all__ = ["hedge_band", "hedge_yardstick", "rewards"]
