# 09 — Traceability, decisions, open items, sources

## 1. Legacy parity matrix

Every legacy capability maps to a requirement, or to an explicit drop with its reason.

### 1.1 Legacy backend routes (`vjumpkung-sd-ui-manager-backend/api.py`, `main.py`)

| Legacy | New | Note |
|---|---|---|
| `GET /api/checkcuda` | **LEG-1** + `GET /api/v1/system` | Kept exactly. `status` now reflects the real runtime (D-23) |
| `GET /api/get_model_packs` | `GET /api/v1/catalog` (FR-BE-CAT) | Now OTA via `MODEL_PACKS_URL`. The legacy path is dropped (D-7) |
| `POST /api/download_selected` | `POST /api/v1/downloads/packs` (FR-BE-DL-1b) | Adds preview and deselect |
| `POST /api/download_custom_model` | `POST /api/v1/downloads` (FR-BE-DL-1a) | The 422 `TOKEN_REQUIRED` becomes envelope code `token_required` |
| `POST /api/import_models` | **LEG-4** + `POST /api/v1/downloads/import` | No longer aborts on the first error |
| `GET /api/download_history` | `GET /api/v1/downloads` | Persisted (FR-BE-DL-16) |
| `PUT /api/update_env/{civitai\|huggingface}` | `PUT/DELETE /api/v1/settings/credentials/{kind}` | Adds presence and clear |
| `GET /api/logs` | `GET /api/v1/logs`, `/logs/download` | Bounded, seq-based |
| `POST /api/restart` | `POST /api/v1/runtime/restart` (+ start/stop) | Supervised, no external scripts |
| `POST/GET /api/install_custom_node[/{id}]` | **LEG-2/3** + `/api/v1/nodes/jobs` | Persisted jobs |
| `GET /api/download-images` | `GET /api/v1/outputs/zip` | Streamed (FR-BE-OUT-1) |
| `WS /ws/{client_id}` | `WS /api/v1/ws` | Dropped legacy path (D-7). No external consumer found |
| Static Next export under `/` | React (Vite) build under `/` (FR-BE-CFG-4) | Traversal bug fixed |

### 1.2 Legacy WS messages

`download` → `download.updated` + `download.progress` · `token_required` → `token.required` · `monitor` → `runtime.status` · `logs` → `log.lines` · `custom_node` → `node.item` · `custom_node_log` → `node.log` · `custom_node_job` → `node.job`.

### 1.3 Legacy frontend (`vjump-resource-manager-frontend/src`)

| Legacy feature | New |
|---|---|
| Loading overlay (endless on failure) | FR-FE-BOOT-1/2, FR-FE-SHELL-4 |
| Header cover image, social links, Thai tutorial link | External images dropped (FR-FE-PLAT-6); links → FR-FE-SET-4 |
| Container status, no-CUDA dialog | FR-FE-OVW-1 |
| Launch ComfyUI / Open JupyterLab (RunPod URL only, hard-coded 8888) | FR-FE-OVW-1 + FR-BE-SYS-4 (RunPod, VastAI, tunnels, overrides) |
| Download outputs | FR-FE-OUT-1 |
| API key manager (errors swallowed) | FR-FE-SET-1 |
| Import download history JSON | FR-FE-MOD-4 |
| Model-pack checklist | FR-FE-MOD-1 |
| Custom model download (status ignored) | FR-FE-MOD-2, FR-FE-MOD-6 |
| Recent downloads + export | FR-FE-MOD-3/4 |
| Install custom nodes, recent jobs | FR-FE-NOD-1..3 |
| xterm log terminal | FR-FE-RUN-2 |
| Restart button with confirmation | FR-FE-RUN-1, FR-FE-SHELL-1 |
| Theme switch (fan menu) | FR-FE-SET-2 + header toggle |
| Token-required dialog (no retry) | FR-FE-MOD-5 (auto retry) |
| Scroll-to-top button | P2 — optional DESIGN.md component on long pages |
| Footer | FR-FE-SET-4 (About) |
| FORGE / INVOKEAI / ZIMAGE gating | Dropped (non-goal, `00-overview.md` §3) |

### 1.4 Legacy image (`vjump-comfyui-runpod`)

| Legacy | New |
|---|---|
| Dockerfile base, apt, cloudflared, uv/venv, nginx, clones, Python RUN, configs, EXPOSE, CMD | FR-IMG-1..7, `05-container.md` §2 (identical deps; backend clone removed; tini added) |
| `start.sh` setup_logging · make_directory · export_env_vars · print_nvidia_gpu · configure_dns | FR-START-1..4 |
| `update_backend` (git pull + pip install at boot) | **Dropped**: the manager ships in the image (FR-START-4) |
| `start_nginx` · `start_backend` · `start_jupyter` | FR-START-4..6 |
| `run_cf_tunnel` / `cf_tunnel.py` | FR-BE-TUN-1 (D-22) |
| `download_model` / `pre_download_model.py` | FR-START-7, FR-BE-DL-18 (D-21) |
| `run_custom_script` | FR-START-8, LEG-5 |
| `start_comfyui` / `start_process.sh` / `stop_process.sh` | FR-START-9, FR-BE-RUN (scripts become CLI wrappers) |
| `gpu_info.sh` | Kept as is (FR-START-3) |
| Workflows (Docker Hub ×3, ghcr ×1) | FR-CI-4, FR-CI-8 (ghcr only) |

## 2. Decision log

These decisions were made on 2026-11-27 by advisor review, unless noted. D-31..D-45 were made on 2026-11-29. Change one only through a new `D-n` that supersedes it.

| ID | Decision | Why |
|---|---|---|
| D-1 | **Superseded by D-31 (2026-11-29).** Single-threaded wasm build (`gpui_web` `default-features=false`) | SharedArrayBuffer needs cross-origin isolation, which plain-HTTP VastAI can never provide |
| D-2 | One aria2c JSON-RPC daemon (loopback, secret) for Direct, CivitAI and the HF fallback; hf CLI for HF; gdown for Drive | Multi-connection speed (legacy flags), real progress, pause/resume. Signed URLs are resolved natively, so tokens never reach CDNs |
| D-3 | JSON documents with atomic writes in `STATE_DIR`, no SQLite | The state is tiny; SQLite locking on network volumes is a risk |
| D-4 | Tokens in memory + env only | Legacy parity; keeps secrets off shared volumes |
| D-5 | `MANAGER_AUTH_TOKEN` optional, off by default. Scripts use the loopback port 8010. Not relying on `OPEN_BUTTON_TOKEN` | Parity. A loopback bypass on 8000 would be unsafe (cloudflared arrives from 127.0.0.1). `OPEN_BUTTON_TOKEN` is unverified for custom images |
| D-6 | The manager supervises ComfyUI through a `setsid bash` launcher that tees to `PROGRAM_LOG` and `/proc/1/fd/1`, with pid + start-time adoption | Keeps the exact legacy log behaviour. A manager crash cannot break ComfyUI |
| D-7 | Legacy routes kept: LEG-1..4 only. Every other legacy route and `/ws/{id}` returns 404 | No consumer exists besides the old frontend (code search of the notebooks repo, 2026-11-27) |
| D-8 | Paths fixed at `/notebooks/ComfyUI` and `/notebooks/my-runpod-volume`; no volume-root override | `custom_script.sh` and the remote YAML hard-code them |
| D-9 | Keep nginx 3001. cloudflared tunnels are managed by the manager, default on. DNS override default on | Parity with legacy templates, and the tunnel is the only HTTPS path on VastAI |
| D-10 | ghcr only. Tags `edge`/`sha-*` on main, semver + `latest` + `cu130` on tags. Registry build cache | The GHA cache's 10 GB limit evicts the multi-GB Python layer |
| D-11 | Keep every legacy Python package, including the FastAPI stack | User mandate; notebooks and nodes may depend on them; `custom_script.sh` uses `rich` |
| D-12 | SageAttention wheel copied into `docker/wheels/` as a plain git file with SHA256SUMS | The legacy file exists only on an unmerged branch; LFS adds quota; a release asset needs the user's account |
| D-13 | `MODEL_PACKS_URL` defaults to the legacy backend repo's raw `main` URL of `resources/comfy_model_packs.json`; a snapshot is bundled | The owner still maintains that file there (commits up to 2026-11-26), so the workflow doesn't change |
| D-14 | `Category` is a validated name, not an enum. Folders come from `extra_model_paths.yaml`; `unet`/`clip` are used as written | Matches legacy downloads and ComfyUI's view of the folders |
| D-15 | P0 = legacy parity + progress/cancel/retry/persistence/preview/disk/log download. P1 = library, installed-nodes management, gallery, Thai, `/safe`, hash routes. P2 = registry browse, launch options, CivitAI identify. Out of scope: portable env/pip/keyring | Scope control |
| D-16 | **Superseded by D-31 (2026-11-29).** The web gateway uses gloo-net (fetch + WS), with web-sys as fallback — not GPUI's internal HTTP client | A stable public API; a testable seam (confirm in PH0) |
| D-17 | **Superseded by D-35 (2026-11-29).** Header uses a ~95 % opaque page colour instead of DESIGN.md's 80 % + 12 px blur | GPUI has no backdrop blur |
| D-18 | No marker swipe animation (DESIGN.md's hero gesture) | The app has no hero; the marker is used only for the active nav and section headings |
| D-19 | **Superseded by D-31 (2026-11-29).** Candidate pin `gpui-kit =0.11.0` (gpui-pre / gpui-pre-web 0.3.14). The local gpui-kit skill (0.7 / GPUI 0.3.8) is used for patterns only | The latest published version (observed 2026-11-27); final pins come from PH0 |
| D-20 | Requirements are self-contained; reference repos are porting aids only | Agents must not need the sibling repos to understand a requirement |
| D-21 | `pre_download_model.py` is replaced by `vjump-manager downloads import` | It works with auth on, and is one fewer script |
| D-22 | `cf_tunnel.py` is replaced by manager-owned tunnels (FR-BE-TUN-1) | Tunnel URLs show in the UI, and tunnels restart with backoff |
| D-23 | LEG-1 `status` reports the real runtime state (legacy forced `NOT_RUNNING` when CUDA was unavailable) | The shape is unchanged; the script only checks the exit code |
| D-24 | **Superseded by D-32 (2026-11-29).** `vjump-web` never depends on `domain`; the server is the validation authority | The UI sees only DTOs; no rule duplication drift |
| D-25 | Phases are named PH0–PH6, distinct from priorities P0–P2 | Avoids ambiguity in reports |
| D-26 | DESIGN.md header navigation replaces the portable app's sidebar | DESIGN.md is normative |
| D-27 | Custom-node jobs persist (≤ 20) instead of living only in memory | History survives a manager respawn |
| D-28 | JupyterLab flags unchanged, plus `--port $JUPYTER_LAB_PORT` and an optional `JUPYTER_TOKEN` | Parity, with an opt-in hardening |
| D-29 | **Superseded by D-31 (2026-11-29).** ADR-0001 (GPUI web) is conditional on the PH0 gate. If rejected, the default recommendation is Leptos | GPUI web is officially "showcase only" (gpui-kit docs) |
| D-30 | Playwright stays the automated E2E in CI (FR-CI-6, Chromium + Firefox). For the Chrome cells of the PH0/PH6 browser matrix on its own machine, the agent uses the chrome-devtools MCP server (`.mcp.json`), within the limits in `03-frontend.md` §9. The MCP is not a CI gate | User decision. Firefox is MUST (`03-frontend.md` §1) and the MCP drives only Chrome. Its input tools cannot click inside the GPUI canvas, which the E2E reaches through the `e2e` bridge. MCP tools need an agent session, so they cannot run as an unattended CI job |
| D-31 | The browser UI is React + Vite + TypeScript (ADR-0003): TanStack Query for server state, Zustand for client state, one raw browser WebSocket, shadcn/ui on Base UI (`base-vega`) with Tailwind v4 and DESIGN.md tokens, no router library. Consequences: Thai uses native browser line breaking (no U+200B build step); E2E reaches DOM controls by role and test id (no `e2e` bridge); the CSP drops `'wasm-unsafe-eval'`. Supersedes D-1 (its no-isolation constraint stays in FR-FE-PLAT-2), D-16, D-19 and D-29 | User decision (2026-11-29). A mature DOM platform: keyboard and screen-reader semantics, selectable text, native Thai shaping and breaking, no WebGL baseline, a small bundle. The owner's portable app already runs this stack with DESIGN.md |
| D-32 | `crates/client` is removed. The browser application layer is TypeScript in `web/src/shared` plus each feature's `.ts` logic, with ESLint import boundaries and an 80 % Vitest line-coverage gate on `.ts` files. Supersedes D-24: the UI never depends on `domain`, `application` or `infrastructure`; it sees only the generated contract types, and the server stays the validation authority | One language per side; the same layering intent as ADR-0002 |
| D-33 | TypeScript wire types are generated from `crates/contracts` by ts-rs during `cargo test` (64-bit integers exported as `number`), committed, and drift-checked in CI | Keeps a single definition of the wire format (ADR-0002) without hand-written duplicates |
| D-34 | PH0 (GPUI-web feasibility spike) is dropped. The browser-matrix baseline and the budget measurement move to the PH1 exit, and the 5,000-row fps check to the PH2 log viewer. PH1 is current. D-30's "PH0/PH6 browser matrix" now reads PH1/PH6 | The spike only de-risked GPUI on the web; the PH0 gate's fallback choice has been made by the user |
| D-35 | The header uses DESIGN.md's translucent 80 % page colour with a 12 px backdrop blur. Supersedes D-17 | CSS supports `backdrop-filter` in every MUST browser |
| D-36 | PH1 interim stand-ins. Until their own phase delivers them: LEG-1 answers fixed values (`cuda:false`, `gpu_name:""`, `pytorch_version:""`, `runpod_id:` `RUNPOD_POD_ID` or `""`, `status:"NOT_RUNNING"`, `ui:"COMFY"`; FR-BE-LEG-1, PH2); `docker/start.sh` only runs `exec vjump-manager serve` (FR-START-1..10, PH2/PH3); the Dockerfile and smoke stage copy only files that exist (`gpu_info.sh`/`start_process.sh`/`stop_process.sh` and `test/fake_comfy.py` PH2; `scripts/gdown_driver.py`, `resources/` PH3) | FR-CI-7 and FR-IMG-6 need a LEG-1 route and a `start.sh`; the gate forbids PH2/PH3 behaviour. LEG shape, paths and env names unchanged |
| D-37 | PH1 IDs delivered in part. PH1 delivers the parts with a PH1 entry point; the rest ships with its feature: FR-FE-PLAT-5 WS open → PH2; FR-BE-CFG-1 `/internal/v1/*` → 404 `not_found` until PH2 (runtime)/PH3 (import); FR-BE-CFG-2 keys added per phase; FR-BE-CFG-3 WS PH2, `/internal/v1` PH2/PH3, LEG-2..4 PH3/PH4; FR-BE-CFG-6 WS 1001 PH2, aria2 stop PH3; NFR-SEC-1 child-env/argv/state/WS/API checks PH3; NFR-SEC-4 URL/count/remote-size limits PH3/PH4 (PH1: 1 MiB body); NFR-SEC-5 aria2 PH3 (PH1: 8010 loopback); NFR-SEC-6 CSRF PH5 (PH1: no CORS) | No code path exists before those phases; an early WS logs a console error, which the PH1 exit forbids |
| D-38 | Internal cargo-chef stages. Stages are `uv → web-builder → rust-chef → rust-planner → rust-builder → runtime → smoke`; `rust-chef` = pinned Rust image + cargo-chef 0.1.78, `rust-planner` = `cargo chef prepare`. Every build passes `--target` (`smoke` is the last stage, so it would be the untargeted default) | FR-IMG-3's dependency cache needs a planner separate from cook/build |
| D-39 | Linux CI runs `cargo xtask check` in the `rust` job. The contract check compares a clean export with the files in the checkout. The `web` job still checks and uploads the built shell. See FR-CI-2 and `01-architecture.md` §8. | Runs the same command used locally and detects deleted DTOs whose old TS files remain in the tree. |
| D-40 | PH2 adds optional `gpu_reason: "no_gpu"` to the system snapshot and optional `log_epoch` to WS hello (`04-contracts.md` §§3–4). | Exposes the required no-GPU reason and distinguishes a reconnect from a manager restart even when old and new log sequences overlap. |
| D-41 | The boot logger ignores TERM/INT. The boot trap leaves the manager running for up to 12 s after stop is accepted, until the process PID file is removed. See FR-START-1 and FR-START-9. | Keeps the output pipe open during Tini shutdown and lets the supervisor finish its 10 s stop escalation window. |
| D-42 | PH2 applies snapshot and action feedback rules to its implemented endpoints. Queue progress coalescing, token/conflict prompts and the 500-job idle test follow the real queue in PH3. Later feature snapshots arrive with their features. See FR-BE-WS-4, FR-FE-SHELL-4, FR-FE-CLI-2 and NFR-PERF-1. | Keeps PH2 verification on real runtime and log data and exercises queue behavior against its actual implementation. |
| D-43 | The runtime launcher calls Linux `setsid` before starting Bash. Bash waits for the manager to record its identity, then runs the legacy command with detached output. See FR-BE-RUN-2. | Prevents ComfyUI from starting without a PID record if the manager dies during launch. |
| D-44 | Authenticated HF fallback uses an ephemeral loopback relay for aria2. The relay forwards authorization to the original HTTPS HF origin and permanently strips it when the origin changes. See FR-BE-DL-12 and NFR-SEC-2. | aria2 can replay custom headers on redirects. The relay controls each outbound request. |
| D-45 | Catalog and download history persist only replayable public URLs. Public pack previews give redacted URLs opaque selection fragments. A restart-interrupted private download requires resubmitting the original URL. See FR-BE-CAT-2/3/7 and FR-BE-DL-16. | Preserves usable cache entries and keeps opaque query data and private Drive resource keys out of state. |
| D-46 | Custom-node subprocesses use an allow-list `CommandSpec`: a fixed set of locale, path, proxy, CA, build and Python/uv/CUDA variables. Secret-like names and `RUNPOD_*` are dropped. `git` adds `GIT_TERMINAL_PROMPT=0` and `GIT_HTTP_LOW_SPEED_LIMIT=1000`/`_TIME=60`. The PH3 download engines keep their deny-list scrub. There are no wall-clock timeouts. See `01-architecture.md` §7. | `install.py` runs third-party code as root (NFR-SEC-8), so it must not inherit tokens. Long CUDA builds are legitimate, but a stalled clone is not. |
| D-47 | Node-job admission. v1 `POST /nodes/jobs` validates every URL and returns `422 invalid` with `details.fields`, or `409 busy` while a node job is queued or running. LEG-2 returns `422 {detail}` only for structural errors and always queues (FIFO). A rule violation fails that item during the run. URLs with a query or fragment are rejected, and repository names must match `[A-Za-z0-9._-]+` (legacy). See FR-BE-NODE-2 and `04-contracts.md` §2. | Keeps `custom_script.sh` batches working when one URL is bad, as the legacy backend did, and gives the UI field-level errors. |
| D-48 | A node job removes `custom_nodes/<repo>` when an item fails, at runtime and at recovery, only if the job created that folder itself (`created_dir`, persisted privately in `node_jobs.json`). The folder must be a direct child and a real directory. An unreadable or newer `node_jobs.json` is moved to `*.bak-<ts>`. See FR-BE-NODE-7, `04-contracts.md` §7 and `01-architecture.md` §7. | Otherwise a failed install leaves a stale folder that every retry reports as `already_installed`. A corrupt state file must not crash-loop the boot. |
| D-49 | With auth enabled, protected HTTP responses use `Cache-Control: no-store`. The two unversioned login fonts use `no-cache` in both modes. See FR-BE-CFG-4 and FR-BE-AUTH-1. | Protected UI requests must reach the manager for a session check. The server-rendered login page loads its own fonts at stable URLs. |
| D-50 | Render the main program log in read-only xterm.js with bounded scrollback and ANSI SGR styling. Pin xterm.js and FitAddon at the PH5 gate. Validate escapes before rendering, preserve plain-text redaction, and search without ANSI formatting. See FR-FE-PLAT-1, FR-FE-RUN-2/3, FR-FE-PERF-1, FR-FE-A11Y-2 and FR-BE-LOG-2/5. | The main log shows technical diagnostics for advanced users. ANSI colors help distinguish messages. |
| D-51 | FR-IMG-8 semantics. The build args are `COMFYUI_REF`, `COMFYUI_MANAGER_REF` (empty = the legacy `git clone --depth=1` of the default branch HEAD) and `CLOUDFLARED_VERSION` (`latest` = the legacy download URL). A non-empty ref (SHA, tag or branch) goes through `docker/clone_at_ref.sh`, bind-mounted at build time and never in a layer. It fetches only that ref at depth 1 and checks it out on the default branch, which tracks `origin`, so `git pull --ff-only` keeps working (tested with an empty ref, the HEAD SHA and the older tag v0.46.0, which fast-forwards). The labels `io.github.vjumpkung.comfyui.commit`, `io.github.vjumpkung.comfyui-manager.commit` and `io.github.vjumpkung.cloudflared.version` record the build args, so a local default build records empty / `latest`. The `docker` job resolves all three on every build except PRs (FR-CI-4). **Trade-off:** whenever upstream HEAD moves, the clone layer and the Python RUN layer rebuild and are re-pushed, so FR-IMG-4's "a code change only re-pushes the last layers" (and `06-ci-cd.md` §2) holds only while the upstream inputs are unchanged. An upstream break turns CI red, and CI has no pin override. See FR-IMG-8 and `05-container.md` §2.1. | Legacy cloned fresh on every build and had no cache. With a constant clone command, the registry cache froze ComfyUI at whatever HEAD first populated it. A shallow clone followed by a fetch and reset would leave two shallow roots and break `git pull --ff-only`. |
| D-52 | Release automation. A stable tag `vX.Y.Z` runs a `release` job after the `docker` job. It measures the compressed size (the sum of the layer sizes of the linux/amd64 manifest under the pushed digest) and the uncompressed size (`docker pull`, then `docker image inspect`; the storage driver is logged). `cargo xtask release-notes` prints the notes from `RELEASE_*` env values, and `gh release create --draft --verify-tag` creates the draft. The notes list both sizes, and the RunPod container disk is `ceil(uncompressed GB) + 20`. "Requirement IDs delivered" lists every `FR-` and `NFR-` row whose phase has the status `Approved` or `Awaiting approval` in `08-phases.md` §1, grouped by phase. It skips `Current`, `Blocked` and `Dropped` phases, `—` phases and rows that start with `**Dropped`. The tag is cut while PH6 is `Awaiting approval`, so PH6 IDs are included. Also from PH6: the `docker` job `needs: e2e`, so no image is built or pushed unless e2e passes (branch protection stays an optional user setting); permissions are set per job (top level `contents: read`); the e2e `timeout-minutes` is 30, as `06-ci-cd.md` §2 says (it was 45). See FR-IMG-9, FR-CI-4, FR-CI-6 and FR-CI-10. | The container disk holds the unpacked image, so the uncompressed size sets the recommendation. The `release` job runs only on a real tag, so `v1.0.0` is its first end-to-end run. Its pieces were tested locally. |
| D-53 | Supply-chain policy (FR-CI-9). Every `uses:` in `ci.yml` and `docker.yml` is pinned as `owner/repo@<40-hex> # vX.Y.Z`, GitHub-owned actions included. The `rust` job installs `cargo-deny@0.22.1` with `taiki-e/install-action` and runs `cargo deny --locked check advisories licenses sources` before `cargo xtask check`. It is 0.22.1, not 0.22.2, because the pinned install-action manifest has no 0.22.2 and would fall back to cargo-binstall. The root `deny.toml` targets `x86_64-unknown-linux-gnu`, sets `yanked = "deny"` and has no advisory ignores (the run found no advisories; `serde_yaml` 0.9.34 is archived upstream but has no RUSTSEC advisory). Its licence allow-list is the 13 SPDX ids in use, `private.ignore = true` covers the workspace crates (`publish = false`, no licence field), unknown registries and git sources are denied (crates.io only), and there are no bans. `.github/dependabot.yml` covers `github-actions` (`/`), `cargo` (`/`) and `npm` (`/web`) weekly, with `cooldown.default-days: 1` (the same as `minimumReleaseAge: 1440` in `web/pnpm-workspace.yaml`) and no groups. Merge dependency updates only at a phase boundary, with a `D-n` (FR-FE-PLAT-1, NFR-MAINT-1). | Mutable action tags and just-published releases are a supply-chain risk. SHA pins, the one-day cooldown and the phase-boundary rule keep every dependency change reviewed and recorded. |
| D-54 | PH6 browser audit follow-up. Keep the compact navigation below 1024 px (DESIGN.md §Navigation, FR-FE-SHELL-2). Show Catalog Packs below the other Models sections (FR-FE-MOD-1/2/3), and reveal Storage and Services with the initial System result (FR-FE-OVW-1). Implement the DESIGN.md scroll-to-top control (FR-FE-SHELL-7). | The desktop row clipped at 768 px. Delayed catalog and system data moved controls and cards out of view. The fixed scroll-to-top control makes long lists easier to navigate. |
| D-55 | PH6 releases the UI fixes as `v1.0.1`. The owner authorized the push to `main`, tag, and release (FR-CI-10, `08-phases.md` §4). | The owner chose the patch version after testing `edge`. |
| D-56 | PH6 acceptance fixes. Wait for all ComfyUI worker threads before replacement and report the node-job restart result after launch (FR-BE-RUN-4, FR-BE-NODE-6). Add the readiness-gated provider shortcut, the scrollable download queue and fixed columns on Models and Custom nodes. Open installation logs in a modal (FR-FE-SHELL-1, FR-FE-MOD-3, FR-FE-NOD-1/2/3). | The owner observed premature stop failure, requested direct access once ComfyUI is ready, and reported table shifts when opening logs. |
| D-57 | Hugging Face files whose resolved size exceeds 50,000,000,000 bytes go straight to aria2 (`signed: false`), through the D-44 relay when a token is configured; smaller or unknown-size files keep the hf CLI. Amends D-2. See FR-BE-DL-3/12. | huggingface_hub 2.5.0 refuses plain-HTTP downloads above `MAX_HTTP_DOWNLOAD_SIZE` and the manager sets `HF_HUB_DISABLE_XET=1`; the owner reported failures above 50 GB and asked for an aria2 fallback. |
| D-58 | Custom-download name extension dedupe. In Custom mode, for every provider, the last extension of `name` is compared ASCII case-insensitively with the provider extension: it is replaced when equal and the provider extension is appended otherwise (`file` and `file.safetensors` → `file.safetensors`; `file.ckpt` → `file.ckpt.safetensors`). Amends FR-BE-DL-10. Owner request 2026-11-30. | The owner reported that `file.safetensors` was saved as `file.safetensors.safetensors`. This mirrors legacy `_get_huggingface_filename` (worker/download.py:448) but deliberately drops its case-sensitive substring test and its Hugging Face-only scope. |
| D-59 | VastAI ComfyUI shortcut and cloudflared exit diagnostics. The VastAI shortcut opens the server's absolute ComfyUI link (`http://{PUBLIC_IPADDR}:{VAST_TCP_PORT_8188}` or `COMFY_PUBLIC_URL`) and falls back to the ComfyUI-port tunnel only when that link is `same_host`. Amends D-56 and FR-FE-SHELL-1. A cloudflared exit is logged with its last 20 non-empty stderr lines (lossy UTF-8, each cut to 512 bytes, Debug-escaped, through the redacting log sinks). Amends FR-BE-TUN-1. Owner request 2026-12-03. | The owner asked for the instance's public IP instead of cloudflared, and reported `cloudflared exited port=8188 status=exit status: 1` with no cause shown, because the manager discarded every stderr line except the tunnel URL. |
| D-60 | Models page UX: successful Custom URL, pack and import submissions scroll to the Queue section (reduced motion → instant); the Library category picker uses Base UI Select instead of a native `<select>`. See FR-FE-MOD-3/7. | Owner request (2026-12-03): queued jobs were off-screen, and the native dropdown did not match the themed UI. |
| D-61 | The About tutorial link becomes "Documentation" and follows the UI locale: EN → `https://vjump.dev/blog/tutorial/comfyui-runpod-resource-manager-en`, TH → `https://vjump.dev/blog/tutorial/comfyui-runpod-resource-manager`. See FR-FE-SET-4. | Owner request (2026-12-03): new bilingual Resource Manager guides replace the Thai-only RunPod tutorial. |
| D-62 | The GPU probe runs an nvidia-ml-py (`pynvml`) script in `/opt/venv` instead of loading `libnvidia-ml.so.1` from Rust, and reports each MIG instance as a GPU; the nvidia-smi fallback reads bracketed placeholders such as `[Insufficient Permissions]` as 0. nvidia-ml-py comes from `nvitop` in the frozen list (05-container.md §2.2), so that list is unchanged. See FR-BE-SYS-1. | Owner request (2026-12-03): on a MIG GPU (RTX PRO 6000 MIG 2g.48gb) NVML most likely failed on the parent device's memory query and the System card showed no GPU. |
| D-63 | The image never installs the deprecated `pynvml` package: `docker/uv_excludes.txt` (`pynvml`) is copied to `/etc/uv/excludes.txt` and `UV_EXCLUDE` points to it, so a uv install of `pynvml` is a no-op and a transitive `pynvml` is dropped. The custom-node installer also replaces a requirements line naming `pynvml` (any version, extras, marker, URL or `#egg=`) with `nvidia-ml-py`, logs it as `REPLACED`, and reports a failure under `nvidia-ml-py`. The build checks (FR-IMG-7) prove the exclude applies and `import pynvml` works. Plain `pip` and an `install.py` that calls it are not covered; the escape hatch is `env -u UV_EXCLUDE uv pip install pynvml`. See FR-BE-NODE-4, FR-IMG-4, FR-IMG-7. | Owner request (2026-12-03): pynvml is deprecated; old pynvml releases replace nvidia-ml-py's pynvml module that the GPU probe imports. |
| D-64 | JupyterLab's output goes to `/notebooks/jupyter.log` and also to the boot log (container stdout and `PROGRAM_LOG`), including its login URL with the token. This is an accepted exception to NFR-SEC-1 for the Jupyter token only: anyone who can read the container logs can open JupyterLab. See FR-START-6. | Owner request (2026-12-04): on VastAI, `/lab?token=…` was rejected and the token Jupyter really used could not be seen from the host's log view. |
| D-65 | The manager serves an MCP endpoint, `POST /mcp`, built on the official Rust SDK `rmcp` (stateless, JSON responses), instead of running the upstream `Comfy-Org/comfy-mcp`. It reuses `MANAGER_AUTH_TOKEN` as a bearer token on `/mcp` only, with the same constant-time verification and the same failure limiter as the login. That amends FR-BE-AUTH-1 (the bearer exception), NFR-SEC-4 (a 16 MiB body cap on `/mcp`) and NFR-SEC-6 (no `Origin` required with a bearer). `rmcp` Host validation is disabled, because the `Host` varies per RunPod proxy, VastAI IP and tunnel, and the token protects the route. The server calls the infrastructure `ComfyApi` directly, with no application use case: the data is pass-through JSON, as in the downloads handlers. No new env name, so `05-container.md` §5 is unchanged. See FR-BE-MCP-1..11, NFR-SEC-11, ADR-0004. | The upstream project is stdio-only, shells out to a local comfy-cli, rejects https URLs and has no auth, so it cannot reach a RunPod or VastAI pod, and it is AGPL. One endpoint in the manager reuses the single shared token (`00-overview.md` §3), the supervisor and the download queue. |

## 3. Items to validate

| Item | Phase | How |
|---|---|---|
| Thai line breaking, combining marks and IME in Chrome and Firefox | PH5 | FR-FE-I18N-2 Thai checks |
| Kanit weight remap against Jakarta | PH5 | Screenshots with the Thai catalog (FR-FE-DS-2) |
| VastAI env vars (`PUBLIC_IPADDR`, `VAST_TCP_PORT_<n>`, `VAST_CONTAINERLABEL`) | PH2 (code), PH6 (pod) | Log the env names on a real instance |
| VastAI launch mode that runs the image CMD, and the on-start fallback | PH6 | User-run acceptance |
| `hf` CLI present in the venv transitively | PH1 | FR-IMG-7 build check |
| RunPod proxy idle timeout (~100 s) and WebSocket behaviour | PH2 (design), PH6 (pod) | 10-minute idle WS test through the proxy |
| Container disk recommendation | PH6 | Validated. Measured: RC image 11.36 GB uncompressed → 32 GB (image + 20 GB; each release's notes recompute it, FR-IMG-9) |
| Load time through the RunPod proxy | PH6 | User-run acceptance (FR-FE-PERF-1) |
| ts-rs output matches the contract JSON snapshots (optional fields, tagged WS frames) | PH1 | Validated by `crates/contracts/tests/ts_validation.rs`. Optional fields are omitted in JSON and declared with `?` in TS. Adjacent tagging and flattening preserve `{type, seq, data}` with `seq: number`. |
| ComfyUI `GET /models` and `GET /models/{folder}`, the `/view` `preview` parameter and the 400 `node_errors` shape of `POST /prompt`, against the pinned ComfyUI commit | PH7 | Call each endpoint on ComfyUI at the image's pinned commit in a disposable container (FR-BE-MCP-7..9) |
| `rmcp` stateless mode with JSON responses on the pinned version | PH7 | An integration test of `initialize`, `tools/list` and `tools/call` over `POST /mcp` (FR-BE-MCP-1) |

## 4. Sources (observed 2026-11-27 unless noted)

- GPUI Kit WebAssembly guide (docs v0.11.0): https://gpui-kit.com/docs/webassembly/
- Zed PR "GPUI on the web" #50228 (merged 2026-02-26): https://github.com/zed-industries/zed/pull/50228
- Zed `gpui_web` crate (`multithreaded` default feature, COOP/COEP in trunk example): https://github.com/zed-industries/zed/tree/main/crates/gpui_web
- WebGPU implementation status (gpuweb wiki, edited 2026-10-02): https://github.com/gpuweb/gpuweb/wiki/Implementation-Status
- VastAI Instance Portal docs: https://docs.vast.ai/documentation/instances/connect/instance-portal
- WebAssembly threads and cross-origin isolation: https://web.dev/articles/webassembly-threads
- shadcn changelog, Base UI is the default (2026-07; observed 2026-11-29): https://ui.shadcn.com/docs/changelog/2026-07-base-ui-default
- ts-rs README (`TS_RS_EXPORT_DIR`, `TS_RS_LARGE_INT`, default `bigint`; observed 2026-11-29): https://github.com/Aleph-Alpha/ts-rs
- Node.js stops distributing Corepack from v25 (observed 2026-11-29): https://github.com/nodejs/node/pull/57663
- Local evidence: the legacy repos and the portable app listed in `00-overview.md` §8.
