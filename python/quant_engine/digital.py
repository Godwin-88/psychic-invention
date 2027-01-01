"""Event contracts: price with skew, volatility of the next minutes, what resolved markets prove, and the stake.

Computed in Rust (`src/digital.rs`); sources stand there. A contract pays 1 if the price is above (up) or not above (down) the
strike at the close. Time in seconds of a market that never closes, volatility per year of 365 days as a fraction.
"""

from __future__ import annotations

import json
from typing import Any, Dict, Iterable, Mapping, Optional, Sequence

from quant_engine._native import _core

SECONDS_PER_YEAR = 31_536_000.0


def value(spot: float, strike: float, seconds: float, sigma: float, up: bool = True, rate: float = 0.0, dividend: float = 0.0, slope: float = 0.0) -> float:
    return _core.digital_value(float(spot), float(strike), float(seconds) / SECONDS_PER_YEAR, float(sigma), float(rate), float(dividend), float(slope), bool(up))


def deviations(spot: float, strike: float, seconds: float, sigma: float) -> float:
    """Distance of the price from the strike in standard deviations of the time left."""
    return _core.digital_deviations(float(spot), float(strike), float(seconds) / SECONDS_PER_YEAR, float(sigma))


def pair_profit(up_paid: float, down_paid: float, rate: float = 0.0, seconds: float = 0.0) -> float:
    """Riskless profit of one up and one down contract bought together, after costs; below 0 there is none."""
    return _core.digital_pair_profit(float(up_paid), float(down_paid), float(rate), float(seconds) / SECONDS_PER_YEAR)


def not_behind(bets: int, chance: float, price: float) -> float:
    """Chance that equal bets are not behind at the end: exact."""
    return _core.digital_not_behind(int(bets), float(chance), float(price))


def volatility(prices: Sequence[float], seconds: float, every: int) -> Dict[str, Any]:
    """sigma, error, returns of prices at equal steps of `seconds`; each return spans `every` steps."""
    return json.loads(_core.digital_volatility_json(json.dumps({"prices": [float(p) for p in prices], "seconds": float(seconds), "every": int(every)}, allow_nan=False)))


def record(rows: Iterable[Mapping[str, Any]]) -> Dict[str, Any]:
    """Rows {window, fair, up, paid?, bought_up?, edge?} → windows, bets, wins, expected_wins, mean, luck, band, buckets."""
    return json.loads(_core.digital_record_json(json.dumps(list(rows), allow_nan=False)))


def stake(ask: float, cost: float, fair: float, band: float, equity: float, left: float, deviations: float, held: float = 0.0, window_held: float = 0.0,
          contract_limit: float = 0.0025, window_limit: float = 0.01, kelly_fraction: float = 0.25) -> Dict[str, Any]:
    """contracts, stake, edge, sure_edge, kelly and the reason."""
    return json.loads(_core.digital_stake_json(json.dumps({k: float(v) for k, v in locals().items()}, allow_nan=False)))


__all__ = ["SECONDS_PER_YEAR", "deviations", "not_behind", "pair_profit", "record", "stake", "value", "volatility"]
