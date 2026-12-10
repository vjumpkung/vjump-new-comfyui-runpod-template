# 00 — Overview

| | |
|---|---|
| Project | `vjumpkung-comfyui-runpod-template` |
| Status | Requirements v1.1 (2026-11-29). The current phase and each phase's status live in `08-phases.md` §1. PH0 was dropped (D-34). |
| Language | Rust (server), TypeScript (browser UI). Bash and small Python helpers inside the image. |
| Targets | Docker image, `linux/amd64`, NVIDIA GPUs, **CUDA 13 only**. Runs on RunPod and VastAI. |

## 1. Purpose

A cloud GPU image that boots ComfyUI together with a **Resource Manager**: a Rust web app for downloading models, installing custom nodes, watching logs, controlling ComfyUI and collecting outputs. It replaces three legacy projects (§6) with one repository, one Rust server binary and one React + TypeScript web UI.

## 2. Goals

1. **Parity first.** Every feature of the legacy backend and frontend still works. The legacy endpoints that external scripts call keep their exact shapes (`04-contracts.md` §5).
2. **Better downloads.** Byte progress, speed and ETA, pause, cancel and retry, and a history that survives restarts.
3. **Over-the-air content.** The model-pack index comes from a URL set by `MODEL_PACKS_URL`. Custom-node lists and `custom_script.sh` stay remote as before. A new pack or node list needs no image rebuild.
4. **Shared contracts.** The Rust server (axum) and the React + TypeScript UI share typed contracts: the TypeScript types are generated from the Rust DTOs (D-33).
5. **Clean Architecture + DDD.** Layered crates with an enforced dependency rule (`01-architecture.md`).
6. **The vjump.dev design system** (`/DESIGN.md`) in light and dark, for mixed Thai and Latin text.
7. **Automated image.** CI builds the image and pushes it to ghcr (`06-ci-cd.md`).

## 3. Non-goals

- A standalone or desktop app. The UI only runs in a browser that talks to the container.
- CUDA 12.x or older, ROCm, CPU-only images, `arm64`.
- Forge, InvokeAI and Z-Image variants (legacy `UI_TYPE` values). This image is ComfyUI only, and `UI_TYPE` is fixed to `COMFY`.
- The portable app's environment setup wizard, Python and venv management, pip-package UI and OS keyring.
- Multi-user accounts or roles. Access control is at most one shared token (`FR-BE-AUTH`).
- Running the manager outside the container in production. A Windows dev host only builds and runs host tests (`NFR-MAINT-6`).

## 4. Deployment targets

| Platform | How users reach the container | Browser context | Notes |
|---|---|---|---|
| RunPod | `https://<pod-id>-<port>.proxy.runpod.net` (Cloudflare proxy) | Secure (HTTPS) | Proxy has a ~100 s idle timeout *(reference)*, so long requests stream and the WebSocket pings (FR-BE-WS-3). |
| VastAI | `http://<public-ip>:<mapped-port>` (raw IP) | **Not secure** | No secure context: no SharedArrayBuffer (FR-FE-PLAT-2), no `navigator.clipboard` (FR-FE-CAP-3). |
| Either, with a tunnel | `https://<random>.trycloudflare.com` (FR-BE-TUN) | Secure | The only way to get HTTPS (a secure context) on VastAI. |

## 5. System context

```
Browser (Chrome / Firefox)
   │  HTTPS (RunPod proxy, cloudflared)  or  HTTP (VastAI raw IP)
   ▼
┌──────────────────────── container (tini → start.sh) ────────────────────────┐
│ :8000  vjump-manager   REST /api/v1, WS /api/v1/ws, legacy /api/*, web UI   │
│ :8010  vjump-manager   loopback only: legacy + CLI control, never public    │
│ :8188  ComfyUI         launched and supervised by vjump-manager             │
│ :3001  nginx           → :8188 (legacy port, kept)                          │
│ :8888  JupyterLab                                                           │
│ :6800  aria2c RPC      loopback only, secret, owned by vjump-manager        │
│ cloudflared            optional quick tunnels for 8000 / 8188 / 8888        │
│ /notebooks/my-runpod-volume   models, outputs, manager state (volume)       │
└─────────────────────────────────────────────────────────────────────────────┘
```

## 6. Document map

| Doc | Owns |
|---|---|
| `01-architecture.md` | Bounded contexts, crates, dependency rule, coordination, errors, testing strategy |
| `02-backend.md` | `FR-BE-*`: server behaviour |
| `03-frontend.md` | `FR-FE-*`: React web UI, browser matrix, design-system mapping |
| `04-contracts.md` | REST and WebSocket catalog, legacy contracts `LEG-*`, JSON schemas, state files |
| `05-container.md` | `FR-IMG-*`, `FR-START-*`: Dockerfile, layout, ports, env vars, `start.sh`, `custom_script.sh` compatibility |
| `06-ci-cd.md` | `FR-CI-*`: workflows, tags, caches, smoke and E2E tests |
| `07-nfr.md` | `NFR-*`: security, performance, reliability, observability, UX, maintainability, compatibility |
| `08-phases.md` | Phases PH0–PH7, exit criteria, **approval gate**, report template, phase status |
| `09-traceability.md` | Legacy parity matrix, decision log `D-*`, items to validate, sources |
| `../adr/` | ADR-0003 (UI technology; supersedes ADR-0001), ADR-0002 (architecture) |
| `/DESIGN.md` | Visual design system (normative for every UI decision) |

## 7. Conventions

- **Keywords.** MUST = mandatory for the requirement's priority, SHOULD = expected unless a recorded reason says otherwise, MAY = optional.
- **Priority** (the `Pri` column). **P0** = parity and release 1, **P1** = release 1 improvement, **P2** = later.
- **Phase** (the `Ph` column). `PH0`–`PH6` (`08-phases.md`). Priorities and phases are different things: never write "P0" for a phase.
- **IDs.** `FR-BE-<CTX>-n`, `FR-FE-<AREA>-n`, `FR-IMG-n`, `FR-START-n`, `FR-CI-n`, `NFR-<CAT>-n`, `LEG-n` (frozen legacy contracts), `D-n` (decisions). IDs never get reused; a dropped requirement keeps its row marked *Dropped (D-n)*.
- **Fact labels.** *(observed 2026-11-27)* = checked against a live source on that date. *(reference)* = taken from a legacy project in §8. *(to validate)* = expected to hold, but must be proven in the phase that names it before anything depends on it.
- **Paths** are Linux paths inside the container unless they begin with a drive letter.

## 8. Reference sources (read-only)

Agents may read these to port behaviour. They must never modify them.

| Reference | Local path | Use |
|---|---|---|
| Legacy image | `D:\vjump\vjump-comfyui-runpod` | `Dockerfile`, `start.sh`, `start_process.sh`, `stop_process.sh`, `src/*` (nginx, `config.ini`, `extra_model_paths.yaml`, SageAttention wheel) |
| Legacy backend (FastAPI) | `D:\vjump\vjumpkung-sd-ui-manager-backend` | `api.py`, `worker/download.py`, `worker/install_custom_node.py`, `resources/comfy_model_packs.json` |
| Legacy frontend (Next.js) | `D:\vjump\vjump-resource-manager-frontend` | Screens, UX copy, model-type list (`src/lib/mockvalue.ts`) |
| Portable desktop app | `D:\vjump\vjump-comfyui-portable-with-resource-manager` | Rust Clean Architecture patterns, download engines (`crates/infrastructure/src/models/acquisition/*`), `gdown_driver.py`, GUI structure, i18n keys, React UI (`ui/src`: DESIGN.md shadcn components, feature layering) |
| Remote boot script | `https://github.com/vjumpkung/vjump-runpod-notebooks-and-script` (`custom_script.sh`, `resource_list/*.json`, `extra_model_paths.yaml`) | Compatibility contract (`05-container.md` §7) |

These requirements are **self-contained**. Reference files are porting aids, not specifications. Where a reference conflicts with a requirement, the requirement wins.

## 9. Glossary

| Term | Meaning |
|---|---|
| Manager | The `vjump-manager` binary: HTTP server, supervisor and CLI. |
| Pack index | JSON object of categories → packs (`04-contracts.md` §6.1), loaded from `MODEL_PACKS_URL`. |
| Resource list | JSON array of `{name, url, type}`, one pack's files. It is also the import/export format. |
| Category | A model type such as `checkpoints`, `loras` or `unet`. It maps to a folder through `extra_model_paths.yaml` (FR-BE-DL-9). |
| Job | A download job or a custom-node install job, each with its own state machine. |
| Volume | `/notebooks/my-runpod-volume`, the persistent mount. |
| `STATE_DIR` | Manager state on the volume, by default `/notebooks/my-runpod-volume/.vjump-manager`. |
| LEG contract | An HTTP contract that external scripts depend on. It is frozen (`04-contracts.md` §5). |
| Secure context | A browser context served over HTTPS or from `localhost`. SharedArrayBuffer and the async clipboard need one. |
