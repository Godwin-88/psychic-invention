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

from quant_engine._native import _core

AssetClass = Literal["equity", "option", "crypto", "event"]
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


def event_contract(symbol: str, sector: Optional[str] = "event") -> Instrument:
    """A binary event contract paying 1 per contract (price in (0, 1)).

    The gateway charges it at its worst-case loss: p·q for a long,
    (1 − p)·|q| for a short (shorts are refused: buy the other outcome).
    """
    return Instrument(symbol=symbol, asset_class="event", sector=sector)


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
    # Rules 4: {"rate", "dividends": [[years, cash]], "american"}; without it rules 1 to 3 price the option.
    pricing: Optional[Mapping[str, Any]] = None
    problem: Optional[str] = None  # why the quote must not be used for new risk; sent as context "quote_problems"

    @property
    def mid(self) -> float:
        if self.bid > 0 and self.ask > 0:
            return 0.5 * (self.bid + self.ask)
        return self.last

    def to_dict(self) -> dict:
        d = {
            "bid": float(self.bid),
            "ask": float(self.ask),
            "last": float(self.last or 0.0),
            "ts": _epoch(self.ts),
            "implied_vol": self.implied_vol,
            "underlying_price": self.underlying_price,
            "dividend_yield": self.dividend_yield,
        }
        if self.pricing is not None:
            d["pricing"] = dict(self.pricing)
        return d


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


@dataclass(frozen=True)
class OpenOrder:
    """The unfilled part of an order that was accepted and may still fill."""

    client_order_id: str
    instrument: Instrument
    side: Side
    quantity: float
    limit_price: Optional[float] = None
    package: Optional[str] = None  # legs of one package fill together

    def to_dict(self) -> dict:
        return {
            "client_order_id": self.client_order_id,
            "package": self.package,
            "instrument": self.instrument.to_dict(),
            "side": self.side,
            "quantity": float(self.quantity),
            "limit_price": self.limit_price,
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
    open_orders: Sequence[OpenOrder] = ()
    value_unknown: Optional[str] = None  # why `equity` cannot be relied on

    def holding_list(self) -> List[Holding]:
        h = self.holdings
        return list(h.values()) if isinstance(h, Mapping) else list(h)

    def to_dict(self) -> dict:
        d = {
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
        if self.open_orders:
            d["open_orders"] = [o.to_dict() for o in self.open_orders]
        if self.value_unknown:
            d["value_unknown"] = self.value_unknown
        return d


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
        default_factory=lambda: ["equity", "option", "crypto", "event"]
    )
    restricted_symbols: List[str] = field(default_factory=list)
    risk_free_rate: float = 0.04
    default_option_iv: float = 0.30
    fallback_daily_vol: float = 0.03
    min_history: int = 250
    allow_uncovered_calls: bool = False
    min_sessions_short_option: float = 5.0
    max_exit_days: float = 1.0
    exit_participation: float = 0.10
    max_open_interest_pct: float = 0.05
    scenario_limit_pct: float = 0.10
    max_vega_pct: float = 0.005
    max_option_loss_pct: float = 0.10
    max_event_contract_pct: float = 0.0025
    max_event_window_pct: float = 0.01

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
    # Reference price of each leg of a package, in leg order; empty for one order.
    leg_reference_prices: Tuple[float, ...] = ()

    @property
    def failures(self) -> List[CheckResult]:
        return [c for c in self.checks if not c.passed]

    def to_dict(self) -> dict:
        d = {
            "approved": self.approved,
            "reason": self.reason,
            "reference_price": self.reference_price,
            "order_notional": self.order_notional,
            "risk_reducing": self.risk_reducing,
            "checks": [c.to_dict() for c in self.checks],
        }
        if self.leg_reference_prices:  # absent for one order, as the engine writes it
            d["leg_reference_prices"] = list(self.leg_reference_prices)
        return d


# ── Engine calls ─────────────────────────────────────────────────────────────


def build_request(
    order: OrderProposal,
    portfolio: PortfolioSnapshot,
    quotes: Mapping[str, Quote],
    limits: Optional[RiskLimits] = None,
    now: Optional[Union[datetime, float]] = None,
    legs: Sequence[OrderProposal] = (),
    context: Optional[Mapping[str, Any]] = None,
) -> Dict[str, Any]:
    """The engine's complete input as JSON-ready data: store it to replay a decision.

    `legs` are further orders sent with `order` as one package (a spread):
    the engine applies them all before the portfolio checks. `context` is what the
    gate found out about the market (types.rs `MarketContext`), with its rule version.
    """
    req = {
        "order": order.to_dict(),
        "portfolio": portfolio.to_dict(),
        "quotes": {s: q.to_dict() for s, q in quotes.items()},
        "limits": (limits or RiskLimits()).to_dict(),
        "now": _epoch(now if now is not None else datetime.now(timezone.utc)),
    }
    if legs:
        req["legs"] = [leg.to_dict() for leg in legs]
    if context is not None:
        req["context"] = dict(context)
        problems = {s: q.problem for s, q in quotes.items() if q.problem}
        if problems and req["context"].get("rules", 0) >= 4:
            req["context"]["quote_problems"] = problems
    return req


def _decision(raw: Mapping[str, Any]) -> RiskDecision:
    return RiskDecision(
        approved=raw["approved"],
        reason=raw["reason"],
        checks=[CheckResult(**c) for c in raw["checks"]],
        reference_price=raw["reference_price"],
        order_notional=raw["order_notional"],
        risk_reducing=raw["risk_reducing"],
        leg_reference_prices=tuple(raw.get("leg_reference_prices") or ()),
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
    legs: Sequence[OrderProposal] = (),
) -> RiskDecision:
    """Run every pre-trade check on one order, or on a package (`order` + `legs`)."""
    return evaluate_request(build_request(order, portfolio, quotes, limits, now, legs))


def report(
    portfolio: PortfolioSnapshot,
    quotes: Mapping[str, Quote],
    context: Mapping[str, Any],
    limits: Optional[RiskLimits] = None,
    now: Optional[Union[datetime, float]] = None,
) -> Dict[str, Any]:
    """The book's risk with the gate's own calculation (Rust `risk::book`): VaR by method, ES, a simulated day,
    the scenario grid, each name alone, correlations that fail, vega by maturity, and how stable a hedge stays.
    `unknown` names the holdings that could not be measured: the figures are then not the whole book's."""
    return json.loads(_core.risk_report_json(json.dumps({
        "portfolio": portfolio.to_dict(), "quotes": {s: q.to_dict() for s, q in quotes.items()},
        "limits": (limits or RiskLimits()).to_dict(), "context": dict(context),
        "now": _epoch(now if now is not None else datetime.now(timezone.utc))}, allow_nan=True)))


def backtest(days: Sequence[Mapping[str, float]], confidence: float = 0.99, es_level: float = 0.975) -> Dict[str, Any]:
    """Scores of daily risk forecasts (Rust `risk::backtest`): Kupiec, Christoffersen, Acerbi & Szekely Z₂.
    `days`: [{loss, var, var_es, es}], oldest first. {n, breaks, coverage_lr, cluster_lr, z2, verdict, charge}."""
    return json.loads(_core.risk_backtest_json(json.dumps(
        {"days": [dict(d) for d in days], "confidence": confidence, "es_level": es_level})))


def value_book(request: Mapping[str, Any]) -> Dict[str, Any]:
    """Net worth at exit prices (Rust `risk::valuation`): {equity, unknown, marks}.

    `request`: cash, positions [{symbol, asset_class, quantity (signed), multiplier, quote,
    last {price, ts}, doubt {price, ts}}], now, market_open, last_close, params. `unknown`
    says why the value cannot be relied on: no good quote, or a jump seen only once.
    """
    return json.loads(_core.risk_value_json(json.dumps(request, allow_nan=True)))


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
    round_trip_cost: Optional[float] = None,
    risk_unit: Optional[float] = None,
) -> SizeResult:
    """Fractional-Kelly size for a signal score in [-1, 1].

    The score maps linearly from the breakeven win probability 1/(1+b) at 0
    (no bet) to `max_win_prob` at ±1. Pass `win_prob` (a calibrated P(win),
    see `quant_engine.alpha.calibrate`) to size from it instead; the score then
    only sets the direction. Non-finite inputs size to zero.

    `round_trip_cost` (fraction of notional, see `transaction_cost`) with
    `risk_unit` (the loss of a losing bet as a fraction of notional, e.g.
    σ_d·√horizon) sizes on the edge after costs: a bet wins b − c and loses
    1 + c with c = cost / risk_unit, so the breakeven rises to (1 + c)/(1 + b).
    """
    if not all(math.isfinite(float(x)) for x in (score, nav, price)):
        return SizeResult(None, 0.0, 0.0, 0.0, "non-finite input")
    req = {
        "score": float(score),
        "nav": float(nav),
        "price": float(price),
        "risk_weight": risk_weight,
        "win_prob": None if win_prob is None else float(win_prob),
        "round_trip_cost": None if round_trip_cost is None else float(round_trip_cost),
        "risk_unit": None if risk_unit is None else float(risk_unit),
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


@dataclass(frozen=True)
class TransactionCost:
    half_spread: float
    impact: float
    fees: float
    per_side: float
    borrow: float
    round_trip: float
    round_trip_usd: float
    participation: float
    over_participation: bool
    half_spread_from_quote: bool


def transaction_cost(
    price: float,
    quantity: float,
    *,
    side: Side = "buy",
    bid: Optional[float] = None,
    ask: Optional[float] = None,
    adv: Optional[float] = None,
    daily_vol: Optional[float] = None,
    holding_days: float = 0.0,
    opens_short: bool = False,
    **params: float,
) -> TransactionCost:
    """Cost of one trade as fractions of notional (Rust `risk::costs`).

    Per side: half-spread + k·σ_d·√(Q/ADV) (square-root impact) + fees; a round
    trip pays both sides, plus borrow for a short. Without an ADV the impact is
    charged at `max_participation`. Raises ValueError on a crossed quote or a
    non-positive price or quantity. `params`: impact_k, fee_bps,
    default_half_spread_bps, default_daily_vol, max_participation,
    borrow_rate_annual.
    """
    req = {
        "price": float(price),
        "quantity": float(quantity),
        "side": side,
        "bid": bid,
        "ask": ask,
        "adv": adv,
        "daily_vol": daily_vol,
        "holding_days": float(holding_days),
        "opens_short": bool(opens_short),
        "params": params,
    }
    return TransactionCost(
        **json.loads(_core.risk_cost_json(json.dumps(req, allow_nan=True)))
    )


def size_with_costs(
    score: float,
    nav: float,
    price: float,
    *,
    daily_vol: Optional[float],
    horizon_days: float,
    position_scale: float = 1.0,
    adv: Optional[float] = None,
    bid: Optional[float] = None,
    ask: Optional[float] = None,
    risk_weight: Optional[float] = None,
    win_prob: Optional[float] = None,
    opens_short: Optional[bool] = None,
    cost_params: Optional[Mapping[str, float]] = None,
    **size_params: Any,
) -> Tuple[SizeResult, Optional[TransactionCost]]:
    """Kelly fraction net of trading costs, for a bet held `horizon_days`.

    The risk unit is the typical loss of a losing bet, σ_d·√H (a random walk
    over H days), and c = round-trip cost / risk unit (see `size_position`).
    Impact depends on size, so the cost is estimated at the cost-free size
    Q₀ = nav·f₀·position_scale/price and the fraction re-sized once with it.
    The net size is never above Q₀ and impact rises with size, so the cost
    used is at least the cost of the trade made: the estimate errs high.

    Without a usable volatility estimate costs cannot be charged, so there is
    no bet (fail closed). `opens_short` defaults to "a sell is a new short"
    (borrow charged), the conservative reading. Returns (size, cost): the
    size's `kelly_fraction` is the fraction of the unit position (its notional
    and quantity are per unit of nav and price); cost is None when the
    cost-free size is already zero.
    """
    params = {"max_position_pct": 1.0, "min_quantity": 0.0, **size_params}
    gross = size_position(score, nav=1.0, price=1.0, risk_weight=risk_weight, win_prob=win_prob, **params)
    if gross.kelly_fraction <= 0.0 or gross.side is None:
        return gross, None
    if daily_vol is None or not (math.isfinite(daily_vol) and daily_vol > 0.0):
        return SizeResult(None, 0.0, 0.0, 0.0, "no volatility estimate: costs cannot be charged"), None
    if not (math.isfinite(horizon_days) and horizon_days > 0.0):
        raise ValueError("horizon_days must be finite and > 0")
    if not (math.isfinite(position_scale) and position_scale > 0.0):
        raise ValueError("position_scale must be finite and > 0")
    q0 = float(nav) * gross.kelly_fraction * position_scale / float(price)
    if not (q0 > 0.0 and math.isfinite(q0)):
        return SizeResult(None, 0.0, 0.0, 0.0, "non-positive size"), None
    cost = transaction_cost(
        price, q0, side=gross.side, bid=bid, ask=ask, adv=adv, daily_vol=daily_vol,
        holding_days=horizon_days,
        opens_short=(gross.side == "sell") if opens_short is None else bool(opens_short),
        **dict(cost_params or {}),
    )
    risk_unit = daily_vol * math.sqrt(horizon_days)
    net = size_position(score, nav=1.0, price=1.0, risk_weight=risk_weight, win_prob=win_prob,
                        round_trip_cost=cost.round_trip, risk_unit=risk_unit, **params)
    return net, cost


def probable_split(returns: Sequence[float]) -> Optional[Tuple[int, float]]:
    """First return that looks like an unadjusted split or a bad print (Rust).

    |r| ≥ 30% with 1 + r within 1% of k or 1/k for a common split ratio k, or a
    non-finite return or r ≤ −100%. Returns (index, r) or None. A hit means the
    price series needs its corporate actions checked before it is used.
    """
    hit = _core.risk_probable_split([float(r) for r in returns])
    return None if hit is None else (int(hit[0]), float(hit[1]))


def portfolio_breaker(
    equity: float,
    peak_equity: Optional[float],
    day_start_equity: Optional[float],
    max_drawdown_pct: float,
    max_daily_loss_pct: float,
) -> Dict[str, Any]:
    """{trip, reason, value, limit}: whether the loss state should latch the kill switch."""
    req = {
        "equity": float(equity),
        "peak_equity": peak_equity,
        "day_start_equity": day_start_equity,
        "max_drawdown_pct": float(max_drawdown_pct),
        "max_daily_loss_pct": float(max_daily_loss_pct),
    }
    return json.loads(
        _core.risk_portfolio_breaker_json(json.dumps(req, allow_nan=True))
    )


def strategy_breaker(
    returns: Sequence[float],
    *,
    alpha: float = 0.01,
    n_strategies: int = 1,
    min_obs: int = 30,
    expected_edge: float = 0.0,
    rules: int = 0,
    sells_options: bool = False,
) -> Dict[str, Any]:
    """One-sided test that a strategy's realised (net) returns are below its edge.

    Trips when z = (mean − edge)/(s/√n) ≤ −Φ⁻¹(1 − α/m) with n ≥ min_obs;
    returns {trip, reason, n, mean, z, z_crit}. With `rules=2`, option sellers and
    records with rare large losses are judged by the probabilistic Sharpe ratio.
    """
    req = {
        "returns": [float(x) for x in returns],
        "params": {
            "alpha": alpha,
            "n_strategies": int(n_strategies),
            "min_obs": int(min_obs),
            "expected_edge": float(expected_edge),
            "rules": int(rules),
            "sells_options": bool(sells_options),
        },
    }
    return json.loads(_core.risk_strategy_breaker_json(json.dumps(req, allow_nan=True)))


def hedge(lines: Sequence[Mapping[str, Any]], spots: Mapping[str, float], band: float,
          index: Optional[Mapping[str, Any]] = None) -> List[Dict[str, Any]]:
    """Delta hedge in shares of each underlying, or of the book with one index.

    `lines` hold {underlying, quantity, multiplier, delta} (delta per share, None if
    unknown). Returns {symbol, net_delta, trade, reason} per name; trade is signed.
    """
    req = {"lines": [dict(x) for x in lines], "spots": dict(spots), "band": float(band),
           "index": dict(index) if index else None}
    return json.loads(_core.risk_hedge_json(json.dumps(req, allow_nan=False)))


def payoff_bounds(legs: Sequence[Mapping[str, Any]], spot: float, shares: float = 0.0,
                  share_cost: float = 0.0) -> Dict[str, Any]:
    """Max profit and loss (None: unlimited), break-evens and stress loss at expiry, in $.

    `legs` hold {strike, is_call, quantity, multiplier, price, expiry}. Raises ValueError
    for legs that have no single payoff.
    """
    req = {"legs": [dict(x) for x in legs], "spot": float(spot), "shares": float(shares),
           "share_cost": float(share_cost)}
    return json.loads(_core.risk_payoff_json(json.dumps(req, allow_nan=False)))


def extremes(holdings: Sequence[Holding], quotes: Mapping[str, Quote]) -> Dict[str, Any]:
    """Shares held after a very large rise (`up`) or fall (`down`), per underlying, and the
    P&L at −50% and +100% at expiry."""
    req = {"holdings": [h.to_dict() for h in holdings], "quotes": {s: q.to_dict() for s, q in quotes.items()}}
    return json.loads(_core.risk_extremes_json(json.dumps(req, allow_nan=False)))


def sequential_breaker(results: Sequence[float], tau: float = 0.2, alpha: float = 0.01) -> Dict[str, Any]:
    """A breaker that may be checked after every bet: `results` net of costs, in units of their known standard deviation,
    oldest first. Without an edge it ever trips with a chance of at most `alpha`."""
    return json.loads(_core.risk_sequential_json([float(x) for x in results], float(tau), float(alpha)))


__all__ = [
    "sequential_breaker",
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
    "extremes",
    "hedge",
    "payoff_bounds",
    "evaluate_request",
    "event_contract",
    "portfolio_breaker",
    "strategy_breaker",
    "transaction_cost",
    "size_with_costs",
    "probable_split",
    "TransactionCost",
    "incremental_var",
    "portfolio_var",
    "option",
    "reconcile",
    "size_position",
]
