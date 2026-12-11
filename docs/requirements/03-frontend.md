# 03 — Frontend requirements (`web/`)

The UI is a React + TypeScript single-page app built with Vite and served by the manager as static files. ADR-0003 records the decision (D-31). Server state lives in TanStack Query, client state in Zustand, realtime events arrive on one raw browser WebSocket, and components come from shadcn/ui (Base UI, Tailwind v4) styled by DESIGN.md.

## 1. Platform, build and browsers (FR-FE-PLAT)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-PLAT-1 | P0 | PH1 | **Pins.** Exact versions (no `^`/`~`) in `web/package.json` for React, Vite, TypeScript, TanStack Query, xterm.js (D-50), Zustand, Tailwind and the shadcn-generated dependencies (Base UI); `web/pnpm-lock.yaml` committed. Node pinned in `web/.node-version`, pnpm in `packageManager`. Versions are chosen in PH1 from the current stable releases. After PH1, upgrade only at a phase boundary, with a `D-n` entry. |
| FR-FE-PLAT-2 | P0 | PH1 | **No cross-origin isolation.** The UI MUST work without COOP/COEP headers, `crossOriginIsolated` and SharedArrayBuffer, which plain-HTTP VastAI can never provide. |
| FR-FE-PLAT-3 | P0 | PH0 | **Dropped (D-31).** Was: renderer selection (WebGPU/WebGL2) for the GPUI canvas. A DOM UI has no renderer choice. |
| FR-FE-PLAT-4 | P0 | PH1 | **Build.** `cargo xtask build-web` runs `pnpm --dir web install --frozen-lockfile` and `pnpm --dir web build` (`tsc -b && vite build`, content-hashed assets under `web/dist/assets/`). Then `web/scripts/postbuild.mjs` (Node built-ins only) writes `.br` + `.gz` next to each text asset. `pnpm dev` runs the Vite dev server with a proxy for `/api` (HTTP and WS) to `http://127.0.0.1:8000`. A size report fails the build above the budget (FR-FE-PERF-1). |
| FR-FE-PLAT-5 | P0 | PH1 | **Entry point.** `web/src/app/main.tsx` is the composition root: it creates the QueryClient, opens the WebSocket connection, applies the theme and renders the app shell into `#root`, replacing the loading markup. The WebSocket is opened from PH2, when `/api/v1/ws` exists (D-37). |
| FR-FE-PLAT-6 | P0 | PH1 | **No third-party requests at runtime.** Fonts, icons and images come from our own origin (fonts bundled from `@fontsource` packages, emitted as files, never `data:` URIs). |

**Browser support matrix (normative).** Stable channel, current version and the one before it.

| Browser | Windows 10/11 | macOS 14+ | Ubuntu 24.04 |
|---|---|---|---|
| Chrome | MUST | SHOULD¹ | MUST |
| Firefox | MUST | SHOULD¹ | MUST |
| Safari, Edge, mobile | SHOULD (best effort). Not gated. | | |

"MUST" means every PH1/PH6 matrix cell passes on both the HTTPS (RunPod/cloudflared) and the plain-HTTP (non-loopback LAN IP) origin. The matrix grid is {Chrome, Firefox} × {Windows 10/11, Ubuntu 24.04} × {`http://<LAN-IP>:8000`, HTTPS through a cloudflared quick tunnel}. ¹ macOS is tested only if the owner provides a macOS device; it becomes MUST once one is available. Note: `localhost` and `127.0.0.1` count as **secure** contexts, so plain-HTTP tests must use a LAN IP.

## 2. Boot shell (FR-FE-BOOT)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-BOOT-1 | P0 | PH1 | `index.html` is plain DOM in DESIGN.md colours. It shows a loading state inside `#root` until the app mounts and replaces it. It has a `<noscript>` message. |
| FR-FE-BOOT-2 | P0 | PH1 | **Failure panels** (DOM, shown by `public/boot.js`) with distinct messages for: the bundle failed to download or parse, the app did not start (mount timeout), and the server is unreachable. Each panel has plain links to ComfyUI, JupyterLab and `/safe` (computed as in FR-BE-SYS-4, rule 4). |
| FR-FE-BOOT-3 | P0 | PH5 | When auth is on and there is no session, the server redirects to `/login` (FR-BE-AUTH-3) before the bundle loads. |

## 3. App shell and navigation (FR-FE-SHELL)

Layout follows DESIGN.md §Layout and §Navigation. It **replaces** the portable app's sidebar.

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-SHELL-1 | P0 | PH2 | **Header.** 64 px tall, sticky, translucent page colour (80 %) with a 12 px backdrop blur (DESIGN.md §Navigation, D-35), with a bottom Hairline. Left: wordmark "Resource Manager". Right: nav links, a short vertical hairline, the runtime status chip with Start/Stop/Restart, the Open ComfyUI shortcut and the theme toggle. The shortcut opens in a new tab once the runtime is `Running` and its URL is available. It uses the configured service URL (FR-BE-SYS-4). On VastAI that is the absolute ComfyUI link (`http://{PUBLIC_IPADDR}:{VAST_TCP_PORT_8188}` or `COMFY_PUBLIC_URL`). Only when that link is `same_host` does it fall back to the active ComfyUI-port cloudflared tunnel, and it never uses a `same_host` link there (D-56, D-59). |
| FR-FE-SHELL-2 | P0 | PH2 | **Pages:** Overview, ComfyUI, Models, Custom nodes, Outputs, Settings. On desktop the active link is semibold with the **yellow marker**. Below 1024 px a second header row spreads the links as pill tabs and scrolls horizontally when needed. The active tab fills yellow with ink text. There is no hamburger menu (D-54). |
| FR-FE-SHELL-3 | P0 | PH2 | **Content column** at most 64rem, with 20 px gutters (32 px from 640 px up). Section gaps follow DESIGN.md spacing. |
| FR-FE-SHELL-4 | P0 | PH2 | **Feedback.** Toasts (shadcn Sonner) for action results. Dialogs (shadcn Dialog / AlertDialog) for confirmation, token-required and name conflicts. Token and conflict feedback follows the affected actions in PH3 (D-42). Each list has its own empty, loading and error state. There is never an endless spinner: every failed load shows an error and a Retry button (fixes legacy). |
| FR-FE-SHELL-5 | P0 | PH2 | **Connection banner.** While the WS is reconnecting, a callout says so. After reconnecting, the stores resync silently. |
| FR-FE-SHELL-6 | P1 | PH5 | **Hash routes** (`#/models`, `#/nodes`, …): the page survives a reload and can be linked. Implemented with a `hashchange` listener in `shared/lib` (no router library, D-31). |
| FR-FE-SHELL-7 | P1 | PH6 | **Scroll to top.** Use the fixed 44 px yellow button in DESIGN.md once the page is scrolled more than 400 px. Activation focuses the page title and scrolls to the top. Use instant scrolling when the user prefers reduced motion. |

## 4. Screens

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-OVW-1 | P0 | PH2 | **Overview.** Panel cards for **System** (GPU names, CPU, RAM, per-GPU utilization and VRAM bars, driver, CUDA, torch version and `cuda_available`, platform, pod id), **Storage** (volume and root free space) and **Services** (Open ComfyUI, Open JupyterLab, tunnel URLs, each as a pill control). With no CUDA, a callout says "No CUDA detected — recreate the pod" (legacy dialog, now inline and non-blocking). When the platform is VastAI and auth is off, a callout warns that the manager is reachable by anyone (FR-BE-AUTH-3). |
| FR-FE-RUN-1 | P0 | PH2 | **ComfyUI page.** Lifecycle chip, Start/Stop/Restart (stop and restart ask for confirmation), and the crash reason with its last lines when `Crashed`. `External` explains that the manager did not start this process. |
| FR-FE-RUN-2 | P0 | PH2 | **Log viewer.** Display technical program output for advanced users in a read-only xterm.js terminal (D-50). Use Code Slate in both themes and Geist Mono 13 px. Render ANSI SGR colors from the log. Reset formatting after each logical line and strip other control characters except tabs. Wrap long lines and retain 10,000 terminal rows of scrollback. Apply `replace_last` to progress updates. Follow the tail by default and pause when the user scrolls up. Support keyboard scrolling, Tab navigation and copying selected text. Provide Download log (FR-BE-LOG-5) and Clear view (client-side only). Handles 10,000 lines at ≥ 50 fps while scrolling. |
| FR-FE-RUN-3 | P1 | PH5 | Log search and filter (substring, case-insensitive), with match navigation. Match against plain log text, count matching logical lines and select the matching terminal rows when they remain in scrollback (D-50). |
| FR-FE-MOD-1 | P0 | PH3 | **Models → Packs.** Categories in file order, each a section with pack checkboxes, plus filter chips to jump between categories. Expanding a pack loads its preview (FR-BE-CAT-7): items with category and name, each deselectable. "Download selected" queues the packs minus the deselected items, then clears the selection (fixes legacy stale checkmarks). A Catalog source line (remote / cache / bundled, age) has a Refresh control. |
| FR-FE-MOD-2 | P0 | PH3 | **Models → Custom URL.** URL, optional name and a searchable category select (the list comes from the server, common categories first). A provider hint appears as the user types (CivitAI / Hugging Face / Google Drive / Direct / plain HTTP warning). Example URLs are shown as text (no external images). The server result `created`, `duplicate`, `already_downloaded` or `retrying` is shown verbatim in a toast (fixes legacy: the result was ignored). |
| FR-FE-MOD-3 | P0 | PH3 | **Models → Queue.** A table with fixed column widths at a given viewport size, a sticky cyan header and a height-limited scroll region (D-56). Columns show name, category, provider, status chip, and a progress bar showing bytes, speed and ETA ("estimated" when flagged). Row actions: pause, resume, cancel, retry, remove. Resume on hf/gdown jobs warns "restarts from 0 %". The volume's free space is shown above the table. A successful queue action (Custom URL, Download selected, Import) scrolls the page to the queue, instantly when the user prefers reduced motion (D-60). |
| FR-FE-MOD-4 | P0 | PH3 | **Import/Export.** Import a resource-list JSON file (browser file picker, FR-FE-CAP-2) or a URL. Export downloads the history as `export-download-list-<ISO>.json` (legacy name). |
| FR-FE-MOD-5 | P0 | PH3 | **Token-required dialog** on `token.required`: provider, reason, a link to the token page (`civitai.com/user/account`, `huggingface.co/settings/tokens`), a password input, and Save & retry. After saving it retries the failed job automatically (fixes legacy: the user had to start again by hand). Prompts queue one per provider. |
| FR-FE-MOD-6 | P0 | PH3 | **Name-conflict dialog** (409): Overwrite, Keep both or Skip. |
| FR-FE-MOD-7 | P1 | PH5 | **Models → Library.** Files per category, with size and date, delete (confirm) and rename. The category picker is a Base UI select, not a native one (D-60). |
| FR-FE-NOD-1 | P0 | PH4 | **Custom nodes → Install.** A multi-line field accepts pasted git URLs, one per line. Each line is validated (https, ≥ 2 path segments, no credentials, ≤ 100, no duplicates). A pending table with fixed column widths and per-row remove (D-56). A warning callout: "Installing runs the repository's code on this machine." The Install button shows `Installing x/y…`. |
| FR-FE-NOD-2 | P0 | PH4 | **Live progress.** Fixed-width columns for repository, status chip, dependency method and message. Each row with logs opens a modal with a scrollable code block (≤ 200 lines), leaving the table dimensions intact (D-56). The job result toast is success, warning (partial) or error, and shows "ComfyUI restarted" when `restarted`. |
| FR-FE-NOD-3 | P0 | PH4 | **Job history** table with fixed-width columns for time, items and status, persisted server-side (D-56). |
| FR-FE-NOD-4 | P1 | PH5 | **Installed** tab: enable/disable toggle, update, uninstall (confirm), and git commit and dirty flag; then offer "Restart ComfyUI". |
| FR-FE-OUT-1 | P0 | PH5 | **Outputs.** "Download all outputs (.zip)" through a browser download of the server URL (no Blob). |
| FR-FE-OUT-2 | P1 | PH5 | **Gallery.** Grid of thumbnails, preview dialog (image; video and audio with native `<video>` / `<audio>` elements), download, delete (confirm). |
| FR-FE-SET-1 | P0 | PH3 | **Credentials.** CivitAI and Hugging Face rows, each with a status pill (`Not set` / `From env` / `Set this session`), a password input, Save and Clear. Values are never shown or read back. |
| FR-FE-SET-2 | P0 | PH2 | **Appearance.** Theme: System / Light / Dark, defaulting to System through `prefers-color-scheme` and stored in `localStorage` (wrapped in try/catch). Switching disables transitions for one frame (DESIGN.md §Motion). |
| FR-FE-SET-3 | P1 | PH5 | **Language** selector (English / Thai). It ships together with the Thai catalog (FR-FE-I18N-2); until then the UI is English only. The choice is stored in `localStorage`. |
| FR-FE-SET-4 | P0 | PH2 | **About.** Manager version and commit, image tag, ComfyUI commit and secure-context status. Also the legacy header/footer links as plain text links: Report a problem (Facebook), Donate (Ko-fi), and Documentation: the Resource Manager guide on vjump.dev in the UI locale (EN `comfyui-runpod-resource-manager-en`, TH `comfyui-runpod-resource-manager`; D-61). |
| FR-FE-SET-5 | P0 | PH5 | **Access.** Shows whether auth is on, and offers Log out. |

## 5. Design system mapping (FR-FE-DS)

DESIGN.md is normative. The UI applies it directly as CSS: tokens become CSS variables, wired into Tailwind v4 and the shadcn token names as DESIGN.md §Adopting This System describes.

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-DS-1 | P0 | PH1 | **Tokens.** Every colour key becomes a CSS variable in `web/src/app/globals.css` for both themes: the unsuffixed key on `:root` (light), the `-dark` key on `.dark`, and keys without `-dark` (`ink`) constant. `oklch()` and `color-mix()` values are used as written. The shadcn token names (background, foreground, card, popover, primary, secondary, accent, muted, border, input, ring, destructive) map through Tailwind v4 `@theme inline`; the rest (`brand-*`, `marker-*`, `pink-ink`, `note-bg`, `code-*`) are app variables. A Vitest test parses the DESIGN.md frontmatter and fails if a colour key is missing from `globals.css` or has a different value. |
| FR-FE-DS-2 | P0 | PH1 | **Typography** per DESIGN.md §Typography; `clamp()` sizes used as written. Fonts: Plus Jakarta Sans (Latin), Kanit (Thai, limited to `U+02D7, U+0303, U+0331, U+0E01-0E5B, U+200C-200D, U+25CC`) and Geist Mono, from `@fontsource` packages, served same-origin as woff2 files (never inlined). Kanit's weight remap (300–600 registered as 400–700) is applied only if PH5 screenshots with the Thai catalog show it matches Jakarta (DESIGN.md says to compare first). |
| FR-FE-DS-3 | P0 | PH2 | **Components.** Pill buttons 40 px tall with 16 px padding (default: Note Card fill + Control Outline border; hover: Muted Wash). Icon buttons are 40 px circles. Filter chips invert when active. Category tags fill with a highlighter and ink text (light has a 1px ink border). Panel cards have a Hairline border, radius 14 px, padding 24 px and **no shadow**. Tables have a cyan header, vertical dividers and 50 % Muted zebra rows. Code blocks use Code Slate. Callouts use `note-bg`. The focus ring is 2px `ring` with a 2px offset. Radii follow the DESIGN.md scale. Lucide line icons at 18 px. |
| FR-FE-DS-4 | P0 | PH2 | **Marker highlight** with DESIGN.md's `.marker` class (§Marker Highlight). Light: a band behind the lower 0.42 em at 88 %. Dark: a 0.14 em underline with 0.16 em offset. It wraps per line. Use it **only** for the active nav link (yellow) and page section headings (cyan, the H2 role). There is no hero, so the swipe animation is not used (D-18). |
| FR-FE-DS-5 | P0 | PH2 | **Rules kept:** the Ink on Pastel, Pens Are Not Pencils, Flat Paper, Pill and Sheet, and One Family rules. Contrast pairs come only from DESIGN.md. A new token or pattern needs a DESIGN.md update first. |
| FR-FE-DS-6 | P0 | PH2 | **Motion.** Colour transitions at 150 ms. `prefers-reduced-motion` (read through `matchMedia`) disables every non-essential animation. |

## 6. i18n (FR-FE-I18N)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-I18N-1 | P0 | PH2 | All UI strings come from `web/src/shared/i18n/translations.json` (English complete) through a typed `t()`. Server error codes map to keys. Numbers, bytes and durations are formatted in the client. |
| FR-FE-I18N-2 | P1 | PH5 | **Thai (`th`)**, using the browsers' native Thai line breaking and shaping (D-31). Thai checks, run in Chrome and Firefox: combining marks positioned correctly (`ที่ นั้น ปั๊ม`), lines wrap inside Thai words, and Thai IME composition and paste into an input work. Key names follow the portable app's `translations.json` where the meaning matches *(reference)*. |

## 7. Client architecture (FR-FE-CLI) and browser capabilities (FR-FE-CAP)

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-CLI-1 | P0 | PH1 | `web/src/shared/api/` is the only code that touches the network: `http.ts` (typed `fetch` returning the generated contract DTOs or an `ApiError` carrying the server error code) and `ws.ts` (one raw browser `WebSocket` to `/api/v1/ws`; the URL is built from `location`, `wss:` on HTTPS). No HTTP or socket library is used. Views never call `fetch` or `WebSocket` (ESLint, `01-architecture.md` §4). |
| FR-FE-CLI-2 | P0 | PH2 | **Server state.** Each implemented feature loads its REST snapshot through TanStack Query hooks. Downloads, catalog, nodes and server settings add their snapshots with their features (D-42). Pure, unit-tested handlers apply WS events in `seq` order to the Query cache (`setQueryData`). Log lines go to a Zustand buffer. After a reconnect (`hello`), a `resync` event or a `seq` gap, every query is invalidated and logs are refetched with `after_seq` set to the last applied line (FR-BE-LOG-4). A changed log epoch resets the cursor (D-40). Zustand holds client state only: connection status, theme and language preference, the token-prompt queue and the log buffer. |
| FR-FE-CLI-3 | P0 | PH2 | **Reconnect.** Exponential backoff 300 ms → 10 s with ±20 % jitter, unbounded, reset after 30 s connected (fixes legacy fixed 300 ms). While the tab is hidden, polling pauses and the WS stays open. |
| FR-FE-CAP-1 | P0 | PH2 | **Open URL** in a new tab from a click, with a native `<a target="_blank" rel="noopener">` (or `window.open` inside the click handler). |
| FR-FE-CAP-2 | P0 | PH2 | **File pick** with a hidden `<input type="file" accept=".json">`. **File download** with an `<a download>` to a server URL. |
| FR-FE-CAP-3 | P0 | PH2 | **Clipboard.** `navigator.clipboard` in a secure context. Otherwise a hidden-textarea `execCommand('copy')`. If that fails too, a DOM dialog with selectable text. |
| FR-FE-CAP-4 | P0 | PH1 | **Media queries** `prefers-color-scheme` and `prefers-reduced-motion`, plus visibility changes, through small hooks in `shared/lib` (a testable seam). |

## 8. Performance and accessibility

| ID | Pri | Ph | Requirement |
|---|---|---|---|
| FR-FE-PERF-1 | P0 | PH1 | **Budgets,** enforced by `build-web` from PH1 and measured at the PH1 exit. Initial targets: total brotli size of `dist/` ≤ 1 MiB including fonts, of which JS ≤ 350 KiB; the shell renders in ≤ 2 s on a cold load at 50 Mbps (DevTools throttling), confirmed through the RunPod proxy in PH6 acceptance; idle CPU < 5 % of one core; ≥ 50 fps scrolling 5,000 rows (checked with the log viewer in PH2 and required for the xterm.js viewer, FR-FE-RUN-2, D-50). `web/scripts/postbuild.mjs` enforces the size budget: the sum over all of `dist/`, counting brotli size for text files and raw size for `.woff2` and images. A miss is adjusted through a new `D-n`. |
| FR-FE-A11Y-1 | P0 | PH2 | **Keyboard.** Every action is reachable with the keyboard. Tab order follows the visual order, and focus is always visible. Escape closes dialogs. |
| FR-FE-A11Y-2 | P0 | PH6 | **Accessibility statement** in the README: what works (keyboard, semantic DOM, selectable text) and the known gaps. `/safe` (FR-BE-SAFE-1) works without JavaScript, and Download log copies the whole log. The terminal scrollback is a known screen-reader gap (D-50). |

## 9. Testing (frontend)

- Logic (`web/src/**/*.ts`: API wrappers, WS handlers, stores, formatters, backoff schedule): Vitest unit tests, line coverage ≥ 80 % (generated contracts excluded).
- Views (`.tsx`): Vitest + Testing Library (jsdom): navigation, dialogs, empty/loading/error states.
- E2E (FR-CI-6): Playwright on Chromium and Firefox; tests find controls by role and test id. There is no test bridge.
- Agent browser checks (D-30): the agent SHOULD check the Chrome cells of the PH1/PH6 browser matrix on its own machine with the chrome-devtools MCP server in `.mcp.json`. Its tools *(observed 2026-11-27)* cover third-party requests and COOP/COEP headers (`list_network_requests`, `get_network_request`), console errors (`list_console_messages`), screenshots (`take_screenshot`) and load and jank traces (`performance_start_trace`). It drives Chrome only and has network presets only up to Fast 4G. So Firefox, Chrome on other machines, Thai IME composition and the 50 Mbps cold load (PH1 exit) are checked without it. It is not a CI gate: FR-CI-6 (Playwright) stays the automated E2E.
