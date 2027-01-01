"""Searching, luck, other histories, tails and rewards: the engine against published figures (plan CR2, JR2, JR3, QMR3, TUR4, TFR6, SBR1)."""
import math

import numpy as np
import pytest

from quant_engine import alpha, learning
from quant_engine.risk import scenarios


def noise(seed, n, sharpe=0.0, vol=0.01):
    return list(np.random.default_rng(seed).normal(sharpe * vol / math.sqrt(252), vol, n))


def test_the_record_has_its_error_and_no_figure_from_too_few_days():
    r = noise(1, 2520, 1.0)
    f = alpha.record(r, 252)
    x = np.array(r)
    assert f["sharpe"] == pytest.approx(x.mean() / x.std(ddof=1) * math.sqrt(252), rel=1e-9)
    # Lo (2002): √((1 + SR²/2)/n) per period; skew and kurtosis of normal noise change it by a few percent
    assert f["sharpe_error"] == pytest.approx(math.sqrt(252 / 2520), rel=0.05)
    assert f["total_return"] == pytest.approx(np.prod(1 + x) - 1, rel=1e-9)
    curve = np.concatenate([[1.0], np.cumprod(1 + x)])
    assert f["drawdown"]["depth"] == pytest.approx((1 - curve / np.maximum.accumulate(curve)).max(), rel=1e-9)
    assert alpha.record(r[:59], 252)["sharpe"] is None


def test_a_search_over_noise_is_refused_and_names_the_reason():
    got = alpha.search([{"params": [i], "returns": noise(100 + i, 1260)} for i in range(20)], 252, target=1.0)
    # E[max of 20 N(0,1)] = 1.87; over five years .84 a year (Bailey and López de Prado)
    assert got["refused"] and 0.6 < got["luck"] < 1.0
    assert got["expected_live"] == pytest.approx(got["sharpe"][got["chosen"]] / 2)


def test_a_search_may_not_start_with_too_little_data():
    assert alpha.search_allowed(1000, 5, 1.0)["refused"] and not alpha.search_allowed(3, 12, 1.0)["refused"]


def test_other_histories_keep_the_days_together_for_all_assets():
    a, b = scenarios.days(500, 750, 3, seed=9), scenarios.days(500, 750, 3, seed=9)
    assert a == b and len(a) == 750 and 0 <= min(a) and max(a) < 500 and a != scenarios.days(500, 750, 4, seed=9)


def test_a_loss_plan_grows_with_the_years_and_the_stop_lies_behind_the_warning():
    plan = scenarios.loss_plan(noise(4, 2520, 0.8), 252)
    assert [p["years"] for p in plan] == [1, 3, 10]
    assert all(p["loss_p90"] > p["loss_median"] > 0 for p in plan) and plan[0]["loss_median"] < plan[1]["loss_median"] < plan[2]["loss_median"]


def test_student_t_tails_are_found():
    # Hill's estimator on t(3): α = 3, error α/√k; twice the error and the known upward bias of a finite sample
    x = np.random.default_rng(2).standard_t(3, 20000) * 0.01
    p = scenarios.tails(list(x))
    assert abs(p["falls"]["alpha"] - 3) < 0.45 and abs(p["rises"]["alpha"] - 3) < 0.45
    assert p["es_over_var"] > 1.3         # normal: 2.338/1.960 = 1.19


def test_rewards_are_the_profit_less_the_penalty():
    r = learning.rewards([10.0, -4.0, 7.5], [1.0, 0.5, 0.0], equity=1000.0, risk_aversion=10.0)
    assert r["total"] == pytest.approx(r["profit"] - r["penalty"]) and r["profit"] == pytest.approx(12.0) and sum(r["rewards"]) == pytest.approx(r["total"])


def test_the_hedge_band_is_whalley_and_wilmotts():
    # (3/2 · e^(−rT) · λ · S · Γ² / γ)^(1/3)
    assert learning.hedge_band(100, 0.04, 0.001, 0.1) == pytest.approx((1.5 * 0.001 * 100 * 0.04 ** 2 / 0.1) ** (1 / 3), rel=1e-9)
