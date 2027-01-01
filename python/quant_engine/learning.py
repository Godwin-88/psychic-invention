"""The reward of a decision, the exact optimum of a small hedging problem, corrections to theory and their gates (`src/rl/`)."""

from __future__ import annotations

import json
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

from quant_engine._native import _core


def rewards(changes: Sequence[float], costs: Sequence[float], equity: float, risk_aversion: float = 10.0) -> Dict[str, Any]:
    """Change after cost, less (γ/2)·change² with γ = risk_aversion/equity, for each step; and the totals."""
    return json.loads(_core.rl_rewards_json(json.dumps({"changes": [float(x) for x in changes], "costs": [float(x) for x in costs],
                                                        "equity": float(equity), "risk_aversion": float(risk_aversion)}, allow_nan=False)))


def hedge_yardstick(world: Mapping[str, Any]) -> Dict[str, float]:
    """Expected score of no hedge, the full delta, the band, and the best there is, for one sold call."""
    return json.loads(_core.rl_hedge_yardstick_json(json.dumps(dict(world), allow_nan=False)))


def hedge_band(spot: float, gamma: float, cost: float, risk_aversion: float, rate: float = 0.0, years: float = 0.0) -> float:
    return _core.rl_hedge_band(float(spot), float(gamma), float(cost), float(risk_aversion), float(rate), float(years))


def hedge_scores(month: Mapping[str, Any], actions: Sequence[Mapping[str, float]], first: int, count: int) -> List[List[float]]:
    """Score of each correction (`width` .5 to 3, `centre` -.3 to .3; theory is 1 and 0) in each month from number `first` on."""
    return _core.rl_correct_hedge_json(json.dumps({"month": dict(month), "actions": [dict(a) for a in actions], "first": int(first), "count": int(count)}, allow_nan=False))


def order_scores(quote: Mapping[str, float], actions: Sequence[Mapping[str, float]], first: int, count: int) -> List[List[float]]:
    """Score, in half spreads, of each ladder (`first` 0 to .5, `moves` 2 to 4, `wait` 10 to 30 s; theory is 0, 4, 30)."""
    return _core.rl_correct_orders_json(json.dumps({"quote": dict(quote), "actions": [dict(a) for a in actions], "first": int(first), "count": int(count)}, allow_nan=False))


def gate(request: Mapping[str, Any]) -> Dict[str, Any]:
    """`request["gate"]`: simulator, replay, shadow, paper or live, with its evidence. → passed, reason, n, needed, gain, error, bound."""
    return json.loads(_core.rl_gate_json(json.dumps(dict(request), allow_nan=False)))


def replayed(rows: Sequence[Tuple[float, float]]) -> Dict[str, float]:
    """(reward, ratio) of each episode → plain and weighted estimate, and the number of episodes they are worth."""
    return json.loads(_core.rl_replayed_json([(float(r), float(w)) for r, w in rows]))


def act(rule: Mapping[str, Any], state: Mapping[str, Optional[float]]) -> Dict[str, Any]:
    """What a learned rule does in this state; theory when an input is missing or outside its training."""
    return json.loads(_core.rl_act_json(json.dumps({"rule": dict(rule), "state": dict(state)}, allow_nan=False)))


__all__ = ["act", "gate", "hedge_band", "hedge_scores", "hedge_yardstick", "order_scores", "replayed", "rewards"]
