# vjumpkung-comfyui-runpod-template

A CUDA 13 ComfyUI image for **RunPod** and **VastAI**, with a Rust **Resource Manager**. In your browser you can download models (CivitAI, Hugging Face, Google Drive, direct URLs) with live progress, install custom nodes, watch logs, start and stop ComfyUI, and collect outputs.

## Image and tags

Image: `ghcr.io/vjumpkung/vjumpkung-comfyui-runpod-template` (`linux/amd64`, CUDA 13 only).

| Tag | Published when |
|---|---|
| `latest`, `X.Y.Z`, `X.Y`, `cu130` | A stable release `vX.Y.Z` is tagged |
| `edge`, `sha-<7>` | Every push to `main` |

The image labels `io.github.vjumpkung.comfyui.commit`, `io.github.vjumpkung.comfyui-manager.commit` and `io.github.vjumpkung.cloudflared.version` name the bundled upstream versions. Each GitHub release lists the image digest, the compressed and uncompressed sizes, and those versions.

## RunPod template

| Field | Value |
|---|---|
| Container image | `ghcr.io/vjumpkung/vjumpkung-comfyui-runpod-template:latest` (use `:edge` for the newest `main` build) |
| Container disk | **32 GB** (the image is 11.36 GB, plus 20 GB) |
| Volume mount path | `/notebooks/my-runpod-volume` |
| HTTP ports | `8000`, `8188`, `8888`, `3001` |
| TCP ports | `22`, only if you want SSH |
| Environment variables | Put secrets in RunPod secrets and reference them as `{{ RUNPOD_SECRET_<name> }}`, for example `CIVITAI_TOKEN`, `HF_TOKEN` and `MANAGER_AUTH_TOKEN` |

Open the manager at `https://<pod-id>-8000.proxy.runpod.net`.

## VastAI

- **Ports:** `-p 8000:8000 -p 8188:8188 -p 8888:8888 -p 3001:3001`.
- **Volume:** `/notebooks/my-runpod-volume`.
- **Launch mode:** use the mode that runs the image ENTRYPOINT and CMD (Docker entrypoint mode), so `start.sh` runs.
- **Fallback:** for modes that replace the entrypoint, set the on-start command to `bash /notebooks/start.sh &`.

The launch mode and the fallback have not been validated on a real instance yet. They are being confirmed in release acceptance.

VastAI ports are public on the raw IP, and plain HTTP is not a secure context, so the clipboard and similar browser features are limited. Set `MANAGER_AUTH_TOKEN`, and use the HTTPS tunnel URL (Cloudflare quick tunnel) instead of the raw IP.

## Ports

| Port | Bind | Service |
|---|---|---|
| 8000 | public | Resource Manager (UI and API) |
| 8188 | public | ComfyUI |
| 3001 | public | nginx, forwards to ComfyUI on 8188 |
| 8888 | public | JupyterLab |
| 8010 | loopback only | Manager internal listener (no auth), never expose it |
| 6800 | loopback only | aria2 JSON-RPC (secret), never expose it |

## Environment variables

### Common settings

| Name | Default | Effect |
|---|---|---|
| `CIVITAI_TOKEN`, `HF_TOKEN` / `HUGGINGFACE_TOKEN` | unset | Credentials for CivitAI and Hugging Face downloads |
| `MANAGER_AUTH_TOKEN` | unset (open) | Optional access token for the manager (port 8000) |
| `JUPYTER_TOKEN` | empty (tokenless, legacy) | Passed as `--ServerApp.token` |
| `ENABLE_CF_TUNNEL` / `CF_TUNNEL_PORTS` | `1` / `8000,8188,8888` | Quick tunnels; legacy always ran them |
| `PRE_DOWNLOAD_MODEL_URL` | unset | Resource list imported at boot |
| `CUSTOM_SCRIPT_URL` | `https://raw.githubusercontent.com/vjumpkung/vjump-runpod-notebooks-and-script/refs/heads/${BRANCH_ID}/custom_script.sh` | Boot hook; an empty string skips it |
| `BRANCH_ID` | `main` | Branch in the default `CUSTOM_SCRIPT_URL` |
| `COMFY_AUTORESTART` / `COMFY_READY_TIMEOUT_SECS` | `0` / `600` | Runtime supervisor |
| `DOWNLOAD_CONCURRENCY` / `DOWNLOAD_AUTORESUME` | `3` / `1` | Download queue settings |
| `CMD` | `python -u main.py --listen 0.0.0.0 --disable-auto-launch --output-directory /notebooks/my-runpod-volume/output_images/ --enable-cors-header --preview-method auto --disable-partner-nodes` | ComfyUI command line |
| `LOG_LEVEL` | `info` | Manager log level |
| `COMFYUI_CUSTOM_NODES_LIST`, `CUSTOM_NODES_INSTALL_TIMEOUT`, `PUBLIC_KEY`, `BUNKER` | unset | Passed through to `custom_script.sh` (not read by the manager) |

### Paths and advanced

| Name | Default | Effect |
|---|---|---|
| `COMFY_PORT` | `8188` | Readiness probe, links |
| `COMFYUI_PATH` | `/notebooks/ComfyUI` | ComfyUI checkout |
| `RESOURCE_PATH` | `/notebooks/my-runpod-volume/models` | Models root for unmapped categories |
| `OUTPUT_PATH` | `/notebooks/my-runpod-volume/output_images/` | Outputs (zip, gallery) |
| `LOG_PATH` / `PROGRAM_LOG` | `/notebooks/backend.log` / `/notebooks/comfy.log` | Manager log / combined boot and ComfyUI log |
| `JUPYTER_LAB_PORT` | `8888` | JupyterLab port, passed as `--port` |
| `MODEL_PACKS_URL` | `https://raw.githubusercontent.com/vjumpkung/vjumpkung-sd-ui-manager-backend/refs/heads/main/resources/comfy_model_packs.json` | Over-the-air model pack index |
| `MODEL_PACKS_TTL_SECS` | `600` | Catalog refresh TTL |
| `STATE_DIR` | `/notebooks/my-runpod-volume/.vjump-manager` | Manager state |
| `MANAGER_INTERNAL_PORT` | `8010` | Loopback listener |
| `COMFY_PUBLIC_URL` / `JUPYTER_PUBLIC_URL` | unset | Link overrides |
| `DNS_OVERRIDE` | `1` | Write the Google DNS `resolv.conf`, as legacy did |

### Set by `start.sh` or the platform (do not set)

| Name | Value | Effect |
|---|---|---|
| `PLATFORM_ID` | `RUNPOD` (set by `start.sh`) | Informational, for scripts |
| `TORCH_FORCE_WEIGHTS_ONLY_LOAD` / `PYTORCH_ENABLE_UNSAFE_LOAD` | `0` / `1` (set by `start.sh`) | Exported for ComfyUI, as before |
| `PORT` / `HOST` | `8000` / `0.0.0.0` (fixed by `start.sh`) | Manager public listener |
| `UI_TYPE` | `COMFY` (fixed) | Reported as `ui` by `/api/checkcuda` |
| `RESOURCE_MANAGER_API_URL` | `http://127.0.0.1:8010` (exported by `start.sh`) | Lets `custom_script.sh` use the loopback listener, so it works with auth on |
| `RUNPOD_POD_ID`, `RUNPOD_*` | set by RunPod | Platform detection; `RUNPOD_*` is copied to `/etc/rp_environment` |
| `WEB_DIST` / `IMAGE_TAG` / `GIT_COMMIT` | `/opt/vjump-manager/web` / baked / baked | Static UI root and version info, baked at build |

VastAI sets `PUBLIC_IPADDR`, `VAST_TCP_PORT_<n>` and `VAST_CONTAINERLABEL` / `CONTAINER_ID`. The manager reads them to build service links. These names are being confirmed on a real instance in release acceptance.

## Security notes

- **JupyterLab has no token by default** (legacy). Anyone who reaches port 8888 or its tunnel gets a root shell. Set `JUPYTER_TOKEN`. Jupyter's login URL, token included, is printed in the container log (D-64), so anyone who can read that log can log in.
- **Quick tunnels are public URLs**, and they are on by default for ports 8000, 8188 and 8888 (`ENABLE_CF_TUNNEL=1`, `CF_TUNNEL_PORTS`). Narrow them with `CF_TUNNEL_PORTS=8000`, or turn them off with `ENABLE_CF_TUNNEL=0`.
- **VastAI ports are public** on the raw IP.
- **The manager is open unless `MANAGER_AUTH_TOKEN` is set.** The token protects only the manager (port 8000). ComfyUI (8188, 3001) and JupyterLab have no manager auth. RunPod proxy URLs are reachable by anyone who knows them.
- ComfyUI-Manager ships with `security_level = weak` and allows git and pip installs (`docker/config.ini`, legacy).
- Installing a custom node runs its code as root. That code can read every secret in the container, including tokens.
- Logout clears the browser session only. Rotate `MANAGER_AUTH_TOKEN` to invalidate every session.
- Never put real tokens in screenshots or shared logs. The manager redacts known tokens in its logs.

## Connect an MCP client

The manager serves an [MCP](https://modelcontextprotocol.io) endpoint at `/mcp` on port 8000. An AI client can use it to inspect nodes and models, queue a workflow, fetch the result and download models on your pod. With Claude Code:

```bash
# RunPod (HTTPS proxy)
claude mcp add --transport http comfy https://<pod-id>-8000.proxy.runpod.net/mcp --header "Authorization: Bearer <token>"

# VastAI (the mapped port 8000 on the raw IP, or the port 8000 tunnel URL)
claude mcp add --transport http comfy http://<PUBLIC_IPADDR>:<mapped 8000 port>/mcp --header "Authorization: Bearer <token>"
```

`<token>` is your `MANAGER_AUTH_TOKEN`. To keep the token out of a committed file, put it in an environment variable and use `.mcp.json`:

```json
{
  "mcpServers": {
    "comfy": {
      "type": "http",
      "url": "https://<pod-id>-8000.proxy.runpod.net/mcp",
      "headers": { "Authorization": "Bearer ${MANAGER_AUTH_TOKEN}" }
    }
  }
}
```

Tools: `get_status`, `list_node_types`, `get_node_info`, `list_models`, `queue_prompt`, `get_job`, `get_output`, `upload_image`, `interrupt`, `free_memory`, `download_model`, `list_downloads`.

- **Set `MANAGER_AUTH_TOKEN`.** Without it, `/mcp` is open to anyone who can reach port 8000.
- The token travels in a request header, so prefer an HTTPS URL (the RunPod proxy or a tunnel) over a raw IP.
- Wrong tokens count against the same limit as the login: 10 failures per minute per IP. On RunPod every client shares one IP, so a misconfigured MCP client can block browser logins for a minute.
- The tools cannot start or stop ComfyUI or install custom nodes. ComfyUI itself (8188, 3001) stays unauthenticated.

## GPU support

Any NVIDIA GPU whose driver supports CUDA 13. Check that `nvidia-smi` reports CUDA 13.x.

The image uses PyTorch 2.10 cu130. Its kernels cover: `sm_75, sm_80, sm_86, sm_90, sm_100, sm_120 (and compute_120 PTX)`.

The bundled SageAttention wheel covers SM 80, 86, 89 and 120 only. On other architectures (for example SM 90), ComfyUI runs without it. Do not add `--use-sage-attention` to `CMD` there. This is documented, not fixed.

The GPU probe uses the `pynvml` module from `nvidia-ml-py`. The deprecated `pynvml` package would replace that module, so the image tells uv never to install it (`UV_EXCLUDE`), and a custom node that asks for `pynvml` gets `nvidia-ml-py` instead. To install the old package anyway, run `env -u UV_EXCLUDE uv pip install pynvml`.

## Accessibility statement

What works:

- Full keyboard navigation, with a skip link to the main content and a visible focus indicator.
- Semantic HTML, with labelled navigation and controls.
- Selectable text.
- `prefers-reduced-motion` is respected.
- The page language follows the chosen locale (English or Thai).
- `/safe` is a server-rendered page that works without JavaScript: status, links, Start, Stop and Restart, the outputs zip and the log download. The main UI's no-JavaScript message links to it.
- Download log saves the whole program log (redacted, without colour codes), beyond the terminal's 10,000-line scrollback.

Known gaps:

- The log terminal (xterm.js) scrollback is not exposed to screen readers. Use Download log or `/safe` instead.
- `/login` and `/safe` are English only.
- No audit with a screen reader has been done.
- ComfyUI and JupyterLab are third-party UIs and are outside this statement.

## Development

Work follows the phased plan in `docs/requirements/`, which is the source of truth. Rules for coding agents, including the phase approval gate, are in [`AGENTS.md`](AGENTS.md). The single check command is `cargo xtask check`. The server is Rust (axum, tokio) and the UI is React, Vite and TypeScript, styled by [`DESIGN.md`](DESIGN.md). The image succeeds `vjump-comfyui-runpod`, `vjumpkung-sd-ui-manager-backend` and `vjump-resource-manager-frontend`.

| Doc | Content |
|---|---|
| [`AGENTS.md`](AGENTS.md) | Rules for coding agents, including the **phase approval gate** |
| [`docs/requirements/00-overview.md`](docs/requirements/00-overview.md) | Purpose, goals, targets, conventions |
| [`01-architecture.md`](docs/requirements/01-architecture.md) | DDD contexts, Clean Architecture crates, dependency rule |
| [`02-backend.md`](docs/requirements/02-backend.md) | Server requirements |
| [`03-frontend.md`](docs/requirements/03-frontend.md) | React web UI, browser matrix, design mapping |
| [`04-contracts.md`](docs/requirements/04-contracts.md) | REST, WebSocket, legacy contracts, JSON schemas |
| [`05-container.md`](docs/requirements/05-container.md) | Dockerfile, ports, env vars, `start.sh` |
| [`06-ci-cd.md`](docs/requirements/06-ci-cd.md) | Workflows, tags, smoke and E2E tests |
| [`07-nfr.md`](docs/requirements/07-nfr.md) | Security, performance, reliability, compatibility |
| [`08-phases.md`](docs/requirements/08-phases.md) | Phases PH0–PH7, exit criteria, report template |
| [`09-traceability.md`](docs/requirements/09-traceability.md) | Legacy parity, decisions, open items, sources |
| [`docs/adr/`](docs/adr/) | Architecture decision records |
