# Desktop storybook (`r-interface native`)

The desktop storybook runs stories interactively in-process on a live GPU window. It has searchable story browsing, live mouse/keyboard input, reactive UI Labs/Flipbook controls, resizable viewports, phone, tablet and console screens with Roblox's own top bar, an element inspector, an output panel for what the story's scripts write, and a frame-time profiler.

## Launching

```powershell
# From a source checkout (on Windows, start.cmd also runs npm install if needed)
npm run native
npm run native -- --project path/to/project
npm run native -- --story path/to/Button.story.luau

# With a standalone release binary (auto-detects Rojo projects and r-interface.json)
r-interface path/to/project
```

The **Stories** panel lists stories across every place in the project, notes which project file was mounted, warns about missing Rojo `$path`s, and reports if discovery hits safety limits (e.g., an accidentally huge folder). If a story errors or hangs in `WaitForChild`, the preview banner displays the error alongside any project-file [hint](projects.md#rojo-projects-and-explicit-mounts). Everything else its scripts write is in the [Output panel](#script-output).

The status bar names the open story and what it is drawn without: a `StyleLink` that styles nothing (no `StyleSheet`, or one that is not in the DataModel, as when the project file does not mount the sheet), and how many images failed to load. Hover it to see each one and why.

Drag the preview borders to resize the viewport. Control changes update live without remounting the story. Between engine ticks, the storybook predicts mouse wheel scrolling at display refresh rate using Studio's measured scroll spring.

The interface uses your system's UI font (Segoe UI on Windows, Arial on macOS, DejaVu Sans on Linux). Stories still
draw their text in the fonts from your Roblox Studio install.

## The window

The window opens with the story list, the preview and, when the story has controls, its **Controls** on the right. The top bar holds what you use on every story:

- **Edit** / **Play** on the left: how the story runs ([Devices and screen sizes](#devices-and-screen-sizes)), and the **Device** button beside it, which names the screen.
- **Reload** (`Ctrl+R`) on the right, then the pane strip, then **More** (the three dots).

Every pane opens and closes from the strip, one icon each; hover an icon for its name and shortcut. The shortcuts work from anywhere, the preview included, and the story never sees them.

| Pane | Shortcut | What it shows | When the window opens |
|---|---|---|---|
| Stories | `Ctrl+1` | The project's stories, [by storybook](#the-story-list) and folder | open |
| Controls | `Ctrl+2` | The story's UI Labs or Flipbook controls | open, shown while the story has controls |
| Inspector | `Ctrl+3` | The [element inspector](#inspecting-elements) | closed |
| Output | `Ctrl+4` or `F9` | [What the story's scripts write](#script-output) | closed |
| Profiler | `Ctrl+5` | Frame times of the preview and the story's engine; `Ctrl+P` pauses it | closed |
| MicroProfiler | `Ctrl+F6` | Roblox's MicroProfiler (its icon joins the strip while the profiler is open) | closed |

The storybook remembers which panes are open, their sizes and Fit when you close it, and opens the same way next time (`storybook/layout.json` in r-interface's state folder).

### The story list

In a project with storybooks (UI Labs or Flipbook `*.storybook.luau` modules), the **Stories** pane lists stories by storybook. Each storybook is a group with the stories it holds, folder by folder, and the stories that no storybook holds come last under **Without a storybook**. A story belongs to the storybook it opens with: the first storybook, by path, whose `storyRoots` contain its module. Groups are named by the storybook's `name`, or else by its file's name (an `init.storybook.luau` by its folder's).

Click a group's heading to close or open it. Groups stay closed while the storybook runs, also after **Look for stories again**, and the group of a story you open opens. A search shows its matches in closed groups too. A storybook that holds no story is listed with a count of 0; one that fails to load shows **failed**, with its error on hover.

The storybook finds which storybook holds each story by mounting each place's project once in the background, which loads every storybook module the way opening a story does. If that takes longer than two seconds, the stories are listed by folder until it finishes. A project without storybook files lists its stories by folder, as before. Set `R_INTERFACE_STORYBOOK_GROUPS=0` to list them by folder alone in every project.

**More** holds the rarer options:

- **Fit to the window**: the preview fitted to the window (on by default), else at its own size with scroll bars.
- **Pause the story**: its clock stops until you resume it; a control you change still draws. While it is paused, a **Paused** button in the top bar resumes it.
- **Save**: the preview as a PNG (`render.png` in `--out`), and the profiler's trace (with the Profiler open; each save is a new `trace-<date>-<time>.json`).

Panes slide open and shut, popovers drop in, and buttons light up under the pointer, each in under a fifth of a second. A click acts at once and never waits for the motion. The profiler records only while its pane is open: closed, it costs nothing, and it starts afresh when opened again. With no story running (none open, or the story paused), the window draws a frame when there is input, and otherwise once a second.

## Devices and screen sizes

The **Device** control runs the story as `r-interface render` does with the same options, so you can check UI at a phone's size and see what Roblox's own UI covers:

| Setting | Choices | `r-interface render` option |
|---|---|---|
| Mode (**Edit** / **Play** in the top bar) | **Edit** (Studio's edit viewport, as UI Labs mounts a story) or **Play** (a playing client: the story in the local player's `PlayerGui`, Roblox's top bar and player list drawn over it, [Roblox's own GUI](render.md#robloxs-own-gui)) | `--mode edit\|play` |
| Input | Desktop, Touch or Gamepad (`UserInputService`'s device; touch hides the player list, gamepad the menu button) | `--device` |
| Top bar inset | The top bar's inset in Play (the setting shows only then), 58 px as on a client; `0` shows a client without it | `--topbar-inset` |
| Backdrop | What the GUI is drawn over in Play (the setting shows only then): **Grey**, the storybook's flat fill (the default), or **Sky**, the sky a client shows behind its GUI ([the Sky backdrop](render.md#the-sky-backdrop---background-sky)) | `--background sky` |
| Screen | Phone, portrait (390 × 844 at 3×) and landscape (844 × 390 at 3×), Tablet (1180 × 820 at 2×), Desktop (1920 × 1080 at 1×), Console (1920 × 1080 at 1×, a gamepad), or a **Custom size** and scale (it unfolds under the screens) | `--viewport`, `--scale` |

The Device button opens the other settings. A choice applies at once: the story opens again with its controls as they were. Picking a screen (or Apply for a custom size) also closes the popover; Input, Top bar inset and Backdrop keep it open. A screen also picks its input (a phone or tablet is touch, the console a gamepad), which you can change after. In Play the story fills the screen with no canvas around it, as in `r-interface render`; in Edit the canvas keeps its margin (`--margin`, 48 px). The settings last until you close the app; there is no command-line flag for them.

The preview is then the picture `r-interface render` draws: for example, with Play, Touch and Phone, landscape the preview is what `r-interface render --story <file> --mode play --device touch --viewport 844x390 --scale 3` writes to `render.png`, pixel for pixel (and Edit what it writes with `--margin 48`).

Use **Sky** to judge what depends on what is behind the GUI: drop shadows, partly transparent frames, blur. It is the project's own `Lighting` and `Sky` when its place has them, and Roblox's default sky otherwise, seen from a new camera. The sky is drawn once per Lighting and screen size, which takes a moment the first time (the status bar says "Drawing the sky"); the story shows over grey until then. Roblox's default sky comes from your Studio install, like its fonts: without one, the status bar says the sky could not be drawn and the preview stays grey. With Play, Sky and Desktop the preview is what `r-interface render --story <file> --mode play --background sky --viewport 1920x1080 --scale 1` writes.

## Inspecting elements

Open the **Inspector** (`Ctrl+3`) to check sizes and alignment:

- **Hover** the preview: the GuiObject under the pointer is outlined, with its name and size above it. It is the topmost object in the engine's hit order as the last frame drew it (what `GetGuiObjectsAtPosition` answers; Roblox's own top bar and player list are above the story, as for input). **Scroll** to step down to the objects below it, and back up: a transparent frame laid over a whole window is often the topmost. With several objects under the pointer, the panel labels the one it shows with its place among them, counting from the top (`Under the pointer, N of M`).
- The right panel shows its **name, class and path**, its **AbsolutePosition** and its **AbsoluteSize**, in logical (GUI) pixels.
- **Click** an element to pin it, and click it again (or **Unpin**) to let it go. With one pinned, hovering another draws **rulers** between their edges with the distances in pixels: across the gap where they are apart, else between their left and right (top and bottom) edges, as a browser's dev tools do.

While the Inspector is open, the pointer's moves, clicks and wheel don't reach the story; the keyboard still does. The inspector reads what the last frame laid out without running the story's getters, so it changes nothing the story can see; turned off, it costs nothing.

## Script output

The **Output** pane (`Ctrl+4`, or `F9`, the key that opens a Roblox client's developer console) opens under the preview. It lists what the open story's scripts write, in order, as the engine reports it:

- `print` and `warn` lines, LogService's lines (`LogService:Info` and the others), and errors with their stack (`Stack Begin`, a `Script '<path>', Line <n>` line for each frame of the script's own code, `Stack End`). That covers an error that stops the story, one raised later in a connection or a spawned thread, and one the engine logs, such as a bad argument. A member the engine doesn't emulate is listed at its first use.
- Each kind has Studio's colour: prints white, info and stacks blue, warnings orange, errors red. Beside each line is the story's clock when it was written: minutes and seconds since its engine started (`00:01.250`). The chips at the top count each kind; click one to hide or show its lines.
- The panel empties each time the story opens again (Reload, a Device setting, a resize, another story), and **Clear** empties it by hand. It keeps the newest 5,000 lines; when a story writes more, it says how many older lines it dropped.
- Click a line to select it, Shift+click to select a range, or press `Ctrl+A` for every line shown. `Ctrl+C`, **Copy** or the right-click menu copies them as text (with nothing selected, **Copy** takes every line shown). A copied line reads `00:01.250  [warn] message`, an error's stack below it.

It works the same in Edit and Play. The panel is closed by default, and closed it costs nothing: the storybook asks the engine for no lines and draws no panel. Lines written before you open it are still there when you do, up to the newest 5,000.

## App mode

`--app` shows one story as a whole window, for a desktop tool whose interface is an r-interface story. It needs `--story`.

```powershell
r-interface --story path/to/Tool.story.luau --app --title "My Tool" --icon tool.png --host
```

- The story fills the window. None of the storybook's own interface is shown: no top bar, pane strip, panes or status bar. The storybook's shortcuts (`Ctrl+1` to `Ctrl+5`, `F9`, `Ctrl+F6`, `Ctrl+R`, `Ctrl+P`) go to the story instead, and so do all other keys from the start, without a click on the story first. App mode neither reads nor saves the storybook's layout.
- The story's viewport is the window's size at `--scale`: the window's pixels divided by the scale, in GUI pixels. The story target is the whole viewport (there is no canvas around it, whatever `--margin` says), and its pixels are drawn one to one from the window's top-left corner.
- The window opens with room for `--viewport` at `--scale` (for example `--viewport 800x600 --scale 2` gives a window 1600 × 1200 pixels in size), or maximized with `--maximized`, and the story opens once the window has its size.
- Resizing the window opens the story again at the new size with its controls as they are, as a viewport change in the storybook does. It waits until the window has kept its new size for a quarter of a second, so a drag of the window's edge opens it once.
- A story that fails, or whose mount keeps waiting, shows its problem card with the hint, as in the storybook.

Three flags set up the window, with or without `--app`:

| Flag | What it does |
|---|---|
| `--title <text>` | The window's title. Without it the title is the story's name in app mode (`Tool` for `Tool.story.luau`) and "r-interface Storybook" otherwise. |
| `--icon <png>` | The window's icon, in the title bar and the taskbar, from a PNG file. |
| `--maximized` | Opens the window maximized. |

To set controls, reload the story or read what it prints and which files are dropped on it, add the [host channel](#host-channel) (`--host`).

## Host channel

`--host` connects the storybook to the program that started it, in JSON lines in the live session's format: the storybook writes on its stdout and reads commands on its stdin. Use it to drive a story from your own tool, for example with [`--app`](#app-mode).

```powershell
r-interface --story path/to/Tool.story.luau --host
```

The storybook listens on no network port: commands come only from its stdin. It passes the paths of files dropped on its window out and never opens the files.

Each line it writes for the channel is `@@R-INTERFACE ` and then one JSON object, its `type` first. Ignore other stdout lines.

| Line | When |
|---|---|
| `{"type":"output","kind":"print","message":"saved 3 files","time":2.5}` | The open story wrote a line. Every line the [Output panel](#script-output) lists is sent, in order, from the story's mount on, whether the panel is open or not. `kind` is `print`, `info`, `warn`, `error` or `missing` (a member the engine doesn't emulate), `message` is the text, and `time` is the story's clock in seconds. A line with a stack also has `trace` (the Luau traceback), and a loopback run's line has `side`. Apart from `type`, these are the objects a live session's [`output.lines`](live-preview.md#live-sessions-r-interface-engine----session-1) hold. |
| `{"type":"skipped","lines":12}` | The story wrote more than 5,000 lines in one frame: this many older ones were never sent. |
| `{"type":"hover","paths":["C:\\files\\a.png","C:\\files\\b.txt"]}` | Files are dragged over the window, and again each time the list changes. |
| `{"type":"hover","paths":[]}` | The dragged files left the window or were dropped. |
| `{"type":"drop","paths":["C:\\files\\a.png"]}` | Files were dropped on the window (after the `hover` line with an empty list). |
| `{"type":"failed","message":"Tool.story.luau:12: attempt to index nil"}` | The story failed to open or run, and the window shows the problem card with this message. A reload that fails again sends it again. |
| `{"type":"error","message":"unknown command quit"}` | A line on stdin couldn't be carried out: not JSON, an unknown command, or a control the story doesn't have. |

Send one command per line on stdin:

| Command | What it does |
|---|---|
| `{"cmd":"reload"}` | Opens the story again with its controls as they are, as **Reload** does. |
| `{"cmd":"control","path":["Label"],"value":"Saved"}` | Sets a control without opening the story again, as the Controls panel and a live session's `control` command do. `path` lists the control's names, a group's name first (`["Style","Wide"]`). The value is a boolean, number or string, a colour as `[r, g, b]` with each part from 0 to 1, or a choice's option by its 1-based index or its name. |

A `control` must name one of the open story's controls with a value of its kind; anything else gets an `error` line and changes nothing. A control sent while the story loads is set once it has loaded. The commands act on the story that is open, so without `--story` they follow whichever story you open from the list. When stdin closes the storybook keeps running.

## Replaying input (`--actions`)

Pass `--actions <file>` to feed timed input into the desktop preview starting from frame 0. The storybook exports a profiler trace to `--out` 1 second after the final event (set `R_INTERFACE_REPLAY_EXIT=1` to exit automatically afterward).

> [!NOTE]
> The desktop storybook's `--actions` expects raw [live-session input events](live-preview.md#live-sessions-r-interface-engine----session-1) with timestamps (`{"t": 1.2, "type": "down", "button": 1, "x": ..., "y": ...}`), **not** `r-interface render --actions` high-level actions (`click`, `drag`, `node`). Coordinates are relative to the canvas, which starts `--margin` px (default `48`) above and left of `StoryTarget`: either offset coordinates by 48 px or launch with `--margin 0`.

## Headless captures and benchmarks

```powershell
npm run native -- --headless --story path/to/Button.story.luau --viewport 1200x900 --scale 1.5 --out out/native
npm run native -- --benchmark 240 --story path/to/Button.story.luau --actions actions.json --out out/native-bench
npm run native -- --headless --batch captures.json --out out/batch
```

- `--batch <file>`: reads `[{"scene": "path/scene.json", "out": "path/out"}]` and rasterizes each saved scene with its sibling manifest.
- `--save-frames`: saves unique frames by content hash; `--frame-hashes`: writes per-frame FNV-1a hashes.
- **Profiler:** with the Profiler pane open, **More > Save > Profiler trace** writes CPU, GPU and engine frame timings as JSON. Set `R_INTERFACE_LUAU_PROFILE=<file>` to sample the Luau VM (summarize with `node tools/analysis/luau_profile.mjs`).


## Memory and leak detection

Instance lifetime matches Roblox Studio:
- `Instance:Destroy()` disconnects all connections on the instance and its descendants; unreferenced destroyed trees free on the next GC cycle.
- Closing/switching stories, clicking Reload, or resizing starts a fresh Luau VM and engine.
- Unparented instances are collected only if nothing references them. If a connected handler captures a reference to its own unparented instance, neither Roblox nor `r-interface` collects that cycle (e.g., UI code that unparents without destroying).

Tools for hunting leaks:
- `node tools/native-app/leaks.mjs --story <file> [--control <Group.Name> --flips 10]`: flips a boolean control repeatedly in a live session and reports per-flip instance counts, Luau heap, RSS, retained unparented trees, and the handlers keeping them alive.
- `cargo build --release --features memtrace` with `R_INTERFACE_MEMTRACE=1`: tracks live Rust heap bytes by phase.
