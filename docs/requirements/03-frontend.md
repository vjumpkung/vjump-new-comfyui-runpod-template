# 03 — Frontend requirements (`web/` + `crates/client`)

The UI is Rust, rendered by **GPUI through gpui-kit**, compiled to `wasm32-unknown-unknown` and served by the manager. It is one canvas inside a small DOM boot shell. ADR-0001 records the decision, which is **conditional on PH0**.

## 1. Platform, build and browsers (FR-FE-PLAT)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-PLAT-1 | P0 | PH0 | **Pins.** Candidate pins: `gpui-kit = "=0.11.0"`, which brings `gpui-pre` and `gpui-pre-web` 0.3.14 *(observed 2026-11-27: gpui-kit.com docs v0.11.0, web guide marked "Showcase only")*. Also `wasm-bindgen` and `wasm-bindgen-cli` at the **same** version as the lockfile. PH0 confirms the pins or replaces them, and decides between stable and a dated nightly toolchain. After PH0, upgrade only at a phase boundary, with a `D-n` entry. |
| FR-FE-PLAT-2 | P0 | PH0 | **Single-threaded build.** `gpui_web` is built with `default-features = false`, which turns off `multithreaded` (`wasm_thread` + SharedArrayBuffer). The page MUST work without COOP/COEP headers and without `crossOriginIsolated` (D-1). |
| FR-FE-PLAT-3 | P0 | PH0 | **Renderer.** Use `Auto`: WebGPU when `navigator.gpu` exists (secure context and a supported browser/GPU), otherwise WebGL2. The query `?renderer=webgl\|webgpu` forces one, for diagnostics. **WebGL2 is the required baseline everywhere**, because VastAI over plain HTTP never gets WebGPU. |
| FR-FE-PLAT-4 | P0 | PH1 | **Build.** `cargo xtask build-web [--release]` runs: `cargo build --target wasm32-unknown-unknown` in `web/` → `wasm-bindgen --target web` → `wasm-opt -Oz` → content-hashed file names → `.br` + `.gz` precompression → `web/dist/`. Node is not used. A size report fails the build above the PH0 budget (FR-FE-PERF-1). |
| FR-FE-PLAT-5 | P0 | PH1 | **Entry point.** A `#[wasm_bindgen(start)]` (or exported `run`) function initializes the web platform, registers the same-origin assets, loads fonts, applies the theme and opens the single window with a gpui-kit `Root`. The `ApplicationHandle` stays alive in thread-local storage *(reference: gpui-kit web guide)*. |
| FR-FE-PLAT-6 | P0 | PH0 | **No third-party requests at runtime.** Fonts, icons and images come from our own origin. gpui-kit's default asset endpoint (its published site) MUST be replaced. |

**Browser support matrix (normative).** Stable channel, current version and the one before it.

| Browser | Windows 10/11 | macOS 14+ | Ubuntu 24.04 | Expected renderer *(observed 2026-10-02, gpuweb wiki)* |
|---|---|---|---|---|
| Chrome | MUST | SHOULD¹ | MUST | WebGPU on Windows and macOS (113+), and on Linux with Intel Gen12+ (144+) or NVIDIA on Wayland (147+). Otherwise, and on any plain-HTTP origin, WebGL2. |
| Firefox | MUST | SHOULD¹ | MUST | WebGPU on Windows (141+) and macOS on Apple Silicon (145+/147+). Linux and Intel Macs: WebGL2 (WebGPU is Nightly-only there). Plain HTTP: WebGL2. |
| Safari, Edge, mobile | SHOULD (best effort) | | | Not gated. Mobile is view-only at P2, because gpui-kit's web build disables text entry on touch-only devices *(reference)*. |

"MUST" means every PH0/PH6 matrix cell passes on both the HTTPS (RunPod/cloudflared) and the plain-HTTP (non-loopback LAN IP) origin. ¹ macOS is tested only if the owner provides a macOS device; it becomes MUST once one is available. Note: `localhost` and `127.0.0.1` count as **secure** contexts, so plain-HTTP tests must use a LAN IP.

## 2. Boot shell (FR-FE-BOOT)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-BOOT-1 | P0 | PH1 | `index.html` is plain DOM in DESIGN.md colours. It shows a loading state until the first GPUI frame, then hides. It has a `<noscript>` message. |
| FR-FE-BOOT-2 | P0 | PH1 | **Failure panels** (DOM) with distinct messages for: no WebGL2, wasm download or compile failure, GPU init failure after start (graphics init is asynchronous *(reference)*) and server unreachable. Each panel has plain links to ComfyUI, JupyterLab and `/safe` (computed as in FR-BE-SYS-4, rule 4). |
| FR-FE-BOOT-3 | P0 | PH5 | When auth is on and there is no session, the server redirects to `/login` (FR-BE-AUTH-3) before the wasm loads. |

## 3. App shell and navigation (FR-FE-SHELL)

Layout follows DESIGN.md §Layout and §Navigation. It **replaces** the portable app's sidebar.

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-SHELL-1 | P0 | PH2 | **Header.** 64 px tall, sticky, page colour at about 95 % opacity (GPUI has no backdrop blur, D-17), with a bottom Hairline. Left: wordmark "Resource Manager". Right: nav links, a short vertical hairline, the runtime status chip with Start/Stop/Restart (portable TopBar pattern), and the theme toggle (40 px outlined circle). |
| FR-FE-SHELL-2 | P0 | PH2 | **Pages:** Overview, ComfyUI, Models, Custom nodes, Outputs, Settings. On desktop the active link is semibold with the **yellow marker**. Below 768 px a second header row spreads the links as pill tabs, and the active tab fills yellow with ink text. There is no hamburger menu. |
| FR-FE-SHELL-3 | P0 | PH2 | **Content column** at most 64rem, with 20 px gutters (32 px from 640 px up). Section gaps follow DESIGN.md spacing. |
| FR-FE-SHELL-4 | P0 | PH2 | **Feedback.** Toasts (gpui-kit Notification) for action results. Dialogs (gpui-kit Dialog via `Root`) for confirmation, token-required and name conflicts. Each list has its own empty, loading and error state. There is never an endless spinner: every failed load shows an error and a Retry button (fixes legacy). |
| FR-FE-SHELL-5 | P0 | PH2 | **Connection banner.** While the WS is reconnecting, a callout says so. After reconnecting, the stores resync silently. |
| FR-FE-SHELL-6 | P1 | PH5 | **Hash routes** (`#/models`, `#/nodes`, …): the page survives a reload and can be linked. |

## 4. Screens

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-OVW-1 | P0 | PH2 | **Overview.** Panel cards for **System** (GPU names, VRAM bar, driver, CUDA, torch version and `cuda_available`, platform, pod id), **Storage** (volume and root free space) and **Services** (Open ComfyUI, Open JupyterLab, tunnel URLs, each as a pill control). With no CUDA, a callout says "No CUDA detected — recreate the pod" (legacy dialog, now inline and non-blocking). When the platform is VastAI and auth is off, a callout warns that the manager is reachable by anyone (FR-BE-AUTH-3). |
| FR-FE-RUN-1 | P0 | PH2 | **ComfyUI page.** Lifecycle chip, Start/Stop/Restart (stop and restart ask for confirmation), and the crash reason with its last lines when `Crashed`. `External` explains that the manager did not start this process. |
| FR-FE-RUN-2 | P0 | PH2 | **Log viewer.** Virtualized list in the Code Slate style (dark in both themes), Geist Mono 13 px, line height 1.7. Applies `replace_last`. A follow-tail toggle is on by default and pauses when the user scrolls up. Buttons for Download log (FR-BE-LOG-5) and Clear view (client-side only). Handles 10,000 lines at ≥ 50 fps while scrolling. |
| FR-FE-RUN-3 | P1 | PH5 | Log search and filter (substring, case-insensitive), with match navigation. |
| FR-FE-MOD-1 | P0 | PH3 | **Models → Packs.** Categories in file order, each a section with pack checkboxes, plus filter chips to jump between categories. Expanding a pack loads its preview (FR-BE-CAT-7): items with category and name, each deselectable. "Download selected" queues the packs minus the deselected items, then clears the selection (fixes legacy stale checkmarks). A Catalog source line (remote / cache / bundled, age) has a Refresh control. |
| FR-FE-MOD-2 | P0 | PH3 | **Models → Custom URL.** URL, optional name and a searchable category select (the list comes from the server, common categories first). A provider hint appears as the user types (CivitAI / Hugging Face / Google Drive / Direct / plain HTTP warning). Example URLs are shown as text (no external images). The server result `created`, `duplicate`, `already_downloaded` or `retrying` is shown verbatim in a toast (fixes legacy: the result was ignored). |
| FR-FE-MOD-3 | P0 | PH3 | **Models → Queue.** A table (cyan header) with name, category, provider, status chip, and a progress bar showing bytes, speed and ETA ("estimated" when flagged). Row actions: pause, resume, cancel, retry, remove. Resume on hf/gdown jobs warns "restarts from 0 %". The volume's free space is shown above the table. |
| FR-FE-MOD-4 | P0 | PH3 | **Import/Export.** Import a resource-list JSON file (browser file picker, FR-FE-CAP-2) or a URL. Export downloads the history as `export-download-list-<ISO>.json` (legacy name). |
| FR-FE-MOD-5 | P0 | PH3 | **Token-required dialog** on `token.required`: provider, reason, a link to the token page (`civitai.com/user/account`, `huggingface.co/settings/tokens`), a password input, and Save & retry. After saving it retries the failed job automatically (fixes legacy: the user had to start again by hand). Prompts queue one per provider. |
| FR-FE-MOD-6 | P0 | PH3 | **Name-conflict dialog** (409): Overwrite, Keep both or Skip. |
| FR-FE-MOD-7 | P1 | PH5 | **Models → Library.** Files per category, with size and date, delete (confirm) and rename. |
| FR-FE-NOD-1 | P0 | PH4 | **Custom nodes → Install.** A multi-line field accepts pasted git URLs, one per line. Each line is validated (https, ≥ 2 path segments, no credentials, ≤ 100, no duplicates). A pending table with per-row remove. A warning callout: "Installing runs the repository's code on this machine." The Install button shows `Installing x/y…`. |
| FR-FE-NOD-2 | P0 | PH4 | **Live progress.** Per-row status chip, dependency method and message. Collapsible logs (≤ 200 lines) in a code block. The job result toast is success, warning (partial) or error, and shows "ComfyUI restarted" when `restarted`. |
| FR-FE-NOD-3 | P0 | PH4 | **Job history** table (time, items, status), persisted server-side, so the legacy "cleared on restart" note no longer applies. |
| FR-FE-NOD-4 | P1 | PH5 | **Installed** tab: enable/disable toggle, update, uninstall (confirm), and git commit and dirty flag; then offer "Restart ComfyUI". |
| FR-FE-OUT-1 | P0 | PH5 | **Outputs.** "Download all outputs (.zip)" through a browser download of the server URL (no Blob). |
| FR-FE-OUT-2 | P1 | PH5 | **Gallery.** Grid of thumbnails, preview dialog (image; video and audio through a DOM overlay if GPUI cannot play them, *to validate*), download, delete (confirm). |
| FR-FE-SET-1 | P0 | PH3 | **Credentials.** CivitAI and Hugging Face rows, each with a status pill (`Not set` / `From env` / `Set this session`), a password input, Save and Clear. Values are never shown or read back. |
| FR-FE-SET-2 | P0 | PH2 | **Appearance.** Theme: System / Light / Dark, defaulting to System through `prefers-color-scheme` and stored in `localStorage` (wrapped in try/catch). Switching disables transitions for one frame (DESIGN.md §Motion). |
| FR-FE-SET-3 | P1 | PH5 | **Language** selector (English / Thai). It ships together with the Thai catalog (FR-FE-I18N-2); until then the UI is English only. The choice is stored in `localStorage`. |
| FR-FE-SET-4 | P0 | PH2 | **About.** Manager version and commit, image tag, ComfyUI commit, browser renderer (WebGPU/WebGL2) and secure-context status. Also the legacy header/footer links as plain text links: Report a problem (Facebook), Donate (Ko-fi), and the Thai tutorial on vjump.dev. |
| FR-FE-SET-5 | P0 | PH5 | **Access.** Shows whether auth is on, and offers Log out. |

## 5. Design system mapping (FR-FE-DS)

DESIGN.md is normative. GPUI has no CSS engine, so the theme is a Rust struct generated from the DESIGN.md frontmatter.

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-DS-1 | P0 | PH1 | **Tokens.** Every colour key maps to a field in `web/src/shared/theme` for both themes: the unsuffixed key is light, `-dark` is dark, and keys without `-dark` (`ink`) are constant. Values that are not plain hex are **precomputed** to sRGB hex at build time: `destructive` `oklch()` and `note-bg` `color-mix()`. Tokens with a gpui-kit counterpart (background, foreground, card, popover, primary, secondary, accent, muted, border, input, ring, destructive) are mapped into its theme. The rest (`brand-*`, `marker-*`, `pink-ink`, `note-bg`, `code-*`) live in an app `Palette`. |
| FR-FE-DS-2 | P0 | PH1 | **Typography** per DESIGN.md §Typography. `clamp()` sizes are computed from the viewport width with the same formula. Fonts: Plus Jakarta Sans (Latin), Kanit (Thai, limited to `U+02D7, U+0303, U+0331, U+0E01-0E5B, U+200C-200D, U+25CC`) and Geist Mono. They are served same-origin in a format the GPUI text system accepts (TTF/OTF, *to validate PH0*), and registered before the first window. Kanit's weight remap (300–600 registered as 400–700) is applied only if PH0 screenshots show it matches Jakarta (DESIGN.md says to compare first). |
| FR-FE-DS-3 | P0 | PH2 | **Components.** Pill buttons 40 px tall with 16 px padding (default: Note Card fill + Control Outline border; hover: Muted Wash). Icon buttons are 40 px circles. Filter chips invert when active. Category tags fill with a highlighter and ink text (light has a 1px ink border). Panel cards have a Hairline border, radius 14 px, padding 24 px and **no shadow**. Tables have a cyan header, vertical dividers and 50 % Muted zebra rows. Code blocks use Code Slate. Callouts use `note-bg`. The focus ring is 2px `ring` with a 2px offset. Radii follow the DESIGN.md scale. Lucide line icons at 18 px. |
| FR-FE-DS-4 | P0 | PH2 | **Marker highlight** as a custom element. Light: a quad behind the lower 0.42 em at 88 %. Dark: a 0.14 em underline with 0.16 em offset. It wraps per line. Use it **only** for the active nav link (yellow) and page section headings (cyan, the H2 role). There is no hero, so the swipe animation is not used (D-18). |
| FR-FE-DS-5 | P0 | PH2 | **Rules kept:** the Ink on Pastel, Pens Are Not Pencils, Flat Paper, Pill and Sheet, and One Family rules. Contrast pairs come only from DESIGN.md. A new token or pattern needs a DESIGN.md update first. |
| FR-FE-DS-6 | P0 | PH2 | **Motion.** Colour transitions at 150 ms. `prefers-reduced-motion` (read through `matchMedia`) disables every non-essential animation. |

## 6. i18n (FR-FE-I18N)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-I18N-1 | P0 | PH2 | All UI strings come from a key catalog in `crates/client` (English complete). Server error codes map to keys. Numbers, bytes and durations are formatted in the client. |
| FR-FE-I18N-2 | P1 | PH5 | **Thai (`th`)**, gated on the PH0 Thai test. If GPUI does not break lines inside Thai words, `xtask` inserts U+200B at word boundaries in the Thai catalog at build time (ICU4X segmenter). Combining marks must position correctly. Key names follow the portable app's `translations.json` where the meaning matches *(reference)*. |

## 7. Client architecture (FR-FE-CLI) and browser capabilities (FR-FE-CAP)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-CLI-1 | P0 | PH1 | `crates/client` defines an `ApiGateway` trait (typed REST calls returning contract DTOs or a `ClientError` code) and an `EventStream` trait (WS). Adapters in `web` use gloo-net (fetch + WebSocket), with raw web-sys as the fallback (D-16). Views never call HTTP directly. |
| FR-FE-CLI-2 | P0 | PH2 | **Stores.** One per feature (runtime, logs, downloads, catalog, nodes, system, settings). Each is a GPUI `Entity` in `web` wrapping a pure reducer from `client`: a snapshot from REST, then WS events applied in `seq` order. A `resync` event or a gap in `seq` triggers a refetch of the snapshot. |
| FR-FE-CLI-3 | P0 | PH2 | **Reconnect.** Exponential backoff 300 ms → 10 s with ±20 % jitter, unbounded, reset after 30 s connected (fixes legacy fixed 300 ms). While the tab is hidden, polling pauses and the WS stays open. |
| FR-FE-CAP-1 | P0 | PH0 | **Open URL** in a new tab from a click. If `window.open` is blocked because GPUI handles the click outside the browser's user-activation window *(to validate PH0)*, use the fallback: a transparent DOM `<a target="_blank">` positioned over the control. |
| FR-FE-CAP-2 | P0 | PH0 | **File pick** with a hidden `<input type="file" accept=".json">`. **File download** with an `<a download>` to a server URL. Same activation caveat and fallback as FR-FE-CAP-1. |
| FR-FE-CAP-3 | P0 | PH0 | **Clipboard.** `navigator.clipboard` in a secure context. Otherwise a hidden-textarea `execCommand('copy')`. If that fails too, a DOM dialog with selectable text. |
| FR-FE-CAP-4 | P0 | PH1 | **Media queries** `prefers-color-scheme` and `prefers-reduced-motion`, plus visibility changes, through web-sys behind a `BrowserEnv` seam. |

## 8. Performance and accessibility

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-PERF-1 | P0 | PH0 | **Budgets,** set from PH0 measurements and enforced by `build-web` from PH1. Initial targets: total brotli transfer ≤ 6 MiB including fonts; first frame ≤ 5 s on a 50 Mbps link through the RunPod proxy; idle CPU < 5 % of one core; ≥ 50 fps scrolling 5,000 rows. |
| FR-FE-A11Y-1 | P0 | PH2 | **Keyboard.** Every action is reachable with the keyboard. Tab order follows the visual order, and focus is always visible. Escape closes dialogs. |
| FR-FE-A11Y-2 | P0 | PH6 | **Accessibility statement** in the README: the canvas UI has no screen-reader semantics and no text selection. `/safe` (FR-BE-SAFE-1) and Download log are the alternatives. |

## 9. Testing (frontend)

- `client`: host unit tests for reducers, resync, the backoff schedule and formatting (coverage ≥ 80 %).
- `web` views: gpui-kit headless tests on the native host if the view code compiles natively, with browser adapters behind traits *(to validate PH0)*.
- E2E (FR-CI-6): Playwright on Chromium and Firefox with software WebGL. Feature `e2e` exposes `window.__vjm_test` (element bounds by test id, current page, store snapshots) so tests can click canvas controls. The bridge is never compiled into release builds.
- Agent browser checks (D-30): the agent SHOULD check the Chrome cells of the PH0/PH6 browser matrix on its own machine with the chrome-devtools MCP server in `.mcp.json`. Its tools *(observed 2026-11-27)* cover third-party requests and COOP/COEP headers (`list_network_requests`, `get_network_request`), console errors (`list_console_messages`), screenshots (`take_screenshot`) and load and jank traces (`performance_start_trace`). It drives Chrome only, clicks page-snapshot elements rather than canvas coordinates, and has network presets only up to Fast 4G. So Firefox, Chrome on other machines, clicks on GPUI canvas controls, Thai IME composition and the 50 Mbps cold load (PH0 criterion 6) are checked without it. It is not a CI gate: FR-CI-6 (Playwright) stays the automated E2E.
