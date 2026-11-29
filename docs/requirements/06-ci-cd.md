# 06 — CI/CD (`.github/workflows/`)

Workflows replace the legacy four (Docker Hub plus ghcr) with ghcr only. The only credential used is `GITHUB_TOKEN`.

## 1. Workflows

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-CI-1 | P0 | PH1 | **`ci.yml`** runs on `push` (all branches) and `pull_request`, with `permissions: contents: read` and `concurrency: ci-${{ github.ref }}` (cancel in progress). Its jobs are FR-CI-2, FR-CI-3 and, from PH4, FR-CI-5. |
| FR-CI-2 | P0 | PH1 | **`rust` job** (ubuntu-24.04). Uses the toolchain from `rust-toolchain.toml` and a `Swatinem/rust-cache`-style cache. Sets up pinned Node and pnpm and runs `cargo xtask check` (D-39). The command runs fmt, Clippy with `-D warnings`, locked workspace tests, architecture checks, coverage gates of domain 90 % and application 80 %, ShellCheck and the web checks. The test run exports TS contracts into an empty directory and checks their paths and contents against the repository (D-33). |
| FR-CI-3 | P0 | PH1 | **`web` job.** Sets up Node from `web/.node-version` (`actions/setup-node`) and pnpm from `packageManager` (`pnpm/action-setup`), runs `pnpm install --frozen-lockfile`, then ESLint, Prettier `--check`, `tsc -b`, Vitest with the 80 % coverage gate and `pnpm build`. The build enforces the size budget (FR-FE-PERF-1). Uploads `web/dist` as an artifact. |
| FR-CI-4 | P0 | PH1 | **`docker.yml`** runs on `push` to `main`, tags `v*`, `pull_request` (build only) and `workflow_dispatch`. Permissions: `contents: read`, `packages: write`, `attestations: write`, `id-token: write`. Steps, in order: (1) free disk space (remove dotnet, android, ghc, the hosted toolcache, and `docker system prune -af`); (2) `docker/setup-buildx-action`; (3) `docker/login-action` to `ghcr.io` with `GITHUB_TOKEN` (not on PRs); (4) build target **`smoke`** and run `docker/test/smoke.sh` (FR-CI-7); (5) build and push target **`runtime`** with tags from `docker/metadata-action` (FR-CI-8), build args `IMAGE_TAG` and `GIT_COMMIT`, and cache `type=registry,ref=ghcr.io/<owner>/<repo>:buildcache,mode=max`; (6) `actions/attest-build-provenance` with `push-to-registry: true`. A PR runs only steps 1, 2 and 4. |
| FR-CI-5 | P0 | PH4 | **Legacy replay test** (in the `rust` job). A server integration test performs **exactly** the HTTP calls `custom_script.sh` makes (wait on LEG-1, POST LEG-2, poll LEG-3 until a final status), and checks every field the script validates (`04-contracts.md` §5). It also runs the script's own embedded Python validator (extracted into `docker/test/custom_script_validator.py`) against the responses. |
| FR-CI-6 | P1 | PH5 | **`e2e` job** (from PH5, required from PH6). Starts the smoke image with `fake_comfy.py` and fixture HTTP servers. Runs Playwright on Chromium and Firefox headless. Scenarios: boot without any third-party request, visit every page, start/stop runtime (fake), queue a fixture download and see it complete, install a fixture git repo node, switch theme. Screenshots are uploaded on failure. |
| FR-CI-7 | P0 | PH1 | **Smoke script** `docker/test/smoke.sh`. It boots the manager in the smoke image and asserts: `/api/v1/health` 200; `/` returns `index.html`; the hashed JS entry asset has `Content-Type: text/javascript` and serves `Content-Encoding: br` when requested; `/api/checkcuda` is 200 with all six LEG-1 keys (`cuda:false` is fine); `/../etc/passwd` and `/%2e%2e/etc/passwd` return 404; port 8010 is not reachable from outside the container. From PH2, it also runs runtime start → `running` → stop against `fake_comfy.py`. |
| FR-CI-8 | P0 | PH1 | **Tags.** `main` → `edge` and `sha-<7>`. `vX.Y.Z` → `X.Y.Z`, `X.Y`, `latest` and `cu130`. No other tags; no Docker Hub (D-10). |
| FR-CI-9 | P1 | PH6 | Pin third-party actions by commit SHA (as the legacy ghcr workflow did), and add Dependabot for `github-actions`, `cargo` and `npm` (`/web`). Add `cargo deny check` (advisories, licenses, sources) to the `rust` job. |
| FR-CI-10 | P1 | PH6 | **Release.** Pushing tag `vX.Y.Z` (done by the user) builds the image and creates a draft GitHub release, whose notes list the requirement IDs delivered, the image digest and size, and the resolved ComfyUI commit. |

## 2. Constraints

- Every job has `timeout-minutes` (rust 30, web 30, docker 120, e2e 30).
- Heavy Docker layers come first (FR-IMG-4) and use the registry cache, so a code-only change rebuilds only the last layers. The GitHub Actions cache is not used for Docker layers (its 10 GB limit evicts the Python layer, D-10).
- CI must not need a GPU. GPU-dependent checks run only in PH6 acceptance, on pods the user starts.
- Nothing in CI pushes to `main` or creates tags. Only users push.
