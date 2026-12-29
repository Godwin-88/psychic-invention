"""
Alpha layer against theory (Quant Engineering Standard §2).

- Forecast combination (Bates & Granger 1969; Grinold & Kahn ch. 10): a single
  source returns itself, equal and opposite forecasts cancel to no bet, the
  combination is invariant to scaling all weights, unproven sources (weight 0)
  carry no information.
- Information coefficient (Grinold & Kahn ch. 6): a forecaster whose score is
  a linear function of the outcome has IC = 1; an independent one has IC ≈ 0
  within the sampling error 1/√n (Fisher); shrinkage is precision weighted.
- Calibration (Think Bayes ch. 4): no evidence reproduces the engine's prior
  score → P(win) map exactly, so sizing does not change until outcomes arrive;
  a zero score is still no bet; well-calibrated forecasts have ECE ≈ 0 and
  Murphy's decomposition holds.
- Selection (Bailey & López de Prado 2012/2014; AFML ch. 7, 14): PSR(SR̂) = ½;
  DSR falls as trials grow and equals PSR(0) for one trial; Gaussian returns
  have skew ≈ 0 and kurtosis ≈ 3; purged folds never leak.
"""

import math
import random

import pytest

alpha = pytest.importorskip("quant_engine.alpha")
from quant_engine.risk.gateway import size_position  # noqa: E402


def test_combination_identities():
    one = alpha.combine([("quant", 0.42, 0.06)])
    assert one["score"] == pytest.approx(0.42, abs=1e-15) and one["agreement"] == 1.0
    opp = alpha.combine([("a", 0.7, 0.05), ("b", -0.7, 0.05)])
    assert opp["score"] == 0.0 and opp["agreement"] == 0.0
    a = alpha.combine([("a", 0.9, 1), ("b", -0.3, 2), ("c", 0.1, 5)])
    b = alpha.combine([("a", 0.9, 7), ("b", -0.3, 14), ("c", 0.1, 35)])
    assert a["score"] == pytest.approx(b["score"], abs=1e-15)
    assert alpha.combine([("llm", 0.95, 0.0)])["score"] == 0.0


def test_ic_perfect_and_independent_forecasters():
    rng = random.Random(11)
    xs = [rng.uniform(-1, 1) for _ in range(2000)]
    perfect = alpha.skill_posterior(
        alpha.skill_update(None, [(x, 0.02 * x) for x in xs], 1e9), 0.0, 0.0
    )
    assert perfect["ic_hat"] == pytest.approx(1.0, abs=1e-9)
    noise = [(x, rng.gauss(0, 0.01)) for x in xs]
    ind = alpha.skill_posterior(alpha.skill_update(None, noise, 1e9), 0.0, 0.0)
    # |IC| < 4/√n: two-sided false-alarm rate ≈ 6e-5 under independence.
    assert abs(ind["ic_hat"]) < 4 / math.sqrt(len(xs))
    assert ind["n_eff"] == pytest.approx(len(xs), rel=1e-12)


def test_unproven_source_has_zero_weight():
    s = alpha.skill_posterior(None, prior_ic=0.0, prior_n=50)
    assert s["weight"] == 0.0 and s["ic_post"] == 0.0


def test_no_evidence_calibration_reproduces_prior_sizing_exactly():
    scores = [i / 20 for i in range(1, 21)]
    probs = alpha.calibrate([], scores=scores)["win_probs"]
    for s, p in zip(scores, probs):
        base = size_position(s, 1e5, 100.0)
        cal = size_position(s, 1e5, 100.0, win_prob=p)
        assert cal.kelly_fraction == pytest.approx(base.kelly_fraction, abs=1e-12), s
    assert alpha.calibrate([], scores=[0.0])["win_probs"] == [pytest.approx(0.4)]
    assert size_position(0.0, 1e5, 100.0, win_prob=0.9).kelly_fraction == 0.0


def test_calibration_learns_observed_rates_and_metrics():
    # A bin that wins 20% of the time must pull P(win) below breakeven: no bet.
    buckets = [{"wins": 0, "n": 0}] * 4 + [{"wins": 2000, "n": 10000}]
    p = alpha.calibrate(buckets, scores=[0.9])["win_probs"][0]
    assert p < 0.4 and size_position(0.9, 1e5, 100.0, win_prob=p).kelly_fraction == 0.0
    rng = random.Random(3)
    probs = [rng.choice([0.1, 0.3, 0.5, 0.7, 0.9]) for _ in range(20000)]
    outs = [rng.random() < q for q in probs]
    m = alpha.calibration_metrics(probs, outs, 10)
    assert m["ece"] < 0.02  # calibrated by construction; ECE ~ O(1/√(n/bins))
    assert m["brier"] == pytest.approx(
        m["reliability"] - m["resolution"] + m["uncertainty"], abs=1e-12
    )


def test_psr_dsr_identities_and_gaussian_moments():
    rng = random.Random(5)
    r = [0.0008 + rng.gauss(0, 0.01) for _ in range(5000)]
    out = alpha.sharpe(r, n_trials=1)
    st = out["stats"]
    assert abs(st["skew"]) < 4 * math.sqrt(6 / len(r))
    assert st["kurtosis"] == pytest.approx(3.0, abs=4 * math.sqrt(24 / len(r)))
    assert out["dsr"] == pytest.approx(out["psr"], abs=1e-15)
    d = [alpha.sharpe(r, n_trials=n)["dsr"] for n in (1, 10, 100, 1000)]
    assert d == sorted(d, reverse=True) and d[0] > d[-1]


def test_promotion_gate():
    rng = random.Random(9)
    good = [0.004 + rng.gauss(0, 0.01) for _ in range(300)]
    paper = alpha.promotion(
        {
            "strategy": "m",
            "current": "shadow",
            "requested": "paper",
            "returns": good,
            "n_trials": 1,
        }
    )
    assert paper["approved"], paper["reason"]
    live = alpha.promotion(
        {
            "strategy": "m",
            "current": "paper",
            "requested": "live",
            "returns": good,
            "n_trials": 5,
        }
    )
    assert live["approved"], live["reason"]
    noise = [rng.gauss(0, 0.01) for _ in range(300)]
    bad = alpha.promotion(
        {
            "strategy": "n",
            "current": "paper",
            "requested": "live",
            "returns": noise,
            "n_trials": 200,
        }
    )
    assert not bad["approved"]
    assert alpha.promotion(
        {
            "strategy": "n",
            "current": "live",
            "requested": "shadow",
            "returns": [],
            "n_trials": 1,
        }
    )["approved"]


def test_purged_kfold_partition():
    folds = alpha.purged_kfold(100, 5, label_horizon=3, embargo_pct=0.02)
    tests = sorted(i for f in folds for i in f["test"])
    assert tests == list(range(100))
    for f in folds:
        lo, hi = f["test"][0], f["test"][-1] + 1
        assert all(i + 3 < lo or i >= hi + 2 for i in f["train"])
