"""quant_engine is a standalone library: no web framework, no app/ imports,
no silent fallback to the reference engine."""

import subprocess
import sys

import numpy as np
import pytest

from quant_engine.vol.calibration import heston_calibrate


def test_library_imports_without_app_or_web_framework():
    code = (
        "import sys\n"
        "import quant_engine, quant_engine.risk, quant_engine.vol\n"
        "import quant_engine.optimizer.hrp, quant_engine.optimizer.mvo\n"
        "bad = [m for m in sys.modules if m.split('.')[0] in "
        "('fastapi', 'starlette', 'pydantic', 'app', 'pricing_engine_mock')]\n"
        "assert not bad, bad\n"
    )
    # Run outside the repo root so app/ is not importable by accident; this
    # needs the installed library (wheel or `maturin develop`).
    probe = subprocess.run(
        [sys.executable, "-c", "import quant_engine"], cwd="/", capture_output=True
    )
    if probe.returncode:
        pytest.skip("quant_engine is not installed")
    subprocess.run([sys.executable, "-c", code], check=True, cwd="/")


def test_heston_calibrate_accepts_an_explicit_engine():
    import pricing_engine_mock as ref

    s, r = 100.0, 0.03
    strikes = np.array([90.0, 100.0, 110.0] * 2)
    expiries = np.array([0.5] * 3 + [1.0] * 3)
    true = (0.04, 1.5, 0.04, 0.5, -0.6)
    prices = np.array(
        ref.price_heston_calls_batch(
            s, list(strikes), list(expiries), true[0], r, *true[1:], 0.0, False
        )
    )
    res = heston_calibrate(s, r, strikes, expiries, prices, engine=ref)
    assert res.n_options == 6
    assert res.rmse < 1e-3


def test_pricing_reexports_the_rust_engine():
    pricing = pytest.importorskip("quant_engine.pricing", exc_type=ImportError)
    for name in (
        "price_call",
        "price_american",
        "price_heston_calls_batch",
        "calculate_bs_call_greeks",
        "price_mc_with_error",
    ):
        assert name in pricing.__all__, name
    assert pricing.price_call(100, 100, 1.0, 0.05, 0.2) == pytest.approx(
        10.450583572185565, abs=1e-12
    )
