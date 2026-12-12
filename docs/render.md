# Rendering from the command line

CLI reference for `node cli/r-interface.mjs` (or `npm run r-interface -- <command>`), standalone `r-interface` subcommands, frame-by-frame sequences, Git diffs, sweeps, profiling, and text-first inspection.

## Command overview

| Command | Purpose |
|---|---|
| `r-interface render --story <file>` | Render a story (or `--module`, `--model`, `--fixture`, `--scene`) to PNG and `scene.json` |
| `r-interface sequence --story <file>` | Capture an animation frame by frame as PNGs, layout trace, and MP4 videos |
| `r-interface stories [--place <name>\|all]` | List stories discovered in the project |
| `r-interface sweep` | Render every story in the project and group failures by root cause |
| `r-interface compare --story <file>` | Capture in Roblox Studio and offline, diffing layout rects and pixels ([studio.md](studio.md)) |
| `r-interface diff --git-ref <ref> --story <file>` | Render a story at `<ref>` vs. your working tree and diff layout + pixels |
| `r-interface cost --story <file>` | Deterministic UI cost pass: quads/glyphs, overdraw, CanvasGroup RT bytes, hidden DOM, sequence layout churn, and an unmeasured draw/batch model ([cost.md](cost.md)) |
| `r-interface cost compare <before> <after>` | Deterministic A/B diff between two `cost.json` reports ([cost.md](cost.md)) |
| `r-interface record --harness <file.luau>` | Run a Luau harness in play mode and record the 3D `Workspace` for `r-object` |
| `r-interface profile diff <before> <after>` | Compare two engine profiles ([Profiles](#profiles---profile)) |
| `r-interface profile view <dir> [<dir2>]` | Interactive terminal viewer for a profile or diff ([Profiles](#profiles---profile)) |
| `r-interface profile render <dir> --view <name\|all> --out <path>` | Export profile viewer screens to PNG, SVG, or text |
| `r-interface native` | Launch the interactive desktop storybook ([storybook.md](storybook.md)) |
| `r-interface doctor [--fix]` / `r-interface clean` / `r-interface selftest` | Check environment, prune output dir, run offline selftests |

In this table `r-interface` is the Node CLI, `node cli/r-interface.mjs` (`npm run r-interface -- <command>`). Its `sweep`, `diff`, `cost`, `play` and `profile` hand their arguments to the `r-interface` binary's own, so release binaries support them identically without Node; `compare`, `stories`, `native`, `doctor`, `clean` and `selftest` are the Node CLI's alone.

**Global flags & environment:** `--state-dir <dir>` (`R_INTERFACE_STATE_DIR`), `R_INTERFACE_OUT_DIR`, `--json` (JSON-only stdout), `--isolated`, and `--no-service` ([live-preview.md](live-preview.md#how-a-render-runs)).

## Render

```powershell
node cli/r-interface.mjs render --story path/to/Button.story.luau --viewport 1200x900 --time 1
```

### Key options

| Option | Description |
|---|---|
| `--story`, `--module`, `--model`, `--fixture`, `--scene` | Input source ([stories.md](stories.md)). `--scene` renders a saved `scene.json` without running Luau. |
| `--project`, `--place`, `--roots`, `--rojo`, `--mount` | Project mounting ([projects.md](projects.md)). Defaults to `R_INTERFACE_PROJECT` or `examples/project`; stories outside mounted roots mount under `ReplicatedStorage.RInterfaceFixtures`. |
| `--viewport WxH`, `--scale N` | Logical viewport size (default `1920x1080`) and DPI scale (default `1.5`). Append `@physical` (e.g., `1800x1350@physical`) or use `--viewport-from <ref.png>` to divide physical pixels by `--scale`. |
| `--glyph-scale R` | Lay the UI out and rasterize its text at `R` device pixels per GUI pixel, and draw the picture at `--scale` with the text magnified from those rasters (bilinear), the way a Roblox client draws a `SurfaceGui` (`R = 1`: one texel per canvas pixel). Frames, images and strokes stay sharp at `--scale`. Use it for an image of a `SurfaceGui` seen magnified, e.g. `--scale 12 --glyph-scale 1` ([text.md](text.md#text-on-a-surfacegui)). `scene.json` then holds `viewport.glyphScale` beside `scale`. Off by default. |
| `--time S` | Virtual seconds to simulate scripts and tweens before capturing (snaps to nearest 60 Hz frame). |
| `--background r,g,b\|transparent\|sky` | Background fill (`transparent` writes straight alpha in `render.png`; `sky` draws the sky a client shows behind its GUI: [the Sky backdrop](#the-sky-backdrop---background-sky)). |
| `--out <dir>`, `--tag <name>`, `--keep` | Output location (default `out/<name>`, optional `<out>/<name>/` subfolder, or numbered sibling with `--keep`). |
| `--no-png`, `--offline` | Skip PNG rasterization; disallow HTTP asset downloads. |
| `--placeholders` | Draw missing images as magenta/black checkerboards labeled with their asset ID (off by default to match Studio). Placeholders stay inside `<out>/assets/` and never enter the shared cache; images remain listed in `missingImages`. |
| `--controls JSON\|file` | Initial control values (e.g., `'{"Group.Name": 2}'`). List available controls with `node cli/controls.mjs`. |
| `--actions JSON\|file` | Scripted mouse/keyboard input timeline ([stories.md](stories.md#timed-input---actions)). |
| `--rotation-clipping enabled\|disabled` | Toggle modern Roblox clipping of rotated descendants (default `enabled`). |
| `--mode edit\|play`, `--device desktop\|touch\|gamepad`, `--player <name>`, `--place-id <n>`, `--topbar-inset <px>` | Emulated client environment settings. In play mode the top-bar inset is 58 (a client's top bar) unless given, and Roblox's own GUI is drawn over the story's ([Roblox's own GUI](#robloxs-own-gui)); `--topbar-inset 0` shows a client without it. |
| `--run-context loopback`, `--server-harness <file>`, `--latency <frames>` | With `--mode play`: the story runs on the client of a server and client in one run (the engine's "Loopback run context"). The server mounts the project and runs the harness's `Server` (`{ Server = function(Context) ... end }`; without it, the place's own server scripts); the client's DataModel is the server's replicated copy, kept up to date, and remotes cross both ways. `--latency` delays each way by that many frames (default 1). |
| `--client-profile <preset\|file\|JSON>`, `--render-client <userId>` | The engine's client profile (repeatable: layers merged in order). In a loopback run a JSON array is a roster, one real client per entry, and `--render-client` picks whose screen the render shows (default: the first): [Several players in one run](#several-players-in-one-run). |
| `--snapshot-dir <dir>` | Mount Studio-only instances previously exported via `tools/sweep/studio-assets.mjs`. |

### Output files

Every render writes into `--out` (and prints diagnostics to stderr):
- `render.png`: physical-pixel RGBA8 image (straight alpha).
- `scene.json`: full laid-out tree, visual properties, glyph placements, and draw order.
- `summary.json`: status, script errors, unemulated APIs, missing images/fonts (stderr names the first images and why each failed), `styleLinks` (each `StyleLink` that styles nothing: no `StyleSheet`, or one that is not in the DataModel; also on stderr, and in `scene.json`'s `diagnostics.styleLinks`), per-stage timings, `culled` AutomaticSize nodes, `textLinesDropped`, `missingGlyphs`, and script `output`. `missingFonts` lists the cloud fonts that could not be downloaded, then the font families whose text was not drawn at all: neither the family nor the Source Sans Pro fallback had a face, as on a machine without Studio's fonts ([text.md](text.md#fonts-and-fallback)); `scene.json` names those in `diagnostics.unavailableFonts`. Like missing glyphs, missing fonts leave `status` as it is and don't make a sweep's story unclean; the sweep lists them per story and counts them under "Missing fonts".
- A render that could not draw its picture writes no `render.png` (and removes the one an earlier render left there): `summary.json` lists why under `renderErrors`, its `status` is `error`, its `failure` starts with `drawing failed:` (unless the story failed first) and its `png` is `null`, and `r-interface render` exits with code `2`, as for a story that failed. A viewport wider or taller than the GPU's texture limit (8192 px) is one; an element of any size is drawn, as only the part of it that shows needs a texture.
- `dependencies.json`: every source file required during the run.
- `manifest.json`, `glyphs.png`, and `assets/`: bundled glyph atlas and hard links to cached images.


For details on the background render service, kept runs, `--no-service`, and `--isolated`, see [live-preview.md](live-preview.md#how-a-render-runs).

## Sequence (frame-by-frame animation)

```powershell
node cli/r-interface.mjs sequence --story <file> --from 0 --to 4 --fps 60 --crop Stage
```

`r-interface sequence` mounts the story once and captures frames at `from + i / fps`. Whenever `fps` divides 60, frame `i` is pixel-identical to `r-interface render --time <t>`.

- **Range:** `--from` plus `--to` (exclusive), `--frames N`, or `--duration S` (default 1 s); `--fps` (default 60).
- **Cropping & options:** `--crop <node>` (bounding box on frame 0, rounded to even dimensions for video) or `--crop x,y,w,h`; `--pad px`; `--actions`; `--cursor` (draw the platform's default cursor at scripted pointer positions with hover, text, drag and click states at the device scale; off by default); `--no-png`; `--no-video`; `--scenes` (save every frame's `scene.json`); `--cost` (write per-frame deterministic `cost.json`, [cost.md](cost.md)).
- **Output (`out/<name>-sequence`):** `frames/00000.png`..., `trace.json` (per-frame position/size/rotation changes), `video.mp4` (H.264 BT.709 via `ffmpeg` from `PATH` or `R_INTERFACE_FFMPEG`), `video-quarter.mp4` (0.25x slow-motion), `cost.json` (with `--cost`), and `summary.json`.

## Rojo projects and explicit mounts

Use `--rojo <file.project.json>` or repeatable `--mount Service/Name=<dir|file>` without declaring `r-interface.json` places. Running a story with no project flags auto-detects the nearest `default.project.json` (or sole `*.project.json`). See [projects.md](projects.md#rojo-projects-and-explicit-mounts).

## Git ref renders and before/after diffs (`--git-ref`, `r-interface diff`)

- **`--git-ref <ref>`:** Extracts project roots, Rojo `$path`s, `--mount` sources, and the story from `<ref>` into `<state dir>/git-refs/` using a temporary Git index (with `core.longpaths` on Windows). Your working tree and index are left untouched. Files missing at `<ref>` (e.g., newly added stories or gitignored Wally `Packages/`) fall back to the working tree with a stderr note. Requires `git` on `PATH` (`native/src/gitref.rs`).
- **`r-interface diff --git-ref <ref> --story <file>` (the binary's `diff`):** Renders `<ref>` (`<out>/before`) and your working tree (`<out>/after`) concurrently in two processes. It prints summaries and up to 200 layout diffs (`- removed`, `+ added`, `~ changed`), and writes pixel differences into `<out>/diff.png` (unchanged pixels in grayscale; changes shaded yellow to red). Defaults `--out` to `out/<name>-diff`, accepts all `render` flags plus `--json`, and exits with code `2` if either side fails.

## Plugin UIs (`--plugin`)

Pass `--plugin` (or `--plugin '{"Theme":"Dark"}'` / JSON file to seed plugin settings) to expose a `plugin` global (`native/src/engine/story/plugin.luau`) with in-memory `GetSetting`/`SetSetting`, `CreateDockWidgetPluginGui` (returning a real `DockWidgetPluginGui` sized to the viewport and exported as additional layers), stub toolbars/actions/menus, and a mouse at `(0, 0)`.

## Full PlayerGuis (`--all-layers`, `--load`)

- **`--all-layers`:** Renders every enabled `ScreenGui` under `LocalPlayer.PlayerGui` and `CoreGui` (the story's own `RInterfaceStory` is in `CoreGui` in edit mode and in the `PlayerGui` in play mode, [stories.md](stories.md)) in Roblox's exact draw order (`native/src/engine/layers.rs`): `PlayerGui` below `CoreGui`, sorted by `DisplayOrder`, then by when each came into the `PlayerGui` (or `CoreGui`) or was last enabled, the latest on top (verified against lossless 9-ScreenGui Studio captures and 41 scenes in a 0.747 client). A move inside the `PlayerGui` (into a `Folder` of it) keeps the order; a subtree that comes in orders its `ScreenGui`s children first. `ScreenGui`s inside `GuiObject`s are layers of their own ([layout.md](layout.md)), drawn whatever holds them, also without `--all-layers` when they are inside the story's.
- **`--load Service/Name=<file.rbxm>`** (`.rbxmx` or a `.rbx` archive too)**:** Loads a saved model's top-level instances into a `Folder` at `Service/Name` before the story executes (handy for cloning a serialized playtest `PlayerGui`).

```powershell
node cli/r-interface.mjs render --fixture clone-playergui.luau --load "ServerStorage/Saved=playergui.rbxm" --all-layers --viewport 844x390 --scale 1
```

## World GUIs

A `SurfaceGui` or `BillboardGui` in a 3D scene can be drawn as a `ScreenGui` of its size holding its children (a model of
several such `ScreenGui`s draws many in one run). Give that `ScreenGui` the attribute `RInterfaceWorldGui` = `"BillboardGui"` or
`"SurfaceGui"` and its content is drawn as a Roblox client draws that kind's, measured in a 0.747 client at device scales 1
and 1.5:

- **`Path2D`** in either kind: its `Thickness + 1` strip drawn solid, without a `ScreenGui`'s soft edge, at 4 samples a
  pixel ([images.md](images.md#path2d)). Lines of `Thickness` 1, 2 and 4 are 2, 3 and 5 pixels wide.
- **`TextScaled` text in a `BillboardGui`:** a size rule of its own ([text.md](text.md#textscaled-in-a-billboardgui)).

Without the attribute (or with another value) a `ScreenGui` is a `ScreenGui`. The scene's layer for such a `ScreenGui`
names its kind (`"world": "BillboardGui"`), and the render service's summary counts them (`worldGuis`, when there are
any), so a caller can recognize an older r-interface, which draws them as `ScreenGui`s.

A GUI with `ClipsDescendants` off draws past its canvas. Mark the `Frame` that stands for the canvas (a child of the
`ScreenGui`, or one level further down, in a clipping cell) with the attribute `RInterfaceWorldCanvas` = `true`, and its
content is drawn as a client draws it there:

- An object whose own unrotated rect lies over the canvas is drawn whole, however far it runs past it.
- An object whose rect doesn't is left out, also when its stroke, its text or its rotation would reach the canvas. Its
  children are judged by their own rects. A `CanvasGroup` left out this way draws its content without grouping or clipping it.

The layer then says how far the content is drawn past each side of the canvas, left, top, right and bottom in GUI pixels
(`"reach": [56, 0, 0, 0]`), whatever the cell cuts off. The render service's summary lists the same numbers by
`DisplayOrder` (`worldReach`).

```lua
local screen = Instance.new("ScreenGui")
screen:SetAttribute("RInterfaceWorldGui", "BillboardGui") -- a billboard's content, laid out at the billboard's size
```

## Several players in one run

A loopback run (`--mode play --run-context loopback`) can hold several players: give `--client-profile` a roster, a JSON array of client profiles (inline or a file), and each entry becomes a real client of the one server, laid out and driven at its own profile's viewport and device. The engine's roster rules apply: each entry goes over the profile the other layers make, an entry without a user id takes the lowest free one, an entry after the first without a name is `Player<n>`, two entries can't share an id, and a roster lists 64 clients at most.

- **Who runs what:** the story or fixture mounts on the first client, the run's own. The harness (`--server-harness`) runs its `Server(Context)` once and its `Client(Context)` on every client: the others' first, in roster order, then the first's, as `r-engine run` starts them. With a roster the `Client` entry runs on the first client too, which a run of one client never does. Without a harness, the place's own scripts start on each side.
- **Actions:** one `--actions` timeline, its clock the server's from the join, drives every client. An action's `client` (a user id) names the client it goes to; without it, the first. Actions at the same `t` go in list order. A click, drag or wheel at a `node` finds the node in that client's own layout, and every move, down, wheel and up it becomes goes to that client. Two clients' input is separate: a press held on one lasts through another's click.
- **The picture:** `render.png` and `scene.json` show one client's screen, `--render-client <userId>`'s (default: the first). The first client's screen is the story, with `--all-layers` as ever; another client's is every enabled `ScreenGui` of its `PlayerGui` and `CoreGui`, laid out at its own viewport. To check two screens, render twice with the same arguments, each with its own `--render-client` and `--out`.
- **Output:** `diagnostics.output` holds every side's lines in the order they were written, each client's with `"side": "client"` and its `"userId"`, the server's with `"side": "server"`. The summary's lines and `--verbose` start with `[client <userId>]` or `[server]`.
- **Failures:** a harness entry that fails on any side, after a yield too, fails the render (`status` `error`, exit code `2`), as does a captured client that has left (`Context.Leave`). An action sent to a client that has left fails the run at its end, as an action whose node isn't found does. A `--render-client` or `client` id that no client of the run has is an error before anything runs, and the error names the option or action, the id and the run's clients; both need a loopback run. A client that can't start fails the run with its roster place and id, and a join the server's harness holds for 600 frames fails it too.
- **Not covered:** `r-interface compare` refuses a roster of several clients (its Studio or sim capture is one client's); live sessions (`--session`) and `r-interface sequence` take one client. The render service runs each such render in a VM of its own.
- **One client:** a run with a roster of one renders exactly as a run without a roster: neither has `side` or `userId` in its output, and neither runs its harness's `Client`.

`examples/trade` is a two-player trade: Ana (the story's client) offers an item, Bo's phone shows the offer, Bo taps Accept, and the server checks both by 1 s:

```powershell
node cli/r-interface.mjs render --fixture examples/trade/Offer.luau --roots examples/trade/src --mode play --run-context loopback `
  --server-harness examples/trade/trade.harness.luau --client-profile examples/trade/players.json `
  --actions examples/trade/actions.json --time 1.2 --render-client 93
```

Each client costs the run an engine, a VM, its copy of the replicated containers and its GUI caches (in examples/trade, about 4 to 6 MB of reserved memory and 7 MB of working set more a client); only the captured client is drawn, and support for several clients adds nothing to the cost of a run of one.

## Roblox's own GUI

A playing Roblox client draws its own GUI over the game's: the top bar's buttons, the player list and the health bar.
`r-interface` draws them in play mode (`--mode play`), as a Roblox 0.747 client running its core scripts draws them at every
device scale, so a play render looks like a client's screen. Edit mode emulates Studio's edit viewport, which has none,
and draws none; so does a play run with `--topbar-inset 0` (a client without the top bar, whose GuiService inset is 0).

| Piece | Where (GUI pixels) | Shown |
|---|---|---|
| Menu button | a dark disc 44 x 44 at (16, 12) with the Roblox logo | always, but not on a gamepad (`--device gamepad`) |
| Unibar | a dark pill at (68, 12), 44 tall: 96 wide with the menu and chat buttons, 52 with the menu button alone | always, but not on a gamepad; chat's button while chat is enabled |
| Player list | 62 px down at the right edge less 170: every player's `DisplayName` (a run has others when a loopback run's `--server-harness` joins them), their teams' headers, and with leaderstats a title row and up to four stat columns; at most 304 px of rows show, the rest scrolls | desktop only (`--device desktop`, the default), until Tab or its x button hides it |
| Health bar | 125 x 20 at the right edge less 141, 24 px down, filled to the local character's health share in green, yellow or red | while the `Humanoid` of `Players.LocalPlayer.Character` (the last one's while `Character` is nil) is below its `MaxHealth` |
| Flash of a hit | a red vignette over the whole screen for about 0.65 s | when that `Humanoid` loses at least 5 % of its `MaxHealth` at once, or a new character has that much less health |
| Gamepad pointer | a white dot in a grey ring, 14 x 14, centred on the mouse (`UserInputService:GetMouseLocation()`), over everything else: at (-1, -1), a quarter of it in the top-left corner, until the mouse moves | on a gamepad (`--device gamepad`) while `UserInputService.MouseIconEnabled` is true |

A game changes them the way it does in a client:

- `StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false)` takes chat's button out of the Unibar, `PlayerList` hides
  the player list, `Health` the health bar and the flash, and `All` all three. The menu button and the Unibar always
  stay, as in a client. Health lost while `Health` is off flashes as it comes back. Of several chat calls in one frame the
  first that changes it shows, as in a client.
- `StarterGui:SetCore("TopbarEnabled", false)` hides the player list and nothing else: a current client keeps its top
  bar, and `GuiService:GetGuiInset()` still reads 58.
- Leaderstats are the `IntValue`, `NumberValue`, `IntConstrainedValue`, `DoubleConstrainedValue`, `StringValue` and
  `BoolValue` children of an instance named `leaderstats` in a player. Each name adds a 77 px column, four at most, with `-` for the players without it. Their
  order is a client's: it depends on the names the run has shown before, and an `IsPrimary` or `Priority` child moves a
  stat to the front. Rows sort by the first column when it holds numbers, highest first, then by name; numbers read as the client writes them
  (`1,234`, `12.3K` for a fractional value past a thousand, `1.2M`, `1B`), booleans as `1` and `0`. A stat (or the
  `leaderstats` folder) that comes or goes shows from the next frame, a frame later still when a `Heartbeat` handler or a
  thread after `task.wait` made the change; a new value shows at once.
- With `Teams`, the players are listed under their team's header and the players of no team last, under `Neutral`. The
  teams the server made (a loopback run's, or the place's) show in the order they came into `Teams`; a team that leaves and
  comes back goes last. Teams the game's client scripts make show before the server's, in the order they came (a client
  orders those made in one frame its own way).
- What moves moves as in a client, frame by frame: the Unibar narrowing or widening after chat changes (from where it is when
  chat changes again), the player list sliding in by its width when it is shown again, the flash fading in and out (a further
  hit does not restart it while it fades in), the buttons' highlights. A call in a
  `Heartbeat` handler or after a `task.wait` shows from the next frame, as in a client; one in `PreSimulation` shows in its own frame.
- `ScreenGui`s of the game draw under all of it, whatever their `DisplayOrder` (Roblox draws its own GUI in the `CoreGui`
  pass). A `ScreenGui` with `ScreenInsets` `CoreUISafeInsets` (the default) is laid out below the 58 px inset.

Roblox's GUI is two `ScreenGui`s outside the game's DataModel, `TopBarApp` and `PlayerList`, listed last in `scene.json`
(`inspect tree` shows them). Game scripts cannot find them, as in a client. Its buttons (the menu button, the Unibar's
items, the player list's rows and x button) take the mouse as a client's do: the game's GUI under them gets no hover,
press or click, `UserInputService` reports a press there as processed, and the button lights up. The menu and Unibar
buttons are round. The x button and Tab hide the player list, and Tab shows it again. What else a click there opens
(Roblox's menu, the chat window, a player's menu) is not drawn.
Their icons and names are text in Roblox's BuilderIcons and BuilderSans fonts, and the health bar and the flash are
images, all read from your Roblox install at run time (as other `rbxasset://` content is); `r-interface` ships none of them.
Without an install the dark shapes are drawn and the icons, names and images are not. Not drawn either: a touch
device's thumbstick and jump button, Roblox's chat window, and the menu a click on the menu button opens.

## The Sky backdrop (`--background sky`)

A client draws its GUI over the game's world, and where the world is empty, over the sky. `--background sky` draws that
sky under the story instead of a flat fill, so drop shadows, partly transparent frames and blur look as they do in a
game. Use it with `--mode play`. It is the storybook's **Sky** backdrop ([storybook.md](storybook.md#devices-and-screen-sizes)):
the preview and a render with the same options are the same picture, pixel for pixel.

- **What sky:** the place's `Lighting` and everything under it (a `Sky`, an `Atmosphere`, `BloomEffect`,
  `ColorCorrectionEffect` and the other effects there), and `Workspace.Terrain.Clouds`, as the project, `--instance` or
  `--mount` put them there and as they are when the frame is exported: a script that sets `Lighting.TimeOfDay` moves the
  sun. A place without a `Sky` shows Roblox's default sky.
- **From where:** a new camera's view, at (0, 20, 20) looking at the origin with a `FieldOfView` of 70, as a client
  shows before a camera script moves it. Only the sky is drawn, not the world's parts or terrain.
- **How:** r-object (`r-object`, linked into `r-interface`) draws it once per Lighting state and frame size, and the
  same picture is used under every frame with them. `scene.json`'s header holds what it drew from under `sky`: the
  camera and the instances with every property Studio saves.
- **Textures:** Roblox's default sky, sun and moon textures are read from your Roblox Studio install at run time, as its
  fonts are (`R_INTERFACE_ROBLOX_CONTENT`; a copied install needs its `PlatformContent` folder beside `content`). `r-interface` ships none
  of them. A place's own `Sky` textures download unless `--offline`.
- **When it fails** (no Studio install for the default sky, a texture that did not download): the frame keeps the
  default fill, and `summary.json` lists the sky under `missingImages` as `r-interface-sky://<digest>` with the reason.

## Sweep

```powershell
node cli/r-interface.mjs sweep [--place all] [--jobs 4] [--timeout 90] [--out out/sweep]
```

`r-interface sweep` renders every story in the project in `--jobs` worker processes (the binary's `r-interface render --worker`), each rendering one story after another with its GPU device, fonts and caches kept. A story that hangs is killed with its worker after `--timeout` seconds, a story that crashes its worker is retried at the end (`--retries 1`), and the next story starts a fresh worker. `R_INTERFACE_SWEEP_ISOLATED=1` (or `--profile`) renders each story in an `r-interface render` process of its own instead. The sweep writes `report.json`, `summary.md` (status per story, grouped failure causes, unemulated APIs, missing images/fonts, slowest stories), and per-story outputs under `<out>/stories/<story>/`.

**Sweep options:**
- `--filter a|b`: render only stories whose path matches any pipe-separated substring.
- `--limit N`: stop after `N` stories.
- `--failed`: re-run only non-clean stories from the previous report and merge results.
- `--summarize`: regenerate `summary.md` and totals from `report.json` without rendering.
- **Forwarded render flags:** `--viewport` (default `1200x900`), `--time` (`1`), `--scale` (`1.5`), `--mode`, `--player`, `--background` (`sky` too), `--project`, `--roots`, `--place-id`, `--rotation-clipping`, `--device`, `--topbar-inset`, `--rojo`, `--rojo-at`, `--git-ref`, `--plugin`, `--mount`, `--offline`, `--no-png`.

**Exit codes:** `node cli/r-interface.mjs sweep` and the binary's `r-interface sweep` exit with the same code, which agrees with the report. A story is clean when it rendered with status `ok`, no script errors and no render errors (`clean` in each record of `report.json`; the totals count them). A story that ran but could not be drawn has status `error` and is grouped under a `render:` cause.

| Code | Meaning |
|---|---|
| `0` | Every story is clean (also when no story matched). |
| `1` | At least one story is not clean: the totals' `clean` is below their `stories`. The headline is printed on stdout and `report.json`, `summary.md` and each story's output are written, as for a clean sweep. Also used when the sweep could not run (for example, no report for `--summarize`); then stdout is empty and the reason is on stderr. |
| `64` | Bad option: nothing was run or written. |

A caller should read the headline or `report.json` whenever stdout has one: exit `1` with a headline is a sweep with failing stories, not a crash. `--failed` and `--summarize` exit by the merged or rebuilt totals.

## Recording 3D scenes (`r-interface record`)

`r-interface record` runs a Luau harness in play mode using the emulator's 3D recorder (`r-engine record`; see [r-engine's CLI docs](https://github.com/Anime-Vanguards/r-engine/blob/main/docs/cli.md)) with `r-interface`'s project setup. It produces `scene.rbxm`, `playback.json`, `events.json`, `camera.json`, and `summary.json`, ready for [r-object](https://github.com/Anime-Vanguards/r-object).

```powershell
node cli/r-interface.mjs record --harness path/to/Harness.luau --seconds 3 --fps 60 --out out/record/demo --context '{"Scenario":"rain"}'
```

## Profiles (`--profile`)

`r-interface render`, `r-interface sequence`, and `r-interface record` expose `r-engine`'s profiling suite via `--profile <kinds> [--profile-out <dir>]` where `<kinds>` is any comma-separated combination of `work`, `caches`, `alloc`, `heap`, `timeline`, `cpu`, `phases`, `time`, `boundary`, or `all` (see [r-engine's profiling docs](https://github.com/Anime-Vanguards/r-engine/blob/main/docs/cli.md#profiles-and-caches)).

- Real GUI layout and text shaping costs are attributed directly to the Luau lines that triggered them, and `caches` tracks layout records, `AutomaticSize` results, shaped paragraphs, and rich-text caches alongside engine caches.
- Outputs go to `<out>/profile/` (`summary.txt`, `profile.json`, `report.html`, folded stacks) split into `startup` (mount) and `frames` phases.
- Profiled runs always execute out-of-service in their own process with interpreted chunks so instruction profiling sees all Luau ([how-it-works.md](how-it-works.md#how-scripts-run)). If a render retries after downloading missing cloud fonts, only the final run is profiled; `sequence` profiles the engine half only.

```powershell
node cli/r-interface.mjs render --story path/to/Shop.story.luau --time 2 --profile all
node cli/r-interface.mjs sequence --story path/to/Shop.story.luau --to 4 --profile heap,alloc --no-video
node cli/r-interface.mjs profile diff out/Shop/before/profile out/Shop/after/profile
node cli/r-interface.mjs profile view out/Shop/after/profile
node cli/r-interface.mjs profile render out/Shop/after/profile --view all --out out/Shop/after/views
node cli/r-interface.mjs profile render out/Shop/after/profile --view issues --out -
```

- `r-interface profile diff <before> <after>` diffs headline metrics, changed functions/lines, caches, and heap usage by type. `r-interface profile report <dir>` regenerates `report.html`.
- `r-interface profile view <dir> [<dir2>]` opens the interactive terminal viewer (Overview, Flame, Calls, Source, Allocations, Heap, Timeline, Caches, Issues, Diff; press `m` to switch metrics, `?` for keybindings).
- `r-interface profile render` renders any view headlessly to `.png`, `.svg`, `.txt`, a directory (`--view all`), or stdout (`--out -`). See [r-engine's profile viewer docs](https://github.com/Anime-Vanguards/r-engine/blob/main/docs/cli.md#the-profile-viewer).

## Inspect (text-first, for agents)

```powershell
node cli/inspect.mjs tree out/Button --depth 6            # Indented hierarchy: class, name, rect, visuals, text
node cli/inspect.mjs tree out/Button --filter Label       # Matching nodes with their ancestor chain
node cli/inspect.mjs node out/Button "Stack.Primary"      # Full JSON for matching nodes
node cli/inspect.mjs at out/Button 60,280                 # Elements at logical coordinate (topmost first)
node cli/inspect.mjs crop out/Button "Primary" --zoom 3   # Zoomed PNG crop of one node from render.png
node cli/inspect.mjs diff out/before out/after            # Layout, visual, and pixel diff of two renders
```

`crop` writes `crop-<node name>.png` beside `render.png` unless `--out` names the file. Characters a file name can't hold on some OS (`< > : " / \ | ? *` and control characters) become `_`, so the name is the same everywhere; `--tag` folder names follow the same rule.

Rects are reported in logical pixels (`AbsolutePosition` / `AbsoluteSize`; with `--topbar-inset`, scripts see `ScreenGui` content shifted up by the inset like Roblox). `Path2D` entries report `GetBoundingRect` and `path=<thickness>#<hex> segments=<n>`. Undrawn or clipped content is flagged inline (`[culled, not drawn: AutomaticSize, centre outside clip]`, `[2 wrapped lines dropped]`, `[missing glyph ...]`).
