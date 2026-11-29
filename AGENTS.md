# AGENTS.md — vjumpkung-comfyui-runpod-template

A CUDA 13 ComfyUI image for RunPod and VastAI with a Rust Resource Manager: an axum server, and a React + Vite + TypeScript UI. The specs live in `docs/requirements/` and are the source of truth.

## 1. Phase gate — STOP AND WAIT (highest-priority rule)

Work proceeds **one phase at a time** (PH1 → PH6; PH0 was dropped, D-34). The current phase is the one marked *Current* in `docs/requirements/08-phases.md` §1.

1. Work **only** on the current phase. Do not start, scaffold, research or "get ahead on" a later phase.
2. When every exit criterion of the phase passes, **STOP**:
   - post the phase report (template below),
   - set the phase status to `Awaiting approval`,
   - **end your turn**.
3. Do **not** continue until the user explicitly approves in a new message (e.g. "approved, start PH3"). Silence, questions or partial feedback are not approval.
4. Requested changes keep you in the same phase. Fix them and re-report.
5. If you are blocked (a criterion you cannot meet, a user-only decision, or a contradiction between docs), stop early and report with status `BLOCKED`.
6. After approval, mark the phase `Approved` with the date, mark the next one `Current — not started`, and begin it.

### Phase report template (≤ 40 lines, no code, no diffs, no full logs)

```markdown
## PHn report — <name>: DONE | BLOCKED
**Exit criteria:** n/N passed  (list only failed or waived ones, with reasons)
**Evidence:** `cargo xtask check` → <last line>; CI run <sha/url>; browser matrix <n/N> (PH1, PH6)
**Delivered:** FR-…, NFR-… (IDs only)
**Deviations:** D-n <one line> — docs updated: <file §>
**Commits:** <hash> <type(area): summary>
**Risks (≤ 5):** <one line each>
**Decisions needed:** 1. <question> — recommend <X>, default if no answer: <Y>
Awaiting approval to start PH(n+1).
```

## 2. Token efficiency

- **Read order:** `08-phases.md` (your phase's section) → the requirement IDs it lists, in their part docs → only the sections those IDs cite. Do not read whole docs "for context".
- Look up requirements by ID (`rg "FR-BE-DL-9" docs/`). Do not re-read files that are already in your context.
- The reference repos listed in `docs/requirements/00-overview.md` §8 are **read-only porting aids**. Open only the files a requirement cites.
- No speculative work: no features, abstractions, configurability or refactors that the current phase's IDs don't require.
- Keep the user-facing text short. Between gates, report only blockers. At a gate, the report template is the whole message.

## 3. Specs and deviations

- `docs/requirements/` and `DESIGN.md` are normative. If code and docs disagree, the docs win until the user approves a change.
- Any deviation is written into the affected doc and logged as a new `D-n` row in `09-traceability.md` §2 **in the same change** (an ADR if it changes architecture). Never deviate silently.
- **Frozen:** the LEG contracts (`04-contracts.md` §5), the paths and env names in `05-container.md` §3 and §5, and the Python dependency list (`05-container.md` §2.2). Changing any of them needs the user's explicit approval.
- Facts labelled *(to validate)* must be proven in the phase that names them before code depends on them.

## 4. Architecture rules (summary of `01-architecture.md`)

- Allowed edges: `application→domain`; `infrastructure→application,domain`; `server→application,infrastructure,domain,contracts`. Everything else is forbidden, and `cargo xtask arch` enforces it.
- `domain` depends only on `thiserror`. `domain` and `application` have no serde, Tokio, axum, reqwest or I/O.
- Use cases are structs with `execute()`. Ports are traits only where inversion is needed. Adapters are wired only in `server` (`main`) and in `web/src/app/main.tsx`.
- Views never call `fetch` or `WebSocket`. They use TanStack Query hooks and Zustand stores; only `web/src/shared/api/` touches the network. ESLint enforces the import boundaries (`01-architecture.md` §4).
- The server is Linux-only (`cfg(unix)` where needed). `web/` is a pnpm package (Node from `web/.node-version`, pnpm from `packageManager`), not a cargo crate. Use pnpm only.

## 5. Commands

- **One check command:** `cargo xtask check` (fmt, clippy `-D warnings`, tests, arch, contract-type drift and coverage gates; in `web/`: ESLint, Prettier, `tsc`, Vitest with coverage and the Vite build). Run it before calling any task done. It must exit 0. Run a single command only to debug a failure; that never replaces a full run.
- Build the UI: `cargo xtask build-web`. TS contract types regenerate during `cargo test -p contracts`; commit them with the contract change. Image: `docker build --target runtime .` (smoke: `--target smoke`).
- On the Windows dev host, Linux-only checks may be skipped locally. CI and Docker are authoritative.

## 6. Git

- Commit **only when the user asks**, or when the user has approved a phase plan that includes committing. Push **only when the user asks**: a push to `main` builds and publishes the image.
- Split commits by area (use the `commit-by-area` skill), in this order: `build` (root manifests, lockfiles, toolchains, including `web/package.json`, `web/pnpm-lock.yaml` and `web/.node-version`) → `domain` → `application` → `infrastructure` → `contracts` → `server` → `web` → `docker` → `scripts`/`xtask` → `ci` (`.github/`) → `docs` → a version bump last.
- Messages: `type(area): summary`, e.g. `feat(server): stream outputs zip`. `docs:`, `ci:` and `build:` take no scope.
- Never commit secrets: `.env*`, tokens, `.claude/settings.local.json`. Never commit `target/`, `dist/` or `node_modules/`.

## 7. Safety

- **Never touch the owner's working ComfyUI install** (its location is in the owner's private instructions). Never read, list, launch, modify or delete it, and never point tests, scripts or builds at it. Use temp dirs and containers.
- Never run anything that costs money or acts externally without the user's explicit request: starting RunPod or VastAI pods, pushing images or tags, publishing releases, posting to GitHub.
- Never put real tokens in tests, fixtures, logs or docs. Use the canary token from the tests (NFR-SEC-1).
- Tests use fixtures and local servers. Network tests are `#[ignore]` unless `VJ_REAL_TOOLS=1`.

## 8. Definition of done (per task)

- The requirement IDs are implemented, with tests at the right level (`01-architecture.md` §9).
- `cargo xtask check` passes, and LSP diagnostics are clean for the changed files.
- The docs are updated for any deviation, and the task is cited by its requirement IDs.
