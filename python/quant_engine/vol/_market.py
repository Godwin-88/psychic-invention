"""Volatility: what comes, what options imply, and the surface. Computed in Rust (`src/vol/`).

Volatilities are annual (252 sessions) and decimal, times are in years of 365 days, horizons in sessions.
Every function raises ValueError with the reason when there is no answer; none falls back to a default.
"""

from __future__ import annotations

import json
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

from quant_engine._native import _core

Bar = Tuple[float, float, float, float]  # open, high, low, close, adjusted alike


def _dump(x: Any) -> str:
    return json.dumps(x, allow_nan=False)


def forecast(bars: Sequence[Bar], horizon: int, implied: Sequence[Optional[float]] = (), events: Sequence[bool] = (),
             history: bool = False, closes_only: bool = False) -> Dict[str, Any]:
    """Volatility of the next `horizon` sessions: `vol` for pricing and sizing, `vol_risk` for limits, with its bands,
    method, score and (on request) every forecast of the past as it would have been made. `closes_only` with
    `history` is the fading average alone, the measure the others must beat."""
    return json.loads(_core.vol_forecast_json(_dump({
        "bars": [[float(x) for x in b] for b in bars], "horizon": int(horizon),
        "implied": [None if v is None else float(v) for v in implied], "events": [bool(e) for e in events], "history": history,
        "closes_only": closes_only})))


def cone(returns: Sequence[float], sessions: int) -> Optional[List[float]]:
    """(smallest, 25%, 50%, 75%, largest) volatility over windows of that length; None if the series is too short."""
    return _core.vol_cone([float(r) for r in returns], int(sessions))


def event(near_vol: float, near: float, far_vol: float, far: float) -> Dict[str, Optional[float]]:
    """What two expiries after an event say of it. `sd` and `move` are None when no event is priced."""
    between, sd, move = _core.vol_event(float(near_vol), float(near), float(far_vol), float(far))
    return {"between": between, "sd": sd, "move": move}


def index(expiries: Sequence[Mapping[str, Any]], tau: float) -> float:
    """Implied volatility over `tau` years by the VIX rule. Each expiry: tau, rate, forward and quotes
    [{strike, call: (bid, ask), put: (bid, ask)}], with 0 for no bid."""
    return _core.vol_index_json(_dump({"expiries": list(expiries), "tau": float(tau)}))


def surface(expiries: Sequence[Mapping[str, Any]]) -> Dict[str, Any]:
    """One surface without arbitrage from expiries {tau, forward, points: [(strike, volatility)]}."""
    return json.loads(_core.vol_surface_json(_dump(list(expiries))))


def at(fitted: Mapping[str, Any], points: Sequence[Tuple[float, float]]) -> List[Optional[float]]:
    """Volatility of a surface at each (ln(strike/forward), years); None beyond its last expiry."""
    return _core.vol_surface_at_json(_dump(fitted), [(float(k), float(t)) for k, t in points])


__all__ = ["at", "cone", "event", "forecast", "index", "surface"]
