"""
Factor Model Estimation — M2 L4: R_it = α_i + β_i^T f_t + ε_it
Time series OLS, covariance Ω̂ = BΣ̂_f B^T + Σ̂_ε
"""

import numpy as np
from dataclasses import dataclass

from quant_engine import portfolio


@dataclass
class FactorModelResult:
    """OLS factor model result."""
    alphas: np.ndarray
    betas: np.ndarray  # N × K
    residuals: np.ndarray
    factor_cov: np.ndarray
    residual_var: np.ndarray
    r_squared: np.ndarray


def estimate_factor_model_ols(returns: np.ndarray, factors: np.ndarray) -> FactorModelResult:
    """
    Time series OLS: R_i = α_i + Fβ_i + ε_i. returns: T × N; factors: T × K, without a constant (one is added here).
    Own variance has T − K − 1 in the denominator: K slopes and the intercept were estimated.
    """
    R, F = np.asarray(returns, float), np.asarray(factors, float)
    F = F.reshape(-1, 1) if F.ndim == 1 else F
    if R.ndim != 2 or F.shape[0] != R.shape[0]:
        raise ValueError("returns and factors must have same T")
    if not (np.isfinite(R).all() and np.isfinite(F).all()):
        raise ValueError("returns and factors must be complete")
    if (np.ptp(F, axis=0) == 0).any():
        raise ValueError("a factor that never moves is an intercept, and that is added here")
    T, K = F.shape
    if T - K - 1 < 1:
        raise ValueError(f"{K} factors need at least {K + 2} periods")
    X = np.column_stack([np.ones(T), F])
    b = np.linalg.lstsq(X, R, rcond=None)[0]
    residuals = R - X @ b
    residual_var = (residuals ** 2).sum(axis=0) / (T - K - 1)
    total = ((R - R.mean(axis=0)) ** 2).sum(axis=0)
    return FactorModelResult(alphas=b[0], betas=b[1:].T, residuals=residuals, factor_cov=np.atleast_2d(np.cov(F.T, ddof=1)), residual_var=residual_var,
                             r_squared=np.clip(1 - (residuals ** 2).sum(axis=0) / np.where(total > 0, total, 1.0), 0, 1))


def number_of_factors(returns: np.ndarray, most: int = 10, shuffles: int = 40, seed: int = 0) -> int:
    """Components whose variance is above the 95th percentile of the same component of shuffled series (Horn 1965): what
    chance alone gives. Each series keeps its own distribution and loses its days."""
    R = np.asarray(returns, float)
    R = (R - R.mean(axis=0)) / R.std(axis=0, ddof=1)
    rng = np.random.default_rng(seed)
    values = lambda x: np.array(portfolio.components(x.T)["variances"])      # noqa: E731
    chance = np.quantile([values(np.column_stack([rng.permutation(c) for c in R.T])) for _ in range(shuffles)], 0.95, axis=0)
    above = values(R) > chance
    return min(most, len(above) if above.all() else int(np.argmin(above)))


def factor_covariance(B: np.ndarray, Sigma_f: np.ndarray, D: np.ndarray) -> np.ndarray:
    """Ω̂ = B Σ_f B^T + D (D = diag of residual variances)."""
    return B @ Sigma_f @ B.T + np.diag(D)
