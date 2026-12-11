# The background render service

`r-object render` and `r-object video` automatically submit jobs to a local background render service, started on first use and shared by every `r-object` process pointing at the same [state directory](building.md#standalone-commands-and-state) (`<checkout>/.cache` in a source build, overridable via `R_OBJECT_STATE_DIR`).

The service keeps the GPU device, compiled pipelines, meshes, textures, and parsed models warm in memory and executes concurrent jobs in parallel. A warm 1024x1024 render takes ~20 ms of GPU time with a client round trip under 100 ms.

Pass `--no-service` (or set `R_OBJECT_NO_SERVICE=1`) to render in-process instead. Implementation: `crates/r-object/src/service/`, `crates/r-object/src/job.rs`, and `crates/r-object/src/budget.rs`.

## Service commands

```sh
r-object service status                   # Port, PID, cache sizes, and active jobs per build
r-object service stop                     # Stop all services for this state directory
r-object service warm                     # Start service if needed and briefly boost GPU clocks
r-object render Model.rbxm --no-service   # Bypass the service for one invocation
```

## Process lifecycle

- **Safe rebuilds:** An `r-object` that cargo built (its folder holds cargo's `deps` and `.fingerprint`) runs its service from a copy of the binary under `<state dir>/bin`, so recompiling `r-object` never fails on a locked executable. Any other `r-object` (a release binary) runs its service from the executable itself: nothing is copied for it (any recent or live staged copies from other builds remain in `<state dir>/bin` until expired). `R_OBJECT_SERVICE_BINARY=copy` or `=direct` chooses either way; to overwrite a release binary in place while its service still runs, run `r-object service stop` first (Windows does not write to a running executable) or set `copy`. When the source binary changes, the service spawns a successor from the new build and exits cleanly once the successor is ready (`R_OBJECT_SERVICE_SUCCESSOR=0` disables auto-handoff). Distinct builds sharing a state directory run side-by-side services; online and `--offline` callers of the same build share one service (`X-R-Object-Offline: 1` forbids network access per request), and an `r-object` that reads the state directory's service records (to start, find, list or stop a service) removes the records of service processes that have exited.
- **Dormant mode & idle exit:** After `R_OBJECT_QUIET_RELEASE` seconds without jobs (default `10`), the service hands off to a lightweight dormant process (~30 MB RSS holding only the GPU adapter; `R_OBJECT_SERVICE_HANDOVER=0` keeps it in-process). Waking on the next job takes 0.12–0.25 s. After `R_OBJECT_SERVICE_IDLE` seconds of inactivity (default `600`), it exits completely.
- **Large playbacks & automatic fallback:** `--playback <file>` passes the playback file by path (`playbackFile`) rather than inlining the JSON in the HTTP body, and the service streams request bodies up to the 512 MiB safety limit (rejecting oversized bodies with HTTP 413). Refused or unavailable service requests (`413`, `429`, `503`, or dropped connections) are logged to `<state dir>/serve.log` and fall back to in-process rendering (printing why); job errors (`400`) and internal/panic failures (`500`) surface directly with the service's error message.
- **Startup & Vulkan tuning:** Starts in under a second and prefers a discrete Vulkan GPU. On Windows it caches the selected driver in `<state dir>/gpu.json` (`R_OBJECT_VULKAN_FILTER=0` disables) and disables implicit Vulkan layers (overlays/capture hooks) unless `VK_LOADER_LAYERS_DISABLE` is set or `R_OBJECT_VULKAN_LAYERS=1`. Render pipelines are compiled on demand, each the first time a view draws with it (the ones a view is missing together, on up to four threads), so a service's start compiles none and a scene pays only for the pipelines it draws with; `R_OBJECT_PROFILE=1` logs each one compiled. This holds for the pipelines r-object asks the driver for: a pipeline family's shader module and layouts are made with the first pipeline of the family, and a driver may still finish compiling a pipeline at its first draw (a software adapter does; that part is kept in the system's shader cache, not in r-object's). Where the backend has a pipeline cache (Vulkan, llvmpipe included; DX12, and so WARP, has none), pipelines cache under `<state dir>/pipelines` (`R_OBJECT_PIPELINE_CACHE=0` disables), written after the views that compiled new ones; the pipelines count as saved only once the file is written, so a write that fails is tried again 30 s later. `R_OBJECT_BACKEND=software` draws on the system's software adapter (WARP on Windows) whatever GPUs the machine has, as a CI runner does.
- **GPU clock warmup (`r-object service warm` / `POST /warm`):** Runs a short GPU burst (at most 0.5 s, canceled immediately when a real job arrives) to wake an idle GPU out of low-power clocks before a clip starts. It also readies `ffmpeg` (its encoder list and a first run of the executable), once per service: a service that is never told a clip is coming starts no `ffmpeg` until a clip needs one.
- **Working directory:** The service runs inside `<state dir>`, not the caller's working directory. Clients send absolute paths plus `relativeTo` for resolving relative asset links inside input files.
- **Local file invalidation:** Local models, maps, textures, meshes, skies, and GUI assets are keyed by file stamp rather than path alone so edits invalidate warm caches automatically; see [local-files.md](local-files.md).

## GPU caches

Idle assets remain resident on the GPU up to per-cache budgets (LRU eviction when exceeded):

| Cache | Default | Environment variable |
|---|---|---|
| Textures | 384 MB | `R_OBJECT_TEXTURE_CACHE_MB` |
| Meshes | 256 MB | `R_OBJECT_MESH_CACHE_MB` |
| Prepared parts | 256 MB | `R_OBJECT_PREPARED_CACHE_MB` |
| Shadow maps | 128 MB | `R_OBJECT_SHADOW_CACHE_MB` |
| Skyboxes | 64 MB | `R_OBJECT_SKY_CACHE_MB` |
| Lighting environments | 64 MB | `R_OBJECT_ENVIRONMENT_CACHE_MB` |

Between renders the service also keeps the render targets it drew into for the next render, up to 256 MiB (48 MiB on a software adapter, where a texture is the process's own memory).

Before each job, the service checks both adapter-wide free VRAM (when available on Windows) and Vulkan's `VK_EXT_memory_budget` (reported under `caches.vram` in `/health`), trimming idle caches if adapter-wide free VRAM drops below 10% or process usage passes 85% of budget (down to 70%). This never blocks a job or changes rendered output. (On Windows, GPU allocations also count against system commit.)

## Memory admission and concurrency limits

To prevent concurrent callers from exhausting RAM or VRAM, the service gates job admission (`crate::budget::admit`). System and process memory accounting is implemented on **Windows only**; Linux and macOS run without memory floors, queues, or caps.

On Windows:
1. **Free-memory floor:** The first job starts only when free system RAM exceeds `R_OBJECT_MEMORY_FLOOR_GB` (default: `4 GB`; `0` disables). If unavailable, it waits up to `R_OBJECT_MEMORY_WAIT` seconds (default `60`) before failing with a breakdown of memory needed vs. available.
2. **Concurrent job sizing:** Additional jobs start only when free RAM covers the floor, in-flight file parses, active job headroom, and the incoming job's estimate (either measured from a prior solo run or estimated via `budget::clip_need` / `budget::still_need`), while keeping the service under 85% of its commit cap.
3. **Cache relief & queuing:** If memory is tight, idle caches are purged first; if still short, the job queues until an active job finishes (notifying the caller once) or times out after `R_OBJECT_MEMORY_WAIT` seconds. Active services also re-check and trim caches every 3 s while below the floor.
4. **Hard process cap:** Each `r-object` process (plus its `ffmpeg` and `r-interface` children) runs inside a Windows Job Object capping committed memory at `R_OBJECT_MAX_MEMORY_GB` (default: `max(6 GB, 40% of RAM)`; `0` disables) to fail cleanly on OOM instead of thrashing the OS.

Additional guardrails:
- `R_OBJECT_MEMORY_FLOOR_GB` and `R_OBJECT_MEMORY_WAIT` are forwarded from the invoking CLI command.
- Parsing `.rbxm`/`.rbxl` peaks at ~80x file size, so file loads reserve 100x file size and deduplicate concurrent loads of the same file.
- Thread pools use half of logical cores, capped at 8 threads per pool (override with `RAYON_NUM_THREADS`).
- On Vulkan (`VK_EXT_memory_budget`) or Windows adapter counters, concurrent service draws wait for free VRAM when needed (a solo draw always starts without waiting). Set `R_OBJECT_GPU_PRIORITY=low` to request low global Vulkan queue priority where supported.
- Draws at once per adapter (`draws.atOnce` and `draws.atOnceUnseen` in `/health`): a software adapter (WARP, llvmpipe) takes one draw at a time and an integrated GPU two, whatever memory is free; a discrete GPU takes as many as its free VRAM allows, and, while that memory cannot be read, as many as a thread pool has threads, held to between 2 and 4. On a software adapter and an integrated GPU a still counts until its images are read back, so the adapter never has more stills' commands to run than that; a clip's frame counts until it is submitted.
- The service runs at most `R_OBJECT_SERVICE_JOBS` jobs at once (default: twice a thread pool's threads, at least 4 and at most 16), the jobs of a `/batch` included: a batch holds one job thread and runs its jobs on it and on helper threads lent from the same limit while it has room. The rest wait their turn in the order they came (`jobs.waiting` and `jobs.atOnce` in `/health`), at most `R_OBJECT_SERVICE_QUEUE` connections of them (default 1024); one more is answered `503` with `"busy": true` at once, and r-object's client then draws in its own process.
- `GET /health`, `POST /shutdown` and `POST /warm` are answered on a thread of their own, one after the other, so a job never holds them up. The service tells them from jobs by the start of the request line, which the accepting thread waits for up to 100 ms: a connection that has sent nothing by then is read on a job thread, where such a request waits its turn like a job. At most 64 of them wait for that thread; past that a connection is closed unanswered.
- Jobs that ask for the very same views of the same scene while those are being drawn take that draw's images instead of drawing them again (`jobs.sharedDraws` in `/health`). Nothing is kept past the draw, each job still writes its own files, and a draw that fails fails only its own job: the jobs that waited for it draw for themselves.


## HTTP API

The service listens on `127.0.0.1` only. Find the active port and the service's `nonce` in `<state dir>/service.json` (latest) or `<state dir>/services/<build>.json` (per build). Every request must include the header `X-R-Object: 1` to block cross-site browser requests, and `X-R-Object-Token` to keep out other programs and accounts on the machine ([SECURITY.md](../SECURITY.md)). A request without `X-R-Object: 1`, or with a `Host` other than `127.0.0.1:<port>` or `localhost:<port>`, is answered `403` from its head alone: none of its body is read. So is one without a good `X-R-Object-Token`; that `403` also gives the service's `nonce`. A head (request line and headers) over 64 KiB is answered `431`.

**The token.** The first service of a state dir makes `<state dir>/services/service.token` (32 random bytes as hex), readable by this account alone: on Windows its owner is this account and its only access entry is this account's; elsewhere it is `0600` in a `0700` folder. A service uses an existing token file only while it is readable by this account alone, and replaces one that is not. `X-R-Object-Token` is the hex HMAC-SHA256 of `<port>/<nonce>`, keyed with the token file's text, so the token itself is never sent and a proof works only for the one service it was made for: a program that took a stale record's port learns nothing it could use. `r-object`'s own clients send it; an older `r-object` gets a `403` that says to update it. A request from another HTTP client, in Python:

```python
import hashlib, hmac, json, pathlib, urllib.request
state = pathlib.Path(".cache"); info = json.loads((state / "service.json").read_text())
token = (state / "services" / "service.token").read_text().strip()
proof = hmac.new(token.encode(), f"{info['port']}/{info['nonce']}".encode(), hashlib.sha256).hexdigest()
urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{info['port']}/health", headers={"X-R-Object": "1", "X-R-Object-Token": proof}))
```

| Endpoint | Behavior |
|---|---|
| `GET /health` | Service status, cache stats, running/queued jobs, in-flight loads, and `commitBytes`. |
| `POST /render` | Run a `RenderJob` JSON payload. Send `X-R-Object-Offline: 1` to forbid network downloads for this job, `X-R-Object-Unasked: 1` when the job is sent without a `GET /health` first (a service that is shutting down then answers `503` with `"leaving": true` instead of running it, and the caller finds or starts the service that stays; `/batch` and `/video` take it too), `X-R-Object-Generation: <build>/<pid>/<started>` (the `build`, `pid` and `started` of the service's record) to have the job run only by the service that record names (another one, listening on a dead service's port, answers `409` with `"stale": true` before running any of it), `X-R-Object-Notes: 1` for streaming `application/x-r-object-notes` lines (`{"note": "..."}` progress followed by `{"status": ..., "answer": ...}`), and `X-R-Object-Setting: R_OBJECT_MEMORY_FLOOR_GB=<GB>` or `R_OBJECT_MEMORY_WAIT=<s>` for per-job limits. |
| `POST /batch` | Run `{"jobs": [job, ...]}` side by side within `R_OBJECT_SERVICE_JOBS` (supports `X-R-Object-Offline: 1`); returns `{"results": [...]}` in the jobs' order. |
| `POST /video` | Run a `VideoJob` (`crates/r-object/src/video.rs`; supports `X-R-Object-Offline: 1`). |
| `POST /warm` | Trigger GPU warmup burst; returns `{"ok": true, "warming": bool}`. |
| `POST /shutdown` | Stop the service cleanly. |

Example `RenderJob` (`crates/r-object/src/job.rs`):

```json
{
  "input": "C:/models/Model.rbxm",
  "select": null,
  "out": "C:/renders/model",
  "views": [
    { "name": "front", "width": 1024, "height": 1024, "camera": { "mode": "orbit", "yaw": 0, "pitch": 10 } },
    {
      "name": "close",
      "width": 512,
      "height": 512,
      "camera": { "mode": "lookAt", "eye": [0, 5, -8], "target": [0, 4, 0], "fov": 40 },
      "background": "transparent",
      "supersample": 2
    }
  ],
  "materialsFrom": "C:/places/Place.rbxl",
  "lightingFrom": null,
  "noPng": false
}
```

## Benchmarks and profiling

- **Concurrency benchmark:** `python tools/throughput.py <models...> --jobs 32 --rounds 4` (on a 16 GB GPU, 32 concurrent `r-object render` processes across 18 models at 1024x1024 completed 72 renders in 0.6 s warm: 120–130 renders/s, ~240 ms median round trip).
- **A/B build comparison:** `python tools/perf_suite.py run results.jsonl --bins base=<exe>,work=<exe>`. Windows sampling profiler lives in `tools/perf-sampler`.
- **GPU & load tracing:** Set `R_OBJECT_GPU_PROFILE=1` to log per-view GPU pass times in ms (stderr, or `serve.log` in service mode). Set `R_OBJECT_PROFILE=1` to log file load waits exceeding 50 ms and each pipeline as it is compiled, with the time it took.
- **RenderDoc captures (Windows):** Run with `--no-service` and `R_OBJECT_RENDERDOC=<path/to/renderdoc.dll>`. Select views via `R_OBJECT_RENDERDOC_VIEWS=<n>` or `<first>-<last>` (default: first view) and customize filenames with `R_OBJECT_RENDERDOC_OUT`.
