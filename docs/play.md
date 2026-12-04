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
- **Physics** is on (`--physics off` turns it off).
- **The world:** each frame the engine's recorder hands what changed in the world to `ror`'s live scene, which draws it as
  `ror video` draws a recording of the same run at that moment, from `Workspace.CurrentCamera` as the client's scripts
  left it at the frame's render step. SurfaceGuis, BillboardGuis and name tags draw as `ror` draws them, by rur in this
  process.
- **The GUI:** the client's PlayerGui, Roblox's top bar and player list, as `rur render --mode play` draws them.
- **Input** goes through rur's input layer, the rules measured against Studio and a 0.747 client
  ([interaction.md](interaction.md)):
  - keys and text (the modifier keys as the left ones: a window can't tell the sides apart);
  - mouse buttons, the wheel and movement; while `UserInputService.MouseBehavior` is `LockCenter` or
    `LockCurrentPosition` the window locks and hides the cursor and the client gets the mouse's movement;
    `MouseIconEnabled` false hides it;
  - gamepads (buttons as `ButtonA` ... `DPadRight`, both sticks), through the `gilrs` crate;
  - a touchscreen's touches as fingers 0 to 9. With `--device touch` and no touchscreen, the mouse is finger 0.

## Not yet

- **Walking:** the PlayerModule's controls move a character through `Player:Move`, which the engine does not emulate yet,
  so the keys and sticks reach the controls but the character stands. The camera follows it and turns with a right-drag.
- **A GUI looked up before the character spawns comes twice:** a client script's `PlayerGui:WaitForChild(name)` gets a
  copy of StarterGui's at once, where a client waits for the spawn, and the spawn's copy comes on top (the engine's).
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
| `{"cmd":"stats"}` | The frame times so far: p50, p95, p99 and mean of the frame and of each part (`ree`, `bridge`, `ror`, `rur`, `present`); with `"reset":true` the times from then on start from none (to leave the start out) |
| `{"cmd":"scene"}`, `{"cmd":"quit"}` | As in a live session |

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
