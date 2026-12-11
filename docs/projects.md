# Projects, places, and mounts

When `r-interface` renders a story, it mounts your game or plugin source tree into an emulated `DataModel` so `require()` calls resolve to real modules.

Implementation: [cli/places.mjs](../cli/places.mjs), [native/src/places.rs](../native/src/places.rs), [cli/rojo.mjs](../cli/rojo.mjs), and [native/src/rojo.rs](../native/src/rojo.rs).

## Source roots

A **root** is a directory organized by Roblox service name:
- `<root>/ReplicatedStorage/Shared/Button.luau` → `game.ReplicatedStorage.Shared.Button`
- `<root>/StarterPlayer/StarterPlayerScripts/...` → `game.StarterPlayer.StarterPlayerScripts...`

File mappings match `rojo build` 7.6.1: folders become `Folder`s (a folder's first of `init.luau`, `init.server.luau` and `init.client.luau` makes it that script, `init.csv` a `LocalizationTable`, and `init.meta.json` applies to it), `.luau` files become `ModuleScript`s (`.server.luau` / `.client.luau` become `Script` / `LocalScript`, `.plugin.luau` a `Script` only a plugin runs), `.json`, `.toml` and `.yaml` files become modules of their data, `.txt` files `StringValue`s, `.csv` files `LocalizationTable`s, and `.model.json`, `.rbxm` and `.rbxmx` files their one instance; a `<name>.meta.json` beside a file applies to its instance. As in Rojo, a suffix counts only in lower case.

Pass `--roots "<dir>;<dir>"` to specify roots directly instead of using a project's `r-interface.json`.

## Projects and `r-interface.json` places

`r-interface` picks the project from `--project <dir>`, else `R_INTERFACE_PROJECT`, else `examples/project` (in a source checkout) or the current directory (in a release binary).

Declare named sets of roots (**places**) in `<project>/r-interface.json`:

```json
{
	"places": [
		{ "name": "client", "roots": ["shared", "client"] },
		{ "name": "server", "roots": ["shared", "server"] }
	]
}
```

- Root paths are relative to the project folder and should be direct children of it (per-root settings below key off the root folder's name).
- Without `places` or `r-interface.json`, the project has a single place named `default` rooted at the project folder itself.
- Story resolution: uses `--place <name>` if passed, else the first place whose roots contain the story file, else the first place. A story outside all mounted roots is mounted standalone under `ReplicatedStorage.RInterfaceFixtures` (so its `require` calls must go through services rather than `script.Parent`).
- `r-interface stories [--place <name>|all]` lists discovered stories (a story in a shared root appears once under the first matching place). The desktop storybook lists stories across all places and watches those roots for edits.

### Additional `r-interface.json` settings

Per-root settings take the form `{ "<key>": { "<root folder name>": value } }`:

| Key | Description |
|---|---|
| `placeIds` | Sets `game.PlaceId` for stories in that root (`--place-id` overrides). |
| `streamingTargetRadius` | Enables workspace streaming with the given radius. |
| `use2022Materials` | Set to `true` if the place uses 2022 materials (`MaterialService.Use2022Materials` is unreadable from Luau; defaults to pre-2022, matching Studio for places without the property). Used by `ViewportFrame`s. |
| `clientGui` | Dotted path to a `ModuleScript` whose `Mount()` builds the client's `PlayerGui`, invoked once when an edit-mode story first accesses `PlayerGui`. |

Project-wide setting:

| Key | Description |
|---|---|
| `compareProbes` | `{ "<name>": { "luau": "<expr>", "fresh": <value> } }` — expressions `r-interface compare` checks in Studio before mounting to detect stale state left by a previous compare. |

## Rojo projects and explicit mounts

Pass a Rojo project file via `--rojo <file.project.json>` or `--project <file.project.json>` instead of `r-interface.json` places:
- A `DataModel` tree mounts each `$path` at its target service path (so Wally's `Packages/` mapped to `ReplicatedStorage.Packages` works out of the box).
- `$className` nodes without `$path` create empty instances of that class; `{ "optional": ... }` paths are skipped if absent.
- A `$path` to another `*.project.json` makes the node that project's tree, as Rojo builds it: its class and children, then the node's own children (a node's own `$className` replaces only a `Folder` root). The tree's root works the same way, so a root that is a `$path` to a `DataModel` project, with more services beside it, is a `DataModel` tree. Chains of project files are followed; a cycle is an error that names its files.
- Non-`DataModel` trees (plugins or models) mount under `ReplicatedStorage/<project name>` (override with `--rojo-at Service/Name`).
- Children come in the order `rojo build` makes them, which is the order `GetChildren` returns: a folder's entries by file name, and a project node's own children by name after what its `$path` makes, both compared byte by byte (capital letters before lower case, `10` before `9`). Layout roots that share a folder list it as one listing of all their entries.
- `globIgnorePaths` leaves out what `rojo build` 7.6.1 leaves out: each glob is matched with the path of every file and folder that a mounted folder lists, from the project file's folder on and spelled as the `$path`s spell it (`src/shared/a.spec.luau`, `../shared/a.luau` below `"$path": "../shared"`), and nothing is made for a match or for anything below it (`src/tests` leaves the folder out, `src/tests/**` keeps it empty). `*` and `?` also cross `/`, and `**/` stands for any folders. A `$path`'s own target and the files Rojo opens by path (a folder's init script and `init.meta.json`, a folder's `default.project.json`) are kept. A project inside the project adds its own globs for its part of the tree. A project with a glob that Rojo can't read is an error.
- `emitLegacyScripts` decides what a `.server` / `.client` file mounts as, as `rojo build` 7.6.1 makes it: true, absent or null gives a `Script` (RunContext `Legacy`) and a `LocalScript`; false gives `Script`s of RunContext `Server` and `Client` (`init.server` / `init.client` and the `.lua` spellings alike). Each project file's own setting holds for its tree: a `$path` to another project file, a folder's own `default.project.json` and a project file beside other files take their own, and one without the setting is true inside a false one. Modules, `.plugin` scripts, `$className` nodes and `.model.json` files are the same either way, and a meta file's `RunContext` is written over the file's. The setting does not change any instance's name. A project whose `emitLegacyScripts` is not a boolean (or null) is an error, as it is in `rojo build`.
- `$properties` and `$attributes` do not change instance names either: the engine gives them to the node's instance as `rojo build` writes them when it reads the project itself (`--rojo`, as `r-engine run --rojo`). A project whose `$properties` or `$attributes` Rojo can't parse (not an object, a `null` value, an array no value takes such as `[[0, 100], [0, 50]]` for a UDim2) is an error, as it is in `rojo build`.
- With `--git-ref`, a project whose `$path`s the ref can't hold (missing there, or in another repository) is mounted as plain `--mount` / `--instance` entries, which carry neither `globIgnorePaths`, `emitLegacyScripts` nor `$properties` / `$attributes`: its `.server` / `.client` files mount as a `Script` and a `LocalScript`, and its nodes keep their classes' defaults.

Add extra mounts with repeatable `--mount Service/Name=<dir|file>` (applied after project mounts). When `--rojo` or `--mount` is passed without `--roots`, default project roots are not mounted. Each run logs what it mounted:

```text
r-interface: Rojo project C:\game\default.project.json: mounted ReplicatedStorage.Packages, ReplicatedStorage.Shared
```

See [examples/rojo-wally](../examples/rojo-wally) for a working Rojo + Wally setup.

### Automatic Rojo detection

When you run a `--story` or `--module` command with no project flags (`--rojo`, `--project`, `--roots`, `--mount`, `--place`, `R_INTERFACE_PROJECT`), `r-interface` walks up from the story folder (then checks the current directory) looking for `default.project.json`, or a lone `*.project.json`. If a folder contains multiple `*.project.json` files without `default.project.json`, `r-interface` mounts none and lists them so you can choose with `--rojo`.

In a Wally package, `default.project.json` is usually the package's own tree, not a DataModel. The package's code finds its dependencies as siblings (`script:FindFirstAncestor("MyPackage").Parent` is the `Packages` folder that holds Wally's link modules), and only the DataModel dev project beside it, the one you serve into Studio to run the stories, has them. So when the `default.project.json` that `r-interface` finds is not a DataModel tree, `r-interface` checks the other `*.project.json` files beside it:

- If exactly one of them is a DataModel tree that mounts the story's file, `r-interface` mounts that one. The storybook without `--story` asks for a project that mounts every folder the package maps.
- If several qualify, `r-interface` keeps `default.project.json`.

Either way, the `r-interface: Rojo project ...` line says which file was used and why, and names the candidates; `--rojo` picks another.

```powershell
cd my-game
r-interface render --story src/shared/Stories/Button.story.luau --viewport 800x450 --dir out/Button
r-interface                                    # Open storybook on the current Rojo project
r-interface C:\games\my-game                   # Same as cd + r-interface (also accepts a *.project.json)
```

Detection never overrides a configured project (a release build respects an `r-interface.json` with `places`, and a checkout build keeps its default project for stories inside it).

**Safety guards:**
- Passing `/` (or a drive root like `C:\`) as a project is rejected so `r-interface` never scans an entire drive.
- Story discovery skips hidden dot-folders (`.git`) and `node_modules`, and stops with an error after 100,000 directories or 30 seconds.
- `r-interface render`, `sequence`, and `engine` reject unknown flags with `unknown option --x` (exit code `2`).

### Missing paths and failure hints

- A missing `$path` logs a warning; if it is a Wally folder (`Packages`, `ServerPackages`, `DevPackages`) beside a `wally.toml`, the warning reminds you to run `wally install`.
- When a story fails with a missing member error (e.g., `Packages is not a valid member of ReplicatedStorage`) or hangs in `WaitForChild`, `r-interface` inspects the project on disk (`native/src/hints.rs`) and prints an actionable hint on stderr, in `scene.json` (`diagnostics.hint`), and above the storybook preview. The hint points out missing `$path`s, unmounted project files (`--rojo`), missing files in mounted folders, unmapped sibling folders, or the DataModel project beside a package's own tree that the run should have mounted.
- When a required module fails, Roblox logs the module's own error and raises `Requested module experienced an error while loading` to the caller. `r-interface render`, headless captures and the storybook show the logged error instead of that wrapper, and work out the hint from it.

## Studio snapshots

If a story clones GUI templates stored only in a Studio place file (e.g., `ServerStorage`), offline runs otherwise see empty placeholder instances. Export those instances from an open Studio into `<Service>.rbxm` files with `node tools/sweep/studio-assets.mjs`, then pass `--snapshot-dir <dir>` to mount them. Snapshots are never loaded implicitly in public builds.

## Environment

| Variable | Description |
|---|---|
| `R_INTERFACE_PROJECT` | Default project directory |
| `R_INTERFACE_STATE_DIR` | Cache, native build, snapshot, and log directory (default `.cache` in checkouts) |
| `R_INTERFACE_OUT_DIR` | Default render output root (default `out`) |
| `R_INTERFACE_ROBLOX_CONTENT` | Path to a Studio `content` directory for fonts and `rbxasset://` textures (default: installed Studio) |
| `R_INTERFACE_BUNDLE_MANIFEST` | Project-relative manifest module whose contents key the model-bundle catalog cache |
