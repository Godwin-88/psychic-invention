"""Shared pytest configuration.

Live-server load tests (test_api_performance.py) need a running API on
localhost:8000 and aiohttp; they run only with RUN_INTEGRATION=1.
"""

import os

import app  # noqa: F401  (puts python/ on sys.path in a bare source checkout)

collect_ignore = []
if os.getenv("RUN_INTEGRATION") != "1":
    collect_ignore.append("test_api_performance.py")
