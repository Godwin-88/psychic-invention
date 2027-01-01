"""Corrections to theory, the five gates and the graph network, through the Python interface (GraphAlpha plan SBR3, SBR4, GDR6)."""

import json
import pathlib

import numpy as np
import pytest
from quant_engine import hedging, learning, portfolio

MONTH = {"vol": 0.2, "nervous": 1.5, "enter": 0.02, "leave": 0.05, "freedom": 4, "cost": 0.003, "risk_aversion": 0.1}


def test_every_action_sees_the_same_month():
    v = np.array(learning.hedge_scores(MONTH, [{"width": 1, "centre": 0}, {"width": 1, "centre": 0}, {"width": 3, "centre": 0.3}], 5, 200))
    assert (v[:, 0] == v[:, 1]).all() and not (v[:, 0] == v[:, 2]).all()
    with pytest.raises(ValueError):
        learning.hedge_scores(MONTH, [{"width": 3.5, "centre": 0}], 1, 1)


def test_gates_and_actions():
    d = learning.gate({"gate": "shadow", "gains": [1.0, 2.0] * 30})
    assert d["passed"] and d["bound"] > 0
    # Sutton & Barto example 5.5 in small: every return that follows the rule is 1, so the weighted estimate is 1 at once.
    r = learning.replayed([(0.0, 0.0)] * 90 + [(1.0, 2.0), (1.0, 1024.0)])
    assert r["weighted"] == 1.0 and abs(r["plain"] - 1) > 5 and r["effective"] < 1.01
    rule = {"use": "hedge_band", "correction": {"width": 0.7, "centre": 0.0}, "range": {"cost": [0.0005, 0.003]}}
    assert learning.act(rule, {"cost": 0.001})["learned"] and not learning.act(rule, {"cost": None})["learned"] and not learning.act(rule, {})["learned"]
    with pytest.raises(ValueError):
        learning.gate({"gate": "shadow", "gains": [1.0] * 60, "note": "unknown fields are refused"})


def test_advice_with_a_correction():
    ask = dict(symbol="X", net_delta=200.0, gamma=92.7, spot=100.0, cost=0.0005, volatility=0.15, years=30 / 365, equity=10_000.0)
    plain, narrow = hedging.advise(**ask), hedging.advise(**ask, correction={"width": 0.7, "centre": 0.0})
    assert narrow["band"] == pytest.approx(0.7 * plain["band"]) and narrow["trade"] < plain["trade"] < 0


def test_the_network_agrees_with_pytorch():
    """Weights and forecasts written by PyTorch 2.7.1 (`research/graph_net` of GraphAlpha): a net with a memory and two kinds of links."""
    d = json.loads((pathlib.Path(__file__).parent / "data" / "graph_net.json").read_text())
    for case in d:
        got = portfolio.net_forecast(case["net"], case["weeks"])
        assert np.abs(np.array(got) - case["forecast"]).max() < 1e-5
