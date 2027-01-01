"""The functions of 0.8.0 through Python: report cards, admission, speed, counts, formulas, networks, relative returns."""
import math
import random

import pytest
from quant_engine import alpha, portfolio


def test_the_tables_of_evidence():
    assert alpha.needed(0.05, 625, 0.95) == pytest.approx(1526, rel=2e-3) and alpha.needed(0.10, 625, 0.95) == pytest.approx(569, rel=2e-3)
    assert alpha.needed(-0.01, 625, 0.95) is None and alpha.breadth(5, 1.0, 5) == pytest.approx(50.4)


def test_report_cards():
    g = random.Random(1)
    f = [g.gauss(0, 1) for _ in range(2000)]
    card = alpha.point_card(f, [0.7 * x + g.gauss(0, 1) for x in f], 1)
    assert card["faults"] == ["exaggerates"] and card["slope"]["estimate"] == pytest.approx(0.7, abs=0.07)   # 3 errors of .022
    even = alpha.share_card([g.random() for _ in range(2000)], 1)
    assert even["enough"] and len(even["bars"]) == 20 and sum(even["bars"]) == pytest.approx(1)
    assert alpha.compare_losses([1.0] * 50, [1.0] * 50, 1) is None


def test_a_source_must_beat_the_simplest_answer():
    came = [i % 7 < 4 for i in range(1000)]
    assert not alpha.direction([True] * 1000, came)["admitted"]
    good = alpha.direction([c if i % 5 else not c for i, c in enumerate(came)], came)
    assert good["admitted"] and sum(good["table"]) == 1000 and good["visible"] == pytest.approx(0.0393, abs=1e-4)


def test_model_card_speed_and_surprise():
    g = random.Random(2)
    x = [[g.gauss(0, 1), g.gauss(0, 1)] for _ in range(600)]
    y = [0.4 * a + g.gauss(0, 1) for a, _ in x]
    folds = [{"train": (0, b), "test": (b + 5, b + 200), "inside": y[:b], "outside": [0.0] * 195} for b in (200, 400)]
    card = alpha.model_card({"inputs": x, "outcome": y, "session": list(range(600)), "horizon": 5, "folds": folds})
    assert not card["admitted"] and card["model"]["inside"] == 0.0
    scores = [[g.gauss(0, 1) for _ in range(4)] + [None] for _ in range(400)]
    s = alpha.speed(scores, [[g.gauss(0, 0.01) for _ in range(4)] + [None] for _ in range(400)], 0.0005)
    assert len(s["versions"]) == 6 and s["versions"][3]["traded"] < s["versions"][0]["traded"] and s["sessions"] == 400
    assert alpha.surprise([{"past": 3, "now": 9}], 7, 1.0) is None and alpha.surprise([{"past": 3, "now": 9}], 9, 1.0)["p"] < 1e-4


def test_formulas_run_and_never_guess():
    price = [500 - 0.8 * i for i in range(21)]
    assert alpha.formula_value("price / lag(price, 20) - 1", {"price": price}) == pytest.approx(-0.032, abs=1e-15)
    assert alpha.formula_inputs("lag(price, 20) + vol") == {"price": 20, "vol": 0}
    with pytest.raises(ValueError, match="not computable"):
        alpha.formula_inputs("__import__('os')")
    with pytest.raises(ValueError, match="needed"):
        alpha.formula_value("lag(price, 21)", {"price": price})


def test_relative_returns_offsets_and_factors():
    left = portfolio.relative(0.03, 0.01, 1.2, 0.02, 0.5, 1.1)
    assert left == pytest.approx(0.03 - 0.012 - 0.5 * (0.02 - 0.011))
    assert portfolio.relative(0.03, 0.01, 1.2) == pytest.approx(0.018)
    spy, funds = portfolio.offsets([1.0], [1.2], [0], [0.5], [1.1])
    assert spy == pytest.approx(-1.2 + 0.55) and funds == [-0.5]
    m = portfolio.matched([[1, 0], [0, 1]], [[0, -1], [1, 0]], [2.0, 1.0])
    assert m["continues"] == [1, 0] and m["sign"] == [-1.0, 1.0] and m["changed"] == [False, False]


def test_reversion_and_networks():
    g = random.Random(3)
    d, moves = 0.0, []
    for _ in range(1500):
        was, d = d, 0.85 * d + g.gauss(0, 0.01)
        moves.append(d - was)
    assert portfolio.reversion(moves)["verdict"] == "turns back" and portfolio.reversion(moves[:200])["verdict"] == "cannot tell"
    a = portfolio.concentration(["A", "B", "C", "D"], [(0, 1, 1.0), (2, 3, 1.0)], [0.6, 0.3, 0.1, 0.0], shock=[0, 1, 0, 0])
    assert a["groups"]["count"] == 2 and a["largest"][1] == pytest.approx(0.9) and math.isclose(a["loss"][1], 4 / 3) and math.isclose(a["loss"][0], 0.5 * a["loss"][1], rel_tol=1e-9) is True
    assert portfolio.neighbours([(0, 1, 1.0)], [None, 2.0]) == [2.0, None]
    assert len(portfolio.random_links(4, [(0, 1, 1.0), (0, 2, 1.0)], 0)) == 2


def test_price_signals_on_relative_returns():
    g = random.Random(4)
    market = [g.gauss(0, 0.01) for _ in range(300)]
    names = [[m + g.gauss(0, 0.01) for m in market] for _ in range(12)]
    days = alpha.behaviour(names, market, [], [None] * 12, 290)
    assert len(days) == 10 and len(days[0]["rows"]) == 12 and days[0]["rows"][0]["outcome"] is not None and days[-1]["rows"][0]["outcome"] is None
    assert max(abs(r["reversal"]) for r in days[0]["rows"]) <= 1
    assert abs(alpha.mean_correlation([[r[i] - m for i, m in enumerate(market)] for r in names])) < 0.06
