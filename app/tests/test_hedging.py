"""The functions of 0.9.0 through Python; the theory tests are beside the Rust code."""

import pytest
from quant_engine import hedging
from quant_engine.options import Contract, greeks


def test_band_and_simulation():
    a = hedging.advise("X", 200, 92.7, 100, 0.0005, 0.15, 30 / 365, 10_000)
    assert a["trade"] == -113 and a["band"] == pytest.approx(86.4, abs=0.1)
    week = hedging.simulate(49, 50, 20 / 52, 0.2, 0.2, 20, 20_000, rate=0.05, drift=0.13)
    assert week["performance"] == pytest.approx(0.19, abs=0.02)                 # Hull, Table 18.4
    assert hedging.simulate(49, 50, 20 / 52, 0.2, 0.2, 20, 5_000, rule="stop_loss")["performance"] > 0.7
    assert hedging.simulate(100, 100, 0.1, 0.2, 0.2, 20, 5_000, cost=0.001, rule="band", risk_aversion=3)["cost"] > 0
    with pytest.raises(ValueError):
        hedging.simulate(100, 100, 0.1, 0.2, 0.2, 20, rule="band")
    with pytest.raises(ValueError):
        hedging.advise("X", 200, float("nan"), 100, 0.0005, 0.15, 30 / 365, 10_000)


def test_a_dearer_sale_earns_the_difference():
    """Hedged daily, the seller earns about vega times (implied less realised) (Sinclair, ch. 1)."""
    c = Contract(100, 100, 30 / 365, 0, "call", sigma=0.25, american=False)
    g = greeks([c])[0]
    r = hedging.simulate(100, 100, 30 / 365, 0.25, 0.20, 63, 40_000, seed=3)
    assert r["mean"] * r["price"] == pytest.approx(5 * g["vega"], rel=0.06)


def test_split_insurance_ruin_and_tail():
    s = hedging.split(Contract(100, 100, 30 / 365, 0, "call", sigma=0.2, american=False), 90, 0.35, 1, 1)
    assert s["actual"] == pytest.approx(-1.6037, abs=1e-4) and s["large"]
    assert sum(s["exact"].values()) == pytest.approx(s["actual"], abs=1e-12)
    assert hedging.insurance(500_000, 2, 1000, 450_000, 0.25, 0.12, 0.04, 0.04) == {"strike": pytest.approx(960), "contracts": pytest.approx(10)}
    assert hedging.ruin_floor(0.5, 0, 1, 0.03) == pytest.approx(0.0244, abs=6e-5)
    assert hedging.tail_ratio(100, 90, 80, 3) == pytest.approx(0.2305, abs=5e-5)
    puts = [(k, 1.3 * hedging.tail_ratio(100, 90, k, 2.3)) for k in (88, 84, 80)]
    assert hedging.tail_fit(100, puts)["alpha"] == pytest.approx(2.3, abs=1e-4)
    assert hedging.skew_delta(0.5, 0.2, -0.005) == pytest.approx(0.4)
