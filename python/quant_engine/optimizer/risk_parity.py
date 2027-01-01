"""
Risk Parity / Equal Risk Contribution — M5 L3: ERC
RC_i = w_i · (Σw)_i / σ_p = 1/N · σ_p for all i
"""

import numpy as np
from dataclasses import dataclass

from quant_engine import portfolio


@dataclass
class RiskParityResult:
    """Risk parity result."""
    weights: np.ndarray
    risk_contributions: np.ndarray
    volatility: float
    method: str


def _risk_contributions(w: np.ndarray, cov: np.ndarray) -> np.ndarray:
    """RC_i = w_i * (Σw)_i / σ_p"""
    sigma_p = np.sqrt(w @ cov @ w)
    if sigma_p < 1e-12:
        return np.zeros_like(w)
    marginal = cov @ w
    return w * marginal / sigma_p


def risk_parity_erc(cov: np.ndarray) -> RiskParityResult:
    """Equal risk from each name: wᵢ(Σw)ᵢ the same for all (Spinu 2013; solved in `src/risk/portfolio.rs`)."""
    w = np.array(portfolio.equal_risk(cov))
    return RiskParityResult(weights=w, risk_contributions=_risk_contributions(w, cov), volatility=float(np.sqrt(w @ cov @ w)), method="erc")
