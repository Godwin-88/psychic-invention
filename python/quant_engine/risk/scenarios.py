"""Other histories that could have happened, and how fat the tails are (`src/risk/{scenarios,tails}.rs`)."""

from __future__ import annotations

import json
from typing import Any, Dict, List, Mapping, Optional, Sequence

from quant_engine._native import _core

MEAN_BLOCK, PATHS = 63.0, 1000


def _dump(x: Any) -> str:
    return json.dumps(x, allow_nan=False)


def _floats(xs: Sequence[float]) -> List[float]:
    return [float(x) for x in xs]


def days(n: int, length: int, path: int, seed: int = 0, mean_block: float = MEAN_BLOCK) -> List[int]:
    """Days of history number `path`, to be used for every asset alike."""
    return _core.scenario_days(int(n), int(length), float(mean_block), int(seed), int(path))


def fits(assets: Sequence[Sequence[float]], paths: int = 200, seed: int = 0, mean_block: float = MEAN_BLOCK) -> List[Dict[str, Any]]:
    """For each asset: do its re-drawn histories look like the real one? `accepted` is the answer."""
    return json.loads(_core.scenario_fit_json(_dump({"assets": [_floats(a) for a in assets], "paths": int(paths), "mean_block": float(mean_block), "seed": int(seed)})))


def luck(returns: Sequence[float], periods_per_year: float, weights: Optional[Sequence[Sequence[float]]] = None,
         assets: Optional[Sequence[Sequence[float]]] = None, paths: int = PATHS, seed: int = 0, mean_block: float = MEAN_BLOCK) -> Dict[str, Any]:
    """5-95% band of the curve and the p-value of the Sharpe ratio for the same trades without skill."""
    return json.loads(_core.scenario_luck_json(_dump({
        "returns": _floats(returns), "periods_per_year": float(periods_per_year), "weights": [_floats(w) for w in weights or []],
        "assets": [_floats(a) for a in assets or []], "paths": int(paths), "seed": int(seed), "mean_block": float(mean_block)})))


def loss_plan(returns: Sequence[float], periods_per_year: float, years: Sequence[float] = (1, 3, 10), paths: int = PATHS, seed: int = 0,
              mean_block: float = MEAN_BLOCK) -> List[Dict[str, float]]:
    """Median and 90% point of the worst loss and of the longest time under water, for each horizon."""
    return json.loads(_core.scenario_loss_plan_json(_dump({
        "returns": _floats(returns), "periods_per_year": float(periods_per_year), "years": _floats(years), "paths": int(paths), "seed": int(seed),
        "mean_block": float(mean_block)})))


def tails(returns: Sequence[float]) -> Dict[str, Any]:
    """Tail index, share of the largest day in the fourth moment, ES over VaR, results without the best and worst days."""
    return json.loads(_core.tail_panel_json(_floats(returns)))


__all__ = ["days", "fits", "loss_plan", "luck", "tails"]
