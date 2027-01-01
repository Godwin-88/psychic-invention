"""The Rust library, or a stand-in that says at the first calculation that it is missing. An app that has its own reference prices
(`pricing_engine_mock`) can so load every module and lose only what Rust alone can do; no number is ever made up."""

try:
    from quant_engine import _core  # noqa: F401
except ImportError:
    class _Missing:
        def __getattr__(self, name):
            if name.startswith("__"):
                raise AttributeError(name)
            raise ImportError(f"{name} needs the Rust engine, which is not installed")

    _core = _Missing()
