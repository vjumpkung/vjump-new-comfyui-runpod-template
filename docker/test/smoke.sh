#!/bin/bash
# Smoke test (FR-CI-7). It is the CMD of the `smoke` image: it boots the manager
# in the background, asserts the PH1 contract with curl, then stops the manager.
# Exit 0 when every check passes, 1 otherwise (the manager log is dumped first).
set -euo pipefail

PUBLIC="http://127.0.0.1:8000"
LOOPBACK="http://127.0.0.1:8010"
MANAGER_LOG="${LOG_PATH:-/notebooks/backend.log}"
WAIT_SECONDS=30

WORK="$(mktemp -d)"
MANAGER_OUT="$WORK/manager.out"
MANAGER_PID=""
CODE=""
TOTAL=0
FAILED=0

cleanup() {
  if [[ -n "$MANAGER_PID" ]] && kill -0 "$MANAGER_PID" 2>/dev/null; then
    kill "$MANAGER_PID" 2>/dev/null || true
    wait "$MANAGER_PID" 2>/dev/null || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

pass() {
  TOTAL=$((TOTAL + 1))
  echo "PASS $1"
}

fail() {
  TOTAL=$((TOTAL + 1))
  FAILED=$((FAILED + 1))
  echo "FAIL $1"
}

dump_logs() {
  echo "--- manager stdout/stderr ($MANAGER_OUT) ---"
  cat "$MANAGER_OUT" 2>/dev/null || true
  if [[ -f "$MANAGER_LOG" ]]; then
    echo "--- manager log ($MANAGER_LOG) ---"
    cat "$MANAGER_LOG"
  fi
}

# fetch NAME URL [CURL_ARGS...]
# Headers go to $WORK/NAME.h, the body to $WORK/NAME.b and the HTTP status to
# $CODE ("000" when curl itself fails).
fetch() {
  local name="$1"
  local url="$2"
  shift 2
  : >"$WORK/$name.h"
  : >"$WORK/$name.b"
  CODE="$(curl -sS --max-time 10 -D "$WORK/$name.h" -o "$WORK/$name.b" -w '%{http_code}' "$@" "$url" 2>/dev/null || true)"
}

# expect_status DESCRIPTION EXPECTED_CODE URL [CURL_ARGS...]
expect_status() {
  local description="$1"
  local expected="$2"
  local url="$3"
  shift 3
  fetch "status" "$url" "$@"
  if [[ "$CODE" == "$expected" ]]; then
    pass "$description"
  else
    fail "$description (expected $expected, got $CODE)"
  fi
}

json_status_ok() {
  python3 -c 'import json, sys
sys.exit(0 if json.load(open(sys.argv[1])).get("status") == "ok" else 1)' "$1" 2>/dev/null
}

json_has_keys() {
  local file="$1"
  shift
  python3 -c 'import json, sys
sys.exit(0 if set(sys.argv[2:]) <= set(json.load(open(sys.argv[1]))) else 1)' "$file" "$@" 2>/dev/null
}

wait_for_health() {
  local attempt
  for ((attempt = 0; attempt < WAIT_SECONDS * 2; attempt++)); do
    if curl -fsS --max-time 2 -o /dev/null "$PUBLIC/api/v1/health" 2>/dev/null; then
      return 0
    fi
    if ! kill -0 "$MANAGER_PID" 2>/dev/null; then
      return 1
    fi
    sleep 0.5
  done
  return 1
}

vjump-manager serve >"$MANAGER_OUT" 2>&1 &
MANAGER_PID=$!

if ! wait_for_health; then
  fail "manager answers $PUBLIC/api/v1/health within ${WAIT_SECONDS}s"
  echo "smoke: $FAILED of $TOTAL checks FAILED"
  dump_logs
  exit 1
fi

# --- /api/v1/health ---------------------------------------------------------
fetch health "$PUBLIC/api/v1/health"
if [[ "$CODE" == "200" ]] && json_status_ok "$WORK/health.b"; then
  pass "GET /api/v1/health is 200 with status ok"
else
  fail "GET /api/v1/health is 200 with status ok (got $CODE)"
fi

# --- / serves index.html ----------------------------------------------------
fetch root "$PUBLIC/"
if [[ "$CODE" == "200" ]] &&
  grep -Eiq '^content-type:[[:space:]]*text/html' "$WORK/root.h" &&
  grep -Fq 'id="root"' "$WORK/root.b"; then
  pass "GET / is 200 text/html index.html with id=\"root\""
else
  fail "GET / is 200 text/html index.html with id=\"root\" (got $CODE)"
fi

# --- hashed JS entry asset: type, brotli, immutable -------------------------
asset="$(grep -oE '/assets/[A-Za-z0-9._~-]+\.js' "$WORK/root.b" | sed -n '1p' || true)"
if [[ -z "$asset" ]]; then
  fail "index.html references a hashed /assets/*.js entry"
else
  pass "index.html references the hashed JS entry $asset"
  fetch asset "$PUBLIC$asset" -H 'Accept-Encoding: br'
  if [[ "$CODE" == "200" ]] &&
    grep -Eiq '^content-type:[[:space:]]*text/javascript' "$WORK/asset.h" &&
    grep -Eiq '^content-encoding:[[:space:]]*br[[:space:]]*$' "$WORK/asset.h" &&
    grep -Eiq '^cache-control:.*immutable' "$WORK/asset.h"; then
    pass "GET $asset is 200 text/javascript, content-encoding br, cache-control immutable"
  else
    fail "GET $asset is 200 text/javascript, content-encoding br, cache-control immutable (got $CODE)"
  fi
fi

# --- /api/checkcuda (LEG-1) on the public listener --------------------------
fetch checkcuda "$PUBLIC/api/checkcuda"
if [[ "$CODE" == "200" ]] &&
  json_has_keys "$WORK/checkcuda.b" cuda gpu_name pytorch_version runpod_id status ui; then
  pass "GET /api/checkcuda is 200 with the six LEG-1 keys"
else
  fail "GET /api/checkcuda is 200 with the six LEG-1 keys (got $CODE)"
fi

# --- path traversal must be 404 (curl must not normalise the path) ----------
expect_status "GET /../etc/passwd is 404" 404 "$PUBLIC/../etc/passwd" --path-as-is
expect_status "GET /%2e%2e/etc/passwd is 404" 404 "$PUBLIC/%2e%2e/etc/passwd" --path-as-is
expect_status "GET /..%5c..%5cetc/passwd is 404" 404 "$PUBLIC/..%5c..%5cetc/passwd" --path-as-is

# --- port 8010 is loopback only ---------------------------------------------
container_ip=""
addresses=()
read -ra addresses <<<"$(hostname -I 2>/dev/null || true)" || true
for candidate in "${addresses[@]}"; do
  case "$candidate" in
  *:*) ;;
  *)
    container_ip="$candidate"
    break
    ;;
  esac
done

if [[ -z "$container_ip" ]]; then
  fail "hostname -I reports a container IPv4 address"
else
  pass "container IPv4 address is $container_ip"
  expect_status "GET http://$container_ip:8000/api/v1/health is 200 (positive control)" 200 \
    "http://$container_ip:8000/api/v1/health"
  probe_exit=0
  curl -sS --max-time 5 -o /dev/null "http://$container_ip:8010/api/checkcuda" >/dev/null 2>&1 || probe_exit=$?
  if [[ "$probe_exit" -eq 7 ]]; then
    pass "http://$container_ip:8010 refuses connections (curl exit 7)"
  else
    fail "http://$container_ip:8010 refuses connections (curl exit $probe_exit, expected 7)"
  fi
fi
expect_status "GET $LOOPBACK/api/checkcuda is 200 (loopback works)" 200 "$LOOPBACK/api/checkcuda"

# --- verdict ----------------------------------------------------------------
if [[ "$FAILED" -gt 0 ]]; then
  echo "smoke: $FAILED of $TOTAL checks FAILED"
  dump_logs
  exit 1
fi
echo "smoke: all $TOTAL checks passed"
