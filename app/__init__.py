# Transact Application - DPE + Portfolio Management
#
# The analytics live in the quant_engine library (python/quant_engine). An
# installed wheel or `maturin develop` takes precedence; in a plain source
# checkout we fall back to the source tree so the app still runs (with the
# reference pricing engine, since the Rust extension is not built).
import sys as _sys
from pathlib import Path as _Path

try:
    import quant_engine as _qe  # noqa: F401
except ImportError:  # pragma: no cover - source checkout without install
    _src = _Path(__file__).resolve().parent.parent / "python"
    if _src.is_dir():
        _sys.path.append(str(_src))
