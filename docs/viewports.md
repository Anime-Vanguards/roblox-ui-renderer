# Rendering 3D ViewportFrames

`r-interface` renders `ViewportFrame` contents by exporting a content-addressed 3D snapshot (models, camera, lighting, background fill, and place materials) to a persistent 3D worker process, then compositing the resulting PNG through the normal UI image pipeline. `WorldModel` descendants are traversed as containers, and the previous image stays visible while a new snapshot renders.

Without a 3D worker installed, `ViewportFrame`s render only their background fill (matching an empty Studio viewport) and diagnostics explain how to install `r-object`.

## Studio compositing rules

Measured in Studio 0.747 (`fixtures/viewport-probe-fade.luau`, `viewport-probe-layer.luau`, `viewport-probe-materials.luau`):
- Studio renders the 3D world at the frame's **logical size** (independent of DPI scale) into a render target cleared to `BackgroundColor3` at opacity `1 - BackgroundTransparency`, then composites that target as the frame's image.
- Because the background fill and 3D scene share one layer, `ImageColor3`, `ImageTransparency`, `UIGradient`, `UICorner`, and `Rotation` apply to both together (at `ImageTransparency = 1`, only the border remains).
- Borders, `UIStroke`, and GUI children render separately on top without being tinted or faded by `ImageColor3`/`ImageTransparency`.
- How many samples a part's edge has depends on the graphics quality level and the device scale (Studio 0.747 and 0.750). Below scale 2: one at levels 1-16 (hard edges), two at level 17, four from level 18. At scale 2 and up: four at every level measured.
- With two or four samples, part edges average against the full-strength `BackgroundColor3` regardless of `BackgroundTransparency`, so a frame at `BackgroundTransparency = 1` shows a thin outline in its `BackgroundColor3`. With one sample there is no outline. At 1.5x DPI, upscaling softens part edges across ~3 device pixels.
- `r-interface` draws `ViewportFrame`s for level 21, the highest, so a render below scale 2 has the outline where a Studio or client at a low level has none. `r-interface compare` draws them for the level that Studio was at ([studio.md](studio.md#graphics-quality-level)), and `r-interface play --quality` for the level it is given.
- Parts use the place's material generation (places without `MaterialService.Use2022Materials` use pre-2022 materials; configure per root via `use2022Materials` in [r-interface.json](projects.md#additional-r-interfacejson-settings)).

## Installing `r-object`

[r-object](https://github.com/Anime-Vanguards/r-object) (`r-object` 0.5.0+) provides `r-object viewport-worker`, which `r-interface` spawns automatically across CLI renders, release binaries, and the desktop storybook (no Node.js or `r-interface` checkout required).

Install `r-object` using any of:
- `rokit add --global Anime-Vanguards/r-object r-object` (rokit puts it on your `PATH`);
- Download a release zip from [r-object Releases](https://github.com/Anime-Vanguards/r-object/releases) and put `r-object` on your `PATH` (or set `R_INTERFACE_VIEWPORT_WORKER` to its path).
- Build a sibling checkout alongside `r-interface` (`cargo build --release` in `../r-object`).

Lookup order: `R_INTERFACE_VIEWPORT_WORKER` → `../r-object/target/release/r-object` (source builds only) → `r-object` on `PATH`. If an older `r-object` binary lacks `viewport-worker`, diagnostics report its version.

## Worker JSON protocol

`r-interface` (`native/src/viewports.rs`) launches `<executable> viewport-worker [--offline]` and communicates over stdin/stdout using one JSON object per line, one request at a time. The worker shuts down when its stdin closes. Any compatible executable can substitute for `r-object`:

| Request | Reply |
|---|---|
| `{ "viewport": <snapshot>, "out": "<file.png>" }` | `{ "file": "<file.png>", "background": true }` or `{ "error": "..." }` |
| `{ "command": "catalog", "av": "<project dir>" }` *(optional)* | `{ "bundles": ["<key>", ...] }` |
| `{ "command": "bundle", "av": "<project dir>", "path": "<key>", "out": "<file.rbxm>" }` *(optional)* | `{ "file": "<file.rbxm>" }` |

**Snapshot contents:**
- Logical `width`/`height` (capped at 2048 px per axis), `CurrentCamera` (`CFrame` + `FieldOfView`), and `background` (`color` `0..1`, `transparency`).
- `instances`: `ViewportFrame` first (`Ambient`, `LightColor`, `LightDirection`), followed by descendants (`MeshPart`s include `InitialSize` for `Size / InitialSize` scaling), plus the place's `MaterialService` (`Use2022MaterialsXml` and `MaterialVariant`s) as an additional root.
- `quality` (whole number, 1-21) and `deviceScale` (above 0, at most 8): the graphics quality level and GUI scale the frame is seen at, from which the worker picks its edge samples. Both are added when the picture is asked for and are not part of the snapshot's hash in the image URI. A render scale above 8 is sent as 8, which draws the same edges. `r-object` 0.24.0 and older ignore both fields and always draw four samples.
- If the worker renders over `background`, it returns `"background": true`. If it returns a transparent PNG instead, `r-interface` composites it over the fill (`opacity = c + b * (1 - c)`).

**Caching & timeouts:**
- Rapid viewport updates coalesce so each slot keeps only its latest render. If a request takes longer than 90 seconds, `r-interface` terminates the worker and spawns a fresh one on the next job.
- One-shot renders persist the newest 512 rendered viewport PNGs in `<state dir>/viewports-persisted/` keyed by snapshot hash, quality level, device scale and worker build, so repeated renders do not start the worker.
- `catalog`/`bundle` are optional lazy-model hooks (`R_INTERFACE_BUNDLE_MANIFEST` keys the catalog cache); `r-object`'s stock worker handles `viewport` (and `asset`, see `r-object`'s `docs/viewport-worker.md`).


## Smoke test

With `r-object` installed:

```powershell
node cli/r-interface.mjs render --fixture fixtures/viewport-models.luau --viewport 820x360 --scale 1 --out out/viewport-models --no-service
node tools/tests/viewports.mjs
```
