"""The compiled Rust pricing engine.

Every function of the extension module is re-exported here, e.g.
``pricing.price_call(s, k, tau, r, sigma, q)``. Importing this module raises
ImportError if the extension is not built; there is deliberately no fallback
to an approximate engine.
"""

from quant_engine import _core
from quant_engine._core import *  # noqa: F401,F403

__all__ = [name for name in dir(_core) if not name.startswith("_")]
