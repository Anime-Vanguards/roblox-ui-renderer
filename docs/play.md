# Playing a place (`rur play`)

`rur play` opens a window and plays a place as a Roblox client does: the place's own scripts run on a server and a client
in this process, your keyboard, mouse, gamepads and touchscreen reach the client live, roblox-object-renderer (`ror`)
draws the 3D world and rur draws the GUI over it, at your display's rate.

```sh
rur play path/to/default.project.json        # a Rojo project
rur play path/to/project-folder              # a folder with a default.project.json
rur play path/to/place.rbxl                  # a place file
rur play --project <dir> --place <name>      # a project's place (rur.json), as rur render takes it
```

`node cli/rur.mjs play ...` and `rur-native play ...` are the same command.

## What runs

- **The engine:** roblox-engine-emulator runs a loopback server and client in one process, as `--run-context loopback`
  does without a harness: the server's scripts start, the player joins, the client's scripts start (StarterPlayerScripts,
  the PlayerGui's LocalScripts), and the client steps by the wall clock: a frame's Heartbeats as a client's and one render
  step per frame shown. A frame that runs long is one long frame for the client, as on a Roblox client.
- **Roblox's default player scripts** come with the place, as with a Roblox client: the PlayerModule (its camera and
  controls), PlayerScriptsLoader, RbxCharacterSounds and a character's Animate, each where the place has none of its own.
  The engine reads them from your Roblox Studio install (`RUR_ROBLOX_CONTENT` names its `content` folder) and says once
  when it finds none. A client profile with `"playerScripts": false` leaves them out.
- **Physics** is on (`--physics off` turns it off). The client moves its own character, as a Roblox client does: the
  PlayerModule's controls walk it through `Player:Move` (WASD, a stick, the touch thumbstick) and the camera follows.
- **Unemulated members:** what a script uses and the engine does not emulate answers a stand-in value and is reported once;
  `--unemulated error` (or `REE_UNEMULATED=error`) makes every use raise `<Class.Member> is not emulated` in the script
  instead, each with a `missing` line of its own
  ([the engine's options](https://github.com/Anime-Vanguards/roblox-engine-emulator/blob/main/docs/cli.md#engine-options)).
- **The world:** each frame the engine's recorder hands what changed in the world to `ror`'s live scene, which draws it as
  `ror video` draws a recording of the same run at that moment, from `Workspace.CurrentCamera` as the client's scripts
  left it at the frame's render step. SurfaceGuis, BillboardGuis and name tags draw as `ror` draws them, by rur in this
  process.
- **The GUI:** the client's PlayerGui, Roblox's top bar and player list, as `rur render --mode play` draws them.
- **Teleports** of the player to another place of the project go there ([below](#teleports)). Any other fails as it
  does in a Studio session that reaches no web: `TeleportAsync` of a reserved server (by access code, or a new one) and
  `ReserveServer` (in a run of no project's places) raise `HTTP unknown error (HttpError: ConnectFail)`, any other
  teleport `Failed to send teleport authorization request` (a reserved server's also fires `OnTeleport` and
  `TeleportInitFailed`). A game shows its teleport failure at once instead of waiting out its own timeout on its
  loading screen. A `--server-harness` answers them instead.
- **A frame behind:** the world and the GUI of the frame the engine stepped last are drawn, each on a thread of its own,
  while the engine steps the next one. The window shows the engine's frame before the one it just stepped, and a frame
  takes about as long as the slowest of the three instead of their sum. `RUR_PLAY_PIPELINE=0` steps each frame, then
  draws it.
- **Hot script functions run as native code** on x86-64, the client's and the server's: a function called 16 times, or
  a loop past 64 turns, compiles while the engine counts the same work as when it interprets it. rur's own chunks and
  the engine's Luau stay interpreted. `REE_DISABLE_WORK_JIT=1` interprets everything.
- **The server steps at 60 Hz:** the window steps the place's server once 1/60 s has gathered, by the time gathered,
  and the client every frame. A frame of 16.7 ms or longer steps both, as `--headless`, `--replay` and record runs
  always do. `RUR_PLAY_FIXED_SERVER=0` steps the server with every frame.
- **Input** goes through rur's input layer, the rules measured against Studio and a 0.747 client
  ([interaction.md](interaction.md)):
  - keys and text (the modifier keys as the left ones: a window can't tell the sides apart);
  - mouse buttons, the wheel and movement; while `UserInputService.MouseBehavior` is `LockCenter` or
    `LockCurrentPosition` the window locks and hides the cursor and the client gets the mouse's movement;
    `MouseIconEnabled` false hides it (it reads true until a script turns it off, as on a client). While the Developer
    Console or the MicroProfiler is open the mouse is the window's: never locked, the cursor shown. The pointer over the
    console, and a press or the wheel outside the game's frame (the MicroProfiler's panel), are the window's too;
  - gamepads (buttons as `ButtonA` ... `DPadRight`, both sticks), through the `gilrs` crate;
  - a touchscreen's touches as fingers 0 to 9. With `--device touch` and no touchscreen, the mouse is finger 0.

## Not yet

- **Sound** is not played.
- **Roblox's menu:** the top bar's menu button highlights under the pointer and on a click, but no menu opens.

## Options

The options rur's other commands take, with the same names: `--project`, `--place`, `--roots`, `--rojo`, `--mount`,
`--snapshot`, `--player`, `--device desktop|touch|gamepad|phone`, `--client-profile`, `--viewport WxH` (the GUI's size,
default 1600x900), `--scale S` (device pixels per GUI pixel, default 1), `--physics on|off`, `--offline`, `--verbose`.
And:

| Option | |
|---|---|
| `--quality <1-21>` | Draw the world as a Roblox client at that graphics quality level does (`ror render --quality`); default 21 |
| `--session` | Programs drive the session over stdio (below) |
| `--headless` | No window: the session's commands step the frames, `1 / --fps` seconds of the engine's clock each (implies `--session`) |
| `--fps <n>` | A headless run's frame rate (60) |
| `--out <dir>` | Where screenshots and recordings go (`play/`) |
| `--vsync off` | Present frames uncapped instead of at the display's rate |
| `--fullscreen` | The window covers the screen (F11 switches) |
| `--flags <dir>` | Where F8 saves a flag's bundle (`<out>/flags`) |
| `--replay <bundle>` | Play a flag's bundle again, headless, to its moment ([below](#flags-and-replays)) |
| `--snapshot <place>=<file>` | The snapshot of the project's place `<place>`: for the place the run starts in (`--place`) and a teleport's ([below](#teleports)) |
| `--requests <module.luau>` | A Luau module that answers the server's requests first ([below](#teleports)) |

## Teleports

A place's server that teleports the player (`TeleportService:TeleportAsync` with the player in its list) sends it to the
place it names, as a Roblox client goes:

- **The request goes through.** The server's requests reach a handler of rur's (the engine's `Context.OnRequest`, in place
  before the place's scripts start): `ReserveServer` answers an access code, and a `TeleportAsync` the playing player is in
  to a place of the project comes back as it does with a harness that lets it through (a `TeleportAsyncResult` where the
  options name a private server).
- **The target place opens.** A frame after the request came back, the place closes and the project's place whose place
  id is the teleport's opens with the same options, its own `--place` and its snapshots (`--snapshot <place>=<file>`; a
  plain `--snapshot` is the start place's). A place's id is the game's own data, as the engine reads it for a run of that
  place: rur.json's `placeIds` for the place's root, else the Studio project's `studioPlaceId`. Only a project's places are
  candidates: a run of a place file or a Rojo project file has no other place to go to.
- **The player arrives as a teleport brings it.** The new run's client profile says where the player came from
  (`game.placeId` and `game.privateServerId` the target's; `joinData` the source place and game, the players teleported
  together and the options' teleport data). The new server's `Player:GetJoinData()` answers it and the client's
  `TeleportService:GetLocalPlayerTeleportData()` its `TeleportData`. A reserved server's `game.PrivateServerId` is an id
  of the access code's.
- **A teleport that cannot go fails** as in a Studio session with no web (above): a place id no place of the project
  has, say. rur play's output names the project's places (`rur play: a teleport to place id <id> fails as with no web`).
- **A session** sees the frame that followed a teleport: its reply's `teleport` says where it went (`placeId`, `place`,
  `privateServerId`), and the output goes on from the new place. Time starts again at 0 there.

`rur play` plays one client: a teleport of several players carries every one of them in `joinData.Members`, and only the
playing player arrives. Nothing else of the old run carries over: the new place's data stores start as a new run's do
(empty, or the client profile's `data`), so a game that saves a player in one place and loads it in the next sees a new
player there.

`--requests <module.luau>` answers the server's requests before rur does: a Luau file that returns its handler,
`function(Request)`, run on the server as a ModuleScript (with `game`, as the place's scripts have it). It gets each
request a harness's `Context.OnRequest` handler gets (the engine's docs/engine.md: the data stores, MessagingService,
teleports and HttpService's `GetAsync`, `PostAsync` and `RequestAsync`) and answers as one does: nil to go on, a string
to fail the request with, or an HTTP request's response (`{ StatusCode, Body, Headers }`). That is the way to play a game
that calls a web service of its own, with a local stand-in for it.

```sh
rur play --project <dir> --place lobby --snapshot lobby=lobby.rbxl --snapshot game=match.rbxl --requests matchmaking.luau
```

## While playing

| Keys | |
|---|---|
| Ctrl+Shift+F1 | Stats: summary. FPS, the frame time graph, memory, instances, deferred jobs |
| Ctrl+Shift+F2 | Stats: render. Each part of the frame now, at p50 and p95, and its share |
| Ctrl+Shift+F3 | Stats: network. The loopback's server and client, the world's stream to ror |
| Ctrl+Shift+F4 | Stats: physics. Whether it runs, its step and the engine's buckets |
| Ctrl+F6 | The MicroProfiler: every scope of each frame on one time axis (Ctrl+P pauses it) |
| F8 | Flag this moment: saves a bundle, then asks for a note (Enter keeps it, Esc leaves it empty) |
| F9 | The Developer Console: the client's or the server's output, each kind in its colour and an error's stack under it, filtered by kind (Output, Info, Warnings, Errors; a member the engine does not emulate shows with the warnings) and by text |
| F11 | Full screen on or off |

The keys are Roblox's own for its stats panes, MicroProfiler and Developer Console; the game's scripts don't get them.

### Stats

The panes stack at the top left of the game's view; each opens and closes on its key. The summary's graph shows the last 180 frames,
one bar each, split into the frame's parts bottom to top:

| Part | What it times |
|---|---|
| `ree` | the engine's frame: the input, the step (the server's and the client's, physics and scripts), the PlayerGui's layout and export |
| `bridge` | the frame's change handed from the engine's recorder to ror's live scene |
| `live scene` | ror resolving the world at the frame's moment |
| `ror draw` | ror drawing the world |
| `rur GUI` | rur making the GUI's scene ready, then drawing it |
| `present` | the rest of the frame: the window's own work and the wait for the display |

Lines mark 60 and 30 FPS. A frame that took at least twice the median and 8 ms more is a spike: a red ▲ over its
bar, the largest written beside it. Hover a bar for its breakdown. The render pane splits `ree` further: input, step,
and GUI layout and export; the physics pane lists the step's buckets (heartbeat, deferred, timers, tweens and the rest).

The world and the GUI are drawn on threads of their own, beside the engine's step: their parts in the graph are what the
frame waited for them past the step (the world's draw counted from its end); the render pane's `live scene` and `ror
draw` rows are the world's whole times. The numbers are each frame's own; nothing is smoothed or averaged away. Closed,
the overlay costs nothing: it reads no counts and draws nothing, and the MicroProfiler records only while it is open.
The engine steps the server and the client together, so the step is one number for both.

## Flags and replays

F8 saves the moment as a bundle in `--flags` (`<out>/flags`), a folder named by its UTC time and frame
(`20261205-141502-f5321`):

| File | |
|---|---|
| `bundle.json` | the moment (frame, game time), the note, the run's options, the build (rur's version and commit, the engine's and ror's commits, the executable) |
| `screenshot.png` | the frame as shown, the GUI over the world |
| `inputs.jsonl` | every frame from the run's first: the time it covered, the input that went in and the server's step |
| `timings.json` | the last 15 s of frames, each with its split and counts |
| `output.json` | the last 15 s of output lines |
| `recording/` | the run's recording, which `ror video` draws ([Recordings](#recordings)) |
| `note.txt` | the note typed after F8 |

```sh
rur play --replay <bundle>                   # replay.png, replay.json, replay-diff.png when it differs
rur play --replay <bundle> --session         # then a session from that frame on
```

`--replay` opens the bundle's place with its options, from the folder the run started in, plays the input log
headless to the moment and writes the frame into `--out` (default `<bundle>/replay`): `replay.png`, `replay.json`
(whether it matches the bundle's screenshot, how many pixels differ and by how much) and, if they differ,
`replay-diff.png` (the replay dimmed, every differing pixel red). Each frame of the log is stepped with the time it
took in the window, so a replay is the run's frames, not a fixed rate's, and the server steps on the frames it stepped
on in the window (`inputs.jsonl` logs each frame's server step; a bundle without them steps the server every frame).
With `--session` the session's commands go on from the moment.

## Programs: `--session`

One JSON command a line on stdin; each reply is one line on stdout starting `@@RUR ` (other lines are not replies). The
first reply is `ready`. The commands and input events are rur's live session's ([live-preview.md](live-preview.md)), plus
play's own:

| Command | |
|---|---|
| `{"cmd":"frame","dt":0.0167,"events":[...]}` | Input, then a frame. Headless: whole frames of the fixed step covering `dt`, replied with the GUI's scene delta. In a window the events go into its next frame |
| `{"cmd":"step","frames":n,"dt":0.0167,"events":[...]}` | Headless: `n` whole frames at a fixed `dt` (default `1 / --fps`), the events in the first |
| `{"cmd":"screenshot","file":"x.png"}` | The frame as a PNG (default `<out>/screenshot-<time>.png`): the GUI over the world; `"layer":"world"` the world alone, `"layer":"gui"` the GUI alone (transparent where it draws nothing) |
| `{"cmd":"eval","side":"client","source":"return workspace.CurrentCamera.CFrame"}` | Luau on the `client` or the `server` at a game script's identity; its values as JSON (an Instance or a function as its `tostring`) |
| `{"cmd":"record","action":"start"}`, `{"cmd":"record","action":"stop","out":"<dir>"}` | A recording `ror video` draws (below) |
| `{"cmd":"stats"}` | The frame times so far: p50, p95, p99 and mean of the frame and of each part (`ree`, `bridge`, `ror`, `rur`, `present`, and within them `input`, `step`, `gui`, `live`, `draw`); with `"reset":true` the times from then on start from none (to leave the start out) |
| `{"cmd":"flag","note":"..."}` | A flag's bundle of this moment, as F8 saves it, into `"dir"` or `--flags`; replied with its `bundle.json` and `dir` |
| `{"cmd":"console","open":true,"side":"server","search":"text"}` | In a window: opens or closes the Developer Console, shows the `client`'s or the `server`'s lines, filters them by text; replied with the rows it shows |
| `{"cmd":"overlay","panes":["summary","render"],"hover":"spike"}` | In a window: opens exactly the stats panes named (`summary`, `render`, `network`, `physics`), `"micro":true` the MicroProfiler; `hover` hovers the graph at `[x, y]` (the window's points), at its largest spike (`"spike"`) or with the pointer again (`null`). For programs and recordings |
| `{"cmd":"scene"}`, `{"cmd":"quit"}` | As in a live session |

Input events are at the window's points from its top-left corner, where a mouse on a Roblox client is. A GUI object is drawn
and clicked at its `AbsolutePosition` plus `GuiService:GetGuiInset()` in every ScreenGui, as on a client:
`AbsolutePosition` counts from below the top bar, and a ScreenGui that ignores the inset sits at (0, -inset) (the Play
scenario "GUI/inset button", [tools/play](../tools/play/README.md)).

Each headless frame's reply carries the frame's moment (`time`) and, when the run wrote any, its new output lines as a
live session's `output` (`{"lines": [...], "skipped": 0}`; a window prints them instead). With the same commands a
headless run draws the same frames.

### Recordings

`record stop` writes what `ree record` writes (`scene.rbxm`, `playback.json`, `events.json`, `camera.json`,
`summary.json`) and replies with `from` and `to`, the moments `record start` and `record stop` were asked at. A play
recording holds the run from its first frame, every frame's change as it was drawn (no tweens fitted, no key dropped);
draw the part you recorded with:

```sh
ror video <out>/scene.rbxm --playback <out>/playback.json --camera-track <out>/camera.json --start <from> --duration <to - from>
```

At the moments `rur play` drew (each frame reply's `time`), the clip's world is the world play drew, pixel for pixel:

```sh
ROR_NO_GUIS=screen ror video <out>/scene.rbxm --playback <out>/playback.json --camera-track <out>/camera.json \
  --keep-default-camera --times <time>,<time>,...
```

compared with `{"cmd":"screenshot","layer":"world"}` at those frames. `ROR_NO_GUIS=screen` leaves out the PlayerGui and
Roblox's own GUI, which play draws with rur (the `"layer":"gui"` screenshot is `rur-native render`'s frame), and
`--keep-default-camera` keeps a new Camera's first key, which play draws too. SurfaceGuis and BillboardGuis can differ
by a few levels here and there: ror draws the world GUIs a frame lacks together, and a GUI's pixels depend on what it
was drawn with, which differs between a frame drawn live and a video of several moments. With `ROR_NO_GUIS=1` on both sides
the two are the same pixel for pixel.

## Library: `rur_native::play`

A program that embeds rur (the `desktop` feature) plays a place with [`Play`](../native/src/play/mod.rs):

```rust
let options = rur_native::play::Options::parse(&["path/to/default.project.json".into()])?;
let gpu = std::sync::Arc::new(ror::render::gpu::Gpu::new()?);
let mut play = rur_native::play::Play::open(&options, gpu)?;
play.input(serde_json::json!({"type": "key", "key": "W", "down": true}));
play.step(1.0 / 60.0, false)?;
let drawn = play.draw()?;            // the world and the GUI, textures on the device
let (width, height, rgba) = play.screenshot()?;
```

`input` takes the live session's event shapes, `step` steps a frame (`true`: as a window presents), `draw` gives the
world's and the GUI's textures on the device you gave, `screenshot` reads the frame back, and `eval`, `record_start`,
`record_stop` and `output` are the session's commands.
