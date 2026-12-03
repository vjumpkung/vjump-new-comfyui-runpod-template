#!/bin/bash
# Smoke test (FR-CI-7). Run the production boot script in the smoke image with
# fake ComfyUI and Jupyter, then check the HTTP and runtime contracts.
set -euo pipefail

PUBLIC="http://127.0.0.1:8000"
LOOPBACK="http://127.0.0.1:8010"
RUNTIME="$PUBLIC/api/v1/runtime"
SYSTEM_STATS="http://127.0.0.1:8188/system_stats"
PID_FILE=/tmp/python_process.pid
WAIT_SECONDS=30

WORK="$(mktemp -d)"
BOOT_OUT="$WORK/boot.out"
BOOT_PID=""
DOWNLOAD_FIXTURE_PID=""
CODE=""
TOTAL=0
FAILED=0

cleanup() {
  if [[ -n "$BOOT_PID" ]] && kill -0 "$BOOT_PID" 2>/dev/null; then
    stop_boot 2>/dev/null || true
  fi
  if [[ -n "$DOWNLOAD_FIXTURE_PID" ]]; then
    kill "$DOWNLOAD_FIXTURE_PID" 2>/dev/null || true
    wait "$DOWNLOAD_FIXTURE_PID" 2>/dev/null || true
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
  echo "--- boot stdout/stderr ---"
  cat "$BOOT_OUT" 2>/dev/null || true
  if [[ -f "$WORK/backend.log" ]]; then
    echo "--- manager log ---"
    cat "$WORK/backend.log"
  fi
}

require() {
  local description="$1"
  shift
  if "$@"; then
    pass "$description"
  else
    fail "$description"
    echo "smoke: $FAILED of $TOTAL checks FAILED"
    dump_logs
    exit 1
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
  CODE="$(curl --noproxy '*' -sS --max-time 10 -D "$WORK/$name.h" -o "$WORK/$name.b" -w '%{http_code}' "$@" "$url" 2>/dev/null || true)"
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

json_field() {
  python3 -c 'import json, sys
value = json.load(sys.stdin)
for key in sys.argv[1:]:
    value = value[key]
print(value)' "${@:2}" <"$1" 2>/dev/null
}

wait_for_http() {
  local expected="$1" url="$2" deadline=$((SECONDS + WAIT_SECONDS))
  while ((SECONDS < deadline)) && kill -0 "$BOOT_PID" 2>/dev/null; do
    fetch poll "$url" --max-time 1
    if [[ "$CODE" == "$expected" ]]; then
      return 0
    fi
    sleep 0.25
  done
  return 1
}

wait_for_state() {
  local state="$1" deadline=$((SECONDS + WAIT_SECONDS))
  while ((SECONDS < deadline)) && kill -0 "$BOOT_PID" 2>/dev/null; do
    fetch runtime "$RUNTIME" --max-time 1
    if [[ "$CODE" == 200 && "$(json_field "$WORK/runtime.b" state)" == "$state" ]]; then
      return 0
    fi
    sleep 0.25
  done
  echo "Last runtime status ($CODE): $(cat "$WORK/runtime.b" 2>/dev/null)"
  return 1
}

owned_fixture_pid() {
  local pid
  pid="$(json_field "$WORK/runtime.b" pid)" || return 1
  fetch fixture "$SYSTEM_STATS" --max-time 1
  if [[ "$CODE" == 200 && "$pid" =~ ^[1-9][0-9]+$ && "$(json_field "$WORK/fixture.b" pid)" == "$pid" ]]; then
    printf '%s\n' "$pid"
  else
    return 1
  fi
}

runtime_stopped() {
  fetch fixture "$SYSTEM_STATS" --max-time 1
  [[ "$CODE" == 000 && ! -e "$PID_FILE" ]]
}

wait_for_respawn() {
  local previous_pid="$1" pid deadline=$((SECONDS + WAIT_SECONDS))
  while ((SECONDS < deadline)) && kill -0 "$BOOT_PID" 2>/dev/null; do
    pid="$(pgrep -x vjump-manager || true)"
    if [[ "$pid" =~ ^[1-9][0-9]+$ && "$pid" != "$previous_pid" ]]; then
      return 0
    fi
    sleep 0.25
  done
  return 1
}

stop_boot() {
  local deadline=$((SECONDS + WAIT_SECONDS)) status=0
  kill -TERM "$BOOT_PID" || return 1
  while kill -0 "$BOOT_PID" 2>/dev/null; do
    if ((SECONDS >= deadline)); then
      kill -KILL "$BOOT_PID" 2>/dev/null || true
      break
    fi
    sleep 0.25
  done
  wait "$BOOT_PID" || status=$?
  BOOT_PID=""
  return "$status"
}

wait_for_file() {
  local file="$1" deadline=$((SECONDS + ${2:-WAIT_SECONDS}))
  while ((SECONDS < deadline)); do
    if [[ -s "$file" ]]; then
      return 0
    fi
    sleep 0.25
  done
  return 1
}

# Only the boot process inherits these fixture settings.
mkdir -p "$WORK/bin" "$WORK/comfy"
cp /opt/smoke/fake_comfy.py "$WORK/comfy/"
python3 /opt/smoke/download_fixture.py "$WORK" &
DOWNLOAD_FIXTURE_PID=$!
require "local boot download fixture binds" wait_for_file "$WORK/fixture-url"
DOWNLOAD_FIXTURE_URL="$(cat "$WORK/fixture-url")"
cat >"$WORK/bin/jupyter" <<'SH'
#!/bin/bash
printf '%s\n' "$@"
exec sleep infinity
SH
chmod +x "$WORK/bin/jupyter"
(
  export PATH="$WORK/bin:$PATH"
  export COMFYUI_PATH="$WORK/comfy" COMFY_PORT=8188
  export CMD="python3 -u fake_comfy.py"
  export PROGRAM_LOG="$WORK/comfy.log" LOG_PATH="$WORK/backend.log"
  export RESOURCE_PATH="$WORK/models" OUTPUT_PATH="$WORK/output" STATE_DIR="$WORK/state"
  export DNS_OVERRIDE=0 CUSTOM_SCRIPT_URL='' ENABLE_CF_TUNNEL=0
  export MANAGER_AUTH_TOKEN='' MANAGER_INTERNAL_PORT=8010
  export COMFY_AUTORESTART=0 COMFY_READY_TIMEOUT_SECS=60
  export FAKE_COMFY_READY_FILE="$WORK/ready"
  export PRE_DOWNLOAD_MODEL_URL="$DOWNLOAD_FIXTURE_URL/models.json"
  export HF_TOKEN='' HUGGINGFACE_TOKEN='' CIVITAI_TOKEN=''
  export JUPYTER_LAB_PORT=18888 JUPYTER_TOKEN=smoke-test-token
  exec /usr/bin/tini -s -g -- /bin/bash /notebooks/start.sh
) >"$BOOT_OUT" 2>&1 &
BOOT_PID=$!

require "manager boots and answers /api/v1/health within ${WAIT_SECONDS}s" \
  wait_for_http 200 "$PUBLIC/api/v1/health"
require "boot starts the fake runtime with readiness held" wait_for_http 503 "$SYSTEM_STATS"
require "runtime remains starting before readiness" wait_for_state starting
require "boot skips the torch check without a GPU" grep -Fq '[start] skipping torch CUDA check' "$WORK/comfy.log"
require "boot creates the ckpts model directory" test -d "$WORK/models/ckpts"
require "boot creates the output directory" test -d "$WORK/output"
require "boot creates the state directory" test -d "$WORK/state"
require "boot downloads the resource-list item from the fixture" \
  wait_for_file "$WORK/models/loras/boot-fixture.safetensors"
require "boot verifies and publishes the exact fixture bytes" \
  cmp -s <(printf 'PH3 boot download fixture\n') "$WORK/models/loras/boot-fixture.safetensors"
require "Jupyter receives the configured port" grep -Fxq '18888' /notebooks/jupyter.log
require "Jupyter receives the configured token" grep -Fxq -- '--ServerApp.token=smoke-test-token' /notebooks/jupyter.log
require "Jupyter output reaches the boot log" grep -Fxq -- '--ServerApp.token=smoke-test-token' "$WORK/comfy.log"
touch "$WORK/ready"
require "runtime becomes running after readiness returns 200" wait_for_state running
require "initial runtime owns the listening fixture process" test -n "$(owned_fixture_pid)"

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
fetch checkcuda "$PUBLIC/api/checkcuda" --max-time 1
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
  curl --noproxy '*' -sS --max-time 5 -o /dev/null "http://$container_ip:8010/api/checkcuda" >/dev/null 2>&1 || probe_exit=$?
  if [[ "$probe_exit" -eq 7 ]]; then
    pass "http://$container_ip:8010 refuses connections (curl exit 7)"
  else
    fail "http://$container_ip:8010 refuses connections (curl exit $probe_exit, expected 7)"
  fi
fi
expect_status "GET $LOOPBACK/api/checkcuda is 200 within 1s" 200 "$LOOPBACK/api/checkcuda" --max-time 1

# --- LEG-2/LEG-3 custom-node routes on both listeners (FR-BE-LEG-2) ----------
# Cheap checks only: nothing is installed here.
for base in "$PUBLIC" "$LOOPBACK"; do
  fetch nodes_list "$base/api/install_custom_node"
  if [[ "$CODE" == "200" && "$(tr -d '[:space:]' <"$WORK/nodes_list.b")" == "[]" ]]; then
    pass "GET $base/api/install_custom_node is 200 with an empty list"
  else
    fail "GET $base/api/install_custom_node is 200 with an empty list (got $CODE)"
  fi
  fetch nodes_missing "$base/api/install_custom_node/00000000000000000000000000000000"
  if [[ "$CODE" == "404" ]] && json_has_keys "$WORK/nodes_missing.b" detail; then
    pass "GET $base/api/install_custom_node/<unknown id> is 404 with a detail"
  else
    fail "GET $base/api/install_custom_node/<unknown id> is 404 with a detail (got $CODE)"
  fi
  expect_status "POST $base/api/install_custom_node with both urls and url is 422" 422 \
    "$base/api/install_custom_node" -X POST -H 'content-type: application/json' \
    --data '{"urls":["https://github.com/octocat/Hello-World.git"],"url":"https://github.com/octocat/Hello-World.git"}'
done

# --- PH2 runtime lifecycle -------------------------------------------------
expect_status "POST /runtime/stop is 202" 202 "$RUNTIME/stop" -X POST
require "runtime reaches stopped" wait_for_state stopped
require "stop shuts down the fixture and removes its pid file" runtime_stopped

expect_status "POST /runtime/start is 202" 202 "$RUNTIME/start" -X POST
require "explicit start reaches running" wait_for_state running
before_restart="$(owned_fixture_pid || true)"
require "manager owns the explicitly started fixture" test -n "$before_restart"

expect_status "POST /runtime/restart is 202" 202 "$RUNTIME/restart" -X POST
require "restart reaches running" wait_for_state running
after_restart="$(owned_fixture_pid || true)"
require "manager owns the fixture after restart" test -n "$after_restart"
require "restart replaces the fixture process" test "$after_restart" != "$before_restart"

require "trigger the fixture's crash handler" kill -USR1 "$after_restart"
require "unexpected exit is detected" wait_for_state crashed
require "crash status reports the fixture exit code" test "$(json_field "$WORK/runtime.b" last_exit code)" = 42

expect_status "POST /runtime/restart from crashed is 202" 202 "$RUNTIME/restart" -X POST
require "restart from crashed reaches running" wait_for_state running
before_adoption="$(owned_fixture_pid || true)"
require "manager owns a fixture before adoption" test -n "$before_adoption"

manager_pid="$(pgrep -x vjump-manager || true)"
require "find the single manager process" test "$(wc -w <<<"$manager_pid")" -eq 1
require "kill the manager with SIGKILL" kill -KILL "$manager_pid"
require "fake runtime survives the manager's SIGKILL" wait_for_http 200 "$SYSTEM_STATS"
require "boot respawns the manager with a new PID" wait_for_respawn "$manager_pid"
require "respawned manager answers /api/v1/health" wait_for_http 200 "$PUBLIC/api/v1/health"
require "respawned manager reports running" wait_for_state running
require "respawned manager adopts the same listening fixture" test "$(owned_fixture_pid)" = "$before_adoption"
require "manager respawn leaves the boot import at one invocation" \
  test "$(wc -l <"$WORK/boot-import-requests")" -eq 1

if [[ "${VJ_REAL_TOOLS:-0}" == 1 ]]; then
  require "opt-in smoke image has the real HF CLI" command -v hf
  expect_status "public HF file accepted by the download queue" 200 "$PUBLIC/api/import_models" \
    -H 'content-type: application/json' \
    --data '[{"name":"PH3 public HF smoke","url":"https://huggingface.co/openai-community/gpt2/resolve/main/config.json","type":"ph3_hf_smoke"}]'
  require "public HF fixture completes" wait_for_file "$WORK/models/ph3_hf_smoke/config.json" 120
  require "public HF fixture is the GPT-2 config" \
    test "$(json_field "$WORK/models/ph3_hf_smoke/config.json" model_type)" = gpt2
  fetch hf_jobs "$PUBLIC/api/v1/downloads"
  require "public HF fixture completed through the HF engine" python3 -c 'import json, sys
jobs = json.load(sys.stdin)
sys.exit(0 if any(job["category"] == "ph3_hf_smoke" and job["engine"] == "hf"
                  and job["state"] == "completed" for job in jobs) else 1)' <"$WORK/hf_jobs.b"
fi

require "boot handles TERM and exits zero" stop_boot
require "boot shutdown stops the adopted fixture and clears its pid file" runtime_stopped

# --- verdict ----------------------------------------------------------------
if [[ "$FAILED" -gt 0 ]]; then
  echo "smoke: $FAILED of $TOTAL checks FAILED"
  dump_logs
  exit 1
fi
echo "smoke: all $TOTAL checks passed"
