"""Without the Rust library the app keeps all its routes; what only Rust can do says so. Regression: one import at the top of a module
took every route of the blotter away, without an error."""

import subprocess
import sys
import textwrap


def test_every_module_loads_and_a_calculation_says_what_is_missing():
    code = textwrap.dedent("""
        import sys
        sys.modules["quant_engine._core"] = None
        import app                     # puts the source on the path in a bare checkout
        import quant_engine.alpha, quant_engine.options, quant_engine.hedging, quant_engine.risk.gateway, quant_engine.vol
        from quant_engine import portfolio
        import app.main as m
        assert m.TRANSACT_AVAILABLE
        try:
            portfolio.components([[1.0, 2.0, 3.0], [2.0, 1.0, 4.0]])
        except ImportError as e:
            assert "needs the Rust engine" in str(e)
        else:
            raise AssertionError("a number came from nowhere")
    """)
    r = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr[-1500:]
