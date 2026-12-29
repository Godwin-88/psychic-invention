"""quant_engine — derivatives pricing, risk and portfolio analytics.

Subpackages
-----------
pricing    Compiled Rust engine: Black-Scholes, FFT, Heston, American, Monte
           Carlo prices and Greeks (theta per day, vega and rho per 1%).
risk       Value at Risk and Expected Shortfall (historical, parametric, MC).
alpha      Forecast combination, source skill (IC), calibrated win probability,
           deflated Sharpe, purged k-fold and strategy promotion.
vol        Implied volatility (Brent) and Heston calibration.
optimizer  MVO, Black-Litterman, risk parity, HRP, Kelly. Needs the
           ``optimizer`` extra (cvxpy) for the convex solvers.

``import quant_engine`` loads nothing heavy; import the subpackage you need.
The library has no web-framework dependency.
"""

from importlib import metadata as _metadata

try:
    __version__ = _metadata.version("quant_engine")
except _metadata.PackageNotFoundError:  # source checkout, not installed
    __version__ = "0.0.0+source"

__all__ = ["__version__"]
