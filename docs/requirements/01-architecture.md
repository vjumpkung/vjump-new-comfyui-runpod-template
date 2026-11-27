# 01 — Architecture (normative)

This is the Rust adaptation of Clean Architecture and DDD that the owner already approved for the portable app *(reference: portable `docs/adr/0002-clean-architecture-ddd.md`)*, extended with a browser client. The rationale is in `../adr/0002-architecture.md`.

## 1. Principles

- Dependencies point inward: **domain ← application ← infrastructure / presentation**.
- Use cases are concrete structs with `async fn execute(&self, input) -> Result<Output, Error>`. There is no `InputPort` or presenter trait per use case.
- Traits (ports) exist only where dependency inversion is needed: repositories, providers, processes, filesystem, clock, event sink and gateway.
- Domain and application code never see serde, Tokio, axum, reqwest, GPUI or the filesystem.
- Composition (choosing the concrete adapters) happens in exactly two places: `crates/server` (`main`) and `web` (the wasm entry point).

## 2. Bounded contexts

Each context is a module inside each layer crate, and exposes a small facade. A context gets its own crate only when build time or independent change justifies it.

| Context | Aggregates and key types (domain) | Owns |
|---|---|---|
| `platform` | `GpuInfo`, `CudaInfo`, `TorchProbe`, `Platform` (`RunPod{pod_id}` / `Vast{public_ip, port_map}` / `Local`), `ServiceLink`, `DiskUsage` | FR-BE-SYS |
| `tunnels` | `Tunnel` (`port`, `state`, `public_url`) | FR-BE-TUN |
| `comfy_runtime` | `Runtime` (aggregate). `Lifecycle`: `Stopped → Starting → Running → Stopping`, plus `Crashed` and `External`. `LaunchCommand`, `ProcessIdentity` (`pid` + start time) | FR-BE-RUN |
| `logs` | `LogLine` (`seq`, `ts_ms`, `text`, `replace_last`), `LogCursor`, ring-buffer policy | FR-BE-LOG |
| `catalog` | `PackIndex` (ordered categories → `Pack{id,name,url}`), `ResourceList`, `ResourceItem{name,url,category}`, `CatalogSource` (`Remote` / `Cache` / `Bundled`) | FR-BE-CAT |
| `acquisition` | `DownloadJob` (aggregate, state machine in FR-BE-DL-4), `SourceRef` (`CivitAi` / `HuggingFace` / `GoogleDrive` / `Direct`), `ProviderIdentity`, `ExpectedHash`, `DownloadFailure` codes | FR-BE-DL |
| `library` | `ModelFile` (category, relative path, size, mtime) | FR-BE-LIB (P1) |
| `custom_nodes` | `NodeInstallJob` (aggregate) with `NodeInstallItem`s, `RepoUrl` (validated: https, no credentials), `DependencyMethod`, `ProtectedPackages`; `InstalledNode` (P1) | FR-BE-NODE |
| `outputs` | `OutputLocation` (relative path under `OUTPUT_PATH`), `MediaKind` | FR-BE-OUT |
| `settings` | `CredentialKind` (`CivitAi`, `HuggingFace`), `CredentialPresence` (`Unset` / `FromEnv` / `Runtime`). Token **values** never enter domain or application types. | FR-BE-SET |
| `access` | `AccessPolicy` (`Open` / `TokenRequired`), `Session` | FR-BE-AUTH |
| `shared` (kernel) | `SafeName`, `RelativePath`, `Sha256`, `ByteSize`, `JobId`, `Category` (validated name, **not** a closed enum), `Timestamp` | — |

## 3. Repository layout

```
Cargo.toml                 workspace: crates/*, xtask   (resolver 3, edition 2024)
rust-toolchain.toml        pinned stable (portable app uses 1.99.0; re-check in PH1)
crates/
  domain/                  entities, value objects, transitions     deps: thiserror
  application/             use cases, port traits, orchestration     deps: domain, thiserror, async-trait, futures-core
  infrastructure/          adapters: aria2 RPC, hf / gdown / git / uv / python / cloudflared subprocesses,
                           reqwest (rustls), NVML (+ nvidia-smi fallback), JSON file stores, fs, YAML
  contracts/               serde DTOs for REST + WS + LEG; wasm-compatible   deps: serde, serde_json
  server/                  axum + tower-http; controllers, presenters, WS hub, LEG adapters, static web,
                           CLI (serve | comfy … | downloads import …); composition root; bin `vjump-manager`
  client/                  browser-side application layer: gateway port, feature stores, view models,
                           reconnect policy, i18n catalog; host-testable   deps: contracts, thiserror, futures
web/                       SEPARATE cargo workspace (own Cargo.lock + rust-toolchain.toml)
  Cargo.toml               crate `vjump-web` (cdylib): GPUI views + browser adapters + wasm entry point
  src/app | src/features/<context> | src/shared/{ui,theme,platform}
  static/                  index.html boot shell, fonts, icons
xtask/                     cargo xtask: check | arch | build-web | dist
docker/                    start.sh, gpu_info.sh, start_process.sh, stop_process.sh, nginx conf,
                           config.ini, extra_model_paths.yaml, scripts/gdown_driver.py, wheels/
resources/                 comfy_model_packs.json (bundled fallback snapshot)
e2e/                       browser E2E (Playwright; the only Node code in the repo)
spikes/                    PH0 throwaway spike (deleted or archived at the PH0 gate)
Dockerfile                 repo root (FR-IMG)
```

`web/` is its own workspace for two reasons. Its toolchain or features may differ (gpui-kit's web build may need nightly, decided in PH0). And `cargo clippy --workspace` on the host would otherwise try to build GPUI natively for crates that only make sense in a browser.

## 4. Dependency rule

Allowed workspace edges. **Every other edge is forbidden.**

```
application    → domain
infrastructure → application, domain
server         → application, infrastructure, domain, contracts
client         → contracts
vjump-web      → client, contracts          (never domain, application or infrastructure)
```

| Layer | MAY contain | MUST NOT contain |
|---|---|---|
| domain | Pure rules, validated constructors, state transitions, context errors | serde, Tokio, I/O, clock or env access |
| application | Use cases, plain input/output structs, port traits (`Send + Sync`, async-trait), port error enums, maintenance gate | serde derives, axum, reqwest or Tokio types |
| infrastructure | Provider and persistence DTOs, subprocesses, Tokio scheduling, containment checks, adapter→port error translation | axum types, contract DTOs |
| contracts | Plain serde structs and enums, stable wire names, `#[serde(rename_all = "snake_case")]` | Logic, I/O, domain types |
| server | Controllers, presenters (domain/application → contracts), auth middleware, WS hub, static files, composition | Business rules; filesystem access outside adapters |
| client | Gateway and event-stream traits, stores and reducers, view-model derivation, retry/reconnect policy, i18n lookup | GPUI, web-sys, gloo; domain rules (the server is the validation authority) |
| vjump-web | GPUI views, theme, browser adapters (gloo-net fetch/WebSocket, file pick/download, open URL, clipboard, `matchMedia`), wasm entry | Business rules; direct HTTP calls from views (views go through `client` stores) |

## 5. Cross-context coordination

- **Maintenance gate.** A single application-level async lock serializes ComfyUI start, stop and restart, and custom-node install jobs.
  - Acquire it **before** reading process state.
  - A node job that restarts ComfyUI at its end does so **while it still holds** the gate, so there is no re-entry.
  - Downloads, catalog refresh, log tailing and outputs zipping are **not** gated.
- **Awaited orchestration over events.** Required effects run in sequence inside the use case, for example "node job finished → restart ComfyUI if it is running". The event hub (`EventSink` port) only notifies the UI.
- **Clock and ids** come from ports (`Clock`, `IdGenerator`), so tests are deterministic.

## 6. Errors and redaction

- Each layer owns `thiserror` enums. Domain errors map to application errors, which map to contract error codes in the server presenter.
- Error codes are stable `snake_case` strings (`04-contracts.md` §1). Messages are human-readable English. The UI translates the **code**, never the message.
- **Redaction (MUST).** Tokens, signed URLs, `token=` query values, URL userinfo and `Authorization` headers never appear in logs, errors, WS events, persisted state or process argv. A single `Redactor` in infrastructure is applied at every sink (tracing layer, error presenter, job persistence).

## 7. Runtime and persistence

- Tokio multi-thread runtime in the server. Blocking work (hashing, zip, directory scans) runs in `spawn_blocking`.
- Subprocesses are built through one `CommandSpec` builder with an allow-listed environment. Secrets are passed only through the child's environment, never in argv. Each child gets its own process group so the whole tree can be killed.
- **Persistence.** JSON documents behind repository ports, in `STATE_DIR`. Writes are atomic: temp file in the same directory, `fsync`, then `rename`. Each document has a top-level `"version"` for migrations. There is no SQLite: the state is small (D-3), and file locking on network volumes is a risk.
- State written by a newer manager version is never downgraded. An unknown future version is moved aside to `*.bak-<ts>` and the manager starts empty, with a warning.

## 8. Enforcement

| Check | Tool | Fails when |
|---|---|---|
| Dependency edges | `cargo xtask arch` (reads `cargo metadata` for both workspaces, including build and target-specific deps) | A forbidden edge exists, or `domain` / `application` / `contracts` / `client` gain a dependency outside their allow-lists (§3) |
| Lint | `cargo clippy --all-targets --locked -- -D warnings` (both workspaces; web with `--target wasm32-unknown-unknown`) | Any warning |
| Format | `cargo fmt --all -- --check` | Diff |
| Coverage | `cargo llvm-cov` | Line coverage below: domain 90 %, application 80 %, client 80 % |
| Contracts | JSON snapshot tests in `contracts` for every DTO and every LEG shape | Wire shape changes without a snapshot update |

`cargo xtask check` runs everything above plus all tests. It is the single command agents run (AGENTS.md).

## 9. Testing strategy

| Level | Scope | Examples |
|---|---|---|
| Domain unit | Pure | Job transitions, lifecycle transitions, `SafeName`, `RepoUrl`, category validation, filename rules |
| Application | Use cases with fake ports | Start-vs-node-job race on the gate, dedupe, retry and backoff, finalization after a crash, token-required flow |
| Infrastructure integration | Temp dirs, local HTTP fixtures, a real `aria2c`/`git` when present (`#[ignore]` unless `VJ_REAL_TOOLS=1`) | Redirects strip auth, Range resume, atomic writes, pid adoption, log truncation, YAML category map |
| Server / contract | axum `tower::ServiceExt` tests | LEG shapes and status codes, auth cookie, error envelope, traversal-safe static files, **replay of `custom_script.sh`'s exact call sequence** (FR-CI-5) |
| Client | Host unit tests | Reducers apply WS events in order, resync after reconnect, backoff schedule, view-model formatting (bytes, ETA) |
| Web views | gpui-kit headless tests on the native host **if the views compile natively** *(to validate PH0)*; otherwise covered by E2E | Navigation, dialogs, empty/error states |
| E2E | Playwright (Chromium + Firefox) against the smoke image, test bridge feature `e2e` | Boot, navigate all pages, add a fixture download, install a fixture node |
| Agent browser checks | chrome-devtools MCP (`.mcp.json`) in Chrome on the agent's machine, run by the agent; not a CI gate (D-30) | Chrome cells of the PH0/PH6 browser matrix: third-party requests, COOP/COEP headers, console errors, screenshots, traces |
| Acceptance | Real RunPod and VastAI pods (PH6, run by the user) | `08-phases.md` PH6 |
