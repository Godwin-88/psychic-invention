"""The whole-book solver, the portfolio recipes, factors and goals, against theory and other solvers (plan GOR1-GOR7, FPR4, PCR2)."""

import math

import numpy as np
import pytest

from app.factors.factor_model import estimate_factor_model_ols, factor_covariance, number_of_factors
from quant_engine import alpha, options, portfolio as pf
from quant_engine.optimizer.hrp import hrp_weights
from quant_engine.optimizer.mvo import gmv_portfolio, tangency_portfolio
from quant_engine.optimizer.risk_parity import risk_parity_erc


def problem(n, seed):
    """Daily figures of a market with three common factors."""
    rng = np.random.default_rng(seed)
    b = rng.normal([1, 0, 0], [0.3, 0.5, 0.5], (n, 3))
    cov = b @ np.diag([1e-4, 3e-5, 2e-5]) @ b.T + np.diag(rng.uniform(5e-5, 4e-4, n))
    m = rng.normal(0, 4e-4, n)
    held = np.where(rng.random(n) < 0.3, rng.uniform(-0.5, 0.5, n) / n, 0.0)
    return m, cov, rng.uniform(1e-5, 1e-4, n), held, b[:, 0]


@pytest.mark.parametrize("n, seeds", [(5, range(20)), (20, range(15)), (50, range(12)), (200, range(3))])
def test_the_book_agrees_with_cvxpy(n, seeds):
    """Plan GOR1: fifty random problems, the same value to 1e-6 of it and the same weights. Weights of a flat optimum are less
    exact than its value: with a gap g and least curvature c they may differ by √(2g/c)."""
    cp = pytest.importorskip("cvxpy")
    for seed in seeds:
        m, cov, cost, held, beta = problem(n, seed)
        cap, gross, var = 3 / n, 1.0, 0.012
        r = pf.book([{"name": str(i), "mean": m[i], "cost": cost[i], "holding": held[i], "cap": cap, "short": True} for i in range(n)], cov,
                    gross=gross, var_limit=var, exposures=[{"name": "market", "coef": beta, "lower": -0.05, "upper": 0.05}] if seed % 2 else [])
        assert max(r["proof"][k] for k in ("gap", "feasibility", "stationarity")) <= 1e-7
        if r["status"] == "restored":
            continue
        w, root = cp.Variable(n), np.linalg.cholesky(cov)
        limits = [cp.abs(w) <= cap, cp.norm1(w) <= gross, 2.326 * cp.norm(root.T @ w) <= var] + ([cp.abs(beta @ w) <= 0.05] if seed % 2 else [])
        best = cp.Problem(cp.Maximize(1e4 * (m @ w - cp.sum_squares(root.T @ w) - cost @ cp.abs(w - held))), limits)
        best.solve(solver=cp.CLARABEL, tol_gap_abs=1e-11, tol_gap_rel=1e-11, tol_feas=1e-11)
        assert r["value"] == pytest.approx(best.value / 1e4, abs=1e-6 * max(abs(best.value / 1e4), 1e-5)), (n, seed)
        assert np.abs(np.array(r["weights"]) - w.value).max() < 2e-5, (n, seed)


def test_a_limit_that_cannot_be_met_gives_an_error_and_no_weights():
    with pytest.raises(ValueError, match="no portfolio"):
        pf.least_risk(np.diag([0.01, 0.02]), cap=0.4)              # two names at 40% hold no 100%
    with pytest.raises(ValueError, match="positive definite"):
        pf.least_risk([[1.0, 2.0], [2.0, 1.0]])
    with pytest.raises(ValueError):
        pf.book([{"name": "a", "mean": float("nan")}], [[1.0]])


def kkt(w, cov, slope):
    """Largest breach of the conditions for least ½wᵀΣw − slopeᵀw·k on the simplex: equal margins where held, none better elsewhere."""
    g = cov @ w / (w @ cov @ w) - slope
    return max(np.ptp(g[w > 1e-7]), max(0.0, g[w > 1e-7].mean() - g.min()))


def test_the_recipes_are_the_best_of_their_kind():
    """Plan GOR6. Cutting negative weights to zero gave 3.5% more risk than necessary on average and 85% of the best ratio."""
    two = np.diag([0.01, 0.04])
    assert gmv_portfolio(two).weights == pytest.approx([0.8, 0.2], abs=1e-6)
    assert risk_parity_erc(two).weights == pytest.approx([2 / 3, 1 / 3], abs=1e-9)
    for seed in range(10):
        m, cov, *_ = problem(20, seed)
        w = gmv_portfolio(cov).weights
        assert kkt(w, cov, np.zeros(20)) < 2e-5 and w.sum() == pytest.approx(1) and (w >= 0).all()
        t = tangency_portfolio(cov, m).weights
        assert kkt(t, cov, m / (m @ t)) < 2e-5
        rc = risk_parity_erc(cov).risk_contributions
        assert np.abs(rc / rc.sum() - 1 / 20).max() < 1e-5
    with pytest.raises(ValueError, match="cash"):
        tangency_portfolio(two, np.array([0.01, 0.02]), risk_free=0.03)


def test_five_identical_assets_get_a_fifth_each():
    w, *_ = hrp_weights(np.eye(5) * 0.04)
    # Halves of two and three names: inverse variance gives each half its number of names, so each name gets 20%.
    assert w == pytest.approx([0.2] * 5, abs=1e-12)


def test_growth_over_many_scenarios_agrees_with_cvxpy():
    cp = pytest.importorskip("cvxpy")
    rng = np.random.default_rng(4)
    r = np.maximum(rng.standard_t(4, (500, 4)) * 0.6 + [0.1, 0.05, 0.0, -0.1], -1.0)
    got = pf.growth(r, [1 / 500] * 500, [0.5] * 4, gross=0.6, kelly=1.0)
    w = cp.Variable(4)
    best = cp.Problem(cp.Maximize(cp.sum(cp.log(1 + r @ w)) / 500), [w >= 0, w <= 0.5, cp.sum(w) <= 0.6])
    best.solve(solver=cp.CLARABEL)
    assert got["growth"] == pytest.approx(best.value, abs=1e-7) and got["weights"] == pytest.approx(w.value, abs=1e-4)
    with pytest.raises(ValueError, match="add up"):
        pf.growth(r, [1 / 400] * 500, [0.5] * 4)


def test_the_covariance_has_todays_volatilities_and_the_shrunk_correlations():
    x = np.random.default_rng(6).standard_t(5, (40, 60)) * 0.01                 # 40 names, 60 days: the sample matrix is nearly singular
    plain, vols = np.array(pf.covariance(x)), np.linspace(0.01, 0.03, 40)
    c = np.array(pf.covariance(x, vols, 1.3))
    assert np.sqrt(np.diag(c)) == pytest.approx(1.3 * vols, rel=1e-12)
    scale = lambda m: m / np.sqrt(np.outer(np.diag(m), np.diag(m)))      # noqa: E731
    assert scale(c) == pytest.approx(scale(plain), abs=1e-12) and np.diag(plain) == pytest.approx(x.var(axis=1), rel=1e-12)
    assert np.linalg.eigvalsh(c).min() > 10 * abs(np.linalg.eigvalsh(np.cov(x)).min())
    with pytest.raises(ValueError, match="volatility"):
        pf.covariance(x, [0.0] * 40)


def test_components_are_the_eigenvalues():
    x = np.random.default_rng(1).standard_t(4, (30, 250)) * 0.01
    got = pf.components(x)
    assert got["variances"] == pytest.approx(np.sort(np.linalg.eigvalsh(np.cov(x)))[::-1], abs=1e-10)
    few = pf.components(x[:, :20])              # more names than days: only 19 directions exist
    assert len(few["variances"]) == 19
    with pytest.raises(ValueError, match="never moves"):
        pf.components([[1.0, 2.0, 1.0], [3.0, 3.0, 3.0]])


def test_own_risk_is_not_understated_and_one_factor_works():
    """Plan FPR4: own variance 1 ± .05 when twenty slopes are estimated from sixty days; T − 1 in place of T − K − 1 gives .66."""
    rng = np.random.default_rng(2)
    f = rng.normal(size=(60, 20))
    r = f @ rng.normal(size=(20, 400)) + rng.normal(size=(60, 400))
    assert estimate_factor_model_ols(r, f).residual_var.mean() == pytest.approx(1, abs=0.05)
    one = estimate_factor_model_ols(r, f[:, 0])
    assert one.factor_cov.shape == (1, 1) and one.betas.shape == (400, 1)
    assert factor_covariance(one.betas, one.factor_cov, one.residual_var).shape == (400, 400)
    with pytest.raises(ValueError, match="at least"):
        estimate_factor_model_ols(r[:20], f[:20])
    with pytest.raises(ValueError, match="intercept"):
        estimate_factor_model_ols(r, np.ones((60, 1)))


def test_only_real_factors_are_counted():
    rng = np.random.default_rng(3)
    own = rng.standard_t(4, (500, 30))
    assert number_of_factors(own) <= 1                                          # 5% of the time chance passes the first one
    assert number_of_factors(own + rng.normal(size=(500, 3)) @ rng.normal(size=(3, 30))) == 3


def test_goals_by_simulation():
    """Half Kelly with a Sharpe ratio of 1 for three years, simulated day by day: the barrier is looked at once a day and not all
    the time, which is worth a shift of .5826·σ√Δt (Broadie, Glasserman & Kou 1997)."""
    g = pf.goals(0.5, 2.0, 0.8, sharpe=1.0, years=3)
    rng = np.random.default_rng(5)
    x = np.cumsum(rng.normal((0.5 - 0.125) / 252, 0.5 / math.sqrt(252), (20_000, 756)), axis=1)
    shift = 0.5826 * 0.5 / math.sqrt(252)
    up, down = (x.max(axis=1) >= math.log(2) - shift).mean(), (x.min(axis=1) <= math.log(0.8) + shift).mean()
    assert g["target_in_time"] == pytest.approx(up, abs=4 * 0.5 / math.sqrt(20_000)) and g["floor_in_time"] == pytest.approx(down, abs=4 * 0.5 / math.sqrt(20_000))


def test_the_python_side_of_the_new_calls():
    w = alpha.weigh([{"source": "a", "z": 1.0, "ic": 0.05, "n": 900}, {"source": "b", "z": 1.0, "ic": 0.0, "n": 50}])
    assert w["sources"] == ["a"] and w["win_prob"] == pytest.approx(0.52, abs=5e-4)
    from quant_engine.risk.gateway import sequential_breaker
    assert sequential_breaker([-0.4] * 100)["ratio"] == pytest.approx(269, abs=1)
    mu, l = options.view_price_of_risk(0.55, 5 / 252, 0.2, 0.04)
    assert l == pytest.approx((mu - 0.04) / 0.2)
    c, p = (options.view_worth(x, 100, 100, 0.25, 0.04, 0.01, 0.2, 0.0) for x in ("call", "put"))
    assert c - p == pytest.approx(100 * math.exp(-0.0025) - 100 * math.exp(-0.01), abs=1e-12)      # parity
    assert options.svj_call(100, 100, 0.25, 0.04, 0.01, 0.04, 1, 0.04, 1e-5, 0, 0, 0, 0) == pytest.approx(c, abs=1e-5)


def test_the_jump_model_is_fitted_to_a_smile_and_finds_its_prices():
    """Gatheral table 5.5 at two times: what the fit says at a strike that it was not shown is right within .1 volatility point."""
    m = dict(v0=0.0158, kappa=0.5394, theta=0.0439, xi=0.3038, rho=-0.6974, jumps=0.1308, alpha=-0.1151, delta=0.0967)

    def vol(k, t, model):
        price = options.svj_call(1.0, math.exp(k), t, 0.0, 0.0, **model)
        lo, hi = 1e-3, 2.0
        for _ in range(60):
            mid = (lo + hi) / 2
            lo, hi = (mid, hi) if options.view_worth("call", 1.0, math.exp(k), t, 0.0, 0.0, mid, 0.0) < price else (lo, mid)
        return lo

    smiles = [{"tau": t, "points": [(i * 0.05 * math.sqrt(t), vol(i * 0.05 * math.sqrt(t), t, m)) for i in range(-8, 5)]} for t in (1 / 12, 0.5)]
    got = options.svj_fit(smiles)
    assert got["error"] < 5e-4 and vol(-0.07, 1 / 12, got["model"]) == pytest.approx(vol(-0.07, 1 / 12, m), abs=1e-3)
    with pytest.raises(ValueError):
        options.svj_fit([])
