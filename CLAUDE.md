# CLAUDE.md — Derivatives Pricing Engine

## Project Overview

A production-ready, high-performance financial derivatives pricing engine consisting of **four layers**:

| Layer | Technology | Port |
|-------|-----------|------|
| Rust Core Engine | `cdylib` via PyO3 / maturin | — (compiled library) |
| Redis Cache | Docker (`redis:7.2-alpine`) | **6379** |
| Python API | FastAPI + uvicorn | **8000** |
| React Frontend | Vite + TypeScript + Tailwind CSS | **3000** |

---

## Quick Start

```bash
# One command, everything in Docker (Linux): Redis, Postgres, API, frontend
./start.sh                      # --with kb (Neo4j KB) | --with debug | --rebuild
./start.sh status | logs [svc] | stop | reset

# Host-based dev: Redis in Docker, API + frontend on the host
./start-local.sh

# Flags
./start-local.sh --release      # Rust release build
./start-local.sh --no-redis     # skip Redis; in-memory cache only
./start-local.sh --no-frontend  # backend + Redis only
./start-local.sh --mock         # skip Rust; use Python mock engine

# Or use Make targets
make dev
```

---

## Key Commands

### Environment Setup
```bash
python -m venv venv
source venv/Scripts/activate      # Windows (Git Bash)
# source venv/bin/activate         # Linux / macOS
pip install -r requirements-dev.txt     # runtime + test/lint tools
# pip install -r requirements.txt       # runtime only (what the Docker image installs)
# pip install -r requirements-optional.txt   # OpenBB, QuantLib, arch, networkx…
cd frontend && npm ci

# Optional: install OpenBB for broader data sources (large install)
pip install openbb
```

### Build Rust Core (REQUIRED before running the API)
```bash
maturin develop               # dev build (fast, unoptimised)
maturin develop --release     # release build (production performance)
maturin build --release       # abi3 wheel (Python >= 3.10) → target/wheels/
```
> The wheel is the `quant_engine` library: the Rust extension (`quant_engine._core`, re-exported as
> `quant_engine.pricing`) plus the risk / vol / optimizer packages from `python/quant_engine/`.
> `app/` imports from it. In a source checkout without a build, `app` adds `python/` to the path and
> the server falls back to `pricing_engine_mock.py`; `quant_engine.pricing` itself never falls back.
> Release: push a tag `vX.Y.Z` matching `pyproject.toml`'s version → `.github/workflows/release.yml`
> attaches the wheels to a GitHub release.

### Run Backend API
```bash
uvicorn app.main:app --reload --port 8000
# Swagger docs → http://localhost:8000/docs
# ReDoc        → http://localhost:8000/redoc
# Health check → http://localhost:8000/health
```

### Run Frontend
```bash
cd frontend
npm run dev       # http://localhost:3000
npm run build     # production build → frontend/dist/
npm run preview   # preview production build
```

### Testing
```bash
# Python (all) — config in pyproject.toml; live-server load tests need RUN_INTEGRATION=1
pytest
pytest app/tests/ -v --cov=app --cov-report=term-missing

# Python (property-based only)
pytest app/tests/test_mathematical_consistency_properties.py -v
pytest app/tests/test_deriv_api_properties.py -v

# Rust unit + integration
cargo test --no-default-features   # pyo3 extension-module off so tests link

# Rust property-based (proptest)
cargo test --no-default-features --features proptest

# Performance benchmarks
cargo bench

# Frontend
cd frontend && npm test
cd frontend && npm run test:watch
```

### Code Quality
```bash
black app/ --check && isort app/ --check && flake8 app/
black app/ && isort app/          # auto-fix
cargo clippy -- -D warnings
cd frontend && npm run lint
cd frontend && npm run type-check
```

---

## Architecture

```
React UI (port 3000)
    │  HTTP / JSON (proxy → 8000)
    ▼
FastAPI (port 8000)   app/main.py
    ├── /price/*               Black-Scholes, FFT, Heston pricing
    ├── /greeks/*              Delta, Gamma, Theta, Vega, Rho
    ├── /market-data/*         Deriv API integration
    ├── /market-data/live/*    yfinance + OpenBB (Redis-cached) ← NEW
    │     ├── GET /live/quote/{symbol}
    │     ├── GET /live/history/{symbol}
    │     ├── GET /live/options/{symbol}
    │     ├── GET /live/iv/{symbol}
    │     ├── GET /live/batch?symbols=A,B,C
    │     ├── GET /live/news/{symbol}     (OpenBB only)
    │     ├── GET /live/cache/stats
    │     └── DELETE /live/cache
    ├── /portfolio/*           Moments, performance metrics
    ├── /risk/*                VaR, ES (historical / parametric / MC)
    ├── /optimize/*            MVO, Black-Litterman, HRP, Risk-Parity, Kelly
    ├── /scenarios/*           Custom, probabilistic, Monte Carlo, behavioural
    ├── /factors/*             OLS factor model, Fama-MacBeth, Smart Beta, crowding
    ├── /blotter/*             Trade entry, positions, attribution, P&L
    ├── /heston/*              Calibration, implied vol surface
    └── /health                System diagnostics
         │  PyO3 bindings (maturin)
         ▼
    Rust core  src/
    ├── black_scholes.rs           Analytical BS call/put
    ├── fft_pricing_enhanced.rs    Auto-optimised FFT
    ├── heston.rs                  Stochastic vol (numerical integration)
    ├── greeks.rs                  Analytical + numerical Greeks
    ├── monte_carlo.rs             Path simulation
    ├── risk/                      Pre-trade gateway (orders + spread packages, event contracts), VaR, Kelly sizing net of costs, cost model, breakers, recon
    ├── alpha/                     Forecast combination, IC skill, calibration, DSR, promotion
    └── performance_monitor.rs     Metrics

Redis (port 6379) — Docker container
    Namespace: mktdata:*
    ├── mktdata:yf:quote:AAPL       → 5 min TTL  (real-time quote)
    ├── mktdata:yf:history:AAPL:…   → 1 hr  TTL  (OHLCV)
    ├── mktdata:yf:options:AAPL:…   → 5 min TTL  (options chain)
    ├── mktdata:openbb:quote:AAPL   → 5 min TTL
    └── mktdata:<deriv-api-hash>    → 5 min TTL  (Deriv API responses)
```

### Cache Hierarchy (per request)
```
L1  In-process TTLCache  (30 s,  per uvicorn worker, zero-latency)
L2  Redis               (5 min, shared across workers, sub-ms)
L3  Redis long-TTL      (1 hr,  OHLCV history, news)
─── Source API          (yfinance / OpenBB / Deriv) on cache miss
```

---

## New Modules (Redis + Live Data)

| Path | Purpose |
|------|---------|
| `app/cache/__init__.py` | Package export |
| `app/cache/redis_cache.py` | `RedisMarketDataCache` — async L1+L2 cache; auto-fallback to in-memory |
| `app/market_data/__init__.py` | Package export |
| `app/market_data/live_data.py` | `get_yf_quote/history/options/iv`, `get_openbb_quote/history/news` |
| `docker-compose.yml` | Redis 7.2-alpine service + optional Redis Commander UI |
| `.env.example` | All environment variables with comments |

## Module Map

| Path | Purpose |
|------|---------|
| `app/main.py` | FastAPI app, CORS, middleware, all pricing endpoints |
| `app/transact_routes.py` | Transact-tab routes: portfolio, risk, optimizer, blotter, scenarios, factors |
| `app/portfolio_engine.py` | Portfolio moments & performance metrics (Sharpe, Sortino, M2…) |
| `python/quant_engine/` | **The library** (wheel `quant_engine`): `pricing` (Rust `_core`), `risk`, `vol`, `optimizer`; no web-framework dependency |
| `python/quant_engine/risk/var.py` | VaR / ES: historical, parametric, Monte Carlo |
| `python/quant_engine/alpha.py` | Alpha layer — typed wrapper over Rust `src/alpha/`: forecast combination, source skill (IC), calibrated P(win), PSR/DSR, purged k-fold, strategy promotion |
| `python/quant_engine/risk/gateway.py` | Pre-trade risk gateway (single orders and multi-leg packages, event contracts), Kelly sizing net of costs (`size_with_costs`), `transaction_cost` (half-spread + square-root impact + fees + borrow), `probable_split` (unadjusted splits / bad prints), `portfolio_breaker` / `strategy_breaker`, reconciliation — typed wrapper over Rust `src/risk/` (JSON in/out, replayable) |
| `python/quant_engine/optimizer/mvo.py` | Mean-Variance Optimization via cvxpy |
| `python/quant_engine/optimizer/black_litterman.py` | Black-Litterman model |
| `python/quant_engine/optimizer/hrp.py` | Hierarchical Risk Parity |
| `python/quant_engine/optimizer/risk_parity.py` | ERC / Relaxed Risk Parity |
| `python/quant_engine/optimizer/kelly.py` | Kelly criterion (single & multi-asset) |
| `app/blotter/trade_store.py` | In-memory trade blotter |
| `app/blotter/attribution.py` | Performance attribution (alpha, beta, factor, residual) |
| `app/scenarios/scenario_engine.py` | Custom & historical stress tests (GFC, COVID, Quant Melt) |
| `app/scenarios/monte_carlo.py` | MC portfolio simulation (normal / t-dist) |
| `app/scenarios/behavioral.py` | Prospect theory utility & herding VaR |
| `app/factors/factor_model.py` | OLS factor model |
| `app/factors/fama_macbeth.py` | Fama-MacBeth two-stage regression |
| `app/factors/smart_beta.py` | Quintile & signal-weighted smart beta |
| `app/factors/crowding.py` | Factor crowding / herding index |
| `app/tests/test_theory_reading_list.py` | Engine vs textbook results (Hull, Baxter & Rennie, Gatheral, Taleb, Chan); see the Quant Engineering Standard |
| `python/quant_engine/vol/calibration.py` | Heston calibration (vega-weighted least squares) & implied vol (Brent) |
| `app/higher_moments.py` | Coskewness matrix |
| `app/deriv_api_client.py` | Deriv API WebSocket client + L1/L2 cache |
| `app/market_data_endpoints.py` | Market data FastAPI router |
| `app/error_handling.py` | Structured error types + logging (JSON) |
| `app/health_check.py` | `/health` and `/health/detailed` reports |
| `frontend/src/App.tsx` | React router root |
| `frontend/src/components/Transact/TransactPage.tsx` | Transact tab shell (Portfolio / Risk / Optimizer / Scenarios / Blotter) |
| `frontend/src/config/api.ts` | Axios base URL (`VITE_API_URL`) |
| `frontend/src/hooks/useApi.ts` | Generic API fetch hook |

---

## Environment Variables

Copy `.env.example` → `.env` and fill in values. `start-local.sh` auto-loads `.env`.

### Backend (`.env` at project root)
```bash
# Redis (Docker — started by start-local.sh)
REDIS_URL=redis://localhost:6379/0
CACHE_TTL_L1=30       # in-process L1 TTL (seconds)
CACHE_TTL_L2=300      # Redis L2 TTL — real-time quotes, options, IV
CACHE_TTL_L3=3600     # Redis L3 TTL — OHLCV history, news

# Deriv API
DERIV_API_KEY=your_key
DERIV_APP_ID=your_app_id

# OpenBB (optional)
# OPENBB_PAT=your_personal_access_token

MAX_CONCURRENT_REQUESTS=1000
RATE_LIMIT_PER_SECOND=10

# Runtime & security (see app/security.py)
APP_ENV=development        # production: fail closed (no mock engine, keys required)
WRITE_API_KEYS=            # comma-separated; POST /blotter/trade
ADMIN_API_KEYS=            # cache flush, /agents/enrich, marketplace registrations
CORS_ORIGINS=http://localhost:3000,http://127.0.0.1:3000
DATABASE_URL=              # Postgres blotter; required with >1 worker
```

### Frontend (`frontend/.env`)
```bash
VITE_API_URL=http://localhost:8000
VITE_ENV=development
VITE_ENABLE_DEMO=true
# VITE_API_KEY=            # sent as X-API-Key; trusted internal deployments only
```

---

## Common Pitfalls

1. **`cannot import name '_core' from 'quant_engine'`** — Rust extension not built. Run `maturin develop` (or install the wheel) first.
2. **cvxpy not installed** → MVO/Kelly endpoints return 503. `pip install cvxpy`.
3. **Port 8000 in use** → `./start.sh` picks the next free port and saves it to `.env`; for host dev kill the process: `lsof -ti:8000 | xargs kill -9`.
4. **CORS errors in browser** — Allowed origins come from `CORS_ORIGINS` (default `localhost:3000`). Add your frontend origin there.
5. **Feller condition violated** → Heston endpoints return 400 if `2κθ ≤ σᵥ²`. Adjust parameters.
6. **Redis connection refused** → Docker not running. Run `docker compose up -d redis` or use `--no-redis` flag.
7. **`redis.asyncio` AttributeError** → `redis` package too old. `pip install "redis>=5.0"`.
8. **OpenBB import error** → OpenBB is optional. Install with `pip install openbb` or endpoints silently fall back to yfinance.
9. **yfinance returns empty data** → Yahoo Finance rate-limit or symbol not found. Check symbol spelling; wait 30s and retry.
10. **Redis cache stale after code change** → `curl -X DELETE http://localhost:8000/market-data/live/cache` to flush.

---

## Deployment

- **Docker** → `docker build -t pricing-engine .` (multi-stage: Rust builder → slim non-root runtime, `HEALTHCHECK`, gunicorn). Set `APP_ENV=production`, `WRITE_API_KEYS`, `ADMIN_API_KEYS`, `CORS_ORIGINS`; set `DATABASE_URL` before `WEB_CONCURRENCY` > 1.
- **Metrics** → `GET /metrics` (Prometheus: request count and latency by route).
- **CI** → `.github/workflows/ci.yml`: Rust tests + clippy, wheel build + pytest (3.10, 3.12), pip-audit, frontend type-check/test/build, Docker build + smoke test.

- **Backend** → Render.com (`render.yaml`). Build: `build.sh` (Rust toolchain → wheel → install). Start: gunicorn + uvicorn (1 worker until `DATABASE_URL` is set).
- **Frontend** → Vercel (`vercel.json`). Static build: `npm run build` → `dist/`.

---

## Code Style Conventions

- **Python**: Black (line length 88), isort, type hints on public functions.
- **Rust**: `cargo fmt`, `clippy` with no warnings.
- **TypeScript**: strict mode, functional components, custom hooks for API calls.
- **API responses**: always JSON with a `model` field identifying the pricing model used.
- **Error handling**: raise `HTTPException` with descriptive `detail` strings; never swallow exceptions silently.

---

## Quant Engineering Standard (mandatory)

This is a pricing and risk engine that real orders depend on. Every change to a model,
a risk check, sizing or anything that turns numbers into orders meets this bar. "The tests
pass" is not the bar; "the engine agrees with the theory" is.

### 1. Cite the theory
- State the result being implemented and where it comes from (book, chapter, paper) in the
  doc comment: e.g. "Merton (1973): price(S, q) = price(S·e^(−qT), 0)", "Hull ch. 21".
- State conventions explicitly: units of every Greek (vega/rho per 1 vol-point, theta per
  calendar day), day count, compounding, sign conventions, $-delta vs share delta,
  contract multiplier.
- Reference reading list (the canon this repo is checked against): Baxter & Rennie
  *Financial Calculus*; Hull *Options, Futures and Other Derivatives*; Gatheral
  *The Volatility Surface*; Taleb *Dynamic Hedging* and *Statistical Consequences of Fat
  Tails*; Sinclair *Volatility Trading*; Chan *Quantitative Trading*.

### 2. Test against known results, not snapshots
Every model change ships tests from these families (see
`app/tests/test_theory_reading_list.py` for the pattern):
- **Closed-form benchmarks**: published worked examples (Hull's examples to the printed
  precision).
- **Identities to machine precision**: put-call parity with dividends, Δc − Δp = e^(−qT),
  the BS PDE Θ + (r−q)SΔ + ½σ²S²Γ = rV, vega = Γ·S²·σ·T.
- **No-arbitrage bounds**: price bounds, monotone and convex in strike (butterflies ≥ 0),
  Breeden-Litzenberger density integrates to 1, calendar monotonicity.
- **Limiting cases**: σ → 0, deep ITM/OTM, T → 0, Heston ξ → 0 equals BS, American call
  with q = 0 equals European.
- **Cross-method agreement**: analytic vs finite differences vs FFT vs Monte Carlo
  (MC within k standard errors, with k and the false-alarm rate stated).
- **Risk models**: VaR homogeneity and sign symmetry, perfect hedge → 0, subadditivity
  where it should hold; fat-tailed data must show historical VaR > Gaussian and ES ≥ VaR.
- Tolerances are justified in the test (O(h²) FD error, tree convergence, MC error), never
  loosened to make a test pass without explaining why.

### 3. Numerics
- No catastrophic cancellation: rewrite differences of near-equal quantities
  analytically (e.g. Heston: (b − d)/ξ² = −(iu + u²)/(b + d), complex log1p).
- No unbounded loops: every iterative or adaptive routine has an iteration or evaluation
  budget and reports non-convergence instead of hanging.
- Validate inputs at the boundary (finite, positive where required, confidence in (0,1));
  a pricer returns an error, never NaN silently.
- Quantile indices: guard floating error (⌈(1−c)·n − ε⌉).

### 4. Risk decisions fail closed and are replayable
- Missing, stale or crossed market data, missing history, an unavailable control store,
  or a failed audit write → reject, with the reason.
- Decisions are pure functions of a recorded request (no wall clock or I/O inside); the
  request is stored and replay must give an identical decision.
- Charge the risk the model can miss: VaR is the larger of parametric and delta-gamma
  historical simulation, so fat tails and short convexity are both charged.
- Sizing: no information → no bet (Kelly fraction continuous at zero); fractional
  Kelly by default because p is estimated.

### 5. Process
- Rust holds every number and every risk decision; Python orchestrates and does I/O.
- A model change without a theory test is incomplete. A bug found by a theory test gets a
  regression test named after the failure.
- Never weaken a check, skip a test, or widen a limit to get green.
