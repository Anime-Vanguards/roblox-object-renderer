# Assets, caches, and disk use

This page explains how `r-object` resolves and downloads Roblox assets, caches GPU textures, shares files across checkouts, and prevents disk usage from growing unbounded. For how local files on disk are stamped and invalidated across memory, disk, and shared caches, see [local-files.md](local-files.md).

Relevant code lives in `crates/r-object-assets` (content URIs, HTTP downloads, disk cache, content store, Roblox install detection, cookies, Roblox Studio's signed-in account, broker auth, and Open Cloud API keys), `crates/r-object-image`, and `crates/r-object/src/render/texels.rs` (GPU texture preparation).

Throughout this page, `<state dir>` refers to the active [state directory](building.md#standalone-commands-and-state) (`<checkout>/.cache` for source builds).

## Downloads and built-in content

Assets are downloaded from Roblox on first use and cached under `<state dir>/assets`. Before rendering a still or video, `r-object` prefetches missing scene assets concurrently via Roblox's `assetdelivery` batch endpoint (for example, fetching 615 assets for a 19.7k-part map in ~4 s instead of ~40 s sequentially).

Built-in textures, skies, and avatar meshes are read directly from your local Roblox installation (Studio first, falling back to Player). Pass `--offline` to disable network access and use cached files only.

- **No Roblox install:** `rbxasset://` files cannot be read, and each one says so (`no Roblox Studio or Player install found to read it from`); `R_OBJECT_ROBLOX_CONTENT` can name a Roblox `content` folder instead.
- **Old avatar meshes:** places still carry `rbxasset://fonts/head.mesh`, `fonts/torso.mesh` and the four limbs, which Roblox no longer installs. A Roblox client (0.747) draws a part with one of them exactly as with the file Roblox now installs (`avatar/heads/head.mesh`, `avatar/meshes/torso.mesh`, ...), so `r-object` reads that file. Other built-in files Roblox has removed (old gear meshes and textures) are not found, and the render lists them as missing.

### Refused assets

When Roblox refuses an asset, `r-object` records it as missing with the reason returned by `assetdelivery`:

- **Permanent refusals** (`HTTP 403, rejected by Roblox moderation`, `archived by its creator`, `not yet reviewed by Roblox moderation`): refused for all accounts and places. Studio draws nothing for these assets, and `r-object` matches that behavior.
- **Authorization failures** (`not authorized for this account`, `authentication required`): require an [Open Cloud API key](#open-cloud-api-key), a `.ROBLOSECURITY` cookie, [Roblox Studio's account](#roblox-studios-account), an [account broker](#account-broker), or a different account with access ([building.md](building.md)).

### Which credential is tried

`r-object` asks for every asset without a credential first. Only when Roblox refuses it (401, 403 or 409, the permanent refusals above included) does it try a credential, in this order, until one gets the asset:

1. An [Open Cloud API key](#open-cloud-api-key), when one is set: it is the narrower credential.
2. The account: an [account broker](#account-broker)'s token when broker credentials are found; else the `.ROBLOSECURITY` cookie from the environment or env files; else, only with `R_OBJECT_STUDIO_COOKIE=1`, [Roblox Studio's account](#roblox-studios-account).

A refusal is remembered for a day once a credential was tried too; `--refresh` asks again.

### What that means in practice

Roblox no longer gives many public assets to a request without an account: as of December 2026, most meshes and every union in Creator Store models, classic clothing images, the default dynamic head and avatar body meshes answer `HTTP 401, authentication required` unless someone is signed in. Roblox Studio and the Roblox client are always signed in, so they show these; `r-object` shows them only with a credential:

- **Nothing set up (the default):** `r-object` asks as nobody. Public assets that Roblox still serves to everyone draw; the rest are listed as missing, and one line says how many need a signed-in account, why `r-object` had none and what to set. With Roblox Studio signed in on the machine, setting `R_OBJECT_STUDIO_COOKIE=1` is the shortest way.
- **`R_OBJECT_STUDIO_COOKIE=1`, Studio signed in:** `r-object` uses that account for the assets Roblox refuses without one, as Studio would. If Roblox does not take the sign-in (it has expired), the line says so: sign in to Studio again.
- **`R_OBJECT_STUDIO_COOKIE=1`, Studio not signed in or not installed:** there is no account to use, and the line says that Studio has no signed-in account.
- **A cookie, broker or API key set:** that credential is used, as listed above; Studio's account is never read while a cookie or broker is set.
- **An asset the account may not have** (`HTTP 403, not authorized for this account`): Roblox gives it only to the accounts its creator allows. Models taken from the Creator Store since 2026 often carry meshes only the account that took them can download, and a Roblox client cannot load those either.

The render's `summary.json` holds that line as `stats.account` (and the command line prints it after the missing assets); it names the source used (`studio (Windows Credential Manager)`, `env ROBLOSECURITY`), never a value.

### Open Cloud API key

With an [Open Cloud API key](https://create.roblox.com/docs/cloud/auth/api-keys) that has the `legacy-asset:manage` scope, `r-object` downloads the assets the key's owner can access, without a cookie. Lookup order:

1. The `ROBLOX_ASSET_DELIVERY_API_KEY` environment variable.
2. A `ROBLOX_ASSET_DELIVERY_API_KEY=<key>` line in the env files the cookie is read from: the file named by `R_OBJECT_COOKIE_ENV`, then a source checkout's `.env`.

A value that is not a usable header value (whitespace, `;`, `,`, `"`) is skipped. `r-object` reports where the key came from or why a source was skipped, never the key itself.

How the key is used:
- It is sent only as the `x-api-key` header, only over HTTPS to `https://apis.roblox.com/asset-delivery-api/v1/assetId/{id}` (or `.../version/{n}` for a versioned asset), with the same query `r-object` sends assetdelivery for KTX2 transcodes, and only after the request without a credential was refused.
- Redirects are followed without the header. The asset bytes come from the returned CDN URL without it.
- That route has no batch endpoint, so the prefetch uses the key one asset at a time: a batch without a credential first, then the key for each asset that batch refused, then a batch with the account's credential (if any) for what the key could not get.
- Roblox documents a limit of 1000 requests a minute per key owner. `r-object` paces its requests by the `x-ratelimit-remaining` and `x-ratelimit-reset` response headers, and on `HTTP 429` holds back every request with the key until `Retry-After` (or the window's reset) before retrying, never longer than a minute at a time.
- Child processes `r-object` starts (ffmpeg, Studio, r-interface, r-engine) do not inherit `ROBLOX_ASSET_DELIVERY_API_KEY`. `r-object`'s own render service does, since it downloads for its callers. r-interface and r-engine are still given the env files' paths, as for the cookie.

### Account broker

When a team shares a single Roblox account for private assets, an account broker lets you keep the `.ROBLOSECURITY` cookie off developer machines. The broker holds the Roblox session and proxies asset requests using per-user bearer tokens.

When `r-object` finds broker credentials, it ignores any local cookie. Lookup order:

1. `ROBLOX_BROKER_TOKEN` and `ROBLOX_BROKER_URL` environment variables.
2. JSON file at `ROBLOX_BROKER_CREDENTIALS`, defaulting to `~/.config/roblox-broker/credentials.json` (`%USERPROFILE%\.config\roblox-broker\credentials.json` on Windows):
   ```json
   { "url": "https://...", "token": "..." }
   ```
   (Extra keys are ignored.)

The broker URL must use `https://`, or `http://` targeting `127.0.0.1` or `localhost` (e.g., an SSH tunnel). `r-object` rejects any other URL as unusable and does not fall back to a cookie.

**Broker protocol:**
- `r-object` only sends requests to the broker after an unauthenticated Roblox request fails.
- Requests targeting `https://assetdelivery.roblox.com/<path>?<query>` are sent to `<url>/rbx/assetdelivery.roblox.com/<path>?<query>` with `Authorization: Bearer <token>`, preserving the HTTP method, body, and `Content-Type`, and omitting cookies and CSRF tokens (the broker handles Roblox CSRF challenges).
- `r-object` proxies `GET /v1/assetId/{id}[/version/{n}]` (with query parameters) and `POST /v1/assets/batch`. The actual asset bytes are downloaded directly from the returned CDN URL without sending the bearer token.
- The broker must forward Roblox's HTTP status and response body as-is. If the broker itself rejects a request, it must include an `X-Broker-Error: <code>` header and a JSON body `{ "error", "message" }`. `r-object` surfaces that message (e.g., `account broker: the shared account is signed out (HTTP 503)`) without caching it as a Roblox refusal. `HTTP 429` responses with `Retry-After` are retried after waiting.

### Roblox Studio's account

With `R_OBJECT_STUDIO_COOKIE=1`, `r-object` uses the account signed in to Roblox Studio on this machine when no other account credential is set: no broker credentials and no cookie in the environment or env files. It is off by default, and any value other than `1` leaves it off. r-interface reads the same variable, so one setting covers both tools.

`r-object` reads that account's `.ROBLOSECURITY` cookie from where Studio keeps it:
- **Windows:** Windows Credential Manager, in the generic credentials Studio writes under `https://www.roblox.com:RobloxStudioAuth` (the signed-in account's user id, then that account's cookie). Older Studio builds kept it in the registry (`HKCU\Software\Roblox\RobloxStudioBrowser\roblox.com`), which is read when the Credential Manager has none.
- **macOS:** Studio's cookie file, `~/Library/HTTPStorages/com.Roblox.RobloxStudio.binarycookies`: the entries Studio keeps its sign-in in (`/RobloxStudioAuth/userid`, the signed-in account's user id, and `/RobloxStudioAuth/.ROBLOSECURITY<user id>`, its cookie), read as the Credential Manager's are, else a cookie named `.ROBLOSECURITY` itself.
- **Other platforms:** not available.

From there it is handled like any other cookie: sent only to `https://assetdelivery.roblox.com`, never printed, logged, cached or written anywhere. `r-object` reports where the account came from (`studio (Windows Credential Manager)`) and the source's status (`off (set R_OBJECT_STUDIO_COOKIE=1)`, `not found`, `found (<store>)`, `unreadable: <reason>`), never the value.

Child processes still get `R_OBJECT_STUDIO_COOKIE` itself, which is only a setting and not a credential, so `r-object`'s render service and r-interface read the account themselves; the cookie never leaves the process that read it. A render service that is already running keeps the setting it was started with.

The cookie is your own account, with all its access: turn this on only on a machine you alone use, and prefer an [Open Cloud API key](#open-cloud-api-key) where one is enough.

## Texture caches and streaming

- **KTX2 transcodes:** Image assets and `SurfaceAppearance` texture packs use Roblox's KTX2 transcodes (BC1/BC3 with Roblox-generated mipmaps) to match Studio, falling back to the uploaded image if no transcode exists. Set `R_OBJECT_TRANSCODES=0` to force raw uploaded images, or `R_OBJECT_TRANSCODES=phone` to draw the transcodes phones draw (ETC2, decoded on the CPU) instead of the desktop ones. `r-object` asks for the transcode version today's Roblox clients ask for (8) and, where Roblox has no version-8 transcode yet, uses the older one (7rdo) as a client does; set `R_OBJECT_TRANSCODE_VERSION=7rdo` to draw the older ones (what Roblox Studio 0.741 drew).
- **Transcodes still being made:** Roblox makes a transcode the first time anyone asks for it: half of those measured were ready within 10 seconds, nine in ten within 25. `r-object` waits up to 30 seconds for one (the prefetch asks for all of a scene's together, so a scene waits 30 seconds at most). If it is still not ready, or not cached when running `--offline`, `r-object` draws the uploaded image in its place and lists it under `missing` (for example `rbxassetid://N: Roblox is still making its texture transcode (HTTP 406); drew the uploaded image instead`). The upload is never kept in the texture cache in place of the transcode, so the transcode is drawn once it exists (Roblox is asked again after ten minutes, or longer for one that has been in the making longer). A `SurfaceAppearance` whose texture pack layers did not load draws its individual maps and is listed the same way.
- **Full-size uploads:** A `MaterialVariant`'s maps that no texture pack lists are downloaded at their full size (assetdelivery's `Original` representation, up to 4096 x 4096; the default download of an image is at most 1024 x 1024), as Roblox clients make their pack from them ([materials.md](materials.md)). An image uploaded at 1024 x 1024 or less has no full-size upload apart from its download, which is then used. A full-size upload that cannot be had (offline and not cached, or refused) is replaced by the download and listed under `missing`, and never kept in the texture cache in its place.
- **Mesh levels of detail:** A mesh is downloaded in the form Roblox clients draw it: the level-of-detail representation Roblox makes of it, which holds the mesh at full detail and, for a mesh uploaded without levels or with older ones, the levels Roblox generated (`--lod` draws those levels). Where that representation cannot be had, `r-object` uses the uploaded file, which at full detail is the same mesh. Set `R_OBJECT_MESH_LODS=0` to use the uploaded files only.
- **Mipmaps of image files:** A colour image `r-object` has no transcode for (a local content or `file://` image, or an upload without a transcode) gets the mip chain a Roblox client builds for an image file it loads: averaged on the stored values, the colour under transparent texels included as it is, pairs rounded half up, and a side of odd length halved by a two-tap filter (`r_object_image::generate_mips_client`). Minified, such textures stay as bright as the client draws them: thin lines on transparent texels are within a few percent of the client's brightness at 1 to 16 texels a pixel.
- **Prepared GPU textures:** Decoded GPU-ready textures are cached in `<state dir>/textures/<code>` (4 GB LRU budget by default; override with `R_OBJECT_TEXTURE_FILES_MB`) so uploads require a single read and copy per mip level. `<code>` is a hash of the texture-decoding code and locked dependencies (`render/texels.rs`, transcode joining and selection, `r-object-image`), so builds whose texture code differs never share cache files, and a rebuild that leaves that code alone keeps the cache. A texture drawn from a stand-in (the uploaded image, or an older transcode version than the one asked for) is not cached, so the wanted one is drawn once it can be fetched.
- **Mip residency:** Material maps stream only from the finest mip level that the current camera views sample, and the visual output is unchanged. Viewing a large place from a distance, for example, reads ~100 MB instead of 1.46 GB. Set `R_OBJECT_RESIDENCY=off` to load full mip chains. For static-camera videos, feedback is gathered once for visible parts and remaining parts load in full.

## Disk use and shared storage

Renders, Studio captures, and downloaded assets can accumulate tens of gigabytes. The sections below cover what `r-object` does to keep disk use down.

### Shared content store

By default, checkouts, builds, and state directories on the same machine share downloads (`assets/`), prepared textures (`textures/<code>/`), GUI images (`guis/<r-interface build>-<code>/`), refusal records, Vulkan pipeline caches, and GPU selection through a user-level content store (see [building.md](building.md) for default path; set `R_OBJECT_STORE=<dir>` to relocate or `R_OBJECT_STORE=0` to disable).

- When a state directory needs a file, it hard-links it from the store (validating asset metadata/size or texture/GUI headers) or from another state directory registered in `state-dirs.txt`. New downloads and prepared files are published back to the store via atomic rename.
- Eviction is LRU with a default limit of 4096 MB (`R_OBJECT_STORE_MB`), checked at most once per hour.
- Sharing cuts cold startup: a fresh clone's first 4K map clip, for example, drops from 49–89 s to 4.4–4.8 s.
- To link downloads from another tool's cache directory without moving them into the store, set `R_OBJECT_SHARED_STATE_DIRS=<dir>;<dir>`.

### Output and capture deduplication

- **Calibration images:** Calibration runs only write `studio.png` and `r-object.png` by default. `diff.png` and `side-by-side.png` are generated only when `R_OBJECT_DIFF_IMAGES=1` (always enabled for `r-object compare`), or on demand with `python tools/analysis/side_by_side.py <experiment or dir>`.
- **Keeping snapshots:** `python tools/keep.py <tag> [filter]` saves `r-object.png` and `background.png` as hard links named `<tag>.png` / `<tag>-background.png`, which take zero extra disk space until overwritten.
- **Unchanged writes:** Rewriting a file with identical bytes updates its timestamp without rewriting disk blocks, so its hard links stay intact. Fast PNG outputs use adaptive row filtering (23–37% smaller than the Up filter for ~1 ms extra per image).
- **Cleanup (`r-object clean`):** Deduplicates identical files within each category (`out/` PNGs, downloaded assets including shared state dirs, Studio captures, and decoded material packs; never linking captures against `out/`). Flags:
  - `--dry-run`: report savings without changing files.
  - `--older-than <days>`: delete `diff.png` and `side-by-side.png` under `out/` older than `<days>`.
  - `--out <dir>`: target a different output directory.

> [!WARNING]
> Files under `out/` and `<state dir>` may be hard-linked under multiple paths. `r-object` always replaces files atomically via rename so other links stay untouched. If you overwrite files manually, remove the target first (e.g., `cp --remove-destination`) rather than writing in place, or you will mutate every hard link.
