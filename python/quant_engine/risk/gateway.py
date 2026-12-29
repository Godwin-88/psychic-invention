"""
Pre-trade risk gateway, position sizing and reconciliation.

The checks run in the Rust core (`quant_engine._core.risk_evaluate_json`);
this module gives them typed Python inputs and outputs. Every decision is a
pure function of its request, and `build_request` returns that request as
plain JSON-ready data, so a caller can store it and `evaluate_request` will
reproduce the decision exactly.

    from quant_engine.risk.gateway import (
        OrderProposal, PortfolioSnapshot, Quote, RiskLimits, equity, evaluate,
    )
    d = evaluate(OrderProposal(equity("AAPL"), "buy", 100),
                 PortfolioSnapshot(equity=1e6), {"AAPL": Quote(199.9, 200.1, ts)})
    d.approved, d.reason, d.checks

Design rules (enforced in Rust):
- Fail closed: missing, non-finite or stale prices reject the order.
- The kill switch blocks every new order.
- Loss breakers and exposure limits still allow orders that reduce risk;
  per-order checks (notional cap, collar, rate limit, stale quote, spread)
  apply to every order.
"""

from __future__ import annotations

import json
import math
from dataclasses import asdict, dataclass, field, fields
from datetime import date, datetime, timezone
from typing import Any, Dict, List, Literal, Mapping, Optional, Sequence, Tuple, Union

from quant_engine import _core

AssetClass = Literal["equity", "option", "crypto"]
Side = Literal["buy", "sell"]


def _epoch(t: Union[datetime, float, int]) -> float:
    if isinstance(t, (int, float)):
        return float(t)
    if t.tzinfo is None:
        t = t.replace(tzinfo=timezone.utc)
    return t.timestamp()


# ── Inputs ───────────────────────────────────────────────────────────────────


@dataclass(frozen=True)
class OptionSpec:
    underlying: str
    strike: float
    expiry: date
    right: Literal["call", "put"]

    def to_dict(self) -> dict:
        return {
            "underlying": self.underlying,
            "strike": float(self.strike),
            "expiry": self.expiry.isoformat(),
            "right": self.right,
        }


@dataclass(frozen=True)
class Instrument:
    symbol: str
    asset_class: AssetClass = "equity"
    multiplier: Optional[float] = None  # options default to 100
    option: Optional[OptionSpec] = None
    sector: Optional[str] = None

    @property
    def underlying(self) -> str:
        return self.option.underlying if self.option else self.symbol

    @property
    def contract_multiplier(self) -> float:
        if self.multiplier and self.multiplier > 0:
            return float(self.multiplier)
        return 100.0 if self.asset_class == "option" else 1.0

    def to_dict(self) -> dict:
        return {
            "symbol": self.symbol,
            "asset_class": self.asset_class,
            "multiplier": self.multiplier,
            "option": self.option.to_dict() if self.option else None,
            "sector": self.sector,
        }


def equity(symbol: str, sector: Optional[str] = None) -> Instrument:
    return Instrument(symbol=symbol, asset_class="equity", sector=sector)


def crypto(symbol: str, sector: Optional[str] = "crypto") -> Instrument:
    return Instrument(symbol=symbol, asset_class="crypto", sector=sector)


def option(
    symbol: str,
    underlying: str,
    strike: float,
    expiry: date,
    right: Literal["call", "put"],
    multiplier: float = 100.0,
    sector: Optional[str] = None,
) -> Instrument:
    return Instrument(
        symbol=symbol,
        asset_class="option",
        multiplier=multiplier,
        option=OptionSpec(underlying, strike, expiry, right),
        sector=sector,
    )


@dataclass(frozen=True)
class Quote:
    bid: float
    ask: float
    ts: Union[datetime, float]
    last: float = 0.0
    implied_vol: Optional[float] = None
    underlying_price: Optional[float] = None
    source: str = ""
    dividend_yield: Optional[float] = None  # continuous yield of the underlying

    @property
    def mid(self) -> float:
        if self.bid > 0 and self.ask > 0:
            return 0.5 * (self.bid + self.ask)
        return self.last

    def to_dict(self) -> dict:
        return {
            "bid": float(self.bid),
            "ask": float(self.ask),
            "last": float(self.last or 0.0),
            "ts": _epoch(self.ts),
            "implied_vol": self.implied_vol,
            "underlying_price": self.underlying_price,
            "dividend_yield": self.dividend_yield,
        }


@dataclass(frozen=True)
class OrderProposal:
    instrument: Instrument
    side: Side
    quantity: float
    order_type: Literal["market", "limit"] = "market"
    limit_price: Optional[float] = None
    source: str = "manual"

    @property
    def signed_qty(self) -> float:
        return self.quantity if self.side == "buy" else -self.quantity

    def to_dict(self) -> dict:
        return {
            "instrument": self.instrument.to_dict(),
            "side": self.side,
            "quantity": float(self.quantity),
            "order_type": self.order_type,
            "limit_price": self.limit_price,
            "source": self.source,
        }


@dataclass(frozen=True)
class Holding:
    instrument: Instrument
    quantity: float  # signed

    def to_dict(self) -> dict:
        return {
            "instrument": self.instrument.to_dict(),
            "quantity": float(self.quantity),
        }


@dataclass
class PortfolioSnapshot:
    equity: float
    holdings: Union[Mapping[str, Holding], Sequence[Holding]] = field(
        default_factory=dict
    )
    peak_equity: Optional[float] = None
    day_start_equity: Optional[float] = None
    recent_order_times: Sequence[Union[datetime, float]] = ()
    returns_history: Mapping[str, Sequence[float]] = field(default_factory=dict)
    kill_switch: bool = False
    kill_switch_reason: Optional[str] = None
    today: Optional[date] = None

    def holding_list(self) -> List[Holding]:
        h = self.holdings
        return list(h.values()) if isinstance(h, Mapping) else list(h)

    def to_dict(self) -> dict:
        return {
            "equity": float(self.equity),
            "holdings": [h.to_dict() for h in self.holding_list()],
            "peak_equity": self.peak_equity,
            "day_start_equity": self.day_start_equity,
            "recent_order_times": [_epoch(t) for t in self.recent_order_times],
            "returns_history": {
                k: [float(x) for x in v] for k, v in self.returns_history.items()
            },
            "kill_switch": bool(self.kill_switch),
            "kill_switch_reason": self.kill_switch_reason,
            "today": self.today.isoformat() if self.today else None,
        }


@dataclass
class RiskLimits:
    """Limits. Monetary limits in account currency; `*_pct` are fractions."""

    max_order_notional: float = 100_000.0
    max_position_notional: float = 250_000.0
    max_gross_exposure_pct: float = 2.0
    max_concentration_pct: float = 0.25
    max_sector_pct: Optional[float] = None
    max_orders_per_minute: int = 30
    price_collar_bps: float = 200.0
    max_spread_bps: float = 500.0
    max_quote_age_seconds: float = 60.0
    max_drawdown_pct: float = 0.10
    max_daily_loss_pct: float = 0.03
    var_limit_pct: float = 0.05
    var_confidence: float = 0.99
    max_abs_dollar_delta: float = 500_000.0
    max_abs_vega: float = 20_000.0
    max_abs_dollar_gamma: float = 50_000.0
    allow_short: bool = True
    allowed_asset_classes: List[AssetClass] = field(
        default_factory=lambda: ["equity", "option", "crypto"]
    )
    restricted_symbols: List[str] = field(default_factory=list)
    risk_free_rate: float = 0.04
    default_option_iv: float = 0.30
    fallback_daily_vol: float = 0.03

    def __post_init__(self) -> None:
        for f in fields(self):
            v = getattr(self, f.name)
            if f.name == "risk_free_rate" or isinstance(v, bool):
                continue
            if isinstance(v, (int, float)) and not v > 0:
                raise ValueError(f"RiskLimits.{f.name} must be > 0, got {v}")
        if not 0.5 < self.var_confidence < 1:
            raise ValueError("RiskLimits.var_confidence must be in (0.5, 1)")

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: Mapping[str, Any]) -> "RiskLimits":
        known = {f.name for f in fields(cls)}
        unknown = set(d) - known
        if unknown:
            raise ValueError(f"unknown risk limits: {sorted(unknown)}")
        return cls(**dict(d))


# ── Outputs ──────────────────────────────────────────────────────────────────


@dataclass(frozen=True)
class CheckResult:
    name: str
    passed: bool
    detail: str
    value: Optional[float] = None
    limit: Optional[float] = None

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass(frozen=True)
class RiskDecision:
    approved: bool
    reason: str
    checks: List[CheckResult]
    reference_price: Optional[float]
    order_notional: Optional[float]
    risk_reducing: bool

    @property
    def failures(self) -> List[CheckResult]:
        return [c for c in self.checks if not c.passed]

    def to_dict(self) -> dict:
        return {
            "approved": self.approved,
            "reason": self.reason,
            "reference_price": self.reference_price,
            "order_notional": self.order_notional,
            "risk_reducing": self.risk_reducing,
            "checks": [c.to_dict() for c in self.checks],
        }


# ── Engine calls ─────────────────────────────────────────────────────────────


def build_request(
    order: OrderProposal,
    portfolio: PortfolioSnapshot,
    quotes: Mapping[str, Quote],
    limits: Optional[RiskLimits] = None,
    now: Optional[Union[datetime, float]] = None,
) -> Dict[str, Any]:
    """The engine's complete input as JSON-ready data: store it to replay a decision."""
    return {
        "order": order.to_dict(),
        "portfolio": portfolio.to_dict(),
        "quotes": {s: q.to_dict() for s, q in quotes.items()},
        "limits": (limits or RiskLimits()).to_dict(),
        "now": _epoch(now if now is not None else datetime.now(timezone.utc)),
    }


def _decision(raw: Mapping[str, Any]) -> RiskDecision:
    return RiskDecision(
        approved=raw["approved"],
        reason=raw["reason"],
        checks=[CheckResult(**c) for c in raw["checks"]],
        reference_price=raw["reference_price"],
        order_notional=raw["order_notional"],
        risk_reducing=raw["risk_reducing"],
    )


def evaluate_request(request: Mapping[str, Any]) -> RiskDecision:
    """Evaluate a stored request (as built by `build_request`).

    A request the engine cannot read (e.g. a NaN quantity, which JSON cannot
    carry) is rejected, never raised past the caller: the gateway fails closed.
    """
    try:
        raw = _core.risk_evaluate_json(json.dumps(request, allow_nan=True))
    except (ValueError, TypeError) as exc:
        check = CheckResult("request_valid", False, str(exc))
        return RiskDecision(False, f"request_valid: {exc}", [check], None, None, False)
    return _decision(json.loads(raw))


def evaluate(
    order: OrderProposal,
    portfolio: PortfolioSnapshot,
    quotes: Mapping[str, Quote],
    limits: Optional[RiskLimits] = None,
    now: Optional[Union[datetime, float]] = None,
) -> RiskDecision:
    """Run every pre-trade check on one order."""
    return evaluate_request(build_request(order, portfolio, quotes, limits, now))


def default_limits() -> Dict[str, Any]:
    """The engine's built-in limits."""
    return json.loads(_core.risk_default_limits_json())


@dataclass(frozen=True)
class SizeResult:
    side: Optional[Side]
    kelly_fraction: float
    notional: float
    quantity: float
    reason: str


def size_position(
    score: float,
    nav: float,
    price: float,
    risk_weight: Optional[float] = None,
    *,
    payoff_odds: float = 1.5,
    kelly_multiplier: float = 0.5,
    max_fraction: float = 1.0,
    max_position_pct: float = 0.20,
    min_quantity: float = 1e-4,
    max_win_prob: float = 0.75,
    win_prob: Optional[float] = None,
) -> SizeResult:
    """Fractional-Kelly size for a signal score in [-1, 1].

    The score maps linearly from the breakeven win probability 1/(1+b) at 0
    (no bet) to `max_win_prob` at ±1. Pass `win_prob` (a calibrated P(win),
    see `quant_engine.alpha.calibrate`) to size from it instead; the score then
    only sets the direction. Non-finite inputs size to zero.
    """
    if not all(math.isfinite(float(x)) for x in (score, nav, price)):
        return SizeResult(None, 0.0, 0.0, 0.0, "non-finite input")
    req = {
        "score": float(score),
        "nav": float(nav),
        "price": float(price),
        "risk_weight": risk_weight,
        "win_prob": None if win_prob is None else float(win_prob),
        "params": {
            "payoff_odds": payoff_odds,
            "kelly_multiplier": kelly_multiplier,
            "max_fraction": max_fraction,
            "max_position_pct": max_position_pct,
            "min_quantity": min_quantity,
            "max_win_prob": max_win_prob,
        },
    }
    return SizeResult(
        **json.loads(_core.risk_size_json(json.dumps(req, allow_nan=True)))
    )


def portfolio_var(
    exposures: Mapping[str, float],
    returns: Optional[Mapping[str, Sequence[float]]] = None,
    fallback_daily_vol: float = 0.03,
    confidence: float = 0.99,
) -> float:
    """1-day delta-normal VaR of $ exposures by underlying (the gateway's model).

    Names with at least 20 daily returns use their sample covariance over the
    common window; others get `fallback_daily_vol` and zero correlation.
    """
    req = {
        "exposures": {k: float(v) for k, v in exposures.items()},
        "returns": {k: [float(x) for x in v] for k, v in (returns or {}).items()},
        "fallback_daily_vol": fallback_daily_vol,
        "confidence": confidence,
    }
    return float(_core.risk_portfolio_var_json(json.dumps(req)))


def historical_var_es(
    delta: Mapping[str, float],
    returns: Mapping[str, Sequence[float]],
    gamma: Optional[Mapping[str, float]] = None,
    confidence: float = 0.99,
) -> Optional[Tuple[float, float]]:
    """Delta-gamma historical-simulation 1-day (VaR, ES), the gateway's tail model.

    Daily P&L = Σ Δ$·r + Γ$·(r/1%)², with Γ$ the $ P&L of a 1% move from
    convexity (½·Γ·(0.01·S)²·multiplier). Needs ≥100 common returns per
    exposed name; returns None otherwise.
    """
    req = {
        "delta": {k: float(v) for k, v in delta.items()},
        "gamma": {k: float(v) for k, v in (gamma or {}).items()},
        "returns": {k: [float(x) for x in v] for k, v in returns.items()},
        "confidence": confidence,
    }
    r = _core.risk_historical_var_json(json.dumps(req))
    return None if r is None else (float(r[0]), float(r[1]))


def incremental_var(
    exposures: Mapping[str, float],
    trade: Mapping[str, float],
    returns: Optional[Mapping[str, Sequence[float]]] = None,
    fallback_daily_vol: float = 0.03,
    confidence: float = 0.99,
) -> float:
    """VaR(book + trade) − VaR(book): negative when the trade diversifies."""
    post = dict(exposures)
    for k, v in trade.items():
        post[k] = post.get(k, 0.0) + v
    pre_v = portfolio_var(exposures, returns, fallback_daily_vol, confidence)
    return portfolio_var(post, returns, fallback_daily_vol, confidence) - pre_v


def reconcile(
    ledger: Mapping[str, float],
    broker: Mapping[str, float],
    abs_tolerance: float = 1e-6,
    rel_tolerance: float = 0.0,
) -> Dict[str, Any]:
    """Compare ledger and broker positions; returns {ok, checked, breaks: [...]}."""
    req = {
        "ledger": {k: float(v) for k, v in ledger.items()},
        "broker": {k: float(v) for k, v in broker.items()},
        "abs_tolerance": abs_tolerance,
        "rel_tolerance": rel_tolerance,
    }
    return json.loads(_core.risk_reconcile_json(json.dumps(req, allow_nan=True)))


__all__ = [
    "CheckResult",
    "Holding",
    "Instrument",
    "OptionSpec",
    "OrderProposal",
    "PortfolioSnapshot",
    "Quote",
    "RiskDecision",
    "RiskLimits",
    "SizeResult",
    "build_request",
    "crypto",
    "default_limits",
    "equity",
    "evaluate",
    "evaluate_request",
    "incremental_var",
    "portfolio_var",
    "option",
    "reconcile",
    "size_position",
]
