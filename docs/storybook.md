# Desktop storybook (`rur native`)

The desktop storybook runs stories interactively in-process on a live GPU window. It has searchable story browsing, live mouse/keyboard input, reactive UI Labs/Flipbook controls, resizable viewports, phone, tablet and console screens with Roblox's own top bar, an element inspector, and a built-in frame-time profiler.

## Launching

```powershell
# From a source checkout (on Windows, start.cmd also runs npm install if needed)
npm run native
npm run native -- --project path/to/project
npm run native -- --story path/to/Button.story.luau

# With a standalone release binary (auto-detects Rojo projects and rur.json)
rur-native path/to/project
```

The **Stories** panel lists stories across every place in the project, notes which project file was mounted, warns about missing Rojo `$path`s, and reports if discovery hits safety limits (e.g., an accidentally huge folder). If a story errors or hangs in `WaitForChild`, the preview banner displays the error alongside any project-file [hint](projects.md#rojo-projects-and-explicit-mounts).

The status bar names the open story and what it is drawn without: a `StyleLink` that styles nothing (no `StyleSheet`, or one that is not in the DataModel, as when the project file does not mount the sheet), and how many images failed to load. Hover it to see each one and why.

Drag the preview borders to resize the viewport. Control changes update live without remounting the story. Between engine ticks, the storybook predicts mouse wheel scrolling at display refresh rate using Studio's measured scroll spring.

The top bar holds the **Device** control, **Fit** (the preview fitted to the window, else at its own size with scroll bars) and **Inspect**; then **Reload**, **Pause**, **Export** (the preview as a PNG, the profiler's trace) and **View** (the profiler panel, and the MicroProfiler, `Ctrl+F6`). `Ctrl+P` pauses the profiler. The interface uses Builder Sans from your Roblox Studio install (the system's UI font without one).

## Devices and screen sizes

The **Device** control runs the story as `rur render` does with the same options, so you can check UI at a phone's size and see what Roblox's own UI covers:

| Setting | Choices | `rur render` option |
|---|---|---|
| Mode | **Edit** (Studio's edit viewport, as UI Labs mounts a story) or **Play** (a playing client: the story in the local player's `PlayerGui`, Roblox's top bar and player list drawn over it, [Roblox's own GUI](render.md#robloxs-own-gui)) | `--mode edit\|play` |
| Input | Desktop, Touch or Gamepad (`UserInputService`'s device; touch hides the player list, gamepad the menu button) | `--device` |
| Top bar inset | The top bar's inset in Play, 58 px as on a client; `0` shows a client without it | `--topbar-inset` |
| Screen | Phone, portrait (390 × 844 at 3×) and landscape (844 × 390 at 3×), Tablet (1180 × 820 at 2×), Desktop (1920 × 1080 at 1×), Console (1920 × 1080 at 1×, a gamepad), or a custom size and scale | `--viewport`, `--scale` |

A choice applies at once: the story opens again with its controls as they were. Picking a screen (or Apply for a custom size) also closes the panel; Mode, Input and Top bar inset keep it open. A screen also picks its input (a phone or tablet is touch, the console a gamepad), which you can change after. In Play the story fills the screen with no canvas around it, as in `rur render`; in Edit the canvas keeps its margin (`--margin`, 48 px). The settings last until you close the app; there is no command-line flag for them.

The preview is then the picture `rur render` draws: for example, with Play, Touch and Phone, landscape the preview is what `rur render --story <file> --mode play --device touch --viewport 844x390 --scale 3` writes to `render.png`, pixel for pixel (and Edit what it writes with `--margin 48`).

## Inspecting elements

Turn on **Inspect** to check sizes and alignment:

- **Hover** the preview: the GuiObject under the pointer is outlined, with its name and size above it. It is the topmost object in the engine's hit order as the last frame drew it (what `GetGuiObjectsAtPosition` answers; Roblox's own top bar and player list are above the story, as for input). **Scroll** to step down to the objects below it, and back up: a transparent frame laid over a whole window is often the topmost. With several objects under the pointer, the panel labels the one it shows with its place among them, counting from the top (`Under the pointer, N of M`).
- The right panel shows its **name, class and path**, its **AbsolutePosition** and its **AbsoluteSize**, in logical (GUI) pixels.
- **Click** an element to pin it, and click it again (or **Unpin**) to let it go. With one pinned, hovering another draws **rulers** between their edges with the distances in pixels: across the gap where they are apart, else between their left and right (top and bottom) edges, as a browser's dev tools do.

While Inspect is on, the pointer's moves, clicks and wheel don't reach the story; the keyboard still does. The inspector reads what the last frame laid out without running the story's getters, so it changes nothing the story can see; turned off, it costs nothing.

## Replaying input (`--actions`)

Pass `--actions <file>` to feed timed input into the desktop preview starting from frame 0. The storybook exports a profiler trace to `--out` 1 second after the final event (set `RUR_REPLAY_EXIT=1` to exit automatically afterward).

> [!NOTE]
> The desktop storybook's `--actions` expects raw [live-session input events](live-preview.md#live-sessions-rur-native-engine----session-1) with timestamps (`{"t": 1.2, "type": "down", "button": 1, "x": ..., "y": ...}`), **not** `rur render --actions` high-level actions (`click`, `drag`, `node`). Coordinates are relative to the canvas, which starts `--margin` px (default `48`) above and left of `StoryTarget`: either offset coordinates by 48 px or launch with `--margin 0`.

## Headless captures and benchmarks

```powershell
npm run native -- --headless --story path/to/Button.story.luau --viewport 1200x900 --scale 1.5 --out out/native
npm run native -- --benchmark 240 --story path/to/Button.story.luau --actions actions.json --out out/native-bench
npm run native -- --headless --batch captures.json --out out/batch
```

- `--batch <file>`: reads `[{"scene": "path/scene.json", "out": "path/out"}]` and rasterizes each saved scene with its sibling manifest.
- `--save-frames`: saves unique frames by content hash; `--frame-hashes`: writes per-frame FNV-1a hashes.
- **Profiler panel:** Click **Export trace** to dump CPU, GPU, and engine frame timings as JSON. Set `RUR_LUAU_PROFILE=<file>` to sample the Luau VM (summarize with `node tools/analysis/luau_profile.mjs`).


## Memory and leak detection

Instance lifetime matches Roblox Studio:
- `Instance:Destroy()` disconnects all connections on the instance and its descendants; unreferenced destroyed trees free on the next GC cycle.
- Closing/switching stories, clicking Reload, or resizing starts a fresh Luau VM and engine.
- Unparented instances are collected only if nothing references them. If a connected handler captures a reference to its own unparented instance, neither Roblox nor `rur` collects that cycle (e.g., UI code that unparents without destroying).

Tools for hunting leaks:
- `node tools/native-app/leaks.mjs --story <file> [--control <Group.Name> --flips 10]`: flips a boolean control repeatedly in a live session and reports per-flip instance counts, Luau heap, RSS, retained unparented trees, and the handlers keeping them alive.
- `cargo build --release --features memtrace` with `RUR_MEMTRACE=1`: tracks live Rust heap bytes by phase.
