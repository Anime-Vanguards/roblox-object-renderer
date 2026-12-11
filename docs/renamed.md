# Renamed

roblox-object-renderer (`ror`) is now r-object. The repository, its crates, its binary and every name derived from
them changed with the rename. The old names are not read any more: an old environment variable, header, attribute or
schema is ignored or refused, not mapped. The tables below list each change and, where something you keep on disk or
in a place has to change too, what to do.

## Repository and install

| Was | Now |
|---|---|
| `github.com/Anime-Vanguards/roblox-object-renderer` | `github.com/Anime-Vanguards/r-object` |
| parity page (GitHub Pages) path `/roblox-object-renderer/` | `/r-object/`, on the same host |
| rokit line `ror = "<owner>/roblox-object-renderer@<version>"` | `r-object = "<owner>/r-object@<version>"` (the README's quick start has the whole line) |
| release zips `ror-<version>-<os>-<arch>.zip` | `r-object-<version>-<os>-<arch>.zip` |
| canary zips `ror-canary-<os>-<arch>.zip` | `r-object-canary-<os>-<arch>.zip` |
| binary `ror` (`ror.exe`) | `r-object` (`r-object.exe`) |
| sibling projects roblox-engine-emulator (`ree`) and roblox-ui-renderer (`rur`) | r-engine and r-interface |

## Crates

| Was | Now |
|---|---|
| `ror` (lib `ror`) | `r-object` (lib `r_object`) |
| `ror-archive`, `ror-assets`, `ror-image`, `ror-mesh` | `r-object-archive`, `r-object-assets`, `r-object-image`, `r-object-mesh` (libs `r_object_archive`, ...) |
| folders `crates/ror`, `crates/ror-*` | `crates/r-object`, `crates/r-object-*` |

## Environment variables

Every `ROR_` variable is now `R_OBJECT_` (`ROR_STATE_DIR` is `R_OBJECT_STATE_DIR`, `ROR_STORE` is `R_OBJECT_STORE`).
The variables r-object reads from r-interface's set changed from `RUR_` to `R_INTERFACE_` (`RUR_HOME` is
`R_INTERFACE_HOME`). Names that are more than a prefix swap:

| Was | Now |
|---|---|
| `ROR_RUR` | `R_OBJECT_R_INTERFACE` |
| `ROR_RUR_DIRECT` | `R_OBJECT_R_INTERFACE_DIRECT` |
| `ROR_RUR_INVALID_PREFIX` | `R_OBJECT_R_INTERFACE_INVALID_PREFIX` |
| `ROR_REE` | `R_OBJECT_R_ENGINE` |
| `RUR_NATIVE_ENGINE` | `R_INTERFACE_BIN` |
| `RUR_NATIVE_ASSET_MB` | `R_INTERFACE_ASSET_MB` |

## Folders and files

| Was | Now |
|---|---|
| shared asset store `%LOCALAPPDATA%\ror\store` | `%LOCALAPPDATA%\r-object\store` |
| `$XDG_CACHE_HOME/ror/store`, `~/.cache/ror/store` | `$XDG_CACHE_HOME/r-object/store`, `~/.cache/r-object/store` |
| default capture place `ror-capture.rbxl` | `r-object-capture.rbxl` |
| comparison and calibration images `ror.png`, `ror-<part>.png` | `r-object.png`, `r-object-<part>.png` |
| temporary files and folders `ror-*` | `r-object-*` |
| scene board frames `<case>.ror.webp` | `<case>.r-object.webp` |

r-object does not look in the old store folder. To keep the assets it already downloaded, move
`%LOCALAPPDATA%\ror\store` (or `~/.cache/ror/store`) to the new path before the first run. `r-object studio open`
makes the capture place again under its new name.

## HTTP headers (render service)

| Was | Now |
|---|---|
| `X-ROR` | `X-R-Object` |
| `X-ROR-Token`, `X-ROR-Offline`, `X-ROR-Generation`, `X-ROR-Notes`, `X-ROR-Setting`, `X-ROR-Unasked` | `X-R-Object-Token`, `X-R-Object-Offline`, `X-R-Object-Generation`, `X-R-Object-Notes`, `X-R-Object-Setting`, `X-R-Object-Unasked` |
| `X-RUR`, `X-RUR-Token` (r-interface's service) | `X-R-Interface`, `X-R-Interface-Token` |
| `x-rur-pixels` | `x-r-interface-pixels` |

A client that still sends `X-ROR: 1` is refused like any request without the header.

## In your places and models

| Was | Now |
|---|---|
| part attribute `RorShadowOnly` | `RObjectShadowOnly` |
| Lighting attribute `RorNoSunShadowMaps` | `RObjectNoSunShadowMaps` |
| cost loop: removed instances in `ServerStorage.RorCostRemoved`, edited instances tagged `RorCostKeys` | `ServerStorage.RObjectCostRemoved`, `RObjectCostKeys` |
| other instance names and attributes r-object creates (`Ror...`) | `RObject...` |
| Luau globals `_G.__ror_model`, `_G.__ror_materials`, `_G.__ror_timeline` and the other `__ror_*` | `_G.__r_object_model`, `_G.__r_object_materials`, `_G.__r_object_timeline`, `__r_object_*` |

Set the new attribute names on models that use the old ones. To revert cost-loop edits made before the rename, rename
`ServerStorage.RorCostRemoved` to `RObjectCostRemoved` and the `RorCostKeys` tag to `RObjectCostKeys` first.

## JSON schemas and identifiers

| Was | Now |
|---|---|
| edits files `"schema": "ror-edits/1"` | `"schema": "r-object-edits/1"` |
| cost outputs `ror-cost-analysis/1`, `ror-cost-changes/1`, `ror-cost-explain/1`, `ror-cost-timeline/1`, `ror-cost-timeline-explain/1`, `ror-cost-tree/1`, `ror-cost-whatif/1` | `r-object-cost-analysis/1`, `r-object-cost-changes/1`, ... (same suffixes) |
| HTTP user agent `ror-assets/0.1` | `r-object-assets/0.1` |
| Studio MCP client name `ror` | `r-object` |

An edits file that still says `"schema": "ror-edits/1"` is refused: change the line, or drop it (the field is
optional). The formats themselves did not change, so their versions stay at 1.
