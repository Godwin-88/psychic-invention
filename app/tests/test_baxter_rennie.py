"""Baxter & Rennie, *Financial Calculus*: the engine against the printed figures (GraphAlpha plan 4.3, BR10)."""

import math

import numpy as np
import pytest

from quant_engine import pricing as P


def test_calls_of_chapter_3():
    assert P.price_call(20, 25, 2, 0.06, 0.18) == pytest.approx(1.221, abs=5e-4)     # p. 92
    assert P.price_call(10, 12, 1, 0.05, 0.20) == pytest.approx(0.325, abs=5e-4)     # exercise 3.16


def equity_contract(q):
    """p. 110: 0.9 times the index after 5 years, at least 1.3 and at most 1.8 (r 6.5%, σ 15%)."""
    call = lambda k: P.price_call(1.0, k, 5, 0.065, 0.15, q)  # noqa: E731
    return 1.3 * math.exp(-0.065 * 5) + 0.9 * (call(1.3 / 0.9) - call(2.0))


def test_equity_contract_with_and_without_its_dividends():
    assert math.exp((0.065 - 0.04) * 5) == pytest.approx(1.133, abs=5e-4)
    assert P.price_call(1.0, 1.3 / 0.9, 5, 0.065, 0.15, 0.04) == pytest.approx(0.0422, abs=5e-5)
    assert P.price_call(1.0, 2.0, 5, 0.065, 0.15, 0.04) == pytest.approx(0.0067, abs=5e-5)
    assert equity_contract(0.04) == pytest.approx(0.9712, abs=1e-4)
    assert equity_contract(0.0) == pytest.approx(1.0183, abs=1e-4)      # the dividends forgotten


@pytest.mark.parametrize("n", [5, 250])
def test_batch_equals_single_with_one_yield_or_one_per_strike(n):
    ks = list(np.linspace(60, 140, n))
    for q in (0.03, list(np.linspace(0, 0.05, n))):
        each = [q] * n if isinstance(q, float) else q
        calls, puts = P.price_option_chain(100, ks, 0.5, 0.04, 0.25, q)
        assert calls == P.price_calls_batch(100, ks, 0.5, 0.04, 0.25, q)
        assert puts == P.price_puts_batch(100, ks, 0.5, 0.04, 0.25, q)
        for i in range(n):
            assert calls[i] == pytest.approx(P.price_call(100, ks[i], 0.5, 0.04, 0.25, each[i]), abs=1e-12)
            assert puts[i] == pytest.approx(P.price_put(100, ks[i], 0.5, 0.04, 0.25, each[i]), abs=1e-12)
    assert P.price_calls_batch(100, ks, 0.5, 0.04, 0.25) == P.price_calls_batch(100, ks, 0.5, 0.04, 0.25, 0.0)


@pytest.mark.parametrize("ks,q,word", [
    ([100, 0], 0.0, "strike 1"), ([100, float("nan")], 0.0, "strike 1"), ([-5], 0.0, "strike 0"),
    ([100, 101], [0.01], "2 strikes but 1"), ([100, 101], [0.01, float("nan")], "strike 1")])
def test_a_bad_strike_is_an_error_and_not_a_free_option(ks, q, word):
    for f in (P.price_calls_batch, P.price_puts_batch, P.price_option_chain):
        with pytest.raises(ValueError, match=word):
            f(100, ks, 0.5, 0.04, 0.25, q)
