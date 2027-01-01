"""A call must give back the memory of its request.

Up to 0.6.0 every function that takes a string kept it until the process ended (PyO3's "gil-refs" mode puts it in a pool
that is never emptied): a day of decisions cost a megabyte, and a backtest over years was killed for memory."""

import gc
import random
import tracemalloc

from quant_engine import alpha, learning
from quant_engine.risk import scenarios


def test_a_call_gives_back_its_request():
    rng = random.Random(1)
    x = [rng.gauss(0, 0.01) for _ in range(2000)]           # about 45 KB as text
    for call in (lambda: alpha.record(x, 252), lambda: learning.rewards(x, [0.0] * 2000, 1.0), lambda: scenarios.tails(x)):
        call()
        gc.collect()
        tracemalloc.start()
        try:
            before = tracemalloc.get_traced_memory()[0]
            for _ in range(200):
                call()
            gc.collect()
            kept = tracemalloc.get_traced_memory()[0] - before
        finally:
            tracemalloc.stop()
        assert kept < 200_000, f"{kept / 200:.0f} bytes stay after each call"      # one request is 45,000
