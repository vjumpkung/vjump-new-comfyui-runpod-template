# ADR-0002: Clean Architecture + DDD, Rust adaptation with a browser client layer

- Status: **Accepted** (owner mandate: "all of design should be in Domain Driven Design and Clean Architecture"). Confirmed at PH1 (2026-11-29). **Amended by ADR-0003 (2026-11-29):** the `client` and `web/` bullets, the client coverage gate and the two-lockfile consequence are replaced; see ADR-0003 §Changes to ADR-0002.
- Date: 2026-11-27
- Requirements: `01-architecture.md` (normative)

## Context

The owner's portable app already runs an approved Rust adaptation of Clean Architecture. It has four layer crates, use cases as concrete structs, ports only where inversion is needed, and an edge check driven by `cargo metadata` in CI (portable `docs/adr/0002-clean-architecture-ddd.md`, `scripts/check-arch-deps.mjs`). This project adds a server that runs inside the container and a client in the browser.

## Decision

- Server-side layers `domain → application → infrastructure`, with `server` as the presentation layer and composition root. The rules are copied from the portable app.
- `contracts`: serde-only DTOs shared by the server and the browser, so the wire format has a single definition.
- `client`: the browser-side application layer (gateway port, stores, reducers, view models, i18n). It is host-testable, has no GPUI or web-sys dependency, and has its own coverage gate.
- `web/`: GPUI views and browser adapters in a **separate cargo workspace**, because its toolchain or features may differ and GPUI must not build natively in host CI. It depends only on `client` and `contracts`, never on `domain`.
- Bounded contexts are modules inside each layer (`01-architecture.md` §2). A context gets its own crate only when needed.
- Enforcement uses `cargo xtask arch` (Rust instead of the portable app's Node script), clippy `-D warnings`, and coverage gates (domain 90 %, application 80 %, client 80 %).

## Consequences

- The server is the single validation authority. The UI shows server error codes.
- Swapping the UI technology (ADR-0001 fallback) touches only `web/`.
- There are two lockfiles and two toolchain files. `xtask` hides this from agents behind one `cargo xtask check`.
