# r-interface — Offline Renderer for Roblox UI

`r-interface` runs Roblox UI code in an emulated engine outside Roblox, lays it out to match Roblox Studio, and renders it at Studio's device scale. It supports UI Labs, Flipbook, Vide, React/Roact, and Fusion stories, raw Luau modules, saved `.rbxm`/`.rbxmx` trees, and test fixtures.

All layout and compositing rules are calibrated against lossless Roblox Studio captures and numeric dumps, so humans and coding agents can preview, test, and debug UI without opening Studio.

Not affiliated with, endorsed by or sponsored by Roblox Corporation. Roblox is a trademark of Roblox Corporation.

> [!NOTE]
> Nearly all of the code in this repository was written by Anthropic's Claude under maintainer direction. Layout and pixel accuracy are measured against Roblox Studio and verified by automated tests and golden images, but Claude wrote almost all of the implementation.

<a href="https://anime-vanguards.github.io/r-interface/">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="https://anime-vanguards.github.io/r-interface/summary-dark.svg">
<img src="https://anime-vanguards.github.io/r-interface/summary.svg" width="640" alt="r-interface's share of CI checks that match Roblox, per category">
</picture>
</a>

<img src="docs/media/studio-vs-r-interface-settings.jpg" width="100%" alt="A game's settings window captured in Roblox Studio on the left and rendered by r-interface on the right; the two look the same">

A live game's settings window rendered from its unmodified Luau and assets: Roblox Studio on the left, `r-interface` on the right. `r-interface compare` measured **100% exact pixels** (every channel within 2/255) and **206 / 206** identical layout rects (1200x900 at 1.5x device scale, 2026-09-30).

<a href="docs/media/settings-window.mp4"><img src="docs/media/settings-window.webp" width="880" alt="The same settings window running offline: its rows fade in as it opens, the pointer opens the Graphics and Audio tabs, returns to Gameplay and switches two settings on and off"></a>

The same window running offline at 60 FPS with scripted input (`--actions`): rows fade in on open, the pointer switches to Graphics and Audio, returns to Gameplay, and toggles two settings. Captured in one command via `r-interface sequence`. [Full-quality MP4](docs/media/settings-window.mp4).

<details>
<summary>One more window from the same game</summary>

<img src="docs/media/studio-vs-r-interface-challenges.jpg" width="100%" alt="A challenges window with three challenge rows and Play buttons, in Roblox Studio and in r-interface">

A challenges window: 100% exact pixels and 319 / 319 identical layout rects.

</details>

<img src="docs/media/storybook.jpg" width="100%" alt="The r-interface desktop storybook: a story catalog on the left, a button showcase story in the middle with one button hovered, the story's controls and a frame-time profiler on the right">

The desktop storybook (`r-interface native`): browse project stories, interact with mouse and keyboard, tweak controls live, and inspect frame timings.

## Key capabilities

- **Pixel-accurate headless renders (`r-interface render`)** — Outputs `render.png` and `scene.json` (every node's rect, visual styles, glyph positions, and draw order), one-shot or via a warm local render service.
- **Interactive desktop storybook & WebAssembly build** — Preview stories live with pointer/keyboard input, reactive controls, and a built-in profiler on desktop (`r-interface native`) or in the browser (Wasm).
- **Animation & before/after diffs (`r-interface sequence`, `r-interface diff`)** — Replay timed input scripts, export frame-by-frame PNGs, layout traces, and MP4 videos, or compare a story at any Git commit against your working tree.
- **Studio parity checks (`r-interface compare`)** — Capture the same story in Roblox Studio and diff both layout rects and pixels side by side.
- **Text-first inspection (`inspect`)** — Query the laid-out tree, hit-test coordinates, generate zoomed crops, and diff two renders. It is built so humans and agents can debug quickly.

## Quick start

### Option 1: Install a release binary (`r-interface`)

Download a prebuilt zip from [Releases](https://github.com/Anime-Vanguards/r-interface/releases) and extract `r-interface`, or add it to `rokit.toml`:

```toml
r-interface = "Anime-Vanguards/r-interface@0.1.0"
```

For nightly builds of `main` between releases, see the [canary](https://github.com/Anime-Vanguards/r-interface/releases/tag/canary) prerelease (untested as a release and may break).

Verify the install and launch or render:

```sh
r-interface --version
r-interface path/to/your-project                                                # Open desktop storybook
r-interface render --story src/Button.story.luau --project . --dir out/Button   # Headless render
r-interface sweep                                                               # Render all stories & group failures
r-interface diff --git-ref HEAD --story src/Button.story.luau                   # Diff working tree vs. commit
```

What works out of the box with a release binary:
- **Rojo & Wally auto-detection:** Run inside a Rojo project folder and `r-interface` automatically mounts `default.project.json` (or the sole `*.project.json`), or pass `--rojo <file>`. In a Wally package whose `default.project.json` is the package's own tree, it mounts the one DataModel project beside it that mounts the story instead ([docs/projects.md](docs/projects.md#rojo-projects-and-explicit-mounts)).
- **Story frameworks:** UI Labs and [Flipbook](docs/stories.md#flipbook-stories-and-storybooks) stories (React, Roact, Fusion, Vide) work without extra setup.
- **Assets & 3D viewports:** Reads built-in fonts and textures from your local Roblox Studio install, downloads uncached assets and cloud fonts automatically, and renders `ViewportFrame` 3D content via [r-object](docs/viewports.md) if installed. PNG renders and the storybook require a GPU driver.
- **Bug reports:** If stories fail, run `r-interface debug-report` to generate a shareable diagnostic summary ([docs/setup.md](docs/setup.md#when-stories-fail-r-interface-debug-report)).

See [docs/setup.md](docs/setup.md#release-binaries) for supported platforms, state paths, and download verification.

### Option 2: Build from source (Node CLI + native binary)

Build from source to use the Node CLI (`cli/r-interface.mjs`) or the Studio comparison tools, or to contribute. You need **Rust 1.90+** with a C++ toolchain, **Node 18+**, and a **Roblox Studio install** (for fonts and `rbxasset://` textures; `r-interface` ships none). See [docs/setup.md](docs/setup.md).

```powershell
git clone https://github.com/Anime-Vanguards/r-interface
cd r-interface
npm install
node cli/r-interface.mjs render --project examples/project --story examples/project/src/ReplicatedStorage/Stories/Button.story.luau --viewport 800x400
node cli/inspect.mjs tree out/Button --depth 6
npm run native -- --project examples/project
```

The first run compiles `r-interface` (takes a few minutes). `render` writes `render.png`, `scene.json`, and `summary.json` into `out/Button/`; `inspect tree` prints the laid-out hierarchy; `npm run native` opens the desktop storybook. To point at your own project, use `--project` / `R_INTERFACE_PROJECT` and configure places in `r-interface.json` ([docs/projects.md](docs/projects.md)). Run `node cli/r-interface.mjs doctor` to verify your toolchain and environment.


## Documentation

- **Getting started:** [Setup & release binaries](docs/setup.md) · [Projects, places & Rojo](docs/projects.md) · [Stories, controls & actions](docs/stories.md)
- **Workflows:** [Playing a place live (`r-interface play`)](docs/play.md) · [CLI rendering, sequences, sweeps & profiling](docs/render.md) · [Desktop storybook](docs/storybook.md) · [Comparing with Studio](docs/studio.md) · [Browser / WebAssembly build](docs/web.md)
- **Integrations & services:** [Live sessions & render service HTTP API](docs/live-preview.md) · [Assets, API key, cookies & broker](docs/assets.md) · [ViewportFrames with r-object](docs/viewports.md)
- **Measured Studio rules:** [Layout](docs/layout.md) · [Text & fonts](docs/text.md) · [Images, CanvasGroups, strokes, gradients & shadows](docs/images.md) · [Input & scrolling](docs/interaction.md)
- **Internals:** [Architecture & emulator dependency](docs/how-it-works.md) · [Testing & goldens](docs/testing.md) · [Full docs index](docs/README.md)

## Status and known limitations

`r-interface` is used daily by its maintainers, with Windows as the primary platform. On a benchmark of 44 live game stories compared against Studio at 1.5x scale (2026-09-30), **99.99994%** of pixels matched within 2/255 and **8,384 / 8,385** layout rects matched exactly. CLI flags and schemas may still evolve.


Current limitations:
- **3D UI:** `ViewportFrame`s render via `r-object` when installed ([docs/viewports.md](docs/viewports.md)); world-space `SurfaceGui`s and `BillboardGui`s are not rendered directly by `r-interface`.
- **Interactive state:** Plain `render` captures a single timestamp (`--time`); hover/click/scroll states require `--actions` or the desktop storybook.
- **Minor pixel differences:** Small sub-pixel edge differences remain on color emoji edges, single pixels at thin `Path2D` corners, rotated image edges within 0.01 px of a pixel center, single pixels of some minified semi-transparent textures (3 to 4 levels), and color steps on rotated `UIGradient`s.
- **Text rendering modes:** Roblox switches between whole-pixel and quarter-pixel text via a server flag. `r-interface` implements both and defaults to production's current whole-pixel mode (`--text-subpixel on` selects quarter-pixel; see [docs/text.md](docs/text.md#text-modes)).
- **Blurred text `UIShadow`:** `UIShadow` with `Mode = Text` and `BlurRadius > 0` glows from each glyph's distance field as Studio 0.747 does (color emoji in their own colors, underlines and strikethroughs too). Two differences remain: in quarter-pixel text mode a glyph's glow can sit a pixel off, and at device scale 3 a glow one pixel wide (`BlurRadius` 1) rounds the corners of glyphs a little more in Studio. `Inset`, `ShowBehindParent`, and unblurred text shadows match exactly.
- **Partial story runs:** Stories that rely on Studio-only instances or unemulated services, or that yield while mounting, run as far as they can; `r-interface sweep` classifies these separately from renderer bugs.

## Contributing, security, and license

- **Contributing:** [CONTRIBUTING.md](CONTRIBUTING.md) (coding agents: [AGENTS.md](AGENTS.md))
- **Security:** [SECURITY.md](SECURITY.md) (private vulnerability reporting & credential handling)
- **Support & conduct:** [SUPPORT.md](SUPPORT.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
- **License:** GPL-2.0-or-later ([LICENSE](LICENSE), [NOTICE](NOTICE)). Compiled binaries bundle third-party components (FreeType, Luau, Lune, Rust crates) and are distributed under GPL-3.0-or-later; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Not affiliated with or endorsed by Roblox Corporation. Roblox, Roblox Studio, and Luau are trademarks of Roblox Corporation.
