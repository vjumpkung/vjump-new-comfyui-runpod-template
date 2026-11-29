# ADR-0001: Browser UI in Rust with GPUI (gpui-kit) compiled to WebAssembly

- Status: **Superseded** by ADR-0003 on 2026-11-29. Never decided: PH0 was dropped (D-34).
- Date: 2026-11-27
- Requirements: `03-frontend.md` §1, D-1, D-19, D-29

## Context

- The owner mandates **Rust + GPUI on the web, compiled to wasm**, running in Chrome and Firefox. The UI is served from inside a RunPod or VastAI container, and there is no standalone app.
- The owner's portable desktop app rejected both native GPUI and Rust→wasm UIs on 2026-10-15 (portable `docs/adr/0001-ui-technology.md`). That brief demanded a system webview and React reuse. **This project's brief is different**: it is browser-only and asks for GPUI explicitly. This ADR supersedes that decision for this repository only.
- Evidence *(observed 2026-11-27)*:
  - Zed merged a basic `wasm32-unknown-unknown` platform for GPUI on 2026-02-26 (PR #50228). It renders through wgpu with WebGPU or WebGL2, takes keyboard and IME input through a hidden textarea, and enables threads by default.
  - gpui-kit's web guide (docs v0.11.0) calls web support **"Showcase only — not validated as a mature distribution path for full applications"**. It also documents: a single canvas and window; embedded or fetched fonts; asset loading from a configurable endpoint; no DOM accessibility.
  - WebGPU is not available over plain HTTP, which is how VastAI is reached. Firefox on Linux ships WebGPU only in Nightly. WebGL2 is therefore the baseline.
  - Thai shaping and line breaking on GPUI web are undocumented.

## Options

| | Option | For | Against |
|---|---|---|---|
| **A** | **GPUI via gpui-kit, wasm, single-threaded, WebGL2 baseline** | Owner mandate; one language; gpui-kit components (DataTable, Dialog, VirtualList); DESIGN.md is achievable | Immature web target; canvas means no a11y and no text selection; Thai unverified; bundle size |
| B | Leptos (Rust→wasm, real DOM) | Still Rust and wasm; DOM accessibility; text selection; CSS can express DESIGN.md directly | Not GPUI; fewer ready-made data components |
| C | Reuse the React frontend | Mature; the portable app has DESIGN.md components already | Not Rust; contradicts the mandate |

## Decision (proposed)

Option **A**, conditional on every PH0 exit criterion passing. If PH0 fails, the agent reports `BLOCKED` with measurements and recommends **B**, and the owner chooses.

## Consequences

- The UI architecture keeps business logic out of the views (`crates/client`), so a switch to B after PH0 would replace only `web/`.
- Mitigations are part of the requirements: DOM boot shell and error panels, `/safe` page, Download log, DOM fallbacks for opening URLs, files and the clipboard, and same-origin fonts and icons.
- Version churn: exact pins, and upgrades only at phase boundaries.

## PH0 result (fill in at the gate)

- Pins: gpui-kit `…`, gpui-pre / gpui-pre-web `…`, wasm-bindgen `…`, toolchain `…`
- Matrix: n/N cells passed (attach the table)
- Budgets: brotli payload `…` MiB, first frame `…` s at 50 Mbps, idle CPU `…` %
- Thai: shaping `pass/fail`, wrapping `native / needs U+200B`
- Decision: **Accepted / Rejected** on `<date>` by the owner
