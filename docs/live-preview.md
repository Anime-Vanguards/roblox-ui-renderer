# Live sessions and the render service

`r-interface` exposes two programmatic interfaces:
1. **Live sessions (stdio):** Mount a story once and step it frame by frame with input events and control updates.
2. **Background render service (local HTTP):** Keeps VMs, GPU pipelines, fonts, and assets warm in memory for fast repeated renders (`r-interface render` uses this automatically).

## Live sessions (`r-interface engine ... --session 1`)

```sh
r-interface engine --repo <checkout> --story <file> --roots "<dir>;<dir>" --viewport 1200x900 --scale 1.5 --time 0 --session 1
```

Mounts the story and keeps the Luau VM alive. Send one JSON command per line on `stdin`; read replies on `stdout` from lines prefixed with `@@R-INTERFACE ` (ignore other stdout lines). The initial reply is `ready`; it contains the story's control schema and mount diagnostics.

| Command | Action | Reply |
|---|---|---|
| `{"cmd":"frame","dt":0.0167,"events":[...]}` | Dispatch input events, advance whole engine frames covering `dt` seconds, lay out, and export | Scene delta (changed nodes, `removed` IDs, updated draw lists/fonts/header, and `styleLinks` when the StyleLinks that style nothing changed since the ready reply's `diagnostics.styleLinks`) or `unchanged` |
| `{"cmd":"frame","dt":0.0083,"cadence":"display",...}` | Same at display refresh cadence: elapsed Heartbeats + one render step (a loopback client: one frame of the elapsed time for its server, then for it) | Scene delta or `unchanged` |
| `{"cmd":"control","path":["Group","Name"],"value":...}` | Update a UI Labs / Flipbook control and advance one frame | Scene delta |
| `{"cmd":"scene"}` | Export the full current `scene.json` | Full scene |
| `{"cmd":"leaks"}` | Inspect unparented UI trees kept alive by references or connected handlers | Leak report |
| `{"cmd":"quit"}` | Terminate the session | *(none)* |

**Input event shapes** (logical viewport pixels):

```json
{"type":"move","x":600,"y":450}
{"type":"down","button":1,"x":600,"y":450}
{"type":"up","button":1,"x":600,"y":450}
{"type":"down","button":1,"x":300,"y":450,"finger":1}
{"type":"wheel","dx":0,"dy":120,"x":600,"y":450}
{"type":"leave"}
{"type":"key","key":"A","down":true}
{"type":"text","text":"x"}
{"type":"stick","x":0.8,"y":0.3}
```

Wheel `dy` is in logical pixels at `100` per notch (`notches` is also accepted). A `stick` event moves a gamepad thumbstick to `x`, `y` (each `-1` to `1`, `y` up; `stick` `2` for the right one) until the next one. With `--device touch`, `move` / `down` / `up` take a `finger` (0 to 9, default 0), so several fingers can be down at once; an event without one is finger 0. Events follow Studio's per-frame order ([interaction.md](interaction.md)). If a `frame` command includes a `presentation` packet, the reply returns `ScrollingFrame` spring state so a UI host can predict scrolling at display refresh rate.

A `frame` command with `"output": true` also gets `output`: `{"lines": [...], "skipped": n}`, the engine's output lines written since the last reply that carried them, each as `r-engine run` writes it (`kind`: `print`, `info`, `warn`, `error` or `missing`; `message`; `time`, the engine's clock; `trace` and `side` when it has them). A reply carries at most the newest 5,000, and `skipped` counts the lines before those it never sent. The key is left out when nothing is new or the command doesn't ask. The `ready` reply's `diagnostics.output` holds the mount's lines.

See `tools/engine/golden.mjs` (`live` entries) for a complete reference client. The desktop storybook drives the same session API in-process, and `r-interface play --session` speaks it for a place played live ([play.md](play.md)).

## How a render runs

By default, the Node CLI's `render` (`node cli/r-interface.mjs render`) talks to the binary's render service, `r-interface serve` (`native/src/serve.rs`), auto-started in the background by `cli/client.mjs`. Keeping the service warm eliminates startup cost across repeated renders:

- **Standby VM:** Keeps a pre-mounted Luau VM ready for the last startup config (roots, viewport, scale, mode, snapshot dir, mounts), plus cached module sources and bytecode. Invalidated automatically when `data/`, project directory layout, mount-time files, snapshots, or the cloud font index change (using filesystem watches on Windows via `native/src/watch.rs`). Script sources are read on `require`, so edits always take effect immediately.
- **Warm GPU & assets:** Keeps the Vulkan discrete GPU device, compiled shaders, FreeType rasterizer, decoded images, asset resolver, and `r-object` viewport worker (started lazily on first `ViewportFrame`) resident in memory.
- **Kept runs:** Retains the last rendered story's live VM at its final timestamp. A follow-up `r-interface render --time <t2>` on the exact same story/options with `t2 >= t1` resumes directly from `t1` instead of remounting, so animation frame sweeps are fast. Dropped automatically if options, story, files, or past actions differ.
- **Lifecycle:** One service runs per checkout + state directory. It logs to `<state dir>/serve.log`, reclaims memory between bursts, and exits 30 s after its last request.

Pass `--no-service` or `--isolated` (or `R_INTERFACE_ISOLATED=1`) to run the binary's `r-interface render --dir <out>` in a fresh process instead (the Node CLI's `sweep` and `compare` also run out-of-service). `--isolated` additionally pins the last built binary in `<state dir>` so edits to `native/` do not trigger rebuilds mid-run.


## Render service HTTP API

The service binds to `127.0.0.1` only, on a deterministic port derived from checkout + state directory (`4180–4579`, override with `R_INTERFACE_SERVE_PORT`). Every request requires a local `Host` header, `X-R-Interface: 1` and an `X-R-Interface-Token`; a request without them is answered `403` from its head alone, before its body is read.

The service's first start in a state directory makes `<state dir>/services/service.token` (32 random bytes as hex), readable by this account alone: on Windows its owner is this account and its only access entry is this account's; elsewhere it is `0600` in a `0700` folder. A service uses an existing token file only while it is still readable by this account alone, and replaces one that is not. `X-R-Interface-Token` is the hex HMAC-SHA256 of `<port>/<nonce>`, keyed with the token file's text. The nonce is the service's own. The service keeps no record, so the `403` that answers a request without a good proof includes the nonce, and a client sends the request once more with the proof. The token itself is never sent, and a proof works only for the one service it was made for, so a program listening on one of the candidate ports learns nothing it can use. `cli/client.mjs` and r-object's client send it; an older client gets a `403` that says to update it.

| Endpoint | Request body | Response |
|---|---|---|
| `GET /health` | — | `{ service, root, stateDir, pid, port, code, executable, renders }` |
| `GET /stories?project=<dir>` | — | `[{ file, place, key, slug }]` |
| `POST /render` | `{ argv, out, png, offline, env }` | `{ result }` (files written to `out`) |
| `POST /render` (`"pixels": "rgba"`) | Same as above + `"pixels": "rgba"` | `Content-Type: application/x-r-interface-pixels`: one JSON line (`result`, `width`, `height`, `summary`), `\n`, then raw straight-alpha RGBA8 bytes |
| `POST /sequence` | `{ argv, out, offline, env, sequence: { from, to, frames, duration, fps, crop, pad, png, scenes, video } }` | `{ result }` |
| `GET /memory[?collect=1]` | — | Process memory breakdown |
| `POST /shutdown` | — | Stops the service |

`argv` holds engine CLI arguments (`cli/r-interface.mjs runtimeArgs`) and `env` the client's engine environment. A `/render` request may set `R_INTERFACE_CLOCK`, `R_INTERFACE_ORDER`, `R_INTERFACE_PLAYER`, `R_INTERFACE_PLAYER_ID`, `R_INTERFACE_PLAYER_DISPLAY`, `R_INTERFACE_ROTATION_CLIPPING`, `R_INTERFACE_LAYOUT_STATS`, `R_INTERFACE_VERBOSE` and `R_INTERFACE_VIEWPORT_QUALITY` for itself where the service has none of them: it runs in a fresh VM with its own values. If any other variable differs from the running service's, or any at all for `/sequence`, the service returns `HTTP 409` and the client falls back to a one-shot process. With `"pixels": "rgba"` and `"files": false` (and no `placeholders`) a render writes nothing into `out`, which it must still name.
