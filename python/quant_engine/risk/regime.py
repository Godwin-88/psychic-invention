"""The state of the market: a hidden Markov model (`src/risk/hmm.rs`). Only the forward filter is offered,
so no caller can read a probability that later days have changed."""

from __future__ import annotations

import json
from typing import Any, Dict, List, Mapping, Optional, Sequence

from quant_engine._native import _core

Day = Sequence[Optional[float]]


def _dump(x: Any) -> str:
    return json.dumps(x, allow_nan=False)


def _data(days: Sequence[Day], laws: Sequence[str], states: int, floor: Sequence[float], **more: int) -> str:
    return _dump({"days": [list(d) for d in days], "laws": list(laws), "states": int(states), "floor": list(floor), **more})


def fit(days: Sequence[Day], laws: Sequence[str], states: int, floor: Sequence[float], seed: int = 1) -> Dict[str, Any]:
    """Model with its states in rising order of the first feature's scale. `laws`: "t5" or "normal"."""
    return json.loads(_core.regime_fit_json(_data(days, laws, states, floor, seed=seed)))


def choose(days: Sequence[Day], laws: Sequence[str], most: int, floor: Sequence[float], block: int = 252, seed: int = 1) -> Dict[str, Any]:
    """Number of states by the score on unseen blocks, never more than BIC allows."""
    return json.loads(_core.regime_states_json(_data(days, laws, most, floor, block=block, seed=seed)))


def filtered(model: Mapping[str, Any], days: Sequence[Day], yesterday: Optional[Sequence[float]] = None) -> List[List[float]]:
    """P(state) of each day from the days up to it."""
    return json.loads(_core.regime_filter_json(_dump({"model": dict(model), "days": [list(d) for d in days],
                                                      "yesterday": None if yesterday is None else list(yesterday)})))


__all__ = ["choose", "filtered", "fit"]
