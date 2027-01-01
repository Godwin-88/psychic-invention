"""Event contracts through Python: units and refusals; the theory is tested in Rust (`src/digital.rs`)."""
import pytest
from quant_engine import digital
from quant_engine.risk import gateway


def test_examples_of_the_books():
    assert digital.value(10, 10, digital.SECONDS_PER_YEAR, 0.2, rate=0.05) == pytest.approx(0.532, abs=5e-4)      # Baxter & Rennie 3.17
    assert digital.value(1, 1, digital.SECONDS_PER_YEAR, 0.25, slope=-0.3) == pytest.approx(0.569, abs=5e-4)      # Gatheral ch. 8
    assert digital.value(100.2, 100, 300, 0.5) == pytest.approx(0.90, abs=5e-3)
    assert digital.value(100.2, 100, 300, 0.5) + digital.value(100.2, 100, 300, 0.5, up=False) == 1
    assert (round(digital.not_behind(30, 0.45, 0.5), 3), round(digital.not_behind(300, 0.45, 0.5), 3)) == (0.355, 0.046)
    for bad in (dict(spot=0), dict(sigma=0), dict(spot=float("nan"))):
        with pytest.raises(ValueError):
            digital.value(**{"spot": 1, "strike": 1, "seconds": 60, "sigma": 0.5, **bad})


def test_record_and_stake():
    r = digital.record([{"window": str(i), "fair": 0.7, "up": True, "paid": 0.5, "bought_up": True} for i in range(20)])
    assert r["bets"] == 20 and r["luck"] < 1e-5 and r["band"] > 0
    assert digital.stake(0.5, 0.01, 0.6, 0.04, 100_000, 0.9, 0.3)["contracts"] == 490
    assert digital.record([])["luck"] is None


def _ask(qty, events, **limits):
    i = gateway.event_contract("EC:aaaaaaaaaaaa:U")
    request = gateway.build_request(gateway.OrderProposal(i, "buy", qty), gateway.PortfolioSnapshot(equity=100_000, peak_equity=100_000, day_start_equity=100_000),
                                    {i.symbol: gateway.Quote(0.49, 0.50, 1000.0)}, gateway.RiskLimits(**limits), 1000.0)
    return gateway.evaluate_request({**request, "context": {"rules": 6, "events": events}})


def test_the_gate_keeps_event_contracts_small():
    w = {"EC:aaaaaaaaaaaa:U": {"window": "BTC 2027-01-01T00:05Z", "left": 0.9, "deviations": 0.2}}
    fails = lambda d: [c.name for c in d.checks if not c.passed]
    assert _ask(499, w).approved
    assert fails(_ask(501, w)) == ["event_stake"]
    assert fails(_ask(100, {})) == ["event_window"]
    assert fails(_ask(100, {"EC:aaaaaaaaaaaa:U": {"window": "x", "left": 0.19, "deviations": 0.9}})) == ["event_window"]
    assert fails(_ask(100, {"EC:aaaaaaaaaaaa:U": {"window": "x", "left": 0.19, "deviations": None}})) == ["event_window"]
    assert fails(_ask(499, w, max_event_window_pct=0.002)) == ["event_window_stake"]


def test_a_run_of_wins_and_evenly_spread_points():
    from quant_engine import _core, alpha
    assert alpha.run_chance(100, 8, 0.55) == pytest.approx(0.31, abs=0.01)
    assert _core.price_even(42, 40, 0.5, 0.1, 0.2) == pytest.approx(_core.price_call(42, 40, 0.5, 0.1, 0.2), abs=0.003)
