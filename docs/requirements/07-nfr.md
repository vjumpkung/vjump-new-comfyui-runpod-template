# 07 — Non-functional requirements

## 1. Security (NFR-SEC)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| NFR-SEC-1 | P0 | PH1 | **Secrets.** Tokens come only from env or runtime API calls, are held in memory, and are passed to children only through their environment (`HF_TOKEN`) or the aria2 RPC options. They never appear in argv, logs, errors, persisted JSON, WS events or API responses. A test greps logs and state files for a canary token. |
| NFR-SEC-2 | P0 | PH3 | **Auth scope by host.** CivitAI tokens go only to `civitai.*` API hosts. HF tokens go only to `huggingface.co` and `hf.co`. Every cross-host redirect strips them. Signed CDN URLs are fetched with no `Authorization` header. |
| NFR-SEC-3 | P0 | PH1 | **Path containment.** Every filesystem path from a request is resolved against an allowed root (`WEB_DIST`, `OUTPUT_PATH`, category folders, `custom_nodes/`) after symlink resolution. Anything outside → 404/422. `SafeName` rejects separators, `..`, NUL, control characters and Windows-reserved names. |
| NFR-SEC-4 | P0 | PH1 | **Input limits.** JSON bodies ≤ 1 MiB, except `POST /mcp`, which accepts up to 16 MiB so `upload_image` can carry 10 MiB as base64 (enforced by `rmcp`; PH7, FR-BE-MCP-1). Remote JSON ≤ 1 MiB (index) and ≤ 2 MiB (lists). URLs from requests must be `http(s)`, ≤ 2,048 characters, with no userinfo (`MODEL_PACKS_URL` may also be `file://`, FR-BE-CAT-1). At most 100 node URLs per job and 2,000 items per import. |
| NFR-SEC-5 | P0 | PH1 | **Loopback services.** The 8010 listener and aria2 RPC bind only to `127.0.0.1`. The aria2 secret is random (32 bytes), regenerated each start, and kept in a 0600 file. |
| NFR-SEC-6 | P0 | PH1 | **Same-origin API.** No CORS headers. With auth on, state-changing requests require the session cookie (`SameSite=Lax`) **and** an `Origin` header that matches the host (CSRF guard). **Exception (PH7, D-65):** `POST /mcp` also accepts a valid `Authorization: Bearer` token with no `Origin` header. When `Origin` is present it must still match the host, otherwise 403 (FR-BE-MCP-3, NFR-SEC-11). |
| NFR-SEC-7 | P0 | PH1 | **CSP for `index.html`:** `default-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self' data: blob:; font-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'self'`. Any relaxation needs a `D-n` with its reason. |
| NFR-SEC-8 | P0 | PH4 | **Arbitrary code.** Installing a custom node runs its `install.py` and requirements as root, by design (legacy). The UI warns before every install (FR-FE-NOD-1), and the API cannot run anything except the fixed git/python/uv command forms. |
| NFR-SEC-9 | P0 | PH6 | **Documented exposure.** The README states that JupyterLab is tokenless by default (legacy), that quick tunnels are public URLs, that VastAI ports are public, and that the manager is open unless `MANAGER_AUTH_TOKEN` is set. |
| NFR-SEC-10 | P1 | PH6 | A security review of the full diff (`/security-review` or equivalent) runs before `v1.0.0`. Findings are fixed or accepted in a `D-n`. |
| NFR-SEC-11 | P0 | PH7 | **Bearer on `/mcp` only.** `Authorization: Bearer` is accepted on `POST /mcp` and nowhere else; on any other path it is rejected with 401, even with a valid token. The token is checked with the same constant-time HMAC verification as the login, and failures count against the same limiter (10 per minute per IP, 429 with `Retry-After`). The `Authorization` header is stripped after verification. The token never appears in logs, errors or tool responses, and no tool can read a request header. A canary-token test greps the logs and the tool responses for it (FR-BE-MCP-2, FR-BE-MCP-3, NFR-SEC-1). |

## 2. Performance (NFR-PERF)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| NFR-PERF-1 | P0 | PH2 | Manager idle: < 1 % of one core, RSS < 150 MiB with 10,000 log lines. Repeat with 500 jobs once the real queue exists in PH3 (D-42). |
| NFR-PERF-2 | P0 | PH2 | p95 latency < 100 ms for every snapshot `GET` (loopback, excluding network). LEG-1 answers in ≤ 1 s, always. |
| NFR-PERF-3 | P0 | PH3 | Download throughput is at least that of the legacy aria2 flags (`-x 8 -s 8 -k 1M`) for Direct and CivitAI. The hf CLI matches the legacy hf path. |
| NFR-PERF-4 | P0 | PH1 | Web budgets as FR-FE-PERF-1. |
| NFR-PERF-5 | P0 | PH5 | The outputs zip starts streaming in ≤ 1 s, and runs at ≥ 100 MiB/s for local disk (store mode). |

## 3. Reliability (NFR-REL)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| NFR-REL-1 | P0 | PH2 | A manager crash or restart never stops or breaks ComfyUI (FR-BE-RUN-2/6). `start.sh` respawns the manager in ≤ 5 s. |
| NFR-REL-2 | P0 | PH3 | State writes are atomic. A kill -9 at any point leaves each state file at either its old or its new version. Interrupted jobs are reconciled at startup (FR-BE-DL-13/16, FR-BE-NODE-7). |
| NFR-REL-3 | P0 | PH2 | Memory is bounded: ring buffers, per-session WS queues, job caps and log-line caps are all fixed (see each FR). |
| NFR-REL-4 | P0 | PH3 | An external outage (GitHub raw, HF, CivitAI) degrades only its own feature: the catalog falls back (FR-BE-CAT-3), and a job fails with a code. The UI stays usable. |
| NFR-REL-5 | P0 | PH2 | Startup is idempotent. Running `start.sh` steps twice (for example a VastAI on-start re-run) does not duplicate processes: the manager refuses a second instance through a lock file in `/tmp`. |

## 4. Observability (NFR-OBS)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| NFR-OBS-1 | P0 | PH1 | Each request is logged with a request id, method, path, status and latency (debug level for `GET` snapshots, info for mutations). |
| NFR-OBS-2 | P0 | PH2 | Every job and runtime transition is logged at info, with ids and **no** secrets. |
| NFR-OBS-3 | P1 | PH5 | **Diagnostics bundle.** `GET /api/v1/diagnostics` returns a redacted zip: manager log, the last 2,000 ComfyUI log lines, `system`, `runtime`, job summaries and the env-var names that are set (no values). |

## 5. UX and accessibility (NFR-UX)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| NFR-UX-1 | P0 | PH2 | DESIGN.md is normative (FR-FE-DS). New tokens or patterns are added to DESIGN.md first. |
| NFR-UX-2 | P0 | PH2 | Every action gives visible feedback within 100 ms (a pressed state or pending indicator) and a result toast or inline state. No action fails silently (fixes several legacy bugs). |
| NFR-UX-3 | P0 | PH2 | Keyboard operation, visible focus and reduced motion as in FR-FE-A11Y-1 and FR-FE-DS-6. Tap targets ≥ 40 px. |
| NFR-UX-4 | P0 | PH2 | Copy is plain and specific: an error says what failed and what to do next, for example "Hugging Face token required — add it in Settings". |

## 6. Maintainability (NFR-MAINT)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| NFR-MAINT-1 | P0 | PH1 | Exact versions (`=x.y.z`) for key dependencies (axum, tokio, reqwest, serde, ts-rs; and every `web/package.json` dependency at an exact version). `Cargo.lock` and `web/pnpm-lock.yaml` are committed, and CI uses `--locked` (cargo) and `--frozen-lockfile` (pnpm). Node and pnpm are pinned (`web/.node-version`, `packageManager`). |
| NFR-MAINT-2 | P0 | PH1 | Architecture enforcement and coverage gates as in `01-architecture.md` §8. |
| NFR-MAINT-3 | P0 | PH1 | Every deviation from these docs is recorded as a `D-n` (in `09-traceability.md`), or as an ADR when it changes architecture, **in the same change**. |
| NFR-MAINT-4 | P0 | PH1 | Source files stay focused, and a file over about 600 lines is split by responsibility. Public items in `domain`, `application` and `contracts` have doc comments. |
| NFR-MAINT-5 | P0 | PH1 | Generated artifacts (TS contract types, written by ts-rs during `cargo test`) are committed, never edited by hand, and drift-checked in CI. DESIGN.md colour tokens in `globals.css` are checked by a test (FR-FE-DS-1). |
| NFR-MAINT-6 | P0 | PH1 | The server is Linux-only. Unix-specific code sits behind `cfg(unix)`. On the Windows dev host, `cargo xtask check` runs what it can and tells the user to run the Linux checks in CI or Docker. The Windows dev host needs Node from `web/.node-version` and pnpm from `packageManager` (no corepack). |

## 7. Compatibility (NFR-COMPAT)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| NFR-COMPAT-1 | P0 | PH1 | Browser matrix as in `03-frontend.md` §1. |
| NFR-COMPAT-2 | P0 | PH2 | LEG-1..LEG-5 are unchanged (`04-contracts.md` §5, `05-container.md` §7). |
| NFR-COMPAT-3 | P0 | PH6 | GPUs: any NVIDIA GPU whose driver supports CUDA 13. SageAttention kernels cover SM 80/86/89/120 *(reference)*. Other architectures (for example SM 90) run ComfyUI without SageAttention — this is documented, not fixed. |
