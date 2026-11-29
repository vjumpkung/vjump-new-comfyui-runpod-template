# vjumpkung-comfyui-runpod-template

A CUDA 13 ComfyUI image for **RunPod** and **VastAI**, with a Rust **Resource Manager**. In your browser you can download models (CivitAI, Hugging Face, Google Drive, direct URLs) with live progress, install custom nodes, watch logs, start and stop ComfyUI, and collect outputs.

It succeeds `vjump-comfyui-runpod`, `vjumpkung-sd-ui-manager-backend` and `vjump-resource-manager-frontend`.

> **Status:** requirements v1.1 (2026-11-29). Implementation starts at PH1 (Foundations); PH0 was dropped (D-34).

## Stack

- **Server:** Rust, axum, tokio. It supervises ComfyUI, aria2, the hf CLI, gdown, git, uv and cloudflared.
- **UI:** React + Vite + TypeScript: TanStack Query, Zustand, a raw WebSocket, and shadcn/ui (Base UI) with Tailwind v4, styled by [`DESIGN.md`](DESIGN.md).
- **Image:** `nvidia/cuda:13.0.3-base-ubuntu24.04`, Python 3.12, torch 2.10 cu130, built by GitHub Actions and pushed to `ghcr.io`.

## Documentation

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
| [`08-phases.md`](docs/requirements/08-phases.md) | Phases PH0–PH6, exit criteria, report template |
| [`09-traceability.md`](docs/requirements/09-traceability.md) | Legacy parity, decisions, open items, sources |
| [`docs/adr/`](docs/adr/) | Architecture decision records |

## Ports (planned)

| Port | Service |
|---|---|
| 8000 | Resource Manager (UI + API) |
| 8188 | ComfyUI |
| 3001 | nginx → ComfyUI |
| 8888 | JupyterLab |
