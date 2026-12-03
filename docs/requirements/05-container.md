# 05 — Container image and boot (`Dockerfile`, `docker/`)

The image replaces `D:\vjump\vjump-comfyui-runpod` *(reference)*. **Its runtime dependencies stay identical to the legacy Dockerfile.** Only the FastAPI backend clone (and its boot-time self-update) is replaced by the Rust manager.

## 1. Image (FR-IMG)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-IMG-1 | P0 | PH1 | **Name and platform:** `ghcr.io/<owner>/vjumpkung-comfyui-runpod-template`, `linux/amd64` only. **CUDA 13 only:** the runtime base is `nvidia/cuda:13.0.3-base-ubuntu24.04`. No cu12x variants or tags. |
| FR-IMG-2 | P0 | PH1 | **Stages, in this order:** `uv` (`ghcr.io/astral-sh/uv:${UV_VERSION}`, `UV_VERSION=0.12.3`) → `web-builder` → `rust-chef` → `rust-planner` → `rust-builder` (the three cargo-chef stages, D-38) → `runtime` (the shipped image) → `smoke` (CI only, §2.3). `smoke` is the last stage, so every build passes `--target` explicitly (D-38). `web-builder` uses `node:<web/.node-version>-slim` pinned by digest, installs pnpm with `npm install -g pnpm@<packageManager version>`, then runs `pnpm install --frozen-lockfile` and `pnpm build` in `web/`. |
| FR-IMG-3 | P0 | PH1 | **Rust builder.** Pinned Rust image whose glibc is ≤ 2.39, for example `rust:<toolchain>-bookworm` (glibc 2.36), pinned by digest. Dependency layers are cached with `cargo-chef`. It builds `vjump-manager` (release, `--locked`) only. Build args `IMAGE_TAG` and `GIT_COMMIT` are compiled in. |
| FR-IMG-4 | P0 | PH1 | **Runtime layer order.** Heavy, rarely-changing layers come first, so a code change only re-pushes the last layers (while the upstream inputs of FR-IMG-8 are unchanged, D-51): (1) tz + apt (+ `tini`) → (2) cloudflared → (3) uv Python + venv → (4) nginx config → (5) ComfyUI + ComfyUI-Manager clones → (6) **the Python RUN** (§2.2) → (7) ComfyUI config files and the uv excludes file (`UV_EXCLUDE`, D-63) → (8) `docker/` scripts → (9) the manager binary, web dist and bundled resources. |
| FR-IMG-5 | P0 | PH1 | **SageAttention wheel.** Copied from the legacy repo into `docker/wheels/` and tracked as a plain git file (not LFS), with `docker/wheels/SHA256SUMS`. It is bind-mounted at build time (it never enters a layer) and verified with `sha256sum -c` before install. SHA-256: `4cf098c465343258d8cf3d52dda591fe02a7aa3665fadd13865cc8830e06c719` *(observed 2026-11-27)*. The legacy copy exists only on the legacy repo's `feat/cu130-break` branch, which is why it is copied (D-12). |
| FR-IMG-6 | P0 | PH1 | **Entrypoint.** `ENTRYPOINT ["/usr/bin/tini", "-g", "--"]`, `CMD ["/bin/bash", "start.sh"]`, `WORKDIR /notebooks`, `EXPOSE 8188 8888 3001 8000`. |
| FR-IMG-7 | P0 | PH1 | **Build-time checks** (the build fails if any fails): `python --version` is 3.12.x; `uv pip list` shows `torch==2.10.0`; `hf version` runs — if it does not, add `huggingface_hub[hf_xet]` to the Python RUN and record a `D-n` (*to validate*: hf may only be present transitively); `aria2c --version`; `git --version`; `vjump-manager --version`; `test -f /opt/vjump-manager/web/index.html`; and the `pynvml` guard (D-63): `uv pip install --dry-run --offline --no-cache pynvml` reports `Would make no changes` (the uv excludes file applies), `uv pip list` has no `pynvml==`, `uv pip show nvidia-ml-py` succeeds, and `python -I -c 'import pynvml'` works. |
| FR-IMG-8 | P1 | PH6 | Pin the floating inputs through build args, keeping the defaults equal to the legacy behaviour: `COMFYUI_REF` (default: default branch HEAD), `COMFYUI_MANAGER_REF`, `CLOUDFLARED_VERSION` (default `latest`). Write the resolved commit hashes into an image label. **Implemented (D-51):** the clone layer runs `docker/clone_at_ref.sh <url> <dir> <ref>`, bind-mounted at build time and never in a layer. An empty ref is the legacy `git clone --depth=1`. A ref is fetched alone at depth 1 and checked out on the default branch, which tracks `origin`, so `git pull --ff-only` keeps working. A `CLOUDFLARED_VERSION` other than `latest` downloads `releases/download/<version>/cloudflared-linux-amd64.deb`, and the build checks `cloudflared --version`. The labels `io.github.vjumpkung.comfyui.commit`, `io.github.vjumpkung.comfyui-manager.commit` and `io.github.vjumpkung.cloudflared.version` hold the three build args, so a local default build records empty / `latest`. CI resolves all three on every build except PRs (FR-CI-4). |
| FR-IMG-9 | P1 | PH6 | Record the image size per release in the release notes, to set the RunPod container-disk recommendation (§8). The notes list the compressed size (the sum of the amd64 layer sizes) and the uncompressed size (the size Docker reports after a pull). The RunPod disk value derives from the uncompressed size: `ceil(GB) + 20` (D-52). |

## 2. Dockerfile content

### 2.1 Runtime stage (normative skeleton)

PH1 note (D-36): the PH1 image copies only the files that exist. The `gpu_info.sh`, `start_process.sh` and `stop_process.sh` COPY lines arrive in PH2, and `docker/scripts/gdown_driver.py` and the bundled resources in PH3.

```dockerfile
FROM nvidia/cuda:13.0.3-base-ubuntu24.04 AS runtime
ARG PYTHON_VERSION=3.12  CONTAINER_TIMEZONE=UTC  DEBIAN_FRONTEND=noninteractive
ENV PIP_PREFER_BINARY=1 PYTHONUNBUFFERED=1 CMAKE_BUILD_PARALLEL_LEVEL=8 UV_LINK_MODE=copy \
    UV_PYTHON_CACHE_DIR=/root/.cache/uv/python VIRTUAL_ENV=/opt/venv PATH="/opt/venv/bin:${PATH}"
COPY --from=uv /uv /uvx /usr/local/bin/
# apt (legacy list + tini):
#   aria2 bash build-essential ca-certificates curl ffmpeg git git-lfs libgl1 nginx wget tini
#   then: rm -rf /var/lib/apt/lists/* ; mkdir -p /notebooks/program /notebooks/ui
# cloudflared: .deb download via aria2c + dpkg -i; ARG CLOUDFLARED_VERSION=latest (latest URL, else
#   releases/download/<version>/, then a `cloudflared --version` check; FR-IMG-8)
# uv python install ${PYTHON_VERSION}; uv venv /opt/venv; symlink /usr/bin/python and python3 (legacy lines 47-53)
# nginx: docker/nginx_comfyui_conf.conf -> sites-available + sites-enabled symlink (3001 -> 8188, /ws upgrade, 1G body)
# ARG COMFYUI_REF= COMFYUI_MANAGER_REF= (empty = default branch HEAD, legacy); bind-mount docker/clone_at_ref.sh, then
#   clone_at_ref.sh <url> <dir> <ref> for ComfyUI -> /notebooks/ComfyUI and ComfyUI-Manager -> custom_nodes/ComfyUI-Manager (FR-IMG-8)
#   (the legacy third clone of vjumpkung-sd-ui-manager-backend is REMOVED)
# Python RUN: §2.2, verbatim
# COPY docker/config.ini -> ComfyUI/user/__manager__/config.ini
# COPY docker/uv_excludes.txt -> /etc/uv/excludes.txt ; ENV UV_EXCLUDE=/etc/uv/excludes.txt (uv never installs pynvml, D-63)
# COPY docker/extra_model_paths.yaml -> ComfyUI/extra_model_paths.yaml
# COPY docker/{start.sh,gpu_info.sh,start_process.sh,stop_process.sh} -> /notebooks/
# COPY docker/scripts/gdown_driver.py -> /opt/vjump-manager/scripts/
# COPY --from=rust-builder vjump-manager -> /opt/vjump-manager/bin/ (+ symlink /usr/local/bin/vjump-manager)
# COPY --from=web-builder web/dist -> /opt/vjump-manager/web/
# ENTRYPOINT / CMD (FR-IMG-6), then last, so a label change never busts a layer (FR-IMG-8):
LABEL io.github.vjumpkung.comfyui.commit="${COMFYUI_REF}" io.github.vjumpkung.comfyui-manager.commit="${COMFYUI_MANAGER_REF}" \
      io.github.vjumpkung.cloudflared.version="${CLOUDFLARED_VERSION}"
```

### 2.2 Python dependencies (verbatim from the legacy Dockerfile, lines 67–103)

One `RUN`, with the BuildKit cache mount `id=uv-cache,target=/root/.cache/uv` and the wheel bind mount, in `WORKDIR /notebooks/ComfyUI`:

```text
uv pip install comfy-cli jupyterlab jupyter-archive nbformat jupyterlab-git ipywidgets ipykernel ipython pickleshare \
    aiofiles httpx python-dotenv uvicorn rich fastapi websockets requests nvitop gdown "numpy<2.3" imageio-ffmpeg pip
uv pip install torch==2.10.0 torchvision==0.25.0 torchaudio==2.10.0 --index-url https://download.pytorch.org/whl/cu130
uv pip install -r requirements.txt
uv pip install -r custom_nodes/ComfyUI-Manager/requirements.txt
uv pip install /tmp/sageattention-2.2.0+cu130.torch210.sm80.86.89.120-cp312-cp312-linux_x86_64.whl
uv pip install https://github.com/JamePeng/llama-cpp-python/releases/download/v0.4.5-cu130-linux-20261025/llama_cpp_python-0.4.5+cu130-cp312-cp312-linux_x86_64.whl
uv pip install https://github.com/mjun0812/flash-attention-prebuild-wheels/releases/download/v0.9.0/flash_attn-2.8.3+cu130torch2.10-cp312-cp312-linux_x86_64.whl
uv pip install https://github.com/mjun0812/flash-attention-prebuild-wheels/releases/download/v0.8.2/flash_attn_3-3.0.0+cu130torch2.10gite2743ab-cp39-abi3-linux_x86_64.whl
uv pip list
```

Packages that only the old FastAPI backend needed (fastapi, uvicorn, httpx, websockets, aiofiles, python-dotenv, requests) **stay**. User notebooks and custom nodes may rely on them, and `custom_script.sh` uses `rich` (D-11). The SageAttention wheel covers SM 80/86/89/120 only *(reference: file name)*.

### 2.3 Smoke stage (CI)

`FROM ubuntu:24.04 AS smoke`, with `curl`, `git`, `aria2`, `python3`, the manager binary, the web dist, `docker/test/fake_comfy.py` (answers `GET /system_stats` on 8188) and `docker/test/smoke.sh`. There is no CUDA or torch. It exists so CI and E2E can boot the manager in seconds without a GPU (FR-CI-4). In PH1 the stage copies only `docker/test/smoke.sh`; `fake_comfy.py` arrives in PH2 (D-36).

## 3. Filesystem layout

| Path | Content |
|---|---|
| `/notebooks` | `WORKDIR`; `start.sh`, `gpu_info.sh`, `start_process.sh`, `stop_process.sh`, `comfy.log`, `backend.log`, `jupyter.log` |
| `/notebooks/ComfyUI` | ComfyUI git checkout (writable, updated by `custom_script.sh`) with `custom_nodes/ComfyUI-Manager` |
| `/notebooks/my-runpod-volume` | Persistent volume: `models/<category>/`, `output_images/`, `.vjump-manager/` (`STATE_DIR`) |
| `/opt/venv` | Python 3.12 venv (ComfyUI, Jupyter, hf, gdown) |
| `/opt/vjump-manager/{bin,web,scripts}` | Manager binary, web dist, `gdown_driver.py` |
| `/tmp/python_process.pid` | ComfyUI pid + start time (FR-BE-RUN-2) |

These paths are a **compatibility surface**. `custom_script.sh` and the remote `extra_model_paths.yaml` hard-code `/notebooks/ComfyUI` and `/notebooks/my-runpod-volume/models`, so there is no override for the volume root (D-8). `RESOURCE_PATH` and `OUTPUT_PATH` remain overridable.

## 4. Ports

| Port | Bind | Service |
|---|---|---|
| 8000 | `0.0.0.0` | Manager: UI, `/api/v1`, WS, LEG-1..4 |
| 8010 | `127.0.0.1` | Manager loopback: LEG-1..4 and `/internal/v1` (CLI); no auth, never exposed |
| 8188 | `0.0.0.0` | ComfyUI (`--listen 0.0.0.0`, default port) |
| 3001 | `0.0.0.0` | nginx → 8188 (legacy) |
| 8888 | `0.0.0.0` | JupyterLab |
| 6800 | `127.0.0.1` | aria2 JSON-RPC (secret, FR-BE-DL-3) |

## 5. Environment variables

**Legacy, same names and defaults.**

| Name | Default | Effect |
|---|---|---|
| `BRANCH_ID` | `main` | Branch in the default `CUSTOM_SCRIPT_URL` |
| `PLATFORM_ID` | `RUNPOD` (set by `start.sh`) | Informational, for scripts |
| `TORCH_FORCE_WEIGHTS_ONLY_LOAD` / `PYTORCH_ENABLE_UNSAFE_LOAD` | `0` / `1` (set by `start.sh`) | Exported for ComfyUI, as before |
| `PORT` / `HOST` | `8000` / `0.0.0.0` (fixed by `start.sh`) | Manager public listener |
| `COMFY_PORT` | `8188` | Readiness probe, links |
| `UI_TYPE` | `COMFY` (fixed) | LEG-1 `ui` |
| `COMFYUI_PATH` | `/notebooks/ComfyUI` | ComfyUI checkout |
| `RESOURCE_PATH` | `/notebooks/my-runpod-volume/models` | Models root for unmapped categories |
| `OUTPUT_PATH` | `/notebooks/my-runpod-volume/output_images/` | Outputs (zip, gallery) |
| `LOG_PATH` / `PROGRAM_LOG` | `/notebooks/backend.log` / `/notebooks/comfy.log` | Manager log / combined boot + ComfyUI log |
| `JUPYTER_LAB_PORT` | `8888` | JupyterLab port, now actually passed as `--port` |
| `CMD` | `python -u main.py --listen 0.0.0.0 --disable-auto-launch --output-directory /notebooks/my-runpod-volume/output_images/ --enable-cors-header --preview-method auto --disable-partner-nodes` | ComfyUI command line |
| `PRE_DOWNLOAD_MODEL_URL` | unset | Resource list imported at boot (FR-BE-DL-18) |
| `CIVITAI_TOKEN`, `HF_TOKEN` / `HUGGINGFACE_TOKEN` | unset | Credentials (FR-BE-SET-1) |
| `RUNPOD_POD_ID`, `RUNPOD_*` | set by RunPod | Platform detection; `RUNPOD_*` copied to `/etc/rp_environment` |
| `COMFYUI_CUSTOM_NODES_LIST`, `CUSTOM_NODES_INSTALL_TIMEOUT`, `PUBLIC_KEY`, `BUNKER` | unset | Passed through to `custom_script.sh` (not read by the manager) |
| `RESOURCE_MANAGER_API_URL` | `http://127.0.0.1:8010` (exported by `start.sh`) | Lets `custom_script.sh` use the loopback listener, so it works with auth on |

**New.**

| Name | Default | Effect |
|---|---|---|
| `CUSTOM_SCRIPT_URL` | `https://raw.githubusercontent.com/vjumpkung/vjump-runpod-notebooks-and-script/refs/heads/${BRANCH_ID}/custom_script.sh` | Boot hook; empty string skips it |
| `MODEL_PACKS_URL` | `https://raw.githubusercontent.com/vjumpkung/vjumpkung-sd-ui-manager-backend/refs/heads/main/resources/comfy_model_packs.json` | OTA pack index (FR-BE-CAT-1, D-13) |
| `MODEL_PACKS_TTL_SECS` | `600` | Catalog refresh TTL |
| `STATE_DIR` | `/notebooks/my-runpod-volume/.vjump-manager` | Manager state |
| `DOWNLOAD_CONCURRENCY` / `DOWNLOAD_AUTORESUME` | `3` / `1` | Queue settings |
| `MANAGER_AUTH_TOKEN` | unset (open) | Optional access token (FR-BE-AUTH-1) |
| `MANAGER_INTERNAL_PORT` | `8010` | Loopback listener |
| `COMFY_AUTORESTART` / `COMFY_READY_TIMEOUT_SECS` | `0` / `600` | Runtime supervisor |
| `COMFY_PUBLIC_URL` / `JUPYTER_PUBLIC_URL` | unset | Link overrides (FR-BE-SYS-4) |
| `ENABLE_CF_TUNNEL` / `CF_TUNNEL_PORTS` | `1` / `8000,8188,8888` | Quick tunnels (FR-BE-TUN-1); legacy always ran them |
| `DNS_OVERRIDE` | `1` | Write the Google DNS `resolv.conf`, as legacy did |
| `JUPYTER_TOKEN` | empty (tokenless, legacy) | Passed as `--ServerApp.token` |
| `LOG_LEVEL` | `info` | Manager log level |
| `WEB_DIST` / `IMAGE_TAG` / `GIT_COMMIT` | `/opt/vjump-manager/web` / baked / baked | Static UI root, version info |

## 6. Boot sequence: `start.sh` (FR-START)

PH1 note (D-36): until PH2 delivers the steps below, `start.sh` only runs `exec vjump-manager serve`.

| ID | Pri | Ph | Step (in order) |
|---|---|---|---|
| FR-START-1 | P0 | PH2 | Export the fixed legacy vars (§5). Redirect boot output through `tee -a "$PROGRAM_LOG"`. The logger ignores TERM and INT until the boot process releases its output pipe (D-41). |
| FR-START-2 | P0 | PH2 | `make_directory`: `mkdir -p "$RESOURCE_PATH"/{LLM,RMBG,animatediff_models,animatediff_motion_lora,audio_encoders,background_removal,blip,checkpoints,clip,clip_vision,configs,controlnet,detection,diffusers,diffusion_models,embeddings,facedetection,facerestore_models,facexlib,frame_interpolation,geometry_estimation,gligen,grounding-dino,hf_cache_dir,hypernetworks,inpaint,insightface,ipadapter,latent_upscale_models,loras,mmdets,model_patches,nsfw_detector,omnivoice,onnx,optical_flow,photomaker,pulid,reactor,rembg,reswapper,sam2,sams,style_models,text_encoders,ultralytics,unet,upscale_models,vae,vae_approx,yolo}`, plus `ckpts` (the YAML maps `checkpoints` there), `$OUTPUT_PATH` and `$STATE_DIR`. |
| FR-START-3 | P0 | PH2 | `export_env_vars` (`RUNPOD_*` → `/etc/rp_environment`, sourced from `~/.bashrc`), then `print_nvidia_gpu` (`gpu_info.sh` + the torch CUDA check). Both unchanged. |
| FR-START-4 | P0 | PH2 | `configure_dns` when `DNS_OVERRIDE=1`. Start nginx. (The legacy `update_backend` step is **removed**: the manager is in the image and no longer self-updates. Content stays OTA.) |
| FR-START-5 | P0 | PH2 | Start the manager **in a respawn loop** in the background: `( while true; do vjump-manager serve; echo "manager exited $?, restarting"; sleep 2; done ) &`. Wait until `http://127.0.0.1:8010/api/checkcuda` answers, for at most 60 s. The manager starts the cloudflared tunnels when `ENABLE_CF_TUNNEL=1` (replaces `cf_tunnel.py`). |
| FR-START-6 | P0 | PH2 | Start JupyterLab with the legacy flags, plus `--port "$JUPYTER_LAB_PORT"` and `--ServerApp.token="${JUPYTER_TOKEN:-}"`, writing its output to `/notebooks/jupyter.log` and to the boot log (container stdout and `PROGRAM_LOG`), token included (D-64). |
| FR-START-7 | P0 | PH3 | If `PRE_DOWNLOAD_MODEL_URL` is set: `vjump-manager downloads import "$PRE_DOWNLOAD_MODEL_URL"`. Failure is logged and is not fatal. |
| FR-START-8 | P0 | PH2 | If `CUSTOM_SCRIPT_URL` is not empty: `export RESOURCE_MANAGER_API_URL=http://127.0.0.1:${MANAGER_INTERNAL_PORT}`, then `curl -sSf "$CUSTOM_SCRIPT_URL" \| bash -s -- -y` (legacy form). Failure is logged, and boot continues. |
| FR-START-9 | P0 | PH2 | Start ComfyUI with `bash /notebooks/start_process.sh`, now a wrapper for `vjump-manager comfy start` (and `stop_process.sh` for `… comfy stop`). Then `wait` on the manager loop. A `trap` on TERM/INT requests `vjump-manager comfy stop`, waits up to 12 s for PID-file removal, stops the manager loop and exits 0 (D-41). |
| FR-START-10 | P0 | PH2 | `start.sh` passes `shellcheck` (CI, FR-CI-2), and every step echoes a `[start] <step>` line into `PROGRAM_LOG`. |

## 7. `custom_script.sh` compatibility contract (LEG-5)

The remote script (owner's repo, fetched at every boot) MUST keep working **unmodified**. The image guarantees:

1. `bash`, `curl`, `wget`, `git`, `apt-get` (root), `python3` → `/opt/venv` with `rich` importable, and `uv` on `PATH` with `VIRTUAL_ENV=/opt/venv`.
2. `/notebooks/ComfyUI` is a writable git checkout with `custom_nodes/ComfyUI-Manager` (`git pull --ff-only` and `uv pip install -r requirements.txt` succeed). `/notebooks/ComfyUI/extra_model_paths.yaml` is writable, and `/notebooks/my-runpod-volume/models` exists.
3. `RESOURCE_MANAGER_API_URL` answers LEG-1, LEG-2 and LEG-3 with the exact shapes in `04-contracts.md` §5, and LEG-1 is ready within 60 s of FR-START-5.
4. The script runs **before** ComfyUI starts, and its custom-node job may restart ComfyUI only when it is running (FR-BE-NODE-6). At that point it is not, so nothing is restarted.
5. Env `PUBLIC_KEY`, `BUNKER`, `COMFYUI_CUSTOM_NODES_LIST` and `CUSTOM_NODES_INSTALL_TIMEOUT` are passed through. The script's background `runpodctl`/`openssh-server` install needs outbound internet and `apt-get`.

## 8. Platform notes (documented in the README in PH6)

- **RunPod template.** Image `ghcr.io/<owner>/vjumpkung-comfyui-runpod-template:latest`. Volume mount path `/notebooks/my-runpod-volume`. HTTP ports `8000, 8188, 8888, 3001`, and TCP `22` if SSH is wanted. Container disk ≥ image size + 20 GB: **32 GB** for v1.0.0 (uncompressed image 11.36 GB, measured on the RC; each release's notes recompute it, FR-IMG-9). Secrets go in through `{{ RUNPOD_SECRET_* }}` env values.
- **VastAI.** Port mappings `-p 8000:8000 -p 8188:8188 -p 8888:8888 -p 3001:3001`, volume at `/notebooks/my-runpod-volume`. Use the launch mode that runs the image ENTRYPOINT/CMD, so `start.sh` runs *(to validate PH6)*. For launch modes that replace the entrypoint, set the on-start command to `bash /notebooks/start.sh &` *(to validate)*. **Recommend** `MANAGER_AUTH_TOKEN`, and the tunnel URL for HTTPS, because raw-IP ports are public.
