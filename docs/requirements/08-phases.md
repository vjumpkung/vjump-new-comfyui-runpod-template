# 08 — Phases, gates and reports

## 1. Phase status (the single source of truth for "what is current")

| Phase | Name | Status | Approved by user on |
|---|---|---|---|
| PH0 | GPUI-web feasibility spike | **Dropped (D-34)** | — |
| PH1 | Foundations | Approved | 2026-11-29 |
| PH2 | Runtime and system slice | Approved | 2026-11-29 |
| PH3 | Downloads and catalog slice | Approved | 2026-11-29 |
| PH4 | Custom nodes slice | Approved | 2026-11-29 |
| PH5 | Outputs, settings, access, i18n, P1 features | Approved | 2026-11-29 |
| PH6 | Hardening, acceptance, release | Approved | 2026-11-30 |
| PH7 | Comfy MCP endpoint | Approved | 2026-12-12 |

Statuses: `Current — not started`, `Current — in progress`, `Awaiting approval`, `Approved`, `Blocked`, `Dropped` (a phase removed by a `D-n`). The agent sets `Awaiting approval` when it reports. Only after the user's explicit approval does it set `Approved` with the date, and the next phase to `Current — not started`.

## 2. Gate protocol (normative; AGENTS.md repeats it)

1. Work on **one** phase only: the one marked *Current*. Do not create files for, research, or "prepare" a later phase.
2. When every exit criterion of the phase passes, **stop**. Post the phase report (§3), set the status to `Awaiting approval`, and **end the turn**.
3. Continue only after the user explicitly approves in a new message (e.g. "approved, start PH2"). Silence, a question, or partial feedback is **not** approval.
4. If the user asks for changes, the work stays in the same phase. Fix it, then re-report.
5. If you are blocked (a criterion you cannot meet, a user-only decision, or a contradiction between these docs), stop early and report with status `BLOCKED`.
6. Every deviation from the docs is written into the docs (and a `D-n`) **before** reporting. A report never contains a silent deviation.

## 3. Phase report template (≤ 40 lines)

```markdown
## PHn report — <name>: DONE | BLOCKED
**Exit criteria:** n/N passed  (list only the failed or waived ones, with reasons)
**Evidence:** `cargo xtask check` → <last line>; CI run <sha/url>; browser matrix <n/N cells> (PH1, PH6)
**Delivered:** FR-…, FR-…, NFR-… (IDs only)
**Deviations:** D-n <one line each> — docs updated: <file §>
**Commits:** <hash> <type(area): summary>   (one line each)
**Risks (≤ 5):** <one line each>
**Decisions needed:** 1. <question> — recommend <X>, default if no answer: <Y>
Awaiting approval to start PH(n+1).
```

Do not paste code, diffs, full logs or file listings into the report. Link to commits and paths instead.

## 4. Phases

### PH0 — GPUI-web feasibility spike (dropped)

**Dropped on 2026-11-29 (D-34, ADR-0003).** It only de-risked GPUI on the web. Its surviving checks moved: the browser-matrix baseline and the budget measurement to the PH1 exit, and the 5,000-row fps check to the PH2 log viewer (FR-FE-RUN-2).

### PH1 — Foundations

**Scope:** the repo skeleton (`01-architecture.md` §3), `xtask` (`check`, `arch`, `build-web`, `dist`), `contracts` skeleton + snapshot tests, FR-BE-CFG-1..8, FR-FE-PLAT-1, 2, 4..6, FR-FE-PERF-1, FR-FE-BOOT-1/2, NFR-OBS-1, FR-FE-DS-1/2, FR-FE-CLI-1, FR-FE-CAP-4, FR-IMG-1..7, FR-CI-1..4, 7, 8, NFR-SEC-1, 3..7, NFR-MAINT-*, NFR-PERF-4, NFR-COMPAT-1, ADR-0002 status confirmed. Some IDs are delivered in part; see D-37.
**Exit criteria:** `cargo xtask check` passes on Linux (CI). The `ci` and `docker` workflows are green. The smoke script passes. The server serves the React shell (an empty app with header and theme toggle) and `/api/v1/health`. An `edge` image exists on ghcr — pushing `main` to trigger it is a **user action**; the agent asks for it in the report. The shell loads with no console errors and no third-party requests in Chrome and Firefox in every cell of the browser matrix (`03-frontend.md` §1); the agent checks the Chrome cells with the chrome-devtools MCP (D-30). The brotli size report, the 50 Mbps cold-load time and idle CPU are recorded, and FR-FE-PERF-1 is confirmed or adjusted through a `D-n`.

**Local measurements (2026-11-29).** All 14 `cargo xtask check` steps passed on Windows and Linux. The smoke image passed all 12 checks. The build report measured 79.0 KiB JS brotli and 204.0 KiB total (brotli text plus raw fonts and images). Chrome 158 on Windows, loading the Linux smoke container over LAN HTTP with its cache disabled and DevTools set to 50 Mbps, painted the mounted shell in 502 ms. The renderer used 0.029% of one core over a 10-second idle sample. These measurements meet the PH1 portions of FR-FE-PERF-1.

All eight browser matrix cells passed. Chrome 158, Chrome for Testing 157, Firefox 161 and Firefox 160 mounted over LAN HTTP and public Cloudflare HTTPS on Windows and on Ubuntu 24.04 (headless container). Each run had zero console errors and only same-origin requests, and the theme toggle worked.

**CI and release evidence.** Commit `7b325d1` passed [`ci`](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46235171119), including the full Linux workspace check, and [`docker`](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46235171165/attempts/2), including the container smoke test and runtime publication. GHCR serves `ghcr.io/vjumpkung/vjumpkung-comfyui-runpod-template:edge` for `linux/amd64` at index digest `sha256:367d0c67ed4521fe9d99f6e27ad01eec5f098e1742bcf42c9b4903e2f5b62488`.

### PH2 — Runtime and system slice (BE + FE)

**Scope:** FR-BE-SYS-*, FR-BE-RUN-1..8, FR-BE-LOG-*, FR-BE-WS-*, FR-BE-TUN-1, FR-BE-LEG-1/4/5, FR-START-1..6, 8..10, FR-FE-SHELL-1..5, FR-FE-OVW-1, FR-FE-RUN-1/2, FR-FE-SET-2/4, FR-FE-DS-3..6, FR-FE-CLI-2/3, FR-FE-CAP-1..3, FR-FE-I18N-1, FR-FE-A11Y-1, NFR-PERF-1/2, NFR-REL-1/3/5, NFR-OBS-2, NFR-UX-1..4, NFR-COMPAT-2.
**Exit criteria:** in the smoke image with `fake_comfy.py`: start, readiness, stop, restart, crash detection and adoption after `kill -9` of the manager all pass the automated tests. Log tail with `\r` handling. WS reconnect resync with no lost lines. LEG-1 ≤ 1 s. The new `start.sh` boots in `docker run` without a GPU (the GPU steps are skipped gracefully). The Overview and ComfyUI pages work against it.

**Local verification (2026-11-29).** `cargo xtask check` passed all 14 steps on Windows and in Linux. The smoke image passed all 48 checks, including GPU-free boot, runtime adoption and shutdown. The Linux suite covered carriage-return normalization and WebSocket reconnect and overflow recovery. Chrome loaded Overview and exercised Start and the Stop confirmation on plain LAN HTTP with the fixture. The 10,000-line log view mounted 31 visible or overscan rows and averaged 214 animation-frame callbacks per second over the 2-second headless scroll sample. With 10,000 log events and an idle browser session, the manager sampled at 0.60% of one core and 9.81 MiB RSS. Across 30 loopback samples per endpoint, the highest snapshot p95 was 1.07 ms and LEG-1 p95 was 0.30 ms.

**Phase-branch CI.** Commit `efa4751` on `ph2-runtime-system` passed [`ci`](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46239102341) and [`docker`](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46239103052), including the smoke script and CUDA runtime image build.

### PH3 — Downloads and catalog slice

**Scope:** FR-BE-CAT-1..8, FR-BE-DL-1..18, FR-BE-SET-1, FR-BE-LEG-3, FR-START-7, FR-FE-MOD-1..6, FR-FE-SET-1, NFR-SEC-2, NFR-PERF-3, NFR-REL-2/4.
**Exit criteria:** integration tests against local fixtures (CivitAI metadata + 307 signed redirect, HF resolve + `X-Linked-Etag`, Direct with and without Range, Drive driver stub) cover progress, pause/resume, cancel, retry, dedupe, name conflict, hash failure, disk-full and token-required. One real small public HF file downloads through `hf` in the smoke image (network test). The catalog loads from the remote, cache and bundled sources. LEG-4 returns 200. `PRE_DOWNLOAD_MODEL_URL` works at boot.

**Local verification (2026-11-29).** All five exit criteria passed. `cargo xtask check` passed 14 steps and the Linux infrastructure suite passed 85 tests. A fresh smoke image using Canonical's HTTPS Azure mirror passed 57 checks, including the GPT-2 configuration download through `hf`. The manager used 0.58% of one core and 15.6 MiB RSS over 12 idle seconds with 500 persisted jobs and a 100,000-line input log (NFR-PERF-1, D-42). Rust-analyzer reported E0282 on Axum handler definitions that compiled successfully with pinned Cargo and Clippy.

**Phase-branch CI.** Commit `8dd5d13` on `ph3-downloads-catalog` passed [branch CI](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46243384160), [PR CI](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46243386187), and [PR Docker smoke](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46243386092). See [PR #1](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/pull/1).

### PH4 — Custom nodes slice

**Scope:** FR-BE-NODE-1..7, FR-BE-LEG-2, FR-CI-5, FR-FE-NOD-1..3, NFR-SEC-8.
**Exit criteria:** the legacy replay test (FR-CI-5) passes. Installing a fixture repo (with `install.py` and `requirements.txt` including `torch`) skips the protected packages and reports `dependency_method`. `already_installed` is reported. Restart-if-running is honoured. Recovery after a manager restart in the middle of a job works. **Real `custom_script.sh` from `main` runs to completion in `docker run`** against the new image (without a GPU).

**Local verification (2026-11-29).** All six exit criteria passed.
- `cargo xtask check` passed 13 steps on Windows. ShellCheck was skipped there because it is not installed.
- In the Linux Rust container, fmt, Clippy `-D warnings` and ShellCheck are clean. The infrastructure suite passed 117 tests plus the opt-in real-`git` test (`VJ_REAL_TOOLS=1`). The server suite passed 49 tests.
- The FR-CI-5 replay `legacy_replay_of_custom_script_sh` runs on the loopback and public listeners. With `CI=1`, the script's own validator (`docker/test/custom_script_validator.py`) exits 0 on the queued and final responses.
- Unix fixture tests cover the fixed `git`/`install.py`/`uv` command forms: `torch` and `numpy` are skipped, the constraint pins are applied, and `dependency_method` is `requirements.txt`. They also cover `already_installed`, the canary token being absent from logs, events and state, recovery of a job killed mid-clone, and the gate blocking runtime actions. Application tests cover restart-if-running.
- The smoke image passed 58 checks, including LEG-2/3 on ports 8000 and 8010.
- **Real-script run:** the runtime image ran with no GPU and `ENABLE_CF_TUNNEL=0`. It fetched `custom_script.sh` from `main` (`9c319f79`, sha256 `012fb892…653c`). The script waited on LEG-1, posted its 25-node default list to LEG-2, and polled LEG-3. It rendered its table and finished with `COMPLETED: Processed 25 custom node(s): 25 installed, 0 already installed, 0 failed.` and `restarted:false`. 12 items used `requirements.txt` and 13 used `none`. Nine protected lines were skipped, and `torch==2.10.0+cu130` and `numpy==2.2.6` stayed in place. Boot then reached `[start] ComfyUI`. ComfyUI exits without an NVIDIA driver, which is expected on a CPU-only host.

**Phase-branch CI.** Commit `6fec748` on `ph4-custom-nodes` passed [branch CI](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46256341136), [PR CI](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46256346585) (including `legacy_replay_of_custom_script_sh`), and [PR Docker smoke](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46256346531). See [PR #2](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/pull/2), stacked on PR #1.

### PH5 — Outputs, settings, access, i18n and P1 features

**Scope:** FR-BE-OUT-1/2, FR-BE-LIB-1, FR-BE-SET-2, FR-BE-AUTH-1..3, FR-BE-SAFE-1, FR-BE-NODE-8/9, FR-BE-CAT-9, FR-BE-DL-19, FR-FE-BOOT-3, FR-FE-SHELL-6, FR-FE-RUN-3, FR-FE-MOD-7, FR-FE-NOD-4, FR-FE-OUT-1/2, FR-FE-SET-3/5, FR-FE-I18N-2, FR-CI-6, NFR-PERF-5, NFR-OBS-3.
**Exit criteria:** zip streaming starts in ≤ 1 s on a 5 GB fixture folder. With auth on: the UI, API and WS reject requests without a session, and the loopback LEG still works. The Thai locale passes the FR-FE-I18N-2 Thai checks in Chrome and Firefox. The E2E job is green on Chromium and Firefox.

**Local verification (2026-11-29).**

- The release server began a ZIP64 response in 37.6 ms for a fully allocated
  5 GiB fixture and streamed the full archive at 959.4 MiB/s.
- Authenticated smoke managers rejected unauthenticated UI, assets, API and
  WS requests while LEG-1 answered on each loopback listener.
- The local Playwright suite passed on Chromium and Firefox, including Thai
  shaping, wrapping, browser IME input and clipboard paste.
- `cargo xtask check` passed 13 steps on Windows. ShellCheck was skipped,
  and the CPU-only Docker smoke suite passed all 58 checks.

**Phase-branch CI.** All six checks passed for `43dea73` in [draft PR #3](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/pull/3).
[Branch CI](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46268914317) passed all 14 `cargo xtask check` steps on Linux.
[Docker CI](https://github.com/vjumpkung/vjump-new-comfyui-runpod-template/actions/runs/46268937401) passed smoke and all four Chromium and Firefox E2E tests.

**Requested change at the gate (D-50, 2026-11-29).** The main program log uses a read-only xterm.js terminal with ANSI SGR colors. The Windows check passed 13 steps and skipped ShellCheck. The build measured 239.6 KiB JS brotli and 371.9 KiB total. Local Chromium and Firefox smoke tests verified ANSI color, wrapped progress replacement, search, filter, keyboard navigation and follow-tail. A headless scrolling sample with 10,000 logical lines measured 60 fps in Chromium and 240 fps in Firefox. The CI runs above predate D-50.

### PH6 — Hardening, acceptance, release

**Scope:** NFR-SEC-9/10, NFR-COMPAT-1/3, FR-FE-A11Y-2, FR-IMG-8/9, FR-CI-9/10, FR-FE-SHELL-7, README user guide (RunPod and VastAI template setup, env table, ports, security notes, accessibility statement), the browser audit fixes recorded in D-54, the owner acceptance fixes recorded in D-56, and the large-file Hugging Face fix recorded in D-57.
**Exit criteria:**
1. The full browser matrix (`03-frontend.md` §1) passes against the release candidate image.
2. Security review findings are closed.
3. **User-run acceptance:** on one RunPod pod (HTTPS proxy) and one VastAI instance (raw IP), boot the `edge` image, then: download one pack and one CivitAI model, install the default custom nodes through `custom_script.sh`, generate one image, download the outputs zip, and restart ComfyUI from the UI. The user pays for and starts the pods, and the agent gives a checklist.
4. The verified commit is tagged `v1.0.1` and `latest` is published (D-55).

**Local verification (2026-11-29).**

- **Release candidate.** `docker build --target runtime` of this branch used the inputs CI resolves: ComfyUI `892d255e`, ComfyUI-Manager `055b9cd9`, cloudflared 2026.11.2. The labels matched those inputs. Both checkouts sat at those commits and tracked `origin`. The manager reported 1.0.0. The image measured 11.36 GB uncompressed (overlay2), so the RunPod container disk is 32 GB.
- **Exit criterion 1.** All eight matrix cells passed, each on the current and the previous stable version (16 runs). The browsers were Chrome 158.0.8127.88, Chrome for Testing 157.0.8103.78, Firefox 161.0 and Firefox 160.0.1, on Windows 11 and Ubuntu 24.04 (container). The origins were `http://<LAN-IP>:8000` with auth off, and a cloudflared quick tunnel with auth on and a login. Every run visited all six pages, toggled the theme and loaded `/safe`. Every run had zero console errors and only same-origin requests. The chrome-devtools MCP confirmed the Windows Chrome LAN cell (D-30).
- **NFR-COMPAT-3.** On an RTX 3060 (SM 86, driver 610.88), ComfyUI 0.46.0 reached `running` and SageAttention imported. torch 2.10.0+cu130 lists sm_75, sm_80, sm_86, sm_90, sm_100 and sm_120.
- **Exit criterion 2 (NFR-SEC-10).** The review covered the full codebase (`f28a0d6` to the working tree) in four slices with the `/security-review` method: server, core and infrastructure, container and CI, and web. It found nothing at confidence 7 or above, so there is nothing to fix or accept. `pnpm audit --prod` and `cargo deny` were clean.
  - Below-threshold hardening notes: `.dockerignore` now excludes `**/.env*`. Third-party wheels and the cloudflared `.deb` are not hash-checked, and two base images are tag-pinned. The `docker` job holds `packages: write` on same-repo PRs. Logout does not revoke sessions. Child processes inherit the manager's environment (NFR-SEC-8).
- **Checks.** `cargo xtask check` passed 13 steps on Windows. ShellCheck was skipped there, but the six `docker/` scripts passed ShellCheck in a container. actionlint was clean. `cargo xtask release-notes` rendered from real values. The `release` job runs only on a real tag.
- **Criteria 3 and 4** are user actions (checklist below).

**Release follow-up (2026-11-30).** The owner reported testing `edge` and selected `v1.0.1` for the UI fixes (D-55). Chrome DevTools recorded CLS under 0.01 on Models at 390 and 1440 px and Overview at 390 px. The dark runtime badge and hovered trigger measured 7.15:1 and 7.60:1. The header fit at 768 px in English and 1024 px in Thai. Scroll to top passed keyboard and reduced-motion checks (D-54).

**Acceptance fixes (D-56).** Linux fixtures reproduced the stop warning and verified a successful custom-node restart through the next HTTP readiness check. Chromium and Firefox with local fixtures verified the RunPod and VastAI shortcut states, header layout in English and Thai, download queue scrolling and stable columns, and log modal focus restoration.
**Large Hugging Face files (D-57).** `hf download` with the manager's environment (`HF_HUB_DISABLE_XET=1`, huggingface_hub 2.5.0) refused `Minimax-h3_Singularity_ref2va_v2_bf16.safetensors` (66,280,498,488 bytes): "The file is too large to be downloaded using the regular download method". aria2 with the manager's flags fetched 23.8 GB of it from the resolve URL with a valid safetensors header, and a Range request at 66,000,000,000 returned 206. The resolver now sends files over 50,000,000,000 bytes to aria2, covered by `hugging_face_sends_files_over_the_hf_http_limit_to_aria2`. `cargo xtask check` passed 13 steps on Windows (ShellCheck skipped).

**User-run acceptance checklist (exit criterion 3).** The user pays for and starts the pods. The agent does not.

- **First, the user's actions.** Merge PRs #1–#3 and the PH6 PR into `main` and push. That builds and publishes `edge`.
- **RunPod (HTTPS proxy), default settings (auth off).**
  - Create the template from the README and boot `edge`.
  - Open the manager through the proxy URL with DevTools set to 50 Mbps, and note the cold-load time (FR-FE-PERF-1).
  - Download one model pack and one CivitAI model (with `CIVITAI_TOKEN`).
  - Confirm that `custom_script.sh` installs the default custom nodes and prints its final `COMPLETED` status in the log.
  - Generate one image in ComfyUI, then download the outputs zip.
  - Restart ComfyUI from the UI.
  - Leave the manager tab open and idle for 10 minutes through the proxy. Confirm that the live log and WebSocket stay connected or reconnect (`09-traceability.md` §3).
- **VastAI (raw IP).**
  - Set `MANAGER_AUTH_TOKEN`.
  - Note which launch mode ran `start.sh`, and whether the on-start fallback `bash /notebooks/start.sh &` was needed.
  - Run `env | grep -E '^(PUBLIC_IPADDR|VAST_|CONTAINER_ID)'` and report the names, not the values.
  - Confirm that the exposure banner appears when auth is off, or the login page when it is on.
  - Open the port 8000 tunnel URL (HTTPS).
  - Repeat the same workflow steps as on RunPod.
- **Report back.** Pass or fail for each step, the timings, and env names only. Never send tokens.
- **After acceptance (criterion 4).** Push the verified commit and `v1.0.1` at the owner's request. Check the `edge` and `1.0.1` image labels with `docker buildx imagetools inspect`. Publish the workflow-generated draft after the tag checks pass (D-55).

### PH7 — Comfy MCP endpoint

**Scope:** FR-BE-MCP-1..11, NFR-SEC-11, the amendments to FR-BE-AUTH-1, NFR-SEC-4 and NFR-SEC-6, the new `POST /mcp` row in `04-contracts.md` §2, the README "Connect an MCP client" section, ADR-0004 and D-65. Code: `crates/server/src/http/mcp/` and the ComfyUI HTTP client `crates/infrastructure/src/comfy_api.rs`.
**Exit criteria:**
1. FR-BE-MCP-1..11 are implemented, with tests at the right level (`01-architecture.md` §9).
2. **Access tests** pass: a valid bearer without `Origin` is accepted. A wrong or missing bearer gets 401. The 11th failure within a minute from one IP gets 429 with `Retry-After`. A cross-site `Origin` gets 403. A bearer on `/api/v1/*` gets 401. With the token unset, `/mcp` is open. The canary token is absent from the logs and from every header a tool can see.
3. **MCP tests** pass: `initialize` and `tools/list` return the 12 tools. `queue_prompt` succeeds and reports `node_errors` on a 400. `get_job` returns `done` and returns the current state at the wait limit. `get_output` returns an image inline under the 4 MiB cap and metadata with a view URL over it. A 17 MiB body gets 413. With ComfyUI not running, a tool returns the "ComfyUI is <state>" tool error.
4. `cargo xtask check` exits 0.
5. The facts marked *(to validate)* are proven against the pinned ComfyUI commit and the pinned `rmcp` version (`09-traceability.md` §3): ComfyUI `GET /models` and `GET /models/{folder}`, the `/view` `preview` parameter, the shape of the 400 `node_errors` response of `POST /prompt`, and the `rmcp` stateless and JSON-response behaviour. A fact that differs is corrected in the docs through a `D-n` before the report.
6. **User-run acceptance** (checklist below). The user pays for and starts the pods.

**Local verification.**

- `cargo xtask check` passes all its steps. Record the number of steps and the platform. ShellCheck may be skipped on Windows.
- The access tests (criterion 2) and the MCP tests (criterion 3) run against fixtures: a local fake ComfyUI HTTP server for the ComfyUI endpoints, and the real `rmcp` service on the public router.
- The to-validate facts (criterion 5) are checked against ComfyUI at the image's pinned commit in a disposable container. The records go here when done.

**User-run acceptance checklist (exit criterion 6).** The user pays for and starts the pods. The agent does not.

- **RunPod (HTTPS proxy).** Boot the image with `MANAGER_AUTH_TOKEN` set, then:
  - Add the server: `claude mcp add --transport http comfy https://<pod>-8000.proxy.runpod.net/mcp --header "Authorization: Bearer <token>"`.
  - List the tools and confirm that all 12 appear.
  - Generate one image through the tools (`queue_prompt`, `get_job`), then view it with `get_output`.
  - Download one model with `download_model` and watch it with `list_downloads`.
  - Repeat the add with a wrong token and confirm 401.
- **VastAI.** Repeat the same steps through `http://<PUBLIC_IPADDR>:<mapped 8000 port>/mcp`, or through the port 8000 tunnel URL.
- **Report back.** Pass or fail for each step. Never send tokens.

**Owner acceptance (2026-12-12).** The owner reported testing on a real pod and approved PH7. Per-step results and the platform were not recorded.

## 5. Definition of done (every phase)

The phase's requirement IDs are implemented and tested. `cargo xtask check` passes. CI is green on the phase branch. The docs are updated for any deviation (`D-n`). The report is posted, with status `Awaiting approval`.
