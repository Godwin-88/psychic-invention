"""Tier-1 risk engine additions checked against theory.

- Packages: a spread is charged as one book change and its stored request
  replays bit-for-bit; a single order's request is unchanged (no `legs` key).
- Event contracts: worst-case loss p·q is charged to VaR whatever the vol.
- Costs: square-root impact (Torre 1997; Almgren et al. 2005) and Kelly with
  costs, f* = (p(1+b) − (1+c)) / ((b−c)(1+c)), whose breakeven is (1+c)/(1+b).
- Strategy breaker: with no true loss its false-alarm rate is α.
"""

import json
import math
import random
from datetime import date

import pytest

from quant_engine.risk import gateway as g

NOW = 1_795_014_000.0


def q(bid, ask, iv=None):
    return g.Quote(bid, ask, NOW - 1, implied_vol=iv)


def test_spread_package_replays_identically_and_single_request_is_unchanged():
    c500 = g.option("SPY261218C00500000", "SPY", 500, date(2026, 12, 18), "call")
    c510 = g.option("SPY261218C00510000", "SPY", 510, date(2026, 12, 18), "call")
    quotes = {
        "SPY": q(499.95, 500.05),
        "SPY261218C00500000": q(14.9, 15.1, 0.2),
        "SPY261218C00510000": q(9.9, 10.1, 0.2),
    }
    snap = g.PortfolioSnapshot(equity=1e6, peak_equity=1e6, day_start_equity=1e6)
    long, short = g.OrderProposal(c500, "buy", 10), g.OrderProposal(c510, "sell", 10)
    req = g.build_request(long, snap, quotes, now=NOW, legs=[short])
    d1 = g.evaluate_request(json.loads(json.dumps(req)))
    d2 = g.evaluate_request(req)
    assert d1.approved, d1.reason
    assert d1.to_dict() == d2.to_dict()
    assert d1.leg_reference_prices == (15.1, 9.9)
    one = g.build_request(long, snap, quotes, now=NOW)
    assert (
        "legs" not in one
        and "leg_reference_prices" not in g.evaluate_request(one).to_dict()
    )
    # The spread's vega is a fraction of either leg's: the package nets the legs.
    vega = lambda d: next(c.value for c in d.checks if c.name == "vega")  # noqa: E731
    assert vega(d1) < 0.5 * vega(g.evaluate(short, snap, quotes, now=NOW))


def test_event_contract_worst_case_loss_is_its_value():
    ec = g.event_contract("EC:7:UP")
    snap = g.PortfolioSnapshot(equity=1e6, peak_equity=1e6, day_start_equity=1e6)
    d = g.evaluate(
        g.OrderProposal(ec, "buy", 1000), snap, {"EC:7:UP": q(0.59, 0.60)}, now=NOW
    )
    var = next(c for c in d.checks if c.name == "var_budget")
    assert d.approved and var.value == pytest.approx(1000 * 0.595 / 1e6, rel=1e-12)


def test_square_root_impact_and_cost_adjusted_breakeven():
    c1 = g.transaction_cost(
        50.0, 10_000, bid=49.99, ask=50.01, adv=4e6, daily_vol=0.015
    )
    c4 = g.transaction_cost(
        50.0, 40_000, bid=49.99, ask=50.01, adv=4e6, daily_vol=0.015
    )
    assert c4.impact / c1.impact == pytest.approx(2.0, rel=1e-12)
    assert c1.impact == pytest.approx(1.0 * 0.015 * math.sqrt(10_000 / 4e6), rel=1e-12)
    assert c1.round_trip == pytest.approx(2 * (0.0002 + c1.impact + 0.5e-4), rel=1e-9)
    with pytest.raises(ValueError):
        g.transaction_cost(50.0, 100, bid=50.02, ask=50.01)
    # Kelly net of costs: zero exactly at p* = (1+c)/(1+b), positive above it.
    b, unit, cost = 1.5, 0.04, 0.004
    c = cost / unit
    p_star = (1 + c) / (1 + b)
    at = g.size_position(
        1.0, 1e6, 100.0, win_prob=p_star, round_trip_cost=cost, risk_unit=unit
    )
    above = g.size_position(
        1.0, 1e6, 100.0, win_prob=p_star + 0.05, round_trip_cost=cost, risk_unit=unit
    )
    gross = g.size_position(1.0, 1e6, 100.0, win_prob=p_star + 0.05)
    assert at.quantity == 0.0 and 0.0 < above.quantity < gross.quantity
    f_expected = 0.5 * ((p_star + 0.05) * (1 + b) - (1 + c)) / ((b - c) * (1 + c))
    assert above.kelly_fraction == pytest.approx(f_expected, rel=1e-12)


def test_strategy_breaker_false_alarm_rate_is_alpha():
    """2000 zero-edge strategies of 50 iid N(0, 1%) bets at α = 5%.

    The breaker uses the normal quantile, so the true rate is P(t₄₉ < −1.645)
    ≈ 5.3%. Expected trips ≈ 106, sd ≈ √(2000·0.053·0.947) ≈ 10; ±45 is 4.5 sd
    (false-failure rate < 1e-5). The seed fixes the draw.
    """
    rng = random.Random(20261230)
    trips = sum(
        g.strategy_breaker(
            [rng.gauss(0, 0.01) for _ in range(50)], alpha=0.05, min_obs=30
        )["trip"]
        for _ in range(2000)
    )
    assert abs(trips - 106) <= 45, trips
    # And it does find a real loss: mean −0.5% per bet on 1% noise, n = 50.
    loser = [rng.gauss(-0.005, 0.01) for _ in range(50)]
    assert g.strategy_breaker(loser)["trip"]


def test_portfolio_breaker_latches_at_the_limit():
    assert g.portfolio_breaker(90.0, 100.0, None, 0.10, 0.03)[
        "trip"
    ]  # 1 − 0.9 = 0.0999…98
    assert not g.portfolio_breaker(91.0, 100.0, 92.0, 0.10, 0.03)["trip"]


def test_size_with_costs_is_never_above_the_cost_free_size_and_errs_high():
    """Impact is estimated at the cost-free size Q0 ≥ the net size, so it is an
    upper bound on the impact actually paid (impact is increasing in Q)."""
    from quant_engine.risk import gateway as g

    gross = g.size_position(0.6, nav=1.0, price=1.0, max_position_pct=1.0, min_quantity=0.0)
    net, cost = g.size_with_costs(0.6, 1_000_000, 100.0, daily_vol=0.02, horizon_days=5,
                                  position_scale=0.2, adv=2_000_000)
    assert 0 < net.kelly_fraction < gross.kelly_fraction
    q_net = 1_000_000 * net.kelly_fraction * 0.2 / 100.0
    at_net = g.transaction_cost(100.0, q_net, adv=2_000_000, daily_vol=0.02, holding_days=5,
                                opens_short=False)
    assert cost.impact >= at_net.impact


def test_size_with_costs_no_volatility_is_no_bet():
    from quant_engine.risk import gateway as g

    net, cost = g.size_with_costs(0.6, 1e6, 100.0, daily_vol=None, horizon_days=5)
    assert net.kelly_fraction == 0.0 and cost is None and "volatility" in net.reason
    zero, c0 = g.size_with_costs(0.0, 1e6, 100.0, daily_vol=0.02, horizon_days=5)
    assert zero.kelly_fraction == 0.0 and c0 is None  # no information, no bet, no cost


def test_probable_split_binding_flags_splits_and_bad_prints_only():
    from quant_engine.risk import gateway as g

    assert g.probable_split([0.01, -0.5, 0.02]) == (1, -0.5)       # 2-for-1 unadjusted
    assert g.probable_split([0.01, 2.0]) == (1, 2.0)               # 1-for-3 reverse
    assert g.probable_split([0.01, float("nan")])[0] == 1          # bad print
    assert g.probable_split([0.01, -0.35, 0.02]) is None           # a real crash, not a ratio
    assert g.probable_split([]) is None
