# Play scenarios

The parity page's Play category (`tools/parity-page/`) shows what is left before `r-interface play` plays a place as a Roblox
client does, end to end. Each case is a scenario: a test place played headless with inputs at set frames, and a list
of steps, each read on the client at a set frame. The same scenario played on a real Roblox client is the truth. A
scenario matches when every step reads as it did on the client; its results page shows a square per step.

A scenario counts in Play only. When one of its steps differs because of a case that fails in another category (a
r-engine probe, a physics scenario, an r-object frame), the step's row links to that case (`causes.json`), so the page shows
everything left for play without counting anything twice.

## Files

- `scenarios.json`: the groups and the scenarios. A scenario has a `group`, a `name`, `frames`, its `events` (each at
  frame `f`: a `key`, a `mouse` move, delta, `down` or `up`, a `wheel` notch, a gamepad `pad` connect, `button` or
  `stick`, a `touch`, typed `text`, or an `act` the place's scripts carry out) and its `steps` (each at frame `f`: a
  `label`, a `probe` with its `args`, and `tol`, how far each number in its line may be off). `place` (`playground` or
  `roblox-scripts`), `device` (`touch`), `viewport`, `clients` and `needs` (`studio`, `r-object`, `sound` or `players`)
  are optional.
- `probes.luau`: what the steps read, the functions of a `Probe` table. Each returns one line and never yields. Both
  sides run this file as it is: the capture's job on the client (`clientJob` in `scenarios.mjs`) and `run.mjs`'s
  `eval` in r-interface play.
- `place.luau` writes the test places in `places/` from the scripts in `place/` (`lune run tools/play/place.luau`), as
  XML (`lune run tools/play/place.luau <folder> binary` writes binary copies):
  - `playground.rbxlx` has a floor, a SpawnLocation, a wall with a ClickDetector, a ladder, a ProximityPrompt, a
    Sound, a ScreenGui with a button and a text box, a second ScreenGui that resets on spawn, and a Tool. Its scripts
    are the client's log of input, GUI and character events (`PlayLog`), the server's log and the actions scenarios
    ask of it (`PlayServer`), and its own controls (`PlayerModule`): walking, jumping and a camera built on the same
    engine calls as Roblox's.
  - `roblox-scripts.rbxlx` is the same place without the controls, so the client adds Roblox's own player scripts.
- `run.mjs` plays the scenarios in `r-interface play --headless --session` and writes what each step read.
- `data/studio/play/<group>/<name>.json`: what each step read on a headless Roblox 0.747 client running its core
  scripts, on a frame clock, with the events sent through VirtualInputManager. Each scenario played in a session of its
  own, twice, and its file was written only where the two sessions read the same.
- `causes.json`: `{ "<group>/<name>": { "<step label>": [{ "engine", "category", "group", "case" }] } }`. The
  collector checks each against the site it names, and a case that site doesn't have stops the collect. A step's row
  shows only the causes that still fail.

## How a step is read

Frame 0 is the first frame after which `Probe.ready()` holds: the character is in the world, the place's log is
listening, and its controls are loaded. On the client it also waits for the top bar, which the client's core scripts
build a second or two after it joins. The client's and the server's logs are marked read after frame 0's steps. A
frame's events go in before that frame, and its steps are read after it: in r-interface play as the session's `eval` between
frames, and on the client in a render step bound after every other one. A step's line is its label, a colon and what
its probe returned. Two lines match when their words are the same and each number is within the step's tolerance.

## Run it

```sh
node tools/play/run.mjs --engine native/target/release/r-interface.exe --out out/play/play.json [--only "Character/walk"]
node tools/parity-page/collect.mjs --records <the Rust tests' records, with play.json> --out parity.json --results results.json --siblings <site>
```

`run.mjs` plays offline unless `--online`. Public CI runs it on every push with the r-interface the tests built, before
`collect.mjs`. With an r-interface that has no `play` command, each scenario's first step reads "r-interface play is not
built".

## Scenarios that need Studio, r-object or a feature r-interface play lacks

- **Roblox's player scripts** (the PlayerModule, the character's Animate) come only from a Studio install, and their
  source is never committed or downloaded here. Public CI has no Studio, so the scenarios that need them show
  "needs Studio" in their group and count as not matching. `--roblox-content <Studio's content folder>` plays them
  where Studio is installed. The playground's own controls exercise the same engine calls in every run.
- **Features r-interface play doesn't have yet** fail at their first step: sound (a scenario that `needs` `sound`) and several
  players (`players`). r-interface play says it has one by listing it in its `ready` reply's `features`; the scenario then
  plays like any other.
- **The Frame group** compares the world r-interface play draws with `r-object video`'s frame of the same run's recording. It needs
  r-object (`--r-object <r-object>`), which public CI doesn't build here, so it shows "needs r-object" there.
