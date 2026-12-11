# 04 — Contracts (REST, WebSocket, legacy, schemas, state)

Every wire type is defined once in `crates/contracts`, and every shape has a JSON snapshot test (`01-architecture.md` §8). TypeScript types for the UI are generated from it by ts-rs (D-33).

## 1. Conventions (v1)

- JSON, UTF-8, `snake_case` fields. Times are integer epoch milliseconds with an `_ms` suffix (legacy `created_at` keeps its name). Sizes are integer bytes. IDs are strings.
- Requests above 1 MiB are rejected (`413 payload_too_large`). Unknown request fields are ignored. Responses only gain fields within v1 (additive changes); a breaking change needs `/api/v2`.
- **Error envelope** (v1 only; LEG routes keep their own format in §5):
  ```json
  { "error": { "code": "token_required", "message": "Hugging Face token required.", "details": { "provider": "huggingface" } } }
  ```
- Status mapping: `400 bad_request`, `401 unauthorized`, `404 not_found`, `405 method_not_allowed`, `409 conflict` (e.g. `name_conflict`, `busy`, `external_runtime`), `413 payload_too_large`, `422 invalid` (validation: `details.fields[]`) / `token_required`, `429 rate_limited`, `500 internal` (message sanitized), `502 upstream` (a provider failed), `503 unavailable` (e.g. aria2 down).

## 2. REST v1 catalog

`/api/v1` on the public port. Auth applies when it is enabled (FR-BE-AUTH-1).

| Method & path | Request | Success response | Ph |
|---|---|---|---|
| GET `/health` | — | `{status:"ok", version, commit}` | PH1 |
| GET `/system` | — | `SystemInfo` (§3) | PH2 |
| GET `/links` | — | `[ServiceLink]` | PH2 |
| GET `/runtime` | — | `RuntimeStatus` | PH2 |
| POST `/runtime/start` · `/stop` · `/restart` | — | `202 RuntimeStatus` · `409 busy` (gate held) · `409 external_runtime` | PH2 |
| GET `/logs?after_seq=&limit=` | limit ≤ 2000 | `{lines:[LogLine], next_seq, first_seq}` | PH2 |
| GET `/logs/download` | — | `text/plain` stream, `Content-Disposition: attachment; filename="comfy.log"` | PH2 |
| GET `/catalog` | — | `{source:"remote"\|"cache"\|"bundled", fetched_at_ms, error?, warnings, categories:[{name, packs:[{id,name,url}]}]}` | PH3 |
| POST `/catalog/refresh` | — | same as GET `/catalog` | PH3 |
| GET `/catalog/packs/{id}` | — | `{pack:{id,name,url}, items:[ResourceItem & {size_bytes?,present?}], invalid:[{index,reason}]}` | PH3 (metadata PH5) |
| GET `/categories` | — | `[{name, dir, common:bool}]` | PH3 |
| POST `/downloads` | `{url, name?, category, on_conflict?:"overwrite"\|"keep_both"\|"skip"}` | `202 {result:"created"\|"retrying", job}` · `200 {result:"duplicate"\|"already_downloaded", job?}` · `409 name_conflict` · `422 token_required` | PH3 |
| POST `/downloads/packs` | `{pack_ids:[...], exclude_urls?:[...]}` | `202 {created, skipped, results:[{url, result, job_id?}]}` | PH3 |
| POST `/downloads/import` | `{items:[ResourceItem]}` or `{url}` | `202` same as `/downloads/packs` | PH3 |
| GET `/downloads` | — | `[DownloadJob]` (newest first) | PH3 |
| POST `/downloads/{id}/pause` · `/resume` · `/cancel` · `/retry` | — | `200 DownloadJob` · `409 invalid_transition` | PH3 |
| DELETE `/downloads/{id}` | — | `204` (terminal jobs only) | PH3 |
| GET `/downloads/export?ids=` | — | resource list JSON (§6.2), attachment | PH3 |
| GET `/nodes/jobs` · GET `/nodes/jobs/{id}` | — | `[NodeJobSummary]` · `NodeJob` | PH4 |
| POST `/nodes/jobs` | `{urls:[...]}` | `202 NodeJob` · `409 busy` (a node job is queued or running) · `422 invalid` (`details.fields:[{field:"urls[i]", message}]`) | PH4 |
| GET `/nodes` · POST `/nodes/{name}/enable` · `/disable` · `/update` · DELETE `/nodes/{name}` | — | `[InstalledNode]` / `200 InstalledNode` / `204` | PH5 (P1) |
| GET `/outputs/zip` | — | `application/zip` stream | PH5 |
| GET `/outputs?path=&page=` · GET `/outputs/file?path=` · GET `/outputs/thumb?path=` · DELETE `/outputs?path=` | — | listing / file (Range) / image / `204` | PH5 (P1) |
| GET `/library?category=` · DELETE `/library?category=&name=` · POST `/library/rename` | — | `[ModelFile]` / `204` / `200` | PH5 (P1) |
| GET `/settings` | — | `{credentials:{civitai:Presence, huggingface:Presence}, auth_enabled, bandwidth_limit_bps?}` | PH3 |
| PUT `/settings/bandwidth` | `{bandwidth_limit_bps}` (bytes/s, zero is unlimited) | `204` · `503 unavailable` | PH5 (P1) |
| PUT `/settings/credentials/{civitai\|huggingface}` | `{value}` (1–512 chars) | `204` | PH3 |
| DELETE `/settings/credentials/{kind}` | — | `204` | PH3 |
| POST `/settings/credentials/{kind}/test` | — | `{result:"ok"\|"rejected"\|"network"}` | PH5 (P1) |
| POST `/auth/login` | form or JSON `{token}` | `204` + `Set-Cookie` · `401` · `429` | PH5 |
| POST `/auth/logout` · GET `/auth/session` | — | `204` · `{authenticated, auth_enabled}` | PH5 |
| GET `/diagnostics` | — | ZIP attachment with `manager.log`, `comfy.log` and `snapshot.json` | PH5 (P1) |
| POST `/mcp` (not under `/api/v1`) | An MCP JSON-RPC 2.0 message in the `rmcp` streamable-HTTP format; `Authorization: Bearer <token>` when auth is on (FR-BE-MCP-2). Body ≤ 16 MiB | The JSON-RPC response (`application/json`). `401` · `403` (cross-site `Origin`) · `413` · `429` come from the manager | PH7 |

`InstalledNode` has `{name, enabled, remote, branch, commit, dirty}`. The three
Git text fields can be null. An outputs listing returns
`{items:[{path,name,size,mtime_ms,kind}],page,total_pages}`, with one-based pages
and epoch milliseconds. A model-library listing returns `[{name,size,mtime_ms}]`.
Rename accepts `{category,name,new_name}`.

`/internal/v1/*` (loopback port only): POST `runtime/{start,stop,restart}`, GET `runtime/status`, POST `downloads/import` (`{url}`), used by the CLI (FR-BE-CFG-1).

`/mcp` is served on the public port only. Its wire format belongs to `rmcp`, so the §1 conventions (the 1 MiB cap and the error envelope) do not apply to it, and it has no ts-rs types (FR-BE-MCP-1, NFR-SEC-4).

Loopback download import returns `202 {received}` once the list is validated and scheduled. Submit the public v1 import to get per-item admission results. The bundled catalog uses `fetched_at_ms: 0` when there is no fetch timestamp.

## 3. Key DTOs

```text
SystemInfo    { platform:"runpod"|"vast"|"local", pod_id?, public_ip?, gpus:[{index,name,vram_total,vram_used,utilization?,driver}],
                gpu_reason?:"no_gpu", cuda_driver?, torch:{state:"pending"|"ok"|"failed", cuda_available?, torch_version?, cuda_version?, device_name?},
                disks:[{mount,free,total}], cpu_percent?, memory?:{used,total}, versions:{manager,commit,image_tag?,comfyui_commit?,comfyui_date_ms?,python?},
                secure_hint:"https"|"http" }
ServiceLink   { service:"comfyui"|"jupyter"|"manager"|"nginx"|"tunnel", label, port, url?, kind:"absolute"|"same_host" }
RuntimeStatus { state:"stopped"|"starting"|"running"|"stopping"|"crashed"|"external", pid?, since_ms,
                last_exit?:{code?, signal?, reason}, last_lines?:[string] }
LogLine       { seq, ts_ms, text, replace_last:bool }
ResourceItem  { name, url, type }                       // "type" = category, legacy field name
DownloadJob   { id, name, url_redacted, category, provider:"civitai"|"huggingface"|"gdrive"|"direct",
                engine:"aria2"|"hf"|"gdown", state, failure?:{code,message}, file_name?, dest_rel?,
                bytes_done, bytes_total?, speed_bps?, eta_s?, estimated:bool, verified:"sha256"|"size"|"unverified"|null,
                created_ms, updated_ms, attempts }
NodeJob       { job_id, status, message, restarted, created_at, results:[NodeItem] }      // = LEG-2 shape
NodeItem      { index, url, repository?, status, dependency_method?, message, logs:[string] }
Presence      { state:"unset"|"env"|"runtime" }
```

## 4. WebSocket `/api/v1/ws`

- Server → client only (P0). Every frame is `{ "type": "<type>", "seq": <u64>, "data": { … } }`. `seq` increases by one per session, and a gap triggers a client resync (FR-FE-CLI-2).
- Protocol ping every 25 s (FR-BE-WS-3). Client text frames are ignored.

| Type | `data` | Emitted when |
|---|---|---|
| `hello` | `{server_version, auth_enabled, runtime:RuntimeStatus, log_next_seq, log_epoch?}` | On connect |
| `resync` | `{reason:"overflow"\|"restart"}` | The session queue overflowed |
| `runtime.status` | `RuntimeStatus` | Lifecycle change |
| `log.lines` | `{lines:[LogLine]}` | Batched ≤ 10 Hz |
| `system.updated` | `{gpus, disks, torch, cpu_percent?, memory?}` | Probe finished, or hardware use/disk changed (≤ 0.2 Hz) |
| `tunnel.updated` | `{port, state:"starting"\|"up"\|"down", url?}` | Tunnel change |
| `catalog.updated` | `{source, fetched_at_ms}` | Catalog refreshed |
| `download.updated` | `DownloadJob` | Created or state change |
| `download.progress` | `{id, bytes_done, bytes_total?, speed_bps?, eta_s?, estimated}` | ≤ 4 Hz per job |
| `download.removed` | `{id}` | Deleted or pruned |
| `token.required` | `{provider:"civitai"\|"huggingface", reason:"missing"\|"rejected", job_id?, name, url_redacted, category}` | A job hit an auth failure |
| `node.job` | `{job_id, status, message, restarted}` | Job change |
| `node.item` | `{job_id, index, url, repository?, status, dependency_method?, message}` | Item change |
| `node.log` | `{job_id, index, line}` | Every install log line |

A changed `hello.log_epoch` invalidates the previous manager's log cursor. Read the retained log again before resuming incremental delivery (D-40).

## 5. Legacy contracts (frozen)

External scripts call these on `http://localhost:8000` or `RESOURCE_MANAGER_API_URL`. The shapes are copied from the legacy backend *(reference: `api.py`, `worker/install_custom_node.py`)*. Their errors use the FastAPI format `{"detail": …}`, **not** the v1 envelope.

**LEG-1 `GET /api/checkcuda`** → `200`
```json
{"cuda": true, "gpu_name": "NVIDIA RTX 4090", "pytorch_version": "2.10.0+cu130", "runpod_id": "abc123", "status": "RUNNING", "ui": "COMFY"}
```
`status` is `"RUNNING"` when the runtime is `running` or `external`, and `"NOT_RUNNING"` otherwise. `runpod_id` is `RUNPOD_POD_ID` or `""`. `ui` is always `"COMFY"`. It MUST answer in ≤ 1 s, because `custom_script.sh` polls it 30 × 2 s and only checks the exit code.

**LEG-2 `POST /api/install_custom_node`**. Body `{"urls": ["https://github.com/a/b.git", …]}` (1–100 items) **or** `{"url": "…"}`. Both or neither → `422 {"detail": …}`. Success → **`202`**:
```json
{"job_id": "3f2c…(32 hex)", "status": "queued", "message": "Queued 2 custom node(s) for installation.", "restarted": false,
 "created_at": 1764230400000,
 "results": [{"index": 0, "url": "https://github.com/a/b.git", "repository": "b", "status": "queued",
              "dependency_method": null, "message": "Waiting to install.", "logs": []}]}
```

**LEG-3 `GET /api/install_custom_node`** → `200 [job summaries]`, newest first. Same fields as LEG-2 except that `results[].logs` is omitted. **`GET /api/install_custom_node/{job_id}`** → `200` full job, `logs` ≤ 200 lines per item. An unknown id → `404 {"detail": "Custom node installation job not found."}`.

Literals:
- Job `status`: `queued | running | completed | partial | failed`.
- Item `status`: `queued | installing | installed | already_installed | failed`.
- `dependency_method`: `null | "none" | "install.py" | "requirements.txt"`.
- `custom_script.sh` stops polling on `completed | partial | failed`, and validates `status`, `message`, `results[].{url, repository, status, dependency_method, message}` *(reference: remote `custom_script.sh`)*.

**LEG-4 `POST /api/import_models`**. Body `[{"name": "…", "url": "…", "type": "loras"}, …]`. Success → **`200`** `{"status": "received", "message": "Import Models request received."}`. It must be `200`, not `202`. Items that need a token are skipped, and emit `token.required`; the remaining items continue (fixes legacy abort-on-error).

## 6. Data schemas

### 6.1 Pack index (`MODEL_PACKS_URL`, `resources/comfy_model_packs.json`)

A JSON **object**. The key order is significant: it is the display order of the categories. Each key is a category **display** name, and each value is an array of packs:
```json
{
  "Stable Diffusion": [ { "name": "Stable Diffusion 1.5", "url": "https://raw.githubusercontent.com/vjumpkung/vjump-runpod-notebooks-and-script/refs/heads/main/resource_list/sd15_list.json" } ],
  "Flux.1":           [ { "name": "Flux.1 Dev fp8",       "url": "https://raw.githubusercontent.com/…/resource_list/flux_fp8_list.json" } ]
}
```
- `name`: non-empty string. `url`: http(s) URL of a resource list (§6.2). Other fields are ignored. Size ≤ 1 MiB.
- The legacy file has 28 categories and 127 packs *(reference, 2026-11-27)*. Pack URLs live on `raw.githubusercontent.com` and `gist.githubusercontent.com`.

### 6.2 Resource list (pack contents, import/export file, `PRE_DOWNLOAD_MODEL_URL`)

A JSON **array**, with at most 2,000 items:
```json
[ { "name": "flux1-dev-fp8-e4m3fn.safetensors", "url": "https://huggingface.co/Kijai/flux-fp8/resolve/main/flux1-dev-fp8-e4m3fn.safetensors", "type": "unet" },
  { "name": "clip_l.safetensors", "url": "https://huggingface.co/comfyanonymous/flux_text_encoders/resolve/main/clip_l.safetensors", "type": "clip" } ]
```
`type` is the category name, used as written (FR-BE-DL-9). For pack items, `name` is a display label (FR-BE-DL-10).

### 6.3 Custom-node list (`COMFYUI_CUSTOM_NODES_LIST`)

This is the LEG-2 request body (`{"urls": [...]}`), or a URL to a JSON file holding it. `custom_script.sh` consumes it, not the manager *(reference)*.

### 6.4 Category map

Built from `/notebooks/ComfyUI/extra_model_paths.yaml`, section `runpod_worker_comfy`: `base_path` plus the first line of each other key. `is_default`, `base_path` and non-string values are skipped. The list served by `GET /categories` is the union of: the YAML keys; the legacy folder list from `start.sh` `make_directory` (`05-container.md` §6); and the folders that already exist under `RESOURCE_PATH`. **Common** categories come first, in this order: `checkpoints, diffusion_models, unet, loras, vae, text_encoders, clip, clip_vision, controlnet, upscale_models, embeddings`. The rest follow alphabetically.

## 7. Persisted state (`STATE_DIR`, default `/notebooks/my-runpod-volume/.vjump-manager`)

| File | Content | Limits |
|---|---|---|
| `downloads.json` | `{version:1, jobs:[DownloadJob + engine-private resume data (aria2 gid, staging path, expected sha)]}` | 500 jobs |
| `node_jobs.json` | `{version:1, jobs:[NodeJob + private per-item created_dir]}`, oldest first | 20 jobs, 200 log lines per item |
| `catalog/model_packs.json` + `catalog/meta.json` | last-good index, `{url, etag, fetched_at_ms}` | 1 MiB |
| `catalog/lists/<sha16>.json` | resource-list cache | 10 min TTL |
| `thumbs/` (P1) | output thumbnails | LRU, 500 MiB |
| `aria2.conf` | RPC secret (mode 0600), regenerated at each start | — |

Writes are atomic (`01-architecture.md` §7). Tokens are never stored.
