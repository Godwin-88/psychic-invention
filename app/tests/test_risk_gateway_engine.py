"""Rust pre-trade risk gateway via quant_engine.risk.gateway.

Ported from the reference trading layer's gateway tests, plus parity with
the reference Python VaR maths, sizing, reconciliation and replay.
"""

import json
import math
from datetime import date, datetime, timedelta, timezone

import numpy as np
import pytest

pytest.importorskip("quant_engine.pricing", exc_type=ImportError)

from quant_engine.risk import gateway as g  # noqa: E402
from quant_engine.risk.gateway import (  # noqa: E402
    Holding,
    OrderProposal,
    PortfolioSnapshot,
    Quote,
    RiskLimits,
    equity,
    evaluate,
)

NOW = datetime(2026, 11, 18, 15, 0, tzinfo=timezone.utc)


def quotes(**kw):
    return {
        s: Quote(bid, ask, ts=NOW - timedelta(seconds=1))
        for s, (bid, ask) in kw.items()
    }


QS = quotes(AAPL=(199.95, 200.05), SPY=(499.95, 500.05))


def snap(**kw):
    base = dict(equity=1_000_000, peak_equity=1_000_000, day_start_equity=1_000_000)
    base.update(kw)
    return PortfolioSnapshot(**base)


def buy(sym="AAPL", qty=100, **kw):
    return OrderProposal(equity(sym), "buy", qty, **kw)


def failed(decision):
    return {c.name for c in decision.failures}


def test_small_order_is_approved_with_every_check_recorded():
    d = evaluate(buy(), snap(), QS, RiskLimits(), NOW)
    assert d.approved, d.reason
    names = {c.name for c in d.checks}
    assert {
        "kill_switch",
        "order_notional",
        "concentration",
        "var_budget",
        "drawdown_breaker",
    } <= names
    assert d.reference_price == pytest.approx(200.05)


def test_kill_switch_blocks_everything_even_risk_reducing():
    held = {"AAPL": Holding(equity("AAPL"), 100)}
    sell = OrderProposal(equity("AAPL"), "sell", 50)
    d = evaluate(
        sell,
        snap(holdings=held, kill_switch=True, kill_switch_reason="ops"),
        QS,
        RiskLimits(),
        NOW,
    )
    assert not d.approved and "kill_switch" in failed(d)
    assert "ops" in d.reason


@pytest.mark.parametrize(
    "order,limits,check",
    [
        (buy(qty=1000), RiskLimits(max_order_notional=100_000), "order_notional"),
        (
            buy(qty=1500),
            RiskLimits(max_position_notional=250_000, max_order_notional=1e9),
            "position_notional",
        ),
        (
            buy(qty=2000),
            RiskLimits(
                max_concentration_pct=0.25,
                max_order_notional=1e9,
                max_position_notional=1e9,
            ),
            "concentration",
        ),
        (
            buy(order_type="limit", limit_price=210.0),
            RiskLimits(price_collar_bps=200),
            "price_collar",
        ),
        (buy(), RiskLimits(restricted_symbols=["aapl"]), "restricted_list"),
        (
            OrderProposal(equity("AAPL"), "sell", 10),
            RiskLimits(allow_short=False),
            "no_short",
        ),
        (buy(qty=0), RiskLimits(), "order_valid"),
        (buy(order_type="limit"), RiskLimits(), "order_valid"),
        (buy(), RiskLimits(allowed_asset_classes=["option"]), "asset_class_allowed"),
    ],
)
def test_each_limit_rejects(order, limits, check):
    d = evaluate(order, snap(), QS, limits, NOW)
    assert not d.approved
    assert check in failed(d), d.reason


def test_missing_or_stale_quote_fails_closed():
    d = evaluate(buy("ZZZZ"), snap(), QS, RiskLimits(), NOW)
    assert not d.approved and "market_data" in failed(d)
    d = evaluate(
        buy(),
        snap(),
        QS,
        RiskLimits(max_quote_age_seconds=60),
        NOW + timedelta(minutes=5),
    )
    assert "quote_fresh" in failed(d)


def test_quote_from_the_future_is_rejected():
    future = {"AAPL": Quote(199.95, 200.05, ts=NOW + timedelta(minutes=10))}
    assert "quote_fresh" in failed(evaluate(buy(), snap(), future, RiskLimits(), NOW))


def test_nan_inputs_fail_closed_without_raising():
    d = evaluate(buy(qty=float("nan")), snap(), QS, RiskLimits(), NOW)
    assert not d.approved
    bad = {"AAPL": Quote(float("nan"), float("nan"), ts=NOW)}
    d = evaluate(buy(), snap(), bad, RiskLimits(), NOW)
    assert not d.approved


def test_wide_spread_rejected():
    wide = quotes(AAPL=(190, 210))
    assert "spread" in failed(
        evaluate(buy(), snap(), wide, RiskLimits(max_spread_bps=500), NOW)
    )


def test_rate_limit():
    times = [NOW - timedelta(seconds=i) for i in range(30)]
    d = evaluate(
        buy(),
        snap(recent_order_times=times),
        QS,
        RiskLimits(max_orders_per_minute=30),
        NOW,
    )
    assert "order_rate" in failed(d)
    old = [NOW - timedelta(minutes=5)] * 100
    assert evaluate(buy(), snap(recent_order_times=old), QS, RiskLimits(), NOW).approved


def test_drawdown_breaker_blocks_new_risk_but_allows_reducing():
    held = {"AAPL": Holding(equity("AAPL"), 1000)}
    s = snap(equity=880_000, peak_equity=1_000_000, holdings=held)
    d = evaluate(buy(qty=10), s, QS, RiskLimits(max_drawdown_pct=0.10), NOW)
    assert "drawdown_breaker" in failed(d)
    reduce = OrderProposal(equity("AAPL"), "sell", 500)
    d = evaluate(reduce, s, QS, RiskLimits(max_drawdown_pct=0.10), NOW)
    assert d.approved and d.risk_reducing, d.reason


def test_daily_loss_breaker():
    s = snap(equity=960_000, day_start_equity=1_000_000)
    assert "daily_loss_breaker" in failed(
        evaluate(buy(), s, QS, RiskLimits(max_daily_loss_pct=0.03), NOW)
    )


def test_flip_is_not_risk_reducing():
    held = {"AAPL": Holding(equity("AAPL"), 100)}
    d = evaluate(
        OrderProposal(equity("AAPL"), "sell", 300),
        snap(holdings=held),
        QS,
        RiskLimits(),
        NOW,
    )
    assert not d.risk_reducing


def test_var_budget_uses_return_history():
    rng = np.random.default_rng(0)
    hist = {"AAPL": list(rng.normal(0, 0.02, 250))}
    lim = RiskLimits(
        var_limit_pct=0.01, max_order_notional=1e9, max_position_notional=1e9
    )
    d = evaluate(buy(qty=1200), snap(returns_history=hist), QS, lim, NOW)
    assert "var_budget" in failed(d)
    var_check = next(c for c in d.checks if c.name == "var_budget")
    assert var_check.value == pytest.approx(2.326 * 0.02 * 1200 * 200 / 1e6, rel=0.15)


def _reference_var(exposures, returns, fallback_vol, z=2.3263478740408408):
    """The reference trading layer's numpy delta-normal VaR, for parity."""
    names = [k for k, v in exposures.items() if v]
    w = np.array([exposures[n] for n in names])
    have = [n for n in names if len(returns.get(n, ())) >= 20]
    cov = np.diag([fallback_vol**2] * len(names))
    if have:
        length = min(len(returns[n]) for n in have)
        r = np.array([np.asarray(returns[n][-length:], dtype=float) for n in have])
        sub = np.cov(r) if len(have) > 1 else np.array([[np.var(r[0], ddof=1)]])
        idx = [names.index(n) for n in have]
        for a, i in enumerate(idx):
            for b, j in enumerate(idx):
                cov[i, j] = sub[a, b]
    return z * math.sqrt(max(float(w @ cov @ w), 0.0))


def test_portfolio_var_matches_numpy_reference():
    rng = np.random.default_rng(7)
    common = rng.normal(0, 0.01, 300)
    hist = {
        "AAPL": list(common + rng.normal(0, 0.012, 300)),
        "SPY": list(common[-120:] + rng.normal(0, 0.004, 120)),  # shorter history
    }
    held = {"SPY": Holding(equity("SPY"), -300), "QQQ": Holding(equity("QQQ"), 100)}
    qs = {**QS, **quotes(QQQ=(399.95, 400.05))}
    lim = RiskLimits(
        max_order_notional=1e9, max_position_notional=1e9, max_concentration_pct=10
    )
    d = evaluate(buy(qty=500), snap(holdings=held, returns_history=hist), qs, lim, NOW)
    exposures = {"AAPL": 500 * 200.0, "SPY": -300 * 500.0, "QQQ": 100 * 400.0}
    expected = _reference_var(exposures, hist, lim.fallback_daily_vol) / 1e6
    got = next(c for c in d.checks if c.name == "var_budget").value
    assert got == pytest.approx(expected, rel=1e-9)


def test_hedging_trade_passes_var_even_over_budget():
    rng = np.random.default_rng(1)
    hist = {"AAPL": list(rng.normal(0, 0.02, 250))}
    held = {"AAPL": Holding(equity("AAPL"), 2000)}
    reduce = OrderProposal(equity("AAPL"), "sell", 1000)
    lim = RiskLimits(var_limit_pct=0.001, max_order_notional=1e9)
    d = evaluate(reduce, snap(holdings=held, returns_history=hist), QS, lim, NOW)
    assert d.approved, d.reason


def test_fat_finger_cap_applies_even_to_risk_reducing_orders():
    held = {"AAPL": Holding(equity("AAPL"), 2000)}
    reduce = OrderProposal(equity("AAPL"), "sell", 1000)
    d = evaluate(
        reduce, snap(holdings=held), QS, RiskLimits(max_order_notional=100_000), NOW
    )
    assert d.risk_reducing and "order_notional" in failed(d)


def test_option_greeks_limits():
    opt = g.option("SPY261218C00500000", "SPY", 500, date(2026, 12, 18), "call")
    assert opt.contract_multiplier == 100
    qs = {
        "SPY": Quote(499.95, 500.05, ts=NOW),
        "SPY261218C00500000": Quote(14.9, 15.1, ts=NOW, implied_vol=0.2),
    }
    d = evaluate(
        OrderProposal(opt, "buy", 50),
        snap(today=date(2026, 11, 18)),
        qs,
        RiskLimits(max_abs_vega=1_000),
        NOW,
    )
    vega = next(c for c in d.checks if c.name == "vega")
    assert not vega.passed and vega.value > 1_000
    delta = next(c for c in d.checks if c.name == "dollar_delta")
    assert 1.0e6 < delta.value < 1.6e6  # ATM call delta ≈ 0.53 × 50 × 100 × 500


def test_option_without_underlying_price_fails_closed():
    opt = g.option("SPY261218C00500000", "SPY", 500, date(2026, 12, 18), "call")
    qs = {"SPY261218C00500000": Quote(14.9, 15.1, ts=NOW)}
    d = evaluate(OrderProposal(opt, "buy", 1), snap(), qs, RiskLimits(), NOW)
    assert "market_data" in failed(d)


def test_sector_cap_and_crypto():
    lim = RiskLimits(
        max_sector_pct=0.05, max_order_notional=1e9, max_position_notional=1e9
    )
    o = OrderProposal(g.crypto("BTC-USD"), "buy", 2)
    qs = {"BTC-USD": Quote(49_990, 50_010, ts=NOW)}
    d = evaluate(o, snap(), qs, lim, NOW)
    assert "sector_exposure" in failed(d), d.reason


def test_decision_is_deterministic_and_replayable():
    req = g.build_request(buy(), snap(), QS, RiskLimits(), NOW)
    stored = json.loads(json.dumps(req))
    assert (
        g.evaluate_request(stored).to_dict()
        == evaluate(buy(), snap(), QS, RiskLimits(), NOW).to_dict()
    )


def test_python_and_rust_default_limits_agree():
    assert RiskLimits().to_dict() == g.default_limits()


def test_limits_validation():
    with pytest.raises(ValueError):
        RiskLimits(max_order_notional=0)
    with pytest.raises(ValueError):
        RiskLimits.from_dict({"max_ordr_notional": 5})
    assert RiskLimits.from_dict({"max_order_notional": 5}).max_order_notional == 5


def test_sizing_is_half_kelly():
    r = g.size_position(1.0, nav=10_000, price=100)
    assert r.side == "buy"
    assert r.kelly_fraction == pytest.approx(0.875 / 3)
    assert r.notional == pytest.approx(10_000 * 0.875 / 3 * 0.20)
    assert g.size_position(0.0, 10_000, 100).side is None
    assert g.size_position(-0.5, 10_000, 100, risk_weight=0.5).side == "sell"


def test_reconcile():
    r = g.reconcile({"AAPL": 10, "SPY": 5}, {"AAPL": 10, "SPY": 4, "TSLA": 1})
    assert not r["ok"]
    assert {(b["symbol"], b["kind"]) for b in r["breaks"]} == {
        ("SPY", "quantity_mismatch"),
        ("TSLA", "missing_in_ledger"),
    }


def test_portfolio_and_incremental_var():
    rng = np.random.default_rng(3)
    a = rng.normal(0, 0.01, 200)
    hist = {"A": list(a), "B": list(-a + rng.normal(0, 0.001, 200))}
    book = {"A": 1e6}
    assert g.portfolio_var(book, hist) == pytest.approx(
        _reference_var(book, hist, 0.03), rel=1e-9
    )
    # B is almost a perfect hedge of A: adding it cuts VaR.
    assert g.incremental_var(book, {"B": 1e6}, hist) < 0
    assert g.incremental_var(book, {"A": 1e6}, hist) == pytest.approx(
        g.portfolio_var(book, hist), rel=1e-9
    )
    with pytest.raises(ValueError):
        g.portfolio_var(book, hist, confidence=1.5)


def test_size_position_non_finite_inputs_size_to_zero():
    for bad in (dict(score=float("nan")), dict(nav=float("inf")), dict(price=float("nan"))):
        args = dict(score=0.5, nav=1e6, price=100.0) | bad
        r = g.size_position(**args)
        assert r.quantity == 0 and r.side is None
