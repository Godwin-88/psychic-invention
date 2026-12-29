"""The engine against the theory in the reading list.

Each test states a result from the literature and checks the Rust engine
against it: closed-form benchmarks, no-arbitrage bounds, identities that must
hold to machine precision, and limiting cases. Sources:

- Baxter & Rennie, *Financial Calculus* (BR): risk-neutral pricing, forwards,
  dividends as a yield (Merton), martingale property of discounted prices.
- Hull, *Options, Futures and Other Derivatives* (Hull): worked examples for
  prices, Greeks and American options; delta-normal VaR.
- Gatheral, *The Volatility Surface* (Gatheral): Heston limits and parity.
- Taleb, *Dynamic Hedging* (DH): the Greek identities a hedger relies on.
- Taleb, *Statistical Consequences of Fat Tails* (SCFT): Gaussian VaR
  understates fat tails; ES ≥ VaR.
- Chan, *Quantitative Trading* (Chan): Kelly sizing; half-Kelly in practice.

A failure here means the engine disagrees with a textbook result, not that a
snapshot changed. Tolerances are stated per test with the reason.
"""

import math

import numpy as np
import pytest

from quant_engine import pricing as P
from quant_engine.risk import gateway as G

N = lambda x: 0.5 * math.erfc(-x / math.sqrt(2))  # noqa: E731


# ── Hull: worked examples (published to 2-4 significant figures) ────────────


def test_hull_bs_example():
    # Hull Example 15.6: S=42, K=40, r=10%, σ=20%, T=0.5 → c=4.76, p=0.81.
    assert P.price_call(42, 40, 0.5, 0.10, 0.20) == pytest.approx(4.76, abs=5e-3)
    assert P.price_put(42, 40, 0.5, 0.10, 0.20) == pytest.approx(0.81, abs=5e-3)


def test_hull_greeks_example():
    # Hull's running example: S=49, K=50, r=5%, σ=20%, T=20 weeks (0.3846).
    # Δ=0.522, Γ=0.066, vega=12.1 (per unit σ), Θ=−4.31 (per year), ρ=8.91 (per unit r).
    # Engine units: vega and rho per 1 point, theta per calendar day.
    g = P.calculate_bs_call_greeks(49, 50, 0.3846, 0.05, 0.20)
    assert g.delta == pytest.approx(0.522, abs=5e-4)
    assert g.gamma == pytest.approx(0.066, abs=5e-4)
    assert g.vega * 100 == pytest.approx(12.1, abs=0.05)
    assert g.theta * 365 == pytest.approx(-4.31, abs=0.01)
    assert g.rho * 100 == pytest.approx(8.91, abs=0.01)


def test_hull_american_put():
    # Hull, binomial trees: S=K=50, r=10%, σ=40%, T=5 months. A 500-step tree
    # gives 4.283 (Hull reports 4.263 / 4.272 / 4.278 / 4.283 for 30-500 steps).
    price, *_ = P.price_american(50, 50, 5 / 12, 0.10, 0.40, 0.0, False, 2001)
    assert price == pytest.approx(4.283, abs=3e-3)
    euro = P.price_put(50, 50, 5 / 12, 0.10, 0.40)
    assert price > euro  # early-exercise premium is positive for a put with r > 0


def test_american_call_without_dividends_is_european():
    # Merton (1973), Hull ch. 11: never exercise a call early when q = 0.
    am, *_ = P.price_american(100, 95, 1.0, 0.05, 0.25, 0.0, True, 2001)
    assert am == pytest.approx(P.price_call(100, 95, 1.0, 0.05, 0.25), rel=1e-3)


# ── Baxter & Rennie: risk-neutral pricing identities (machine precision) ────

CASES = [
    (100, 100, 1.0, 0.05, 0.20, 0.00),
    (100, 80, 0.25, 0.03, 0.45, 0.02),
    (50, 70, 2.0, 0.01, 0.30, 0.04),
    (2500, 2600, 0.1, 0.04, 0.15, 0.015),
]


@pytest.mark.parametrize("s,k,t,r,v,q", CASES)
def test_put_call_parity_with_dividend_yield(s, k, t, r, v, q):
    # BR §4 (forwards): C − P = S e^{−qT} − K e^{−rT}; the forward is model-free.
    lhs = P.price_call(s, k, t, r, v, q) - P.price_put(s, k, t, r, v, q)
    assert lhs == pytest.approx(s * math.exp(-q * t) - k * math.exp(-r * t), abs=1e-9 * s)


@pytest.mark.parametrize("s,k,t,r,v,q", CASES)
def test_dividend_yield_is_a_spot_adjustment(s, k, t, r, v, q):
    # BR "larger models": with a continuous yield q, price(S, q) = price(S e^{−qT}, 0).
    assert P.price_call(s, k, t, r, v, q) == pytest.approx(P.price_call(s * math.exp(-q * t), k, t, r, v), rel=1e-12)


@pytest.mark.parametrize("s,k,t,r,v,q", CASES)
def test_no_arbitrage_bounds(s, k, t, r, v, q):
    # Hull ch. 11: max(S e^{−qT} − K e^{−rT}, 0) ≤ c ≤ S e^{−qT}; p ≤ K e^{−rT}.
    c, p = P.price_call(s, k, t, r, v, q), P.price_put(s, k, t, r, v, q)
    fwd = s * math.exp(-q * t) - k * math.exp(-r * t)
    assert max(fwd, 0) - 1e-12 <= c <= s * math.exp(-q * t)
    assert max(-fwd, 0) - 1e-12 <= p <= k * math.exp(-r * t)


def test_static_arbitrage_in_strike():
    # Prices in K are decreasing, with slope ≥ −e^{−rT}, and convex (butterflies ≥ 0).
    ks = np.linspace(60, 140, 81)
    c = np.array([P.price_call(100, k, 1.0, 0.03, 0.25, 0.01) for k in ks])
    dk = ks[1] - ks[0]
    slope = np.diff(c) / dk
    assert (slope <= 0).all() and (slope >= -math.exp(-0.03) - 1e-12).all()
    assert (c[:-2] - 2 * c[1:-1] + c[2:] >= -1e-10).all()
    # Breeden-Litzenberger: e^{rT}·∂²C/∂K² is the risk-neutral density; it integrates to ~1.
    dens = math.exp(0.03) * (c[:-2] - 2 * c[1:-1] + c[2:]) / dk**2
    wide = np.linspace(1, 600, 5991)
    cw = np.array([P.price_call(100, k, 1.0, 0.03, 0.25, 0.01) for k in wide])
    dw = wide[1] - wide[0]
    assert (math.exp(0.03) * (cw[:-2] - 2 * cw[1:-1] + cw[2:]) / dw**2).sum() * dw == pytest.approx(1.0, abs=2e-3)
    assert dens.max() > 0


def test_monotone_in_vol_and_calendar():
    # Vega ≥ 0; with q = 0 a longer call is worth at least a shorter one.
    vols = [0.05, 0.1, 0.2, 0.4, 0.8]
    prices = [P.price_call(100, 105, 0.5, 0.02, v) for v in vols]
    assert prices == sorted(prices)
    ts = [0.05, 0.25, 0.5, 1, 2]
    prices = [P.price_call(100, 105, t, 0.02, 0.2) for t in ts]
    assert prices == sorted(prices)


def test_limits():
    # σ → 0: the call is its discounted intrinsic forward value.
    s, k, t, r = 100, 90, 1.0, 0.05
    assert P.price_call(s, k, t, r, 1e-6) == pytest.approx(s - k * math.exp(-r * t), abs=1e-6)
    # Deep OTM → 0; deep ITM → forward.
    assert P.price_call(100, 1e4, 1.0, 0.05, 0.2) < 1e-12
    assert P.price_call(100, 1e-3, 1.0, 0.05, 0.2) == pytest.approx(100 - 1e-3 * math.exp(-0.05), rel=1e-9)


def test_risk_neutral_monte_carlo_converges_to_closed_form():
    # BR ch. 3: the price is the discounted Q-expectation. MC must agree within
    # its own 4-standard-error band (a 1-in-15,000 false alarm rate).
    price, se, _ = P.price_mc_with_error(100, 100, 1.0, 0.05, 0.2, 400_000, True, 7, 0.02)
    bs = P.price_call(100, 100, 1.0, 0.05, 0.2, 0.02)
    assert abs(price - bs) < 4 * se and se < 0.05


def test_fft_matches_closed_form():
    # Carr-Madan FFT under GBM must reproduce Black-Scholes.
    for k in (80, 100, 120):
        assert P.price_call_fft_optimized(100, k, 1.0, 0.05, 0.2) == pytest.approx(
            P.price_call(100, k, 1.0, 0.05, 0.2), abs=1e-2
        )


# ── Taleb, Dynamic Hedging: Greek identities from the BS PDE ────────────────


@pytest.mark.parametrize("s,k,t,r,v,q", CASES)
@pytest.mark.parametrize("call", [True, False])
def test_black_scholes_pde_theta_gamma(s, k, t, r, v, q, call):
    # Θ + (r−q)SΔ + ½σ²S²Γ = rV: theta pays for gamma; the hedger's P&L identity.
    g = (P.calculate_bs_call_greeks if call else P.calculate_bs_put_greeks)(s, k, t, r, v, q)
    val = (P.price_call if call else P.price_put)(s, k, t, r, v, q)
    lhs = g.theta * 365 + (r - q) * s * g.delta + 0.5 * v * v * s * s * g.gamma
    assert lhs == pytest.approx(r * val, abs=1e-8 * s)


@pytest.mark.parametrize("s,k,t,r,v,q", CASES)
def test_vega_gamma_relation_and_delta_parity(s, k, t, r, v, q):
    # Vega = Γ·S²·σ·T (same for calls and puts); Δc − Δp = e^{−qT}.
    c = P.calculate_bs_call_greeks(s, k, t, r, v, q)
    p = P.calculate_bs_put_greeks(s, k, t, r, v, q)
    assert c.vega * 100 == pytest.approx(c.gamma * s * s * v * t, rel=1e-9)
    assert c.gamma == pytest.approx(p.gamma, rel=1e-12) and c.vega == pytest.approx(p.vega, rel=1e-12)
    assert c.delta - p.delta == pytest.approx(math.exp(-q * t), abs=1e-12)


def test_analytic_greeks_match_finite_differences():
    s, k, t, r, v, q, h = 100, 95, 0.75, 0.03, 0.3, 0.01, 1e-3
    g = P.calculate_bs_call_greeks(s, k, t, r, v, q)
    f = lambda S=s, T=t, R=r, V=v: P.price_call(S, k, T, R, V, q)  # noqa: E731
    assert g.delta == pytest.approx((f(S=s + h) - f(S=s - h)) / (2 * h), abs=1e-6)
    assert g.gamma == pytest.approx((f(S=s + h) - 2 * f() + f(S=s - h)) / h**2, abs=1e-4)
    assert g.vega * 100 == pytest.approx((f(V=v + h) - f(V=v - h)) / (2 * h), rel=1e-6)  # O(h²) FD error
    assert g.rho * 100 == pytest.approx((f(R=r + h) - f(R=r - h)) / (2 * h), rel=1e-6)
    assert g.theta * 365 == pytest.approx(-(f(T=t + h) - f(T=t - h)) / (2 * h), rel=1e-6)


# ── Gatheral: Heston ─────────────────────────────────────────────────────────


def test_heston_reduces_to_black_scholes_as_vol_of_vol_vanishes():
    # ξ → 0 with v0 = θ: variance is constant, so Heston = BS with σ = √θ.
    # (At ξ = 1e-4 this used to hang: catastrophic cancellation in the CF.)
    for xi in (1e-2, 1e-4, 1e-6):
        for k in (80, 100, 120):
            h = P.price_heston_call(100, k, 0.04, 0.03, 2.0, 0.04, xi, 0.0, 1.0, 0.01)
            assert h == pytest.approx(P.price_call(100, k, 1.0, 0.03, 0.2, 0.01), abs=5e-3 if xi > 1e-3 else 1e-5)


def test_heston_put_call_parity_and_skew():
    # Calibrated equity parameters often violate Feller (2κθ ≤ ξ²; Gatheral ch. 2), so price without it.
    a = dict(v0=0.04, r=0.03, kappa=1.5, theta=0.05, xi=0.5, rho=-0.7, tau=1.0, q=0.0, enforce_feller=False)
    c = P.price_heston_call(100, 100, **a)
    p = P.price_heston_put(100, 100, **a)
    assert c - p == pytest.approx(100 - 100 * math.exp(-0.03), abs=1e-6)
    # Gatheral ch. 3: ρ < 0 gives a downward skew: implied vol falls with strike.
    from quant_engine.vol.calibration import implied_vol_bs

    ivs = [implied_vol_bs(P.price_heston_call(100, k, **a), 100, k, 0.03, 1.0) for k in (80, 100, 125)]
    assert ivs[0] > ivs[1] > ivs[2]
    assert P.validate_feller_condition_py(1.5, 0.05, 0.5) is (2 * 1.5 * 0.05 > 0.25)


# ── Risk: Hull (VaR), Taleb (fat tails), Chan (Kelly) ────────────────────────


def test_delta_normal_var_single_asset_and_scaling():
    # Hull, model-building approach: VaR = z_c · σ · |Δ$|.
    rng = np.random.default_rng(3)
    r = rng.normal(0, 0.02, 500)
    sd = r.std(ddof=1)
    v = G.portfolio_var({"A": 1e6}, {"A": r}, confidence=0.99)
    assert v == pytest.approx(2.3263478740408408 * sd * 1e6, rel=1e-9)
    assert G.portfolio_var({"A": -1e6}, {"A": r}) == pytest.approx(v, rel=1e-12)  # sign-symmetric
    assert G.portfolio_var({"A": 2e6}, {"A": r}) == pytest.approx(2 * v, rel=1e-12)  # homogeneous


def test_var_diversification_and_hedging():
    rng = np.random.default_rng(4)
    a = rng.normal(0, 0.02, 500)
    b = rng.normal(0, 0.02, 500)
    va, vb = G.portfolio_var({"A": 1e6}, {"A": a}), G.portfolio_var({"B": 1e6}, {"B": b})
    vab = G.portfolio_var({"A": 1e6, "B": 1e6}, {"A": a, "B": b})
    assert vab <= va + vb  # subadditive for the normal model
    # A perfect hedge (identical returns, opposite exposure) has no VaR.
    assert G.portfolio_var({"A": 1e6, "C": -1e6}, {"A": a, "C": a}) == pytest.approx(0, abs=1e-6)
    assert G.incremental_var({"A": 1e6}, {"C": -1e6}, {"A": a, "C": a}) < 0


def test_fat_tails_historical_var_exceeds_gaussian_and_es_exceeds_var():
    # SCFT: with Student-t(3) returns, the 99% loss quantile and the tail mean
    # exceed what a Gaussian with the same variance implies.
    rng = np.random.default_rng(5)
    r = 0.01 * rng.standard_t(3, 5000) / math.sqrt(3)  # unit-variance t(3), 1% daily vol
    hist = G.historical_var_es({"A": 1e6}, {"A": r}, confidence=0.995)
    assert hist is not None
    var, es = hist
    gauss = G.portfolio_var({"A": 1e6}, {"A": r}, confidence=0.995)
    assert var > gauss and es > var
    assert G.historical_var_es({"A": 1e6}, {"A": r[:50]}) is None  # too short: no estimate


def test_short_gamma_is_charged_by_historical_var():
    # DH: a delta-hedged short option book loses on large moves either way.
    rng = np.random.default_rng(6)
    r = rng.normal(0, 0.02, 1000)
    var, _ = G.historical_var_es({"A": 0.0}, {"A": r}, gamma={"A": -2_000.0})
    assert var > 0 and G.portfolio_var({"A": 0.0}, {"A": r}) == 0.0
    long_var, _ = G.historical_var_es({"A": 0.0}, {"A": r}, gamma={"A": 2_000.0})
    assert long_var == 0.0  # long gamma cannot lose under the expansion


def test_kelly_sizing():
    # Chan ch. 6 / Kelly: f* = p − (1−p)/b; the engine runs half-Kelly, capped.
    # The score maps from breakeven p₀ = 1/(1+b) (zero edge) to 0.75 at |s| = 1.
    res = G.size_position(score=0.8, nav=1e6, price=100.0)
    b = 1.5
    p = 1 / (1 + b) + 0.8 * (0.75 - 1 / (1 + b))
    f = (p - (1 - p) / b) / 2
    assert res.kelly_fraction == pytest.approx(f, rel=1e-12)
    assert 0 < res.notional <= 1e6
    assert G.size_position(score=0.0, nav=1e6, price=100.0).notional == 0  # no edge, no bet
    # No information, no bet: the fraction is continuous at 0 (it used to jump to 1/12).
    assert G.size_position(score=1e-6, nav=1e6, price=100.0).kelly_fraction < 1e-6
    for sc in np.linspace(-1, 1, 41):
        r = G.size_position(score=float(sc), nav=1e6, price=100.0)
        assert r.kelly_fraction >= 0 and r.notional <= 0.20 * 1e6 + 1e-6
