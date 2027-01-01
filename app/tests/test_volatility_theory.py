"""Volatility and regimes through the Python interface: published numbers, identities, and what must be refused.

The numerical tests of the methods themselves are in Rust (`src/vol/`, `src/risk/hmm.rs`)."""

import math
import random

import pytest

from quant_engine import vol
from quant_engine.risk import regime


def bars(n, seed=1, sigma=0.01, steps=40):
    g = random.Random(seed)
    c, out = 100.0, []
    for _ in range(n):
        o = p = hi = lo = c
        for _ in range(steps):
            p *= math.exp(sigma / math.sqrt(steps) * g.gauss(0, 1))
            hi, lo = max(hi, p), min(lo, p)
        out.append((o, hi, lo, p))
        c = p
    return out


def test_the_forecast_of_steady_prices_is_their_volatility():
    # Over 48 series of 1,200 days the forecast had mean 1.00 and standard deviation .042 of the truth.
    # Six series: four standard errors are .07 (one false alarm in 15,000).
    f = [vol.forecast(bars(1200, seed), 21) for seed in range(6)]
    assert sum(x["vol"] for x in f) / 6 == pytest.approx(0.01 * math.sqrt(252), rel=0.07)
    assert all(x["vol_risk"] >= x["vol"] and x["slope"] > 0 for x in f)


def test_closes_only_is_the_way_out_and_says_why():
    f = vol.forecast(bars(400), 21)
    assert f["method"] == "ewma" and "750" in f["why"] and f["slope"] == 0.8
    assert vol.forecast(bars(1200), 5, history=True, closes_only=True)["history"]


@pytest.mark.parametrize("bad", [dict(horizon=0), dict(horizon=300), dict(implied=[0.2]), dict(events=[True])])
def test_impossible_requests_are_errors(bad):
    with pytest.raises(ValueError):
        vol.forecast(bars(300), **{"horizon": 21, **bad})
    with pytest.raises(ValueError):
        vol.forecast([(1.0, float("nan"), 1.0, 1.0)] * 300, 21)
    with pytest.raises(ValueError, match="251"):
        vol.forecast(bars(100), 21)


def test_an_event_between_two_expiries():
    """45% at 18 days and 35% at 46 days: 26.7% between them, an event of 8.05%, a move of 6.4% (plan SR5)."""
    e = vol.event(0.45, 18 / 365, 0.35, 46 / 365)
    assert (round(e["between"], 3), round(e["sd"], 4), round(e["move"], 3)) == (0.267, 0.0805, 0.064)
    assert vol.event(0.2, 0.1, 0.25, 0.3)["move"] is None


def smile(tau, k):
    return math.sqrt(0.04 + 0.02 * (math.sqrt((k - 0.02) ** 2 + 0.01) - 0.4 * k)) * (1 + 0.02 * math.sqrt(tau))


def test_a_surface_gives_its_quotes_back_and_refuses_a_calendar_arbitrage():
    ex = [{"tau": t, "forward": 100.0, "points": [(100 * math.exp(k / 50), smile(t, k / 50)) for k in range(-15, 11)]} for t in (0.1, 0.3)]
    s = vol.surface(ex)
    assert vol.at(s, [(0.0, 0.1), (-0.2, 0.3), (0.0, 0.31)])[:2] == pytest.approx([smile(0.1, 0), smile(0.3, -0.2)], abs=2e-3)
    assert vol.at(s, [(0.0, 0.31)]) == [None]
    s["slices"][0]["svi"], s["slices"][1]["svi"] = s["slices"][1]["svi"], s["slices"][0]["svi"]
    with pytest.raises(ValueError, match="calendar"):
        vol.at(s, [(0.0, 0.2)])
    ex[0]["points"] = [(k, 2.5 * v) for k, v in ex[0]["points"]]
    with pytest.raises(ValueError):
        vol.surface(ex)


def test_the_cone():
    r = [math.log(b[3] / b[0]) for b in bars(600)]
    c = vol.cone(r, 21)
    assert c == sorted(c) and c[0] < 0.01 * math.sqrt(252) < c[4]
    assert vol.cone(r[:30], 21) is None


def test_regimes_are_filtered_and_never_smoothed():
    g = random.Random(3)
    days = [[(0.005 if (i // 100) % 2 == 0 else 0.02) * g.gauss(0, 1)] for i in range(1200)]
    m = regime.fit(days, ["t5"], 2, [1e-4])
    p = regime.filtered(m, days)
    assert m["scale"][0][0] < m["scale"][1][0]
    assert p[380][1] > 0.9 and p[290][1] < 0.1
    # The past does not change when days are added, and a restart from a stored day goes on the same way.
    assert regime.filtered(m, days[:600]) == p[:600]
    # (to the last digit that a number keeps on its way through JSON).
    later = regime.filtered(m, days[600:], yesterday=p[599])
    assert all(x == pytest.approx(y, abs=1e-12) for x, y in zip(later, p[600:]))
    assert not [n for n in dir(regime) if "smooth" in n]
    with pytest.raises(ValueError):
        regime.filtered({**m, "moves": [[0.5, 0.4], [0.5, 0.5]]}, days)
