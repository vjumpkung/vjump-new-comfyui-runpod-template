# 02 — Backend requirements (`crates/server` and inner layers)

The server is `vjump-manager`, one Linux binary. Wire shapes live in `04-contracts.md`. Env var defaults are in `05-container.md` §5. Columns: `Pri` = priority, `Ph` = phase.

## 1. Process, config and serving (FR-BE-CFG)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-CFG-1 | P0 | PH1 | **CLI.** `vjump-manager serve` runs the server. `vjump-manager comfy start\|stop\|restart\|status` and `vjump-manager downloads import <url>` are thin clients of the loopback control port (FR-BE-CFG-3). They print one result line, and exit 0 on success or non-zero with an error code. |
| FR-BE-CFG-2 | P0 | PH1 | **Config** is read once from env into a typed `Config` with defaults (`05-container.md` §5). Invalid values fail fast and list every bad key. No `.env` file is read. |
| FR-BE-CFG-3 | P0 | PH1 | **Listeners.** Public `HOST:PORT` (`0.0.0.0:8000`) serves the web UI, `/api/v1/*`, the WS and the LEG routes. Loopback `127.0.0.1:MANAGER_INTERNAL_PORT` (8010) serves the LEG routes and `/internal/v1/*` control routes with **no auth**, and never binds a non-loopback address. |
| FR-BE-CFG-4 | P0 | PH1 | **Static web.** Serve `WEB_DIST` (`/opt/vjump-manager/web`). Use precompressed `.br`/`.gz` when `Accept-Encoding` allows. In open mode, hashed assets under `/assets/` get `Cache-Control: public, max-age=31536000, immutable`, and `index.html` and non-hashed files get `no-cache`. With auth enabled, protected responses get `no-store`. The two unversioned login fonts always get `no-cache` (D-49). Unknown non-API paths fall back to `index.html`. Paths are normalized, and `..`, encoded traversal, backslashes and absolute paths give 404 (fixes legacy bug: unsanitized join). |
| FR-BE-CFG-5 | P0 | PH1 | **Health.** `GET /api/v1/health` answers without touching GPU, disk or network. |
| FR-BE-CFG-6 | P0 | PH1 | **Graceful shutdown** on SIGTERM/SIGINT: stop accepting requests, close WS sessions with code 1001, stop the aria2 daemon (jobs persist as `paused`), and **leave ComfyUI running**. `start.sh` decides about ComfyUI (FR-START-9). |
| FR-BE-CFG-7 | P0 | PH1 | **Logging.** Human-readable `tracing` output to stdout and to `LOG_PATH`, rotated at 10 MiB × 3 and redacted (`01-architecture.md` §6). Level comes from `LOG_LEVEL`. |
| FR-BE-CFG-8 | P0 | PH1 | **Security headers** on every response: `X-Content-Type-Options: nosniff` and `Referrer-Policy: same-origin`. `index.html` also gets a CSP (NFR-SEC-7). No CORS headers: the API is same-origin only (fixes legacy `allow_origins=*` with credentials). |

## 2. Platform and system information (FR-BE-SYS)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-SYS-1 | P0 | PH2 | **GPU.** Report every GPU's name, VRAM total and used, driver version and CUDA driver version through NVML, read by an nvidia-ml-py (`pynvml`) script run with `/opt/venv/bin/python`, with `nvidia-smi --query-gpu` as the fallback. On a MIG-enabled GPU, report each visible MIG instance as a GPU (instance name and VRAM); `index` is the position in the list. (D-62) With no GPU, report `gpus: []` and a `no_gpu` reason; this is not an error. Refresh VRAM every 5 s while at least one client is connected. |
| FR-BE-SYS-2 | P0 | PH2 | **Torch probe.** At startup, run once in the background: `/opt/venv/bin/python -c` printing JSON `{cuda_available, torch_version, cuda_version, device_name}`, with a 60 s timeout. Cache the result. Until it finishes, report it as `pending`. |
| FR-BE-SYS-3 | P0 | PH2 | **Platform detection.** RunPod when `RUNPOD_POD_ID` is set. VastAI when `VAST_CONTAINERLABEL` or `CONTAINER_ID` together with `PUBLIC_IPADDR` is set *(to validate PH2)*. Otherwise `Local`. |
| FR-BE-SYS-4 | P0 | PH2 | **Service links** for ComfyUI (8188), JupyterLab (`JUPYTER_LAB_PORT`), the manager (8000) and nginx (3001). The first rule that applies wins: (1) `COMFY_PUBLIC_URL` / `JUPYTER_PUBLIC_URL` overrides; (2) RunPod `https://{pod}-{port}.proxy.runpod.net`; (3) VastAI `http://{PUBLIC_IPADDR}:{VAST_TCP_PORT_<port>}` *(to validate)*; (4) `kind: "same_host"`, where the client replaces the port of `window.location`. Active tunnel URLs (FR-BE-TUN) are added as extra links. |
| FR-BE-SYS-5 | P0 | PH2 | **Disk.** Report free and total bytes for the volume (`/notebooks/my-runpod-volume`) and for the container root (`/`). |
| FR-BE-SYS-6 | P0 | PH2 | **Versions.** Report manager version, git commit, image tag (`IMAGE_TAG`, baked at build), ComfyUI git commit and date, and the Python version. |

## 3. ComfyUI runtime (FR-BE-RUN)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-RUN-1 | P0 | PH2 | **Lifecycle** `Stopped → Starting → Running → Stopping → Stopped`, plus `Crashed` (exited unexpectedly) and `External` (port 8188 answers, but the process was neither started nor adopted by the manager). Every transition emits `runtime.status`. |
| FR-BE-RUN-2 | P0 | PH2 | **Start.** Under the maintenance gate, launch Bash in a new session with cwd `COMFYUI_PATH` and the container env (`CMD` default in `05-container.md` §5). Record the PID and start time in `/tmp/python_process.pid` before releasing Bash to run `exec $CMD > >(tee -a "$PROGRAM_LOG" >/proc/1/fd/1) 2>&1` (D-43). Refuse when the state is `Starting`, `Running` or `External`. **Why:** output stays in the RunPod container log and a manager crash leaves ComfyUI's stdout intact. |
| FR-BE-RUN-3 | P0 | PH2 | **Readiness.** Poll `GET http://127.0.0.1:8188/system_stats` every 1 s until it returns 200 (→ `Running`) or `COMFY_READY_TIMEOUT_SECS` passes (default 600) → `Crashed` with reason `ready_timeout`. The process is not killed. |
| FR-BE-RUN-4 | P0 | PH2 | **Stop.** Under the gate, send SIGTERM to the process group, wait up to 10 s, then SIGKILL the group. A process whose leader exited still counts as alive while worker threads remain. Finish after the group exits and any direct child is reaped, then remove the pid file (D-56). `External` cannot be stopped: return code `external_runtime`. |
| FR-BE-RUN-5 | P0 | PH2 | **Restart** = stop + start under **one** gate acquisition. When the state is `Stopped` or `Crashed`, restart means start. |
| FR-BE-RUN-6 | P0 | PH2 | **Adoption.** At manager startup, if the pid file exists and the pid with that start time is alive, adopt it and continue health checks. A stale pid file is deleted. The start-time check prevents PID-reuse mistakes. |
| FR-BE-RUN-7 | P0 | PH2 | **Monitoring.** Check every 5 s: whether the owned process is alive, and whether the port is up. If an owned process exits while `Running` or `Starting`, the state becomes `Crashed` with its exit code and the last 50 log lines. |
| FR-BE-RUN-8 | P0 | PH2 | **No auto-start.** The manager starts ComfyUI only on request (`start.sh`, UI, CLI). `COMFY_AUTORESTART=1` (default 0) restarts after a crash, at most 3 times per 10 min. |
| FR-BE-RUN-9 | P2 | — | Launch-options editor (extra args, VRAM mode, attention) layered over `CMD`. |

## 4. Logs (FR-BE-LOG)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-LOG-1 | P0 | PH2 | **Source.** Tail `PROGRAM_LOG` (`/notebooks/comfy.log`), which holds the `start.sh` output **and** the ComfyUI output, as before. Poll at 100 ms, or use inotify. On truncation or replacement, restart from the beginning. At manager startup, load at most the last 2 MiB. |
| FR-BE-LOG-2 | P0 | PH2 | **Normalization.** Decode as UTF-8, replacing invalid bytes. Keep ANSI SGR formatting within each line in the snapshot and live feed (D-50). Strip other terminal controls except tabs before publishing. Check redaction against both the plain and styled line. Publish redacted plain text if either representation requires redaction. Split on `\n`. Within a line, `\r` keeps only the last segment. A line produced by a bare `\r` update (tqdm) is sent with `replace_last: true` so the client overwrites the previous line instead of appending. |
| FR-BE-LOG-3 | P0 | PH2 | **Ring buffer** of the last 10,000 lines or 4 MiB, whichever is hit first. Every line has a monotonic `seq`. |
| FR-BE-LOG-4 | P0 | PH2 | **Delivery.** A snapshot via `GET /api/v1/logs?after_seq=&limit=` (max 2,000 lines). Live `log.lines` batches over WS at most every 100 ms. The client resyncs with `after_seq` after a reconnect, so no line is lost or duplicated (fixes legacy race). |
| FR-BE-LOG-5 | P0 | PH2 | **Download.** `GET /api/v1/logs/download` streams the whole `PROGRAM_LOG` file, redacted line by line. The download strips ANSI escapes. Use it to copy the whole log beyond the bounded terminal scrollback (D-50). |

## 5. Realtime hub (FR-BE-WS)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-WS-1 | P0 | PH2 | One WebSocket at `/api/v1/ws`. Server → client typed events (`04-contracts.md` §4). The first message is `hello`. |
| FR-BE-WS-2 | P0 | PH2 | **Per-session isolation.** Each socket has a bounded queue (1,024 events). An overflowing session gets a `resync` event and its queue is cleared. One slow or broken socket never blocks the others (fixes legacy broadcast loop). |
| FR-BE-WS-3 | P0 | PH2 | **Keep-alive.** Protocol ping every 25 s. Close the session after 2 missed pongs. **Why:** the RunPod/Cloudflare proxy drops idle connections at about 100 s. |
| FR-BE-WS-4 | P0 | PH2 | Status events are never dropped, except as part of a `resync`. Progress events are coalesced to ≤ 4 Hz per job once the queue exists in PH3 (D-42). |

## 6. Model catalog, OTA (FR-BE-CAT)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-CAT-1 | P0 | PH3 | **Source.** `MODEL_PACKS_URL` points to a pack index in the `comfy_model_packs.json` format (`04-contracts.md` §6.1). The default is the legacy file's raw `main` URL (D-13). It may be `https://`, `http://` or an absolute `file://` path. |
| FR-BE-CAT-2 | P0 | PH3 | **Loading.** Fetch at startup, then refresh lazily when older than `MODEL_PACKS_TTL_SECS` (default 600). Send `If-None-Match` with the stored ETag. Limits: 1 MiB, 10 s timeout, 5 redirects. On success, write the last-good copy to `STATE_DIR/catalog/model_packs.json` with its metadata. |
| FR-BE-CAT-3 | P0 | PH3 | **Fallback order:** remote → last-good cache → bundled snapshot (`resources/comfy_model_packs.json`, compiled in with `include_str!`). The API reports `source`, `fetched_at_ms` and the last error. **The catalog never fails to load.** |
| FR-BE-CAT-4 | P0 | PH3 | **Order** of categories and packs is preserved exactly as in the file (order-preserving JSON parsing). |
| FR-BE-CAT-5 | P0 | PH3 | **Validation.** Every pack needs a non-empty `name` and an http(s) `url`. Invalid packs are skipped and counted in `warnings`. Unknown fields are ignored. |
| FR-BE-CAT-6 | P0 | PH3 | **Pack id** = the first 16 hex characters of `sha256(url)`. It stays stable across refreshes. |
| FR-BE-CAT-7 | P0 | PH3 | **Preview.** `GET /api/v1/catalog/packs/{id}` fetches the pack's resource list (limits: 2 MiB, 10 s, at most 2,000 items) and returns its items. The list is cached by URL for 10 min. Invalid items are reported, not fatal. |
| FR-BE-CAT-8 | P0 | PH3 | **Manual refresh.** `POST /api/v1/catalog/refresh` bypasses the TTL and emits `catalog.updated`. |
| FR-BE-CAT-9 | P1 | PH5 | Preview shows each item's size from a `HEAD` request, or the HF/CivitAI API, with at most 8 requests at a time. Items whose target file already exists are marked `present`. |

PH3 keeps pack URLs with private query data in memory and omits them from the disk cache. A resource list containing a private download URL stays in memory for its cache lifetime. Public previews keep an opaque fragment on redacted URLs so selections still identify the corresponding entries (D-45).

## 7. Downloads (FR-BE-DL)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-DL-1 | P0 | PH3 | **Entry points.** (a) A custom URL `{url, name?, category}`. (b) Selected packs `{pack_ids[], exclude_urls[]?}`, expanded into one job per item. (c) Import of a resource list (v1 body or file, LEG-4, `vjump-manager downloads import <url>`, `PRE_DOWNLOAD_MODEL_URL`). Every one of them creates jobs through the same use case. |
| FR-BE-DL-2 | P0 | PH3 | **Provider detection** by host. CivitAI: `civitai.com`, `civitai.green`, `civitai.red`. Hugging Face: `huggingface.co`, `hf.co`. Google Drive: `drive.google.com`, `docs.google.com/uc`, `drive.usercontent.google.com`. Anything else is Direct. Plain `http://` is allowed (legacy parity) and labeled in the UI. |
| FR-BE-DL-3 | P0 | PH3 | **Engines** (behind a `Downloader` port). **aria2** is the default for Direct, CivitAI, Hugging Face files over 50 GB and the HF fallback. It is **one** daemon owned by the manager: `--enable-rpc`, listening on 127.0.0.1 only, port 6800, the RPC secret kept in a 0600 conf file (never in argv), `--continue=true`, `-x 8 -s 8 -k 1M`, `--file-allocation=none`, `--auto-file-renaming=false`, `--max-tries=5 --retry-wait=3`, and no session file. If it dies, the manager restarts it and re-adds the active jobs. **hf CLI** is the default for Hugging Face files up to 50 GB or of unknown size (D-57): `hf download <repo> <path> --revision <rev> --local-dir <staging> [--repo-type dataset\|space]`, with the token only in the child env `HF_TOKEN`. **gdown** handles Google Drive through `docker/scripts/gdown_driver.py`, which emits JSON progress lines *(reference: portable `gdown_driver.py`)*. |
| FR-BE-DL-4 | P0 | PH3 | **Job state machine:** `queued → resolving → downloading → verifying → completed`. Side states: `paused` (from `downloading`/`queued`), `failed` (with a code: `token_required`, `forbidden`, `not_found`, `network`, `integrity`, `disk_full`, `unsupported`, `engine`, `cancelled_by_restart`) and `cancelled`. Only these transitions are legal, and the domain enforces them. |
| FR-BE-DL-5 | P0 | PH3 | **Queue.** Concurrency `DOWNLOAD_CONCURRENCY` (default 3), FIFO. Resolution (metadata calls) runs at most 5 at a time. |
| FR-BE-DL-6 | P0 | PH3 | **Progress.** Bytes done and total, speed and ETA, at most 4 Hz. aria2 values come from `tellStatus`. hf values are **estimated**: the manager polls the staging file sizes, and the job is flagged `estimated: true`. gdown values come from the driver's lines. |
| FR-BE-DL-7 | P0 | PH3 | **Pause, resume, cancel, retry.** aria2 jobs pause and resume through RPC, keeping the `.aria2` control file. hf and gdown jobs: pause = stop, and resume restarts from 0 %, which the UI must say. Cancel kills or removes the transfer and deletes partials. Retry re-queues a `failed` or `cancelled` job. |
| FR-BE-DL-8 | P0 | PH3 | **Automatic retries.** Network and 5xx errors are retried up to 3 times with exponential backoff (5 s, 20 s, 60 s). 4xx errors are not retried, except that a 403/410 on an expired signed URL re-resolves the URL first. |
| FR-BE-DL-9 | P0 | PH3 | **Destination.** The category → folder map comes from `COMFYUI_PATH/extra_model_paths.yaml`: section `runpod_worker_comfy`, `base_path` + the first path of each key. The file is re-read when its mtime changes, because `custom_script.sh` overwrites it after boot. Categories that are not mapped use `RESOURCE_PATH/<category>`. Example: `checkpoints` → `…/models/ckpts/` with the legacy YAML *(reference)*. Resource-list types such as `unet` and `clip` are used **as written**: no aliasing. Unknown categories are accepted if they pass `Category` validation (`[A-Za-z0-9_.-]{1,64}`, not `.` or `..`; legacy folders include `LLM`, `RMBG`, `grounding-dino`), and the folder is created on demand (fixes legacy bug: an absolute `model_type` replaced the base path). |
| FR-BE-DL-10 | P0 | PH3 | **Filenames.** For a custom download with a `name`, the extension comes from the provider or URL. If `name` already ends with that extension (ASCII case-insensitive), it is replaced, otherwise it is appended (`file` and `file.safetensors` → `file.safetensors`; `file.ckpt` → `file.ckpt.safetensors`; D-58). For pack and import items, the name comes from the provider: the CivitAI API file name, the HF path basename, the Drive name, or `Content-Disposition` then the URL basename. The item `name` is only a display label. An HF basename `diffusion_pytorch_model*` gets a `-<8 hex of repo>` suffix *(reference: legacy `_get_huggingface_filename`)*. Every name must pass `SafeName` (no separators, control characters or reserved names). |
| FR-BE-DL-11 | P0 | PH3 | **CivitAI.** Accept model, version and `api/download/models/{versionId}` URLs. Resolve with `GET /api/v1/model-versions/{id}` and `Authorization: Bearer <CIVITAI_TOKEN>`. Pick the file by the `fileId`, `type`, `format`, `size` and `fp` query parameters, else the `primary` file *(reference: `_select_civitai_file`)*. Get the signed URL natively with redirects disabled. Only that signed https URL goes to aria2, **with no auth header**, and it must not contain the token. Verify size and SHA-256. A 401/403 or missing token fails with `token_required`, and emits `token.required` with reason `missing` or `rejected`. Early-access or paid models fail with `forbidden`. |
| FR-BE-DL-12 | P0 | PH3 | **Hugging Face.** Parse `/{owner}/{repo}/(resolve\|blob)/{rev}/{path}` with an optional `datasets/` or `spaces/` prefix, decoding the URL, and reject traversal. Probe access with `HEAD` (at most 3 redirects, HF hosts only). A 401/403 fails with `token_required` (reason `missing` or `rejected`). Take the expected SHA-256 from `X-Linked-Etag` or the API's `lfs.sha256` when present; otherwise the result is marked `unverified`. If `hf` is missing or fails to launch, fall back to aria2 with the Bearer header **in the RPC options** (never in argv), restricted to HF hosts. A file whose resolved size exceeds 50 GB (50,000,000,000 bytes, hf's plain-HTTP limit without Xet) goes straight to aria2 the same way, through the D-44 relay when a token is set (D-57). |
| FR-BE-DL-13 | P0 | PH3 | **Integrity and atomic finish.** Download into a staging path on the same filesystem (`<dest>/.vjm-staging/<job-id>/`). Verify size and SHA-256 when they are known. Then `fsync` and `rename` into place. A failed check leaves no file in the models folder. Finalization is idempotent: at startup, any job found between `verifying` and `completed` is reconciled. |
| FR-BE-DL-14 | P0 | PH3 | **Dedupe.** An active job with the same provider identity is rejected as `duplicate`. If the target file exists: with a known SHA-256, hash it — a match gives `already_downloaded`, a mismatch replaces the file at finish. With no known hash, batch items are skipped as `already_downloaded` (when the size matches or is unknown). A custom single download gets `409 name_conflict` with the options `overwrite`, `keep_both` (`name (1).ext`) or `skip`, and the client asks the user. |
| FR-BE-DL-15 | P0 | PH3 | **Disk space.** Before transfer, require free space ≥ remaining bytes + 1 GiB. Otherwise fail with `disk_full` and say how much is needed. |
| FR-BE-DL-16 | P0 | PH3 | **History.** Jobs persist in `STATE_DIR/downloads.json`, written only on state transitions. On restart, a `downloading` job becomes `paused` (aria2) or `queued` (hf/gdown), and resumes only when the user resumes it or `DOWNLOAD_AUTORESUME=1` (default 1). Keep at most 500 jobs and prune the oldest terminal ones. Persisted and broadcast URLs are redacted (fixes legacy leak). |
| FR-BE-DL-17 | P0 | PH3 | **Export** the history (or selected ids) as a resource list `[{name,url,type}]`, the legacy export format. |
| FR-BE-DL-18 | P0 | PH3 | **`PRE_DOWNLOAD_MODEL_URL`.** `start.sh` calls `vjump-manager downloads import "$PRE_DOWNLOAD_MODEL_URL"`, which imports the list once per boot (replaces `pre_download_model.py`, D-21). |
| FR-BE-DL-19 | P1 | PH5 | Global bandwidth cap (`aria2.changeGlobalOption max-overall-download-limit`), set at runtime from Settings. |

The HF fallback passes the Bearer header to aria2 through RPC. The transfer uses a per-job loopback relay that forwards credentials to the original HTTPS HF origin and strips them permanently on an origin change (D-44).

Direct URLs with opaque query data and Drive URLs with a resource key stay in memory. If restart interrupts one of these jobs, the queue records `cancelled_by_restart` and the original URL can be resubmitted (D-45).

## 8. Custom nodes (FR-BE-NODE)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-NODE-1 | P0 | PH4 | **Install job** from `{urls:[1..100]}` or `{url}`. One job runs at a time, under the maintenance gate. Jobs persist in `STATE_DIR/node_jobs.json`, keeping at most 20 and pruning finished ones oldest first. Each item keeps at most 200 log lines. Shapes and literals: LEG-2/3. |
| FR-BE-NODE-2 | P0 | PH4 | **URL rules.** Only `https://` (http is accepted for parity, with a warning), with at least two path segments. URLs with userinfo or credentials, a query or a fragment are rejected. The repository name is the last segment without `.git`, and must pass `SafeName` and match `[A-Za-z0-9._-]+`. **Admission (D-47):** v1 `POST /nodes/jobs` rejects invalid URLs, duplicates or more than 100 items with `422 invalid` (`details.fields`), and returns `409 busy` while another node job is queued or running. LEG-2 rejects only structural errors (`422 {detail}`) and always queues. A URL that breaks a rule fails its item when the job reaches it. |
| FR-BE-NODE-3 | P0 | PH4 | **Clone.** `git clone --depth=1 --single-branch --no-tags -- <url> <COMFYUI_PATH>/custom_nodes/<repo>`, with `GIT_TERMINAL_PROMPT=0`. If the folder already exists, the item is `already_installed` and nothing changes. |
| FR-BE-NODE-4 | P0 | PH4 | **Dependencies, legacy semantics.** (1) If `install.py` exists at the repo root, run `/opt/venv/bin/python install.py` there. (2) If `requirements.txt` exists, install it **line by line** with `uv pip install -c <constraints>`, where the constraints file pins the installed versions of the protected packages `numpy`, `torch`, `torchaudio`, `torchvision` and `transformers`. Lines naming a protected package are skipped and logged. A line naming the deprecated `pynvml` is replaced by `nvidia-ml-py` (which provides the `pynvml` module) and logged; the image also sets `UV_EXCLUDE` so no uv install adds `pynvml` (D-63). A failed line is logged, and installation continues. `dependency_method` is `none`, `install.py` or `requirements.txt`; when both ran, `requirements.txt` wins *(reference: legacy `install_custom_node.py`)*. |
| FR-BE-NODE-5 | P0 | PH4 | **Item status:** `queued → installing → installed \| already_installed \| failed`. **Job status:** `queued → running → completed` (all installed or already installed) `\| partial \| failed` (all failed). Every change emits `node.item` and `node.job`, and every log line emits `node.log`. |
| FR-BE-NODE-6 | P0 | PH4 | **Restart.** When the job ends with at least one `installed` item and ComfyUI is `Running`, restart ComfyUI once, still under the gate. Set `restarted` after the replacement process launches. Include a restart failure in the job message and leave `restarted` false on failure. HTTP readiness is reported through the runtime lifecycle (D-56). |
| FR-BE-NODE-7 | P0 | PH4 | **Recovery.** At startup, a job persisted as `running` becomes `failed` with message `interrupted by manager restart`. A partially cloned folder is removed when its item never reached `installed`. The same cleanup runs when an item fails during a job. Only a folder the job created itself is removed (`created_dir`, D-48). |
| FR-BE-NODE-8 | P1 | PH5 | **Installed list.** Scan `custom_nodes/` and `custom_nodes/.disabled/` and report the name, enabled flag, git remote, branch, commit and dirty flag. |
| FR-BE-NODE-9 | P1 | PH5 | **Enable/disable** by moving the folder to and from `custom_nodes/.disabled/<name>`. **Update:** `git pull --ff-only`, then the FR-BE-NODE-4 dependency steps; dirty or diverged repos are refused. **Uninstall:** delete after confirmation. All of these run under the gate, and offer a restart afterwards. |
| FR-BE-NODE-10 | P2 | — | Browse and search the Comfy Registry (`api.comfy.org`). |

## 9. Outputs, library, settings, access, tunnels

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-OUT-1 | P0 | PH5 | **Zip export.** `GET /api/v1/outputs/zip` **streams** a store-mode zip of `OUTPUT_PATH`, recursively, with no temp file. The response starts within 1 s, which avoids the proxy's 524 timeout. Filename: `output_images_<YYYY-MM-DD>_<8 hex>.zip` *(legacy)*. A missing or empty folder gives 404 `no_outputs`. Symlinks leaving `OUTPUT_PATH` are skipped. |
| FR-BE-OUT-2 | P1 | PH5 | **Gallery.** Paginated listing (name, size, mtime, kind), file serving with HTTP Range, thumbnails (≤ 320 px, cached in `STATE_DIR/thumbs`), and delete after confirmation. Every path is contained under `OUTPUT_PATH`. |
| FR-BE-LIB-1 | P1 | PH5 | **Model library.** List the files under each category folder (FR-BE-DL-9) with size and mtime. Delete and rename are contained to those folders. |
| FR-BE-SET-1 | P0 | PH3 | **Credentials.** `CIVITAI_TOKEN`, then `HF_TOKEN` or `HUGGINGFACE_TOKEN`, are read from env at startup. They can be set or cleared at runtime through the API. They live **in memory only**, and are never written to disk, logs or responses. The API reports presence only: `unset`, `env` or `runtime`. |
| FR-BE-SET-2 | P1 | PH5 | **Test token.** Call CivitAI `GET /api/v1/me` or HF `GET /api/whoami-v2` and report `ok`, `rejected` or `network`. |
| FR-BE-AUTH-1 | P0 | PH5 | **Optional access token.** When `MANAGER_AUTH_TOKEN` is unset, the manager is open (legacy parity). When it is set, every public route except `/login` (and the static fonts and CSS it uses), `/api/v1/auth/*` and `/api/v1/health` requires a session cookie. That includes `/`, the JS and CSS bundle, `/api/*` and the WS. Without a session, HTML requests are redirected to `/login`, and API/WS requests get `401`. Compare in constant time. Allow at most 10 failed logins per minute per IP (`X-Forwarded-For` is trusted only from loopback). |
| FR-BE-AUTH-2 | P0 | PH5 | **Session cookie** `vjm_session`: HMAC-SHA256 over the issue time and expiry, keyed from the token. 30-day lifetime. `HttpOnly`, `SameSite=Lax`, and `Secure` when the request arrived over HTTPS (the `X-Forwarded-Proto` header is honoured). Changing the token invalidates every session. |
| FR-BE-AUTH-3 | P0 | PH5 | **`/login`** is a server-rendered HTML form (DOM, so password managers work) in DESIGN.md styling. When the platform is VastAI and auth is off, a log warning and a UI banner say the manager is exposed to the internet. |
| FR-BE-TUN-1 | P0 | PH2 | **Quick tunnels.** When `ENABLE_CF_TUNNEL=1` (the default, as in legacy), run `cloudflared tunnel --url http://localhost:<p>` for each port in `CF_TUNNEL_PORTS` (default `8000,8188,8888`) once that port is listening. Parse the `https://*.trycloudflare.com` URL from stderr, publish it as a link, emit `tunnel.updated`, and log `PORT : <p> - <url>` (legacy log format). If a tunnel exits, log the exit status with its last 20 non-empty stderr lines (each cut to 512 bytes; D-59) and restart it with backoff (5 s → 5 min). Replaces `cf_tunnel.py`. |
| FR-BE-SAFE-1 | P1 | PH5 | **`/safe`.** A server-rendered HTML page with status, links, Start/Stop/Restart, the outputs zip and the log download. It is the accessibility and emergency path when the main UI cannot start (blocked script, failed bundle or an old browser). |

## 10. Legacy compatibility (FR-BE-LEG)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-BE-LEG-1 | P0 | PH2 | Serve **LEG-1** (`GET /api/checkcuda`) on both listeners. Answer in ≤ 1 s from cached probe values (FR-BE-SYS-2). While the probe is pending, `cuda` = NVML found ≥ 1 GPU and `pytorch_version` = `""`. PH1 used fixed values (D-36). |
| FR-BE-LEG-2 | P0 | PH4 | Serve **LEG-2/LEG-3** (custom-node jobs) on both listeners, backed by FR-BE-NODE. |
| FR-BE-LEG-3 | P0 | PH3 | Serve **LEG-4** (`POST /api/import_models`) on both listeners, backed by FR-BE-DL-1(c). |
| FR-BE-LEG-4 | P0 | PH2 | No other legacy route or `/ws/{client_id}` is served. They return 404 (D-7). |
| FR-BE-LEG-5 | P0 | PH2 | LEG shapes are frozen. Changing one requires the user's approval, a `D-n` entry, and an update to the replay test (FR-CI-5). |
