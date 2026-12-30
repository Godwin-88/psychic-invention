#!/usr/bin/env bash
# Derivatives Pricing Engine — one command to run the whole stack locally in Docker (Linux).
#
#   ./start.sh                  build if needed, start everything, wait until healthy
#   ./start.sh --with kb        also start Neo4j and load the agent knowledge base
#   ./start.sh --with debug     also start Redis Commander (comma-separate: kb,debug)
#   ./start.sh --rebuild        rebuild images (after Rust, requirements or package.json changes)
#   ./start.sh stop             stop containers, keep data
#   ./start.sh status           containers, health, URLs
#   ./start.sh logs [service]   follow logs (all, or api | frontend | postgres | redis | neo4j)
#   ./start.sh reset            stop and DELETE all data volumes (asks first)
#
# What a start does, in order:
#   1. checks Docker, Compose v2 and the daemon
#   2. creates .env from .env.example on first run with a generated Postgres
#      password (never overwrites an existing .env; adds missing keys only)
#   3. picks host ports: the defaults (API 8000, UI 3000, Redis 6379, Postgres 5433,
#      Neo4j 7475/7688) or, if one is taken by something else (GraphAlpha uses
#      8000 and 6379), the next free one; a choice is saved to .env so it stays put
#   4. builds the images; the first build compiles the Rust engine (several minutes)
#   5. starts Redis and Postgres, then the API and the frontend, and waits for each
#   6. checks that the API serves the Rust engine, not the Python mock
#   7. with --with kb: starts Neo4j and loads knowledge_base/import/*.cypher if empty
#
# ./app and ./frontend are mounted into the containers: both hot-reload on save.
set -Eeuo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$REPO"

WAIT_TIMEOUT="${WAIT_TIMEOUT:-300}"   # seconds per wait

# ── Output ────────────────────────────────────────────────────────────────────
if [[ -t 1 ]]; then
  R=$'\033[0;31m'; G=$'\033[0;32m'; Y=$'\033[1;33m'; C=$'\033[0;36m'; B=$'\033[1m'; N=$'\033[0m'
else
  R=""; G=""; Y=""; C=""; B=""; N=""
fi
STEP="starting"
step() { STEP="$*"; echo "${C}==>${N} ${B}$*${N}"; }
ok()   { echo "  ${G}✓${N} $*"; }
warn() { echo "  ${Y}!${N} $*"; }
die()  { echo "${R}✗ $*${N}" >&2; exit 1; }
trap 'die "failed during: ${STEP} (output above; ./start.sh logs for container logs)"' ERR

dc() { docker compose "${PROFILE_ARGS[@]}" "$@"; }

# ── Arguments ─────────────────────────────────────────────────────────────────
CMD="up"; WITH=""; REBUILD=false; LOG_SVC=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    up|start) CMD="up" ;;
    stop|down) CMD="stop" ;;
    status|ps) CMD="status" ;;
    logs) CMD="logs"; LOG_SVC="${2:-}"; [[ -n "${2:-}" ]] && shift ;;
    reset) CMD="reset" ;;
    --with) WITH="${2:?--with needs a list, e.g. --with kb,debug}"; shift ;;
    --with=*) WITH="${1#--with=}" ;;
    --rebuild) REBUILD=true ;;
    -h|--help) sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown argument: $1 (see ./start.sh --help)" ;;
  esac
  shift
done

PROFILE_ARGS=(); EXTRA=(); KB=false
IFS=',' read -r -a PROFILES <<< "$WITH"
for p in "${PROFILES[@]}"; do
  [[ -z "$p" ]] && continue
  case "$p" in
    kb)    EXTRA+=(neo4j); KB=true ;;
    debug) EXTRA+=(redis-commander) ;;
    *) die "unknown optional service set: $p (kb, debug)" ;;
  esac
  PROFILE_ARGS+=(--profile "$p")
done

# ── Preflight ─────────────────────────────────────────────────────────────────
preflight() {
  step "Checking prerequisites"
  [[ "$(uname -s)" == "Linux" ]] || warn "written for Linux; $(uname -s) may work but is untested"
  command -v docker >/dev/null || die "docker is not installed: https://docs.docker.com/engine/install/"
  docker compose version >/dev/null 2>&1 \
    || die "Docker Compose v2 is missing (the 'docker compose' plugin): sudo apt-get install docker-compose-plugin"
  if ! docker info >/dev/null 2>&1; then
    if [[ -S /var/run/docker.sock && ! -w /var/run/docker.sock ]]; then
      die "no permission on the Docker socket: sudo usermod -aG docker \$USER, then log out and in (or run with sudo)"
    fi
    die "the Docker daemon is not running: sudo systemctl start docker"
  fi
  command -v curl >/dev/null || die "curl is required: sudo apt-get install curl"
  ok "Docker $(docker version --format '{{.Server.Version}}'), Compose $(docker compose version --short)"
}

# ── .env ──────────────────────────────────────────────────────────────────────
rand() { head -c 48 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c "${1:-32}"; }
project() { basename "$REPO" | tr '[:upper:]' '[:lower:]' | tr -cd 'a-z0-9_-'; }
volume_exists() { docker volume ls -q | grep -qx "$(project)_$1"; }
env_get() { [[ -f .env ]] && grep -E "^$1=" .env | tail -1 | cut -d= -f2- | sed 's/[[:space:]]#.*$//; s/^"//; s/"$//' || true; }
set_env() {  # set KEY=VALUE in .env (replace the line, or append)
  if grep -qE "^$1=" .env; then sed -i "s|^$1=.*|$1=$2|" .env; else echo "$1=$2" >> .env; fi
}

ensure_env() {
  step "Configuration (.env)"
  if [[ ! -f .env ]]; then
    [[ -f .env.example ]] || die ".env.example is missing"
    cp .env.example .env
    chmod 600 .env
    if volume_exists postgres-data; then
      warn "existing Postgres volume: keeping the default POSTGRES_PASSWORD it was created with"
    else
      set_env POSTGRES_PASSWORD "$(rand 24)"
    fi
    ok "created .env from .env.example (mode 600)"
    warn "optional keys in .env: DERIV_API_KEY / DERIV_APP_ID, GROQ_API_KEY, OPENBB_PAT"
  else
    ok ".env exists (not modified except for keys below)"
  fi
  if [[ "$(env_get APP_ENV)" =~ ^(production|prod)$ ]]; then
    warn "APP_ENV=production in .env: write/admin endpoints need WRITE_API_KEYS / ADMIN_API_KEYS"
  fi
}

# ── Ports ─────────────────────────────────────────────────────────────────────
port_busy() { (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }
port_is_ours() { docker ps --filter "publish=$1" --format '{{.Names}}' | grep -q '^pricing-engine-'; }

pick_port() {  # pick_port VAR default label
  local var="$1" def="$2" label="$3" want p
  want="${!var:-$(env_get "$var")}"
  if [[ -n "$want" ]]; then   # set explicitly: use it or fail
    if port_busy "$want" && ! port_is_ours "$want"; then
      die "$label port $want ($var) is in use by something else. Free it or set another $var in .env"
    fi
    export "$var=$want"; ok "$label → 127.0.0.1:$want"; return
  fi
  p="$def"
  while port_busy "$p" && ! port_is_ours "$p"; do
    p=$((p + 100))
    (( p > def + 1000 )) && die "no free $label port near $def; set $var in .env"
  done
  export "$var=$p"
  if [[ "$p" != "$def" ]]; then
    set_env "$var" "$p"
    warn "$label: $def is taken by another program, using $p (saved as $var in .env)"
  else
    ok "$label → 127.0.0.1:$p"
  fi
}

choose_ports() {
  step "Host ports"
  pick_port API_PORT 8000 "API"
  pick_port FRONTEND_PORT 3000 "frontend"
  pick_port REDIS_PORT 6379 "Redis"
  pick_port POSTGRES_PORT 5433 "Postgres"
  if [[ "$KB" == true ]]; then
    pick_port NEO4J_HTTP_PORT 7475 "Neo4j browser"
    pick_port NEO4J_BOLT_PORT 7688 "Neo4j bolt"
  fi
  for s in "${EXTRA[@]}"; do [[ "$s" == redis-commander ]] && pick_port REDIS_UI_PORT 8081 "Redis Commander"; done
  return 0
}

# ── Waits ─────────────────────────────────────────────────────────────────────
wait_healthy() {  # wait_healthy <container>; a container without a health check must be running
  local name="$1" t=0 s
  while :; do
    s=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' "$name" 2>/dev/null || echo missing)
    case "$s" in
      healthy) ok "$name healthy (${t}s)"; return 0 ;;
      exited|dead|missing) docker logs --tail 40 "$name" 2>&1 || true; die "$name is $s" ;;
    esac
    (( t >= WAIT_TIMEOUT )) && { docker logs --tail 40 "$name" 2>&1 || true; die "$name not healthy after ${WAIT_TIMEOUT}s (status: $s)"; }
    sleep 3; t=$((t + 3))
  done
}

wait_http() {  # wait_http <url> <label> <container>
  local t=0
  until curl -fsS -o /dev/null --max-time 3 "$1" 2>/dev/null; do
    if [[ "$(docker inspect -f '{{.State.Status}}' "$3" 2>/dev/null)" != "running" ]] \
       || (( $(docker inspect -f '{{.RestartCount}}' "$3" 2>/dev/null || echo 0) > 2 )); then
      docker logs --tail 40 "$3" 2>&1 || true; die "$2 container $3 is not running (restarting or exited)"
    fi
    (( t >= WAIT_TIMEOUT )) && { docker logs --tail 40 "$3" 2>&1 || true; die "$2 did not answer at $1 after ${WAIT_TIMEOUT}s"; }
    sleep 3; t=$((t + 3))
  done
  ok "$2 → $1 (${t}s)"
}

# ── Steps ─────────────────────────────────────────────────────────────────────
build_images() {
  if [[ "$REBUILD" == true ]]; then step "Rebuilding images"; else
    step "Building images (cached after the first run; the first compiles the Rust engine)"; fi
  dc build api frontend
  ok "images ready"
}

start_stack() {
  step "Starting Redis and Postgres"
  dc up -d redis postgres
  wait_healthy pricing-engine-redis
  wait_healthy pricing-engine-postgres

  step "Starting the API and the frontend"
  dc up -d api frontend "${EXTRA[@]}"
  wait_http "http://127.0.0.1:${API_PORT}/health" "API" pricing-engine-api
  local engine
  engine=$(curl -fsS --max-time 5 "http://127.0.0.1:${API_PORT}/" | sed -n 's/.*"engine": *"\([a-z]*\)".*/\1/p')
  [[ "$engine" == "rust" ]] \
    || die "the API is serving the '${engine:-unknown}' engine, not the Rust quant_engine (try ./start.sh --rebuild)"
  ok "Rust quant_engine serving prices"
  wait_http "http://127.0.0.1:${FRONTEND_PORT}" "frontend" pricing-engine-frontend
}

load_kb() {
  [[ "$KB" == true ]] || return 0
  step "Knowledge base (Neo4j)"
  wait_healthy pricing-engine-neo4j
  local pw f want have n
  pw="$(env_get NEO4J_PASSWORD)"; pw="${pw:-pricing-engine-kb}"
  (( ${#pw} >= 8 )) || die "NEO4J_PASSWORD must be at least 8 characters (Neo4j 5 rule)"
  cy() { dc exec -T neo4j cypher-shell -u neo4j -p "$pw" "$@"; }
  # The knowledge base is derived only from these files (the API reads it, never
  # writes it). A complete load records their fingerprint; if the fingerprint is
  # missing (empty or partial load) or differs (files changed), rebuild it.
  want=$(cat knowledge_base/import/0*.cypher | sha256sum | cut -c1-16)
  have=$(cy --format plain "MATCH (k:KbImport {id: 'import'}) RETURN k.sha" | tail -1 | tr -dc '0-9a-f')
  if [[ "$have" != "$want" ]]; then
    cy "MATCH (n) CALL { WITH n DETACH DELETE n } IN TRANSACTIONS OF 10000 ROWS" >/dev/null
    for f in knowledge_base/import/0*.cypher; do
      cy -f "/kb-import/$(basename "$f")" >/dev/null || die "loading $(basename "$f") failed"
    done
    cy "MERGE (k:KbImport {id: 'import'}) SET k.sha = '$want'" >/dev/null
    n=$(cy --format plain "MATCH (n) WHERE NOT n:KbImport RETURN count(n)" | tail -1 | tr -dc '0-9')
    ok "loaded knowledge_base/import ($n nodes, fingerprint $want)"
  else
    n=$(cy --format plain "MATCH (n) WHERE NOT n:KbImport RETURN count(n)" | tail -1 | tr -dc '0-9')
    ok "up to date ($n nodes, fingerprint $want)"
  fi
}

summary() {
  cat <<EOF

${B}Pricing engine is running${N}
  Frontend        ${G}http://localhost:${FRONTEND_PORT}${N}
  API docs        ${G}http://localhost:${API_PORT}/docs${N}
  Health          ${G}http://localhost:${API_PORT}/health/detailed${N}
  Postgres        127.0.0.1:${POSTGRES_PORT}  db blotter  user pricing_engine  (password in .env)
  Redis           127.0.0.1:${REDIS_PORT}
EOF
  [[ "$KB" == true ]] && echo "  Neo4j browser   ${G}http://localhost:${NEO4J_HTTP_PORT}${N}   (neo4j / NEO4J_PASSWORD, default pricing-engine-kb)"
  for s in "${EXTRA[@]}"; do [[ "$s" == redis-commander ]] && echo "  Redis UI        ${G}http://localhost:${REDIS_UI_PORT}${N}"; done
  cat <<EOF

  Logs            ./start.sh logs [api|frontend|postgres|redis]
  Tests           docker compose exec api python -m pytest app/tests -q   (needs requirements-dev; or run on the host)
  Stop            ./start.sh stop        (data kept)
EOF
}

# ── Commands ──────────────────────────────────────────────────────────────────
case "$CMD" in
  up)
    preflight
    ensure_env
    choose_ports
    build_images
    start_stack
    load_kb
    summary
    ;;
  stop)
    step "Stopping the pricing engine (data volumes kept)"
    docker compose --profile '*' stop
    ok "stopped"
    ;;
  status)
    docker compose --profile '*' ps -a --format 'table {{.Name}}\t{{.Status}}\t{{.Ports}}'
    p="$(env_get API_PORT)"; p="${p:-8000}"
    curl -fsS --max-time 3 "http://127.0.0.1:$p/health" >/dev/null 2>&1 \
      && ok "API healthy: http://localhost:$p/docs" || warn "API not answering on :$p"
    ;;
  logs)
    if [[ -n "$LOG_SVC" ]]; then docker compose --profile '*' logs -f --tail 200 "$LOG_SVC"
    else docker compose --profile '*' logs -f --tail 50; fi
    ;;
  reset)
    echo "${R}${B}This deletes ALL pricing-engine data: the Postgres blotter and ledger, Redis, Neo4j.${N}"
    read -r -p "Type DELETE to confirm: " a
    [[ "$a" == "DELETE" ]] || die "aborted"
    docker compose --profile '*' down -v --remove-orphans
    ok "containers and volumes removed; ./start.sh to start fresh"
    ;;
esac
