"""The gate's rules 5: the whole book at today's volatility, on a grid, and at its worst correlation.

- A new view can only raise the charge: for random books VaR under rules 5 is at least that of rules 4, and a stored
  rules-4 request gives the decision it gave before.
- Short convexity: ten at-the-money straddles on $100,000 are refused by the scenario grid, while delta says nothing.
- Largest loss without a model (Taleb, *Dynamic Hedging*, ch. 13): an iron condor loses its width less its credit.
- An exit is never refused for any of these; what cannot be revalued stops new risk only.
"""

import json
import math
import random
import time
from dataclasses import replace
from datetime import date, timedelta

import pytest

from quant_engine.risk import gateway as g

NOW = 1_795_014_000.0
TODAY = date(2026, 11, 18)
EXP = TODAY + timedelta(days=30)


def returns(seed, sd=0.01, beta=0.0, on=None, n=500):
    r = random.Random(seed)
    own = [r.gauss(0, sd) for _ in range(n)]
    return [beta * m + o for m, o in zip(on, own)] if on else own


SPY = returns(1)
HIST = {"SPY": SPY, "QQQ": returns(2, 0.004, 1.1, SPY), "AAPL": returns(3, 0.015, 1.0, SPY), "TLT": returns(4, 0.008, -0.2, SPY)}


def quote(px, iv=None, und=None):
    w = min(0.0005, 0.01) * px
    return g.Quote(px - w, px + w, NOW - 1, implied_vol=iv, underlying_price=und,
                   pricing={"rate": 0.0, "dividends": [], "american": True} if und else None)


def price(s, k, iv, right, days=30):
    from quant_engine import options

    return options.greeks([options.Contract(s, k, days / 365, 0.0, right, sigma=iv)])[0]["price"]


def option(und, k, right, spot=100.0, iv=0.2, exp=EXP):
    sym = f"{und}{exp:%y%m%d}{right[0].upper()}{int(k * 1000):08d}"
    return g.option(sym, und, k, exp, right), {sym: quote(price(spot, k, iv, right, (exp - TODAY).days), iv, spot)}


def ask(orders, holdings=(), quotes=None, equity=100_000.0, rules=5, hist=None, limits=None, open_orders=(), **ctx):
    hist = HIST if hist is None else hist
    q = {k: quote(100.0) for k in ["SPY", "QQQ", "AAPL", "TLT", "NEW"]}
    q.update(quotes or {})
    insts = [o.instrument for o in orders] + [h.instrument for h in holdings]
    unds = {i.option.underlying if i.option else i.symbol for i in insts}
    context = {"rules": rules, "proxies": {}, "no_history": {}, "market_vol": 0.01, "funds": ["SPY", "QQQ", "TLT"],
               "volume": {i.symbol: 1e9 for i in insts}, "open_interest": {i.symbol: 1e9 for i in insts},
               "sessions_to_expiry": {i.symbol: 21 for i in insts}, **ctx}
    snap = g.PortfolioSnapshot(equity=equity, holdings=list(holdings), peak_equity=equity, day_start_equity=equity, today=TODAY,
                               returns_history={u: hist[u] for u in unds if u in hist}, open_orders=list(open_orders))
    lim = limits or g.RiskLimits(max_concentration_pct=5, max_gross_exposure_pct=10, max_spread_bps=5000)
    return g.build_request(orders[0], snap, q, lim, NOW, legs=list(orders[1:]), context=context)


def value(d, name):
    return next(c for c in d.checks if c.name == name)


def straddles(n, side="sell"):
    c, qc = option("SPY", 100, "call")
    p, qp = option("SPY", 100, "put")
    return [g.OrderProposal(c, side, n), g.OrderProposal(p, side, n)], {**qc, **qp}


def test_a_new_view_never_lowers_the_charge_and_old_decisions_stand():
    r = random.Random(5)
    for _ in range(40):
        held = [g.Holding(g.equity(k), r.choice([-1, 1]) * r.randint(1, 400)) for k in ("SPY", "QQQ", "TLT")]
        order = [g.OrderProposal(g.equity("AAPL"), r.choice(["buy", "sell"]), r.randint(1, 300))]
        four, five = (g.evaluate_request(ask(order, held, rules=k)) for k in (4, 5))
        assert value(five, "var_budget").value >= value(four, "var_budget").value - 1e-12
        assert not any(c.name == "scenario" for c in four.checks)
    again = ask(order, held)
    assert g.evaluate_request(again).to_dict() == g.evaluate_request(json.loads(json.dumps(again))).to_dict()


def test_ten_straddles_are_refused_by_the_grid():
    legs, quotes = straddles(10)
    lim = g.RiskLimits(allow_uncovered_calls=True, max_spread_bps=5000, max_concentration_pct=5)
    d = g.evaluate_request(ask(legs, quotes=quotes, limits=lim))
    grid = value(d, "scenario")
    assert not grid.passed and "volatility +25 points" in grid.detail
    # Delta is next to nothing; the smaller trade passes everything but is charged in proportion.
    assert value(d, "dollar_delta").value < 6_000
    one = g.evaluate_request(ask(straddles(1)[0], quotes=quotes, limits=lim))
    assert value(one, "scenario").value == pytest.approx(grid.value / 10, rel=1e-9)
    # Buying them back is an exit, whatever the grid says of what is left.
    held = [g.Holding(o.instrument, -10) for o in legs]
    out = g.evaluate_request(ask(straddles(4, "buy")[0], held, quotes, limits=lim))
    assert out.risk_reducing and out.approved, out.reason


def test_an_iron_condor_loses_its_width_less_its_credit():
    legs, quotes, net = [], {}, 0.0
    for k, right, side in [(90, "put", "buy"), (95, "put", "sell"), (105, "call", "sell"), (110, "call", "buy")]:
        i, q = option("SPY", k, right)
        legs.append(g.OrderProposal(i, side, 1))
        quotes |= q
        net += (1 if side == "sell" else -1) * q[i.symbol].mid
    d = g.evaluate_request(ask(legs, quotes=quotes))
    assert value(d, "option_loss").value == pytest.approx((5 - net) * 100 / 100_000, rel=1e-9)
    # No figure of volatility enters. Thirty of them can lose more than a tenth of the account.
    many = [g.OrderProposal(o.instrument, o.side, 30) for o in legs]
    assert not value(g.evaluate_request(ask(many, quotes=quotes)), "option_loss").passed
    # A covered call adds nothing to what the shares can lose; the same call naked is refused.
    call, q = option("SPY", 105, "call")
    sell = [g.OrderProposal(call, "sell", 1)]
    covered = g.evaluate_request(ask(sell, [g.Holding(g.equity("SPY"), 100)], q))
    assert value(covered, "option_loss").value == 0 and value(covered, "uncovered_calls").passed
    assert not value(g.evaluate_request(ask(sell, quotes=q)), "uncovered_calls").passed
    # A longer option does not protect after it is gone: short March, long January.
    near, q1 = option("SPY", 110, "call")
    far, q2 = option("SPY", 105, "call", exp=EXP + timedelta(days=60))
    bad = g.evaluate_request(ask([g.OrderProposal(near, "buy", 1), g.OrderProposal(far, "sell", 1)], quotes={**q1, **q2}))
    good = g.evaluate_request(ask([g.OrderProposal(far, "buy", 1), g.OrderProposal(near, "sell", 1)], quotes={**q1, **q2}))
    assert value(bad, "option_loss").value > 0.08 and value(good, "option_loss").value < 0.006


def test_a_hedge_with_an_unknown_name_gets_no_credit():
    alone = g.evaluate_request(ask([g.OrderProposal(g.equity("SPY"), "buy", 200)]))
    against = g.evaluate_request(ask([g.OrderProposal(g.equity("SPY"), "buy", 200)], [g.Holding(g.equity("NEW"), -200)], proxies={"NEW": SPY}))
    assert value(against, "var_budget").value > value(alone, "var_budget").value
    # A good hedge is credited in VaR, and tested for coming loose.
    hedged = g.evaluate_request(ask([g.OrderProposal(g.equity("SPY"), "buy", 200)], [g.Holding(g.equity("QQQ"), -180)]))
    assert value(hedged, "var_budget").value < value(alone, "var_budget").value
    assert value(hedged, "correlation_stress").value > 1.5 * value(hedged, "var_budget").value


def test_a_failed_score_raises_the_charge():
    o = [g.OrderProposal(g.equity("SPY"), "buy", 300)]
    a, b = (value(g.evaluate_request(ask(o, charge=k)), "var_budget") for k in (1.0, 1.5))
    assert b.value == pytest.approx(1.5 * a.value, rel=1e-12) and "too low" in b.detail


def test_what_cannot_be_revalued_stops_new_risk_only():
    opt, q = option("SPY", 100, "put")
    q[opt.symbol] = replace(q[opt.symbol], implied_vol=None)
    held = [g.Holding(opt, 2), g.Holding(g.equity("SPY"), 50)]
    new = g.evaluate_request(ask([g.OrderProposal(g.equity("TLT"), "buy", 1)], held, q))
    assert not new.approved and not value(new, "scenario").passed
    assert g.evaluate_request(ask([g.OrderProposal(g.equity("SPY"), "sell", 10)], held, q)).approved


def test_orders_on_their_way_count_filled_where_that_is_worse():
    o = [g.OrderProposal(g.equity("SPY"), "buy", 100)]
    plain, buy, sell = (value(g.evaluate_request(ask(o, open_orders=x)), "scenario").value
                        for x in ([], [g.OpenOrder("a", g.equity("SPY"), "buy", 100)], [g.OpenOrder("a", g.equity("SPY"), "sell", 50)]))
    # 100 shares: 20% alone is the worst, 2% of the account; a resting sale gives no room.
    assert plain == pytest.approx(0.02, rel=1e-9) and buy == pytest.approx(0.04, rel=1e-3) and sell == plain


def test_the_page_shows_the_gates_figures():
    legs, quotes = straddles(1)
    held = [g.Holding(legs[0].instrument, -1), g.Holding(legs[1].instrument, -1), g.Holding(g.equity("SPY"), 100), g.Holding(g.equity("QQQ"), -50)]
    req = ask([g.OrderProposal(g.equity("SPY"), "buy", 1e-9)], held, quotes)
    d = g.evaluate_request(req)
    snap = g.PortfolioSnapshot(equity=100_000.0, holdings=held, today=TODAY, returns_history=req["portfolio"]["returns_history"])
    q = {k: quote(100.0) for k in ("SPY", "QQQ")} | quotes
    r = g.report(snap, q, req["context"], g.RiskLimits(), NOW)
    assert r["charged"] / 1e5 == pytest.approx(value(d, "var_budget").value, rel=1e-6)
    assert r["worst"]["loss"] / 1e5 == pytest.approx(value(d, "scenario").value, rel=1e-6)
    assert max(r["failing"]) / 1e5 == pytest.approx(value(d, "correlation_stress").value, rel=1e-6)
    assert r["option_loss"] / 1e5 == pytest.approx(value(d, "option_loss").value, abs=1e-9)
    assert r["weighted_vega"] / 1e5 == pytest.approx(value(d, "vega_by_maturity").value, rel=1e-6)
    assert r["unknown"] == [] and len(r["grid"]) == 2 * 9 * 4 and set(r["alone"]) == {"SPY", "QQQ"}
    assert r["es"] >= 0 and r["var"]["plain"] <= r["charged"]


def test_scores_of_forecasts():
    good = [{"loss": -1.0, "var": 1.0, "var_es": 0.9, "es": 1.1}] * 250
    bad = [{"loss": 2.0 if i < 10 else -1.0, "var": 1.0, "var_es": 0.9, "es": 1.1} for i in range(250)]
    assert g.backtest(good)["charge"] == 1.0 and g.backtest(good[:20])["verdict"] == "short"
    assert g.backtest(bad)["verdict"] == "bad" and g.backtest(bad)["charge"] == 1.5
    with pytest.raises(ValueError):
        g.backtest([{"loss": math.nan, "var": 1.0, "var_es": 0.9, "es": 1.1}])


def test_a_book_of_ten_options_is_decided_quickly():
    held, quotes = [], {}
    for k in range(90, 110, 2):
        i, q = option("SPY", k, "put" if k < 100 else "call")
        held.append(g.Holding(i, 1))
        quotes |= q
    req = ask([g.OrderProposal(g.equity("SPY"), "buy", 1)], held, quotes)
    t = time.perf_counter()
    g.evaluate_request(req)
    took = time.perf_counter() - t
    print(f"ten options: {took * 1000:.0f} ms")
    assert took < 3.0
