# ADR-0004: MCP endpoint in the manager (`rmcp`)

- Status: **Accepted**
- Date: 2026-12-10
- Requirements: `02-backend.md` §11 (FR-BE-MCP-1..11), `07-nfr.md` NFR-SEC-4, NFR-SEC-6, NFR-SEC-11, `04-contracts.md` §2, D-65

## Context

- The goal is to let an AI client (Claude Code, for example) drive ComfyUI on a RunPod or VastAI pod: inspect nodes and models, queue a workflow, fetch the result, and download a model.
- The upstream `Comfy-Org/comfy-mcp` cannot target a pod. It speaks stdio only, shells out to a local comfy-cli, rejects https URLs and has no auth. A pod is reachable only through an HTTP(S) port (the RunPod proxy, or a raw VastAI port), and the manager already guards port 8000 with one optional token.
- The upstream project is AGPL. This implementation is independent and uses none of its code.
- The manager already has the pieces an MCP server needs: the runtime supervisor and maintenance gate (FR-BE-RUN), the download queue (FR-BE-DL), the service links (FR-BE-SYS-4) and the access token with its login limiter (FR-BE-AUTH-1).

## Options

| | Option | For | Against |
|---|---|---|---|
| A | Run upstream `comfy-mcp` in the container, behind a stdio-to-HTTP bridge | Ready-made tools | Needs comfy-cli, which is not in the frozen Python dependency list (`05-container.md` §2.2). Its lifecycle tools fight the manager's supervisor. It is AGPL, and stdio-only. It rejects https URLs and has no auth, so the bridge would add both |
| B | A FastMCP (Python) sidecar | Mature Python SDK | A new process, port, dependency set and auth to build, supervise and secure |
| **C** | **A `/mcp` endpoint in the manager, on the official Rust SDK `rmcp`** | One process and one port. It reuses the token, the limiter, the supervisor state and the download queue. No new env name | A new dependency (`rmcp`) to pin and track. The MCP surface becomes part of the manager |

## Decision

Option **C**.

- **Transport.** `POST /mcp` on the public listener, served by `rmcp` (exact version pin; features `server`, `macros` and `transport-streamable-http-server`; `schemars` for the tool schemas) in `crates/server/src/http/mcp/`. Stateless (no sessions) and JSON responses. The body limit is 16 MiB. Host validation is disabled, because the `Host` header varies per RunPod proxy, VastAI IP and tunnel; the token protects the route.
- **Auth.** Reuse `MANAGER_AUTH_TOKEN`, with no new env name, so `05-container.md` §5 stays frozen. On `/mcp` only, `Authorization: Bearer <token>` is accepted. It uses the existing constant-time HMAC verification and the same limiter as the login (10 failures per minute per IP; 429 with `Retry-After`). With a valid bearer the `Origin` header is not required, but if present it must be same-origin (403 otherwise). The `Authorization` header is stripped after verification. A bearer on any other path is rejected. A session cookie follows the existing rules. With the token unset, `/mcp` is open, like the rest of the manager.
- **Layering.** The server calls a new infrastructure client, `ComfyApi` (`crates/infrastructure/src/comfy_api.rs`, loopback `127.0.0.1:{COMFY_PORT}`, no proxy, no redirects, 30 s timeout), directly. There is no application use case, because the data is pass-through JSON; the downloads handlers are the precedent. The allowed edge `server → infrastructure` already exists (`01-architecture.md` §4).
- **Tools (12).** `get_status`, `list_node_types`, `get_node_info`, `list_models`, `queue_prompt`, `get_job`, `get_output`, `upload_image`, `interrupt`, `free_memory`, `download_model`, `list_downloads`. There are no tools to start, stop or restart ComfyUI, or to install custom nodes.
- **Behaviour.** Every tool that calls ComfyUI first checks the runtime state and returns the tool error `ComfyUI is <state>` unless it is `Running`. Waits are at most 50 s, because the RunPod proxy cuts a response at about 100 s. `download_model` goes through the existing download queue in Custom mode with the validation of `POST /api/v1/downloads`.

## Consequences

- `07-nfr.md` and `02-backend.md` carry three amendments: FR-BE-AUTH-1 (bearer exception), NFR-SEC-4 (16 MiB on `/mcp`) and NFR-SEC-6 (no `Origin` with a bearer), plus the new NFR-SEC-11.
- Facts about ComfyUI's `/models`, `/view` `preview` and `/prompt` 400 body, and about `rmcp`'s stateless JSON mode, are *(to validate)* in PH7 (`09-traceability.md` §3).
- **Risk: shared-IP lockout on RunPod.** Every client behind the RunPod proxy shares one IP as far as the limiter can tell. A misconfigured MCP client that sends a wrong token 10 times in a minute locks browser logins for the next 60 s. The README says so.
- **Risk: OAuth discovery.** After a 401, some MCP clients try OAuth discovery. The manager has no OAuth, so those attempts fail. The fix is on the client side: check the token in the client's header setting.
- **Risk: token at rest in the client.** The bearer token lives in the client's config. The README recommends `${MANAGER_AUTH_TOKEN}` environment expansion in `.mcp.json`, so the token is not committed.
- **Risk: reach of the token.** A holder can queue any workflow with the installed nodes and download files into the model folders. The tools cannot control the runtime or install nodes.
- **Risk: ComfyUI stays open.** Ports 8188 and 3001 remain unauthenticated, as before (README security notes). The token protects `/mcp`, not ComfyUI itself.
- **Risk: `rmcp` churn.** It is a third-party SDK whose API can change between releases. The exact pin makes an upgrade a deliberate change.
- Stateless mode means no server-initiated messages (no push notifications). The tools do not need them, because waits are bounded polls.
