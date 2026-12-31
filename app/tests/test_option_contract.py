"""One contract, one price: Hull's examples through Python, and the gate's rules 4 (BR3, HR4, HR6, SR4, TDR11)."""

import math
from dataclasses import replace
from datetime import date, datetime, timezone

import pytest

from quant_engine import options as O
from quant_engine.risk import gateway as G
from quant_engine.vol import implied_vol_bs

NOW = 1_795_014_000.0
TODAY = datetime.fromtimestamp(NOW, timezone.utc).date()
EXPIRY = date(2027, 3, 19)
CALL = G.option("AAPL270319C00200000", "AAPL", 200, EXPIRY, "call")


def test_hull_currency_option_has_one_volatility_for_call_and_put():
    # Hull 20.1: AUD at 0.60, 5% at home, 10% abroad, one year, strike 0.59; call 0.0236 and put 0.0419: 14.5%.
    c = O.Contract(0.60, 0.59, 1.0, 0.05, "call", dividend_yield=0.10, american=False)
    assert O.implied_vol(c, 0.0236) == pytest.approx(0.145, abs=5e-4)
    put = 0.0236 - 0.60 * math.exp(-0.10) + 0.59 * math.exp(-0.05)
    assert put == pytest.approx(0.0419, abs=5e-5)
    assert O.implied_vol(replace(c, right="put"), put) == pytest.approx(O.implied_vol(c, 0.0236), abs=1e-6)


@pytest.mark.parametrize("k", [80, 100, 120])
@pytest.mark.parametrize("right", ["call", "put"])
def test_european_volatility_agrees_with_the_independent_solver(k, right):
    c = O.Contract(100, k, 0.5, 0.04, right, sigma=0.31, dividend_yield=0.01, american=False)
    p = O.greeks([c])[0]["price"]
    assert O.implied_vol(c, p) == pytest.approx(0.31, abs=1e-6)
    assert implied_vol_bs(p, 100, k, 0.04, 0.5, right, 0.01) == pytest.approx(0.31, abs=1e-6)


def test_forgetting_the_dividend_overprices_the_call():
    c = O.Contract(40, 40, 0.5, 0.09, "call", sigma=0.30, dividends=[(2 / 12, 0.5), (5 / 12, 0.5)])
    paid, forgotten = (g["price"] for g in O.greeks([c, replace(c, dividends=())]))
    assert paid == pytest.approx(3.72, abs=5e-3) and forgotten == pytest.approx(4.26, abs=1e-2)


def test_reasons_come_through():
    c = O.Contract(100, 90, 0.5, 0.04, "call")
    with pytest.raises(ValueError, match="below"):
        O.implied_vol(c, 5)
    assert O.greeks([replace(c, dividends=[(0.2, 500)])]) == [None]
    with pytest.raises(ValueError):
        O.greeks([replace(c, spot=float("nan"))])


def test_profit_at_expiry_is_the_payoff():
    c = O.Contract(100, 100, 30 / 365, 0.04, "call", sigma=0.2)
    p = O.greeks([c])[0]["price"]
    now, end = O.profit_grid([(c, 100, p)], [90, 100, 110], [0, 30])
    assert end == pytest.approx([-100 * p, -100 * p, 100 * (10 - p)])
    assert now[1] == pytest.approx(0, abs=1e-9) and now[0] > end[0]
    with pytest.raises(ValueError, match="too large"):
        O.profit_grid([(c, 1, p)], [100.0] * 300, list(range(300)))


# ── the gate ─────────────────────────────────────────────────────────────────
def decide(side="buy", rules=4, iv=0.25, pricing=True, problems=None, held=0.0):
    p = {"rate": 0.04, "dividends": [[0.1, 0.3]], "american": True} if pricing else None
    s = CALL.symbol
    ctx = {"rules": rules, "volume": {s: 1e5}, "open_interest": {s: 1e5}, "sessions_to_expiry": {s: 80.0}}
    return G.evaluate_request(G.build_request(
        G.OrderProposal(CALL, side, 1),
        G.PortfolioSnapshot(equity=1e6, today=TODAY, holdings=[G.Holding(CALL, held)] if held else [],
                            returns_history={"AAPL": [0.01 * (-1) ** i for i in range(300)]}),
        {s: G.Quote(9.9, 10.1, NOW, implied_vol=iv, underlying_price=200.0, pricing=p,
                    problem=(problems or {}).get(s)), "AAPL": G.Quote(199.9, 200.1, NOW)},
        now=NOW, context=ctx))


def failed(d):
    return {c.name for c in d.checks if not c.passed}


def test_the_gate_prices_with_the_same_contract_as_everyone():
    d = decide()
    assert d.approved, d.reason
    g = O.greeks([O.Contract(200, 200, (EXPIRY - TODAY).days / 365, 0.04, "call", sigma=0.25, dividends=[(0.1, 0.3)])])[0]
    delta = next(c for c in d.checks if "delta" in c.name)
    assert delta.value == pytest.approx(g["delta"] * 200 * 100, rel=1e-9)


def test_without_a_volatility_nothing_new_is_bought_but_an_exit_passes():
    assert not decide(iv=None).approved
    d = decide(iv=None, side="sell", held=2)
    assert d.approved, d.reason


def test_without_a_rate_the_new_rules_do_not_fall_back_to_a_default():
    assert not decide(pricing=False).approved
    assert decide(pricing=False, side="sell", held=2).approved


def test_a_failed_quote_test_stops_new_risk_and_not_an_exit():
    p = {CALL.symbol: "the butterfly 195/200/205 costs less than nothing"}
    d = decide(problems=p)
    assert failed(d) == {"option_quote"} and "butterfly" in d.reason
    d = decide(problems=p, side="sell", held=2)
    assert d.approved, d.reason


def test_older_rules_do_not_change():
    """Rules 3 used a default volatility; stored decisions must replay as they were made."""
    d = decide(rules=3, iv=None, pricing=False, problems={CALL.symbol: "x"})
    assert d.approved and not any(c.name == "option_quote" for c in d.checks)
