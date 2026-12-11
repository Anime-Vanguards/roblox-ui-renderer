//! Headless runner for the engine: `r-interface engine ...` (the golden check, engine-oracle tests, story
//! controls and ad-hoc runs spawn it), plus the in-process forms `r-interface render` / the render
//! service (story_render.rs, serve.rs: [`run_once`], [`Preloaded`]) and the desktop app ([`Host`]) use:
//!
//!   r-interface engine --fixture <file.luau> --out <scene.json>
//!       [--module <file>] [--story <file>] [--model <file.rbxm|.rbxmx|.rbx>] [--roots "<dir>;<dir>"]
//!       [--project <dir>] [--place <name>] (the engine's launch options)
//!       [--viewport WxH] [--scale S] [--time T] [--mode edit|play] [--player Name] [--place-id N]
//!       [--camera WxH] [--margin M] [--background R,G,B|transparent|sky] [--rotation-clipping enabled|disabled]
//!       [--controls <json|file>] [--actions <json|file>] [--snapshot <file.rbxm>]...
//!       [--snapshot-dir <dir>] [--no-snapshots] [--session 1] [--verbose] [--repo <dir>]
//!       [--mount Service/Name=<dir|file>]... [--instance Service/Name=<ClassName>]...
//!       [--plugin 1|<settings JSON|file>] [--all-layers 1] [--load Service/Name=<file.rbxm|.rbxmx|.rbx>]...
//!       [--topbar-inset px] [--device desktop|touch|gamepad]
//!       [--run-context loopback [--server-harness <file>] [--latency <frames>] [--client-profile <roster>]
//!        [--render-client <userId>]] (several players in one run: roster.rs)
//!
//! `--mount` / `--instance` (in order, after the roots) place a directory, file or instance at an
//! instance path (cli/rojo.mjs translates Rojo project files into them); with mounts and no
//! `--roots` there is no implicit project. `--plugin` defines Studio's `plugin` global
//! (lua/plugin.luau) and exports its dock widgets. `--all-layers 1` exports every enabled ScreenGui
//! the run leaves under the local player's PlayerGui or CoreGui, in Roblox's draw order (layers.rs).
//! `--load` puts a saved model's top-level instances in a Folder at that path before the story runs.
//! `--topbar-inset px` is GuiService's top inset (default 58 in play mode, a playing client's top bar, and 0 in edit
//! mode, as Studio's edit viewport): ScreenGuis with IgnoreGuiInset false start that far down, and GetGuiInset reports
//! it. A play run with an inset shows Roblox's own GUI over the game's (chrome.rs); `--topbar-inset 0` shows none.
//! `--device` is the input hardware UserInputService reports (TouchEnabled, MouseEnabled, GetLastInputType...; default
//! desktop).
//!
//! `--out` (alias `--dump-scene`) writes the scene JSON (else stdout) and a
//! `r-interface: <status>; <n> nodes; <n> output lines; <s>s -> <out>` line on stderr.
//!
//!   r-interface engine-batch
//!
//! runs such engine runs one after another in one process ([`batch`]), each exactly as a process of
//! its own would; `r-interface engine-batch --threads N` runs them side by side on N threads of one
//! process (batch.rs: tools/engine/golden.mjs sends its entries so).
//!
//! Mounts the project, mounts the story, runs virtual time, lays out and exports (story.rs holds
//! the mounting both paths share; this was the Luau runtime's main.luau until the engine replaced
//! it). `--session 1` keeps the story running and answers session commands on stdin (session.rs).
//! [`Host`] is the same mount for the native app's in-process session (runtime.rs drives it and
//! applies its replies). Every VM of every host runs its Luau as a playing client and the emulator's
//! `record` do ([`interpret`]): interpreted, in safe script environments, its work charged on the work
//! clock. Environment: R_INTERFACE_CAMERA / R_INTERFACE_PLACE_ID / R_INTERFACE_PLAYER* /
//! R_INTERFACE_ROTATION_CLIPPING stand in for the flags, R_INTERFACE_CLOCK (recorded Studio clock, scheduler.rs)
//! and R_INTERFACE_ORDER (services/order.rs) come from `r-interface compare`, R_INTERFACE_LUAU_PROFILE samples the Luau
//! stacks (luau_profile.rs).

use std::{
    ops::{Deref, DerefMut},
    rc::Rc,
    time::Instant,
};

use mlua::prelude::*;
use serde_json::{Map, Value as Json, json};

use super::{Engine, Options, export, launch, project, story};
use crate::paths::RInterfaceVariables;

/// The engine CLI's arguments: the emulator's engine options (launch.rs; read through `Deref`, so
/// `args.roots`, `args.mode`, ... are theirs) and what a story render adds.
#[derive(Default, Debug, Clone)]
pub struct Args {
    pub engine: launch::Args,
    /// Whether `--roots` was among the arguments. The engine's `roots` list drops empty entries, so
    /// it is empty both for no `--roots` and for `--roots ""`. Standalone project selection must tell
    /// them apart: omitted roots come from the place, while an empty list means no implicit roots.
    pub roots_given: bool,
    pub fixture: Option<String>,
    pub module: Option<String>,
    pub story: Option<String>,
    pub model: Option<String>,
    pub time: Option<f64>,
    pub margin: f64,
    pub controls: Option<String>,
    pub actions: Option<String>,
    pub session: bool,
    pub background: Option<[f64; 3]>,
    /// `--background transparent`: the scene has no background, so render.png keeps the UI's own
    /// coverage as alpha (r-object draws SurfaceGuis and BillboardGuis from such renders)
    pub transparent: bool,
    /// `--background sky`: the sky a Roblox client shows behind its GUI (the place's Lighting and Sky,
    /// Roblox's default sky without one), drawn by r-object under the scene (engine/sky.rs, backdrop.rs)
    pub sky: bool,
    pub dump_scene: Option<String>,
    /// Writes the source files the run required ({"files": [...]}; `r-interface compare` keys Studio captures on them)
    pub dependencies: Option<String>,
    pub test_hooks: bool,
    pub plugin: Option<String>,
    /// `--all-layers 1`: the export roots are every enabled ScreenGui under the local player's
    /// PlayerGui and CoreGui after the run, the story gui among them (layers.rs)
    pub all_layers: bool,
    /// `--load Service/Name=<file.rbxm>` (repeatable): models loaded into Folders before the story
    /// (story.rs load_models)
    pub loads: Vec<String>,
    /// `--topbar-inset px`: the engine's topbar inset (the client profile's device.topbarInset); unset keeps the
    /// profile's (0 without one)
    pub topbar_inset: Option<f64>,
    /// `--server-harness <file>` with `--run-context loopback`: the loopback harness whose `Server` runs on the pair's
    /// server (the emulator's "Loopback run context"); the story is the client's. None: the place's own server scripts
    pub server_harness: Option<String>,
    /// `--latency <frames>` with `--run-context loopback`: each way's delivery that many frames on (1: the next frame)
    pub latency: Option<u32>,
    /// `--render-client <userId>` with `--run-context loopback`: the client whose screen the scene shows, by its player's user
    /// id (a `--client-profile` roster's; roster.rs); None: the first
    pub render_client: Option<f64>,
    /// `--glyph-scale r`: the GUI is laid out and its text rasterized at r device px per GUI px, and the picture drawn
    /// at `--scale` with the text magnified from those rasters, as a client draws a SurfaceGui (laid out at one
    /// texel per canvas px; notes/text.md "Text on a SurfaceGui in a client"). The scene header then carries
    /// `glyphScale` beside `scale` (export.rs viewport_json). None: everything at `--scale`
    pub glyph_scale: Option<f64>,
    /// A play run's client (`r-interface play`, play/): the place's own client scripts start too, as a loopback run without a harness
    /// starts them (the emulator's `begin_session`); not an option of the command line
    pub play: bool,
    /// How the engines' clock tapes start (the emulator's `ClockTapeStart`: a play window keeps its clocks, a profile's replay
    /// gives them back, play/clock_tape.rs); not an option of the command line
    pub clock_tape: super::ClockTapeStart,
    /// The first argument [`parse`] did not know (a misspelt option, or a value with no option); the
    /// commands people type refuse it ([`parse_command`]), the service and batch requests the CLI
    /// builds skip it
    pub unknown: Option<String>,
}

impl Deref for Args {
    type Target = launch::Args;

    fn deref(&self) -> &launch::Args {
        &self.engine
    }
}

impl DerefMut for Args {
    fn deref_mut(&mut self) -> &mut launch::Args {
        &mut self.engine
    }
}

/// Runs the engine CLI for `r-interface engine ...`; returns the exit code. Other command lines are
/// the native app's (lib.rs NativeOptions).
pub fn dispatch() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("engine-batch") {
        let options = &args[2..];
        if options.iter().any(|arg| arg == "--describe") {
            println!("{}", super::batch::describe());
            return Some(0);
        }
        let frozen = options.iter().any(|arg| arg == "--frozen");
        let Some(at) = options.iter().position(|arg| arg == "--threads") else { return Some(batch_with_options(frozen)) };
        return Some(match options.get(at + 1).and_then(|count| count.parse::<usize>().ok()).filter(|count| (1..=256).contains(count)) {
            Some(threads) => super::batch::run(frozen, threads),
            None => {
                eprintln!("r-interface engine-batch: --threads needs a count from 1 to 256");
                2
            }
        });
    }
    if crate::paths::is_standalone() && args.get(1).map(String::as_str) == Some(BATCH_JOB_COMMAND) {
        return Some(batch_job_child(&args[2..]));
    }
    if args.get(1).map(String::as_str) != Some("engine") {
        return None;
    }
    let parsed = match with_rojo_project(&args[2..]).and_then(|args| parse_command(&args)) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("r-interface engine: {error}");
            return Some(2);
        }
    };
    let code = match run(parsed) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("r-interface engine: {error}");
            1
        }
    };
    #[cfg(feature = "native")]
    crate::viewports::release_shared_workers();
    Some(code)
}

/// `--background r,g,b` (0-255) as 0-1 channels
fn parse_background(text: &str) -> Option<[f64; 3]> {
    let parts: Vec<f64> = text.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    (parts.len() == 3).then(|| [parts[0] / 255.0, parts[1] / 255.0, parts[2] / 255.0])
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    crate::paths::validate_arguments(args)?;
    let mut result = Args::default();
    let mut index = 0;
    while index < args.len() {
        let key = args[index].as_str();
        let value = args.get(index + 1).cloned();
        if let Some(used) = result.engine.accept(key, value.as_ref())? {
            result.roots_given |= key == "--roots";
            index += used;
            continue;
        }
        let need = || value.clone().ok_or_else(|| format!("{key} needs a value"));
        let number = |text: String| text.parse::<f64>().map_err(|_| format!("{key}: not a number"));
        match key {
            "--headless" | "--no-png" => {}
            "--fixture" => result.fixture = Some(need()?),
            "--module" => result.module = Some(need()?),
            "--story" => result.story = Some(need()?),
            "--model" => result.model = Some(need()?),
            "--controls" => result.controls = Some(need()?),
            "--actions" => result.actions = Some(need()?),
            "--session" => result.session = need()? != "0",
            "--time" => result.time = Some(number(need()?)?),
            "--margin" => result.margin = number(need()?)?.floor().max(0.0),
            "--background" => {
                let text = need()?;
                if text == "transparent" || text == "none" {
                    result.transparent = true;
                    result.sky = false;
                    result.background = None;
                } else if text == "sky" {
                    result.sky = true;
                    result.transparent = false;
                } else if let Some(background) = parse_background(&text) {
                    result.background = Some(background);
                    result.transparent = false;
                    result.sky = false;
                }
            }
            "--test-hooks" => result.test_hooks = need()? != "0",
            "--server-harness" => result.server_harness = Some(need()?),
            "--latency" => {
                let text = need()?;
                let frames = text.parse::<u32>().map_err(|_| format!("--latency: expected a whole number of frames, got {text}"))?;
                result.latency = Some(frames);
            }
            "--render-client" => {
                let text = need()?;
                let id = text.trim().parse::<f64>().ok().filter(|id| id.is_finite() && id.fract() == 0.0);
                result.render_client = Some(id.ok_or_else(|| format!("--render-client: expected a user id (a whole number), got {text}"))?);
            }
            "--dump-scene" | "--out" => result.dump_scene = Some(need()?),
            "--dependencies" => result.dependencies = Some(need()?),
            "--plugin" => result.plugin = Some(need()?),
            "--all-layers" => result.all_layers = need()? != "0",
            "--load" => result.loads.push(need()?),
            "--topbar-inset" => result.topbar_inset = Some(number(need()?)?.max(0.0)),
            "--glyph-scale" => {
                let scale = number(need()?)?;
                if !(scale.is_finite() && scale > 0.0) {
                    return Err(format!("--glyph-scale: expected a number above 0, got {scale}"));
                }
                result.glyph_scale = Some(scale);
            }
            // (the Node CLI's engine arguments start with the command's name: cli/engine.mjs engineBaseArgs)
            "engine" if index == 0 => {}
            _ => {
                result.unknown.get_or_insert_with(|| key.to_string());
                index += 1;
                continue;
            }
        }
        index += if matches!(key, "--headless" | "--no-png" | "engine") { 1 } else { 2 };
    }
    Ok(result)
}

/// [`parse`] for a command line someone typed (`r-interface engine`, `render`, `sequence`): an argument it does not
/// know is an error, not skipped
pub fn parse_command(args: &[String]) -> Result<Args, String> {
    let result = parse(args)?;
    match &result.unknown {
        Some(key) if key.starts_with('-') => Err(format!("unknown option {key}")),
        Some(key) => Err(format!("unexpected argument {key:?}: every option takes at most one value (quote a value with spaces)")),
        None => Ok(result),
    }
}

/// The command line of a native story command with its Rojo project resolved ([`crate::rojo::resolve_arguments`]):
/// a project given or found is the run's (`--rojo`, whose tree [`prepare`] mounts), and a line on stderr says which
/// project was mounted where
pub fn with_rojo_project(args: &[String]) -> Result<Vec<String>, String> {
    with_rojo_project_noted(args).map(|(arguments, _)| arguments)
}

/// [`with_rojo_project`], also returning the lines it printed (a failure's hint that repeats one is not printed again)
pub fn with_rojo_project_noted(args: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    let resolved = crate::rojo::resolve_arguments(args)?;
    let printed: Vec<String> = resolved.warnings.iter().cloned().chain(resolved.note()).collect();
    for line in &printed {
        crate::term::project_line(line);
    }
    Ok((resolved.arguments, printed))
}

use launch::absolute;

/// What a run needs from its arguments: the engine options, project roots, snapshot directory and
/// the story target size.
pub struct Prepared {
    pub options: Options,
    pub roots: Vec<String>,
    pub snapshot_dir: Option<String>,
    pub target: (f64, f64),
    /// --mount / --instance, relative paths resolved
    pub mounts: Vec<project::Mount>,
}

/// `--plugin`: "1" (empty settings), inline JSON or a JSON file with the plugin's settings.
fn plugin_settings(args: &Args) -> Result<Option<Json>, String> {
    let Some(spec) = &args.plugin else { return Ok(None) };
    let trimmed = spec.trim();
    if trimmed == "0" {
        return Ok(None);
    }
    if trimmed == "1" || trimmed == "true" || trimmed.is_empty() {
        return Ok(Some(Json::Object(Map::new())));
    }
    let text = if trimmed.starts_with('{') { spec.clone() } else { std::fs::read_to_string(spec).map_err(|e| format!("--plugin {spec}: {e}"))? };
    let settings = super::lune_json::decode(&text).map_err(|e| format!("--plugin: {e}"))?;
    if !settings.is_object() {
        return Err("--plugin: settings must be a JSON object".into());
    }
    Ok(Some(settings))
}

/// The answers of [`batch`] start with this on a line of stdout
pub const BATCH_ANSWER: &str = "@@R-INTERFACE-BATCH ";

/// An inline scene of [`batch`] (`{"inline": true}`) starts with this on a line of stdout
pub const BATCH_SCENE: &str = "@@R-INTERFACE-SCENE ";

/// The command a release batch runner starts a child with: `r-interface engine-batch-job <engine
/// arguments>` runs one job and answers it like [`batch`] does.
pub const BATCH_JOB_COMMAND: &str = "engine-batch-job";

/// `r-interface engine-batch`: engine runs one after another in this process, each exactly as a
/// `r-interface engine <arguments>` process of its own would make it (the golden check sends its scene
/// entries so: a process start, its exit and the reflection load were most of a small run). A job is a
/// line on stdin, `{"argv": [engine arguments], "env": {"R_INTERFACE_…": value}, "id"?: n}`; its variables replace every
/// R_INTERFACE_* variable of the job before. Each run has an engine and a VM of its own, freed after it; what
/// the next run reads unchanged is kept, as in the render service: module sources and their bytecode,
/// mounted model files and the project's listings. Its answer is a line on stdout, `@@R-INTERFACE-BATCH {"code": exit code, "error":
/// message, "id"?: n}`, after whatever the run itself printed; a run that panics answers code 101 and the next
/// job runs. Live sessions (`--session`) are not batched unless sent via `commands`. Internal golden-only
/// flag `--frozen` marks mounted project and script files as immutable for the life of the worker, skipping
/// per-file stat checks between jobs (never pass `--frozen` when files can change on disk). A release build
/// shares this process only with jobs whose environment matches its own; other jobs use `batch_job_process`.
pub fn batch() -> i32 {
    batch_with_options(false)
}

/// What a batch keeps across its jobs while this lives (module sources and their bytecode, the module
/// store's writes held back and flushed in pieces; with `frozen`, files taken as unchanging), put back
/// and flushed when it is dropped.
pub(super) struct SharedCaches {
    frozen: bool,
}

impl SharedCaches {
    pub(super) fn keep(frozen: bool) -> SharedCaches {
        super::lua::modules::reuse_compiled_modules();
        super::lua::modules::set_deferred_store_flush(true);
        if frozen {
            super::lua::modules::set_batch_frozen(true);
            // (and each project's listings and small files as its first mount found them: story.rs TEMPLATES)
            story::share_templates(true);
        }
        SharedCaches { frozen }
    }
}

impl Drop for SharedCaches {
    fn drop(&mut self) {
        if self.frozen {
            story::share_templates(false);
            super::lua::modules::set_batch_frozen(false);
        }
        super::lua::modules::flush_module_store();
        super::lua::modules::set_deferred_store_flush(false);
    }
}

/// What a batch does about memory once `jobs` of its jobs are done: nearly always nothing. A job's
/// freed pages stay committed for the allocator's purge delay (main.rs gives a batch runner a long one)
/// and the next job takes them again. Handing them back after every job, as this did, made the next
/// job fault each page in anew: most of a golden check's page faults and much of its kernel time, with
/// a process memory query per job on top. Only a working set past `ceiling` bytes, looked at every
/// sixteenth job, has the allocator return what this thread holds free.
pub(super) fn after_job(jobs: u64, ceiling: u64) {
    #[cfg(not(target_os = "emscripten"))]
    if jobs.is_multiple_of(16) && crate::memtrace::process_bytes().is_some_and(|(_, working_set)| working_set > ceiling) {
        unsafe {
            libmimalloc_sys::mi_collect(true);
        }
    }
    #[cfg(target_os = "emscripten")]
    let _ = (jobs, ceiling);
}

fn batch_with_options(frozen: bool) -> i32 {
    use std::io::{BufRead, Write};
    let _caches = SharedCaches::keep(frozen);
    let mut jobs: u64 = 0;
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Json>(&line) {
            Ok(job) => batch_job(&job),
            Err(error) => json!({"code": 2, "error": format!("unreadable job: {error}")}),
        };
        jobs += 1;
        after_job(jobs, 1024 * 1024 * 1024);
        let _ = std::io::stderr().flush();
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{BATCH_ANSWER}{answer}");
        let _ = out.flush();
    }
    0
}

pub(super) fn attach_job_id(mut answer: Json, job_id: Option<u64>) -> Json {
    if let (Some(id), Some(obj)) = (job_id, answer.as_object_mut()) {
        obj.insert("id".into(), Json::from(id));
    }
    answer
}

/// A job's engine arguments (the Node CLI's start with the command's name)
pub(super) fn job_arguments(job: &Json) -> Vec<String> {
    let mut argv: Vec<String> = job["argv"].as_array().into_iter().flatten().filter_map(|arg| arg.as_str().map(str::to_string)).collect();
    if argv.first().is_some_and(|arg| arg == "engine") {
        argv.remove(0);
    }
    argv
}

fn batch_job(job: &Json) -> Json {
    let job_id = job.get("id").and_then(Json::as_u64);
    let argv = job_arguments(job);
    let inline = job["inline"].as_bool().unwrap_or(false);
    let commands = job["commands"].as_array().map(Vec::as_slice);
    let dedup_scenes = job["dedupScenes"].as_bool().unwrap_or(false);
    if crate::paths::is_standalone() {
        // Refused before the job picks this process or a child: neither may start work (or choose
        // a default location) for an unusable path.
        if let Err(error) = crate::paths::validate_arguments(&argv) {
            return attach_job_id(json!({"code": 2, "error": error}), job_id);
        }
        // A release build never changes its environment once threads exist (see the `paths` module
        // comment), and a finished run can leave threads behind (workers, GPU drivers). So a job
        // runs here only when this process already has the variables it asks for, which keeps the
        // warm caches and saves a process start. Any other job gets a child that starts with them.
        let variables = job_variables(job);
        if crate::paths::batch_environment_matches(&variables, &argv) {
            return attach_job_id(run_batch_job(&argv, inline, commands, dedup_scenes, job_id, job.get("digest")), job_id);
        }
        if inline || commands.is_some() {
            return attach_job_id(json!({"code": 2, "error": "inline and session batch jobs require matching process environment"}), job_id);
        }
        return attach_job_id(batch_job_process(&variables, &argv), job_id);
    }
    // The job's environment as a process of its own would have it: the runs read R_INTERFACE_CLOCK, R_INTERFACE_ORDER,
    // R_INTERFACE_PLAYER*, R_INTERFACE_EPOCH, R_INTERFACE_FONT_ROOT... when they start
    let names: Vec<std::ffi::OsString> = std::env::vars_os().map(|(name, _)| name).filter(|name| name.to_string_lossy().starts_with("R_INTERFACE_")).collect();
    // SAFETY: jobs run one at a time on this thread, and nothing else in the process reads or
    // writes the environment while it changes (no run is in progress)
    unsafe {
        for name in names {
            std::env::remove_var(name);
        }
        for (name, value) in job["env"].as_object().into_iter().flatten() {
            if let Some(value) = value.as_str().filter(|_| name.starts_with("R_INTERFACE_")) {
                std::env::set_var(name, value);
            }
        }
    }
    attach_job_id(run_batch_job(&argv, inline, commands, dedup_scenes, job_id, job.get("digest")), job_id)
}

enum BatchMode<'a> {
    Standard,
    InlineScene(Option<u64>, Option<&'a Digested>),
    SessionCommands(&'a [Json], bool, Option<super::session::SceneDigests<'a>>),
}

/// An inline scene job that asks for the golden check's digest of its scene (`"digest": {...}`,
/// golden.rs): the checker's normalization, whether it wants the scene sent all the same (`"scene":
/// true`, its check of these digests against its own), the text the digest is of (`"text": true`, to
/// show where the two differ) or the scene kept for it to ask for once it has seen the digest (`"keep":
/// true`, a threaded runner's: batch.rs), and what the job's answer gains.
struct Digested {
    normalizer: Result<super::golden::Normalizer, String>,
    scene: bool,
    text: bool,
    keep: bool,
    answer: std::cell::RefCell<Map<String, Json>>,
}

impl Digested {
    fn of(config: &Json) -> Digested {
        let asks = |key: &str| config[key].as_bool().unwrap_or(false);
        Digested { normalizer: super::golden::Normalizer::from_job(config), scene: asks("scene"), text: asks("text"), keep: asks("keep"), answer: Default::default() }
    }

    /// Keeps the scene of a job answered with its digest alone for the checker to ask for (`"kept":
    /// true` in the answer), where the job runs in a runner that can (batch.rs `keep_scene`)
    fn keep(&self, scene: &mut Json) {
        if self.keep && super::batch::keep_scene(scene) {
            self.answer.borrow_mut().insert("kept".into(), Json::Bool(true));
        }
    }

    /// Notes the scene's digest for the job's answer (`"digest"`, with `"missingFontAssets"` when the
    /// scene reports any: the checker fetches them and says so in its verdict), or why there is none
    /// (`"undigested"`). Whether the scene itself is to be sent: when asked for, or without a digest.
    fn note(&self, scene: &Json) -> bool {
        let digest = self.normalizer.as_ref().map_err(String::clone).and_then(|normalizer| normalizer.scene_digest(scene));
        let mut answer = self.answer.borrow_mut();
        match digest {
            Ok(digest) => {
                answer.insert("digest".into(), Json::String(digest));
                if let Some(text) = self.normalizer.as_ref().ok().filter(|_| self.text).and_then(|normalizer| normalizer.scene_text(scene).ok()) {
                    answer.insert("canonical".into(), Json::String(text));
                }
                if let Some(missing) = scene.pointer("/diagnostics/missingFontAssets").filter(|missing| missing.as_array().is_some_and(|list| !list.is_empty())) {
                    answer.insert("missingFontAssets".into(), missing.clone());
                }
                self.scene
            }
            Err(why) => {
                answer.insert("undigested".into(), Json::String(why));
                true
            }
        }
    }
}

struct CaptureGuard(bool);

impl CaptureGuard {
    fn start() -> Self {
        super::output::capture();
        Self(true)
    }

    fn finish(mut self) -> String {
        self.0 = false;
        super::output::take_captured()
    }
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        if self.0 {
            let _ = super::output::take_captured();
        }
    }
}

/// The structured result is identical for checkout jobs, warm release jobs and child jobs.
pub(super) fn run_batch_job(argv: &[String], inline: bool, commands: Option<&[Json]>, dedup_scenes: bool, job_id: Option<u64>, digest: Option<&Json>) -> Json {
    let args = match parse(argv) {
        Ok(args) if !args.session || commands.is_some() => args,
        Ok(_) => return json!({"code": 2, "error": "live sessions are not batched"}),
        Err(error) => {
            eprintln!("r-interface engine: {error}");
            return json!({"code": 2, "error": error});
        }
    };
    if args.session {
        let cmds = commands.expect("checked above");
        // A session that asks for the golden check's digests of its scenes (`"digest": {...}`, session.rs
        // `SceneDigests`; `"scene": true` for the scenes as well). With a normalization this cannot give
        // (golden.rs), its scenes go out as they would have and the checker digests them.
        let normalizer = digest.filter(|config| config.is_object()).and_then(|config| super::golden::Normalizer::from_job(config).ok());
        let digests = normalizer.as_ref().map(|normalizer| super::session::SceneDigests { normalizer, scenes: digest.is_some_and(|config| config["scene"].as_bool().unwrap_or(false)) });
        let capture = CaptureGuard::start();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_with_mode(args, true, BatchMode::SessionCommands(cmds, dedup_scenes, digests))
        }));
        let captured = capture.finish();
        return match outcome {
            Ok(Ok(code)) => json!({"code": code, "stderr": captured}),
            Ok(Err(error)) => {
                eprintln!("r-interface engine: {error}");
                json!({"code": 1, "error": error, "stderr": captured})
            }
            Err(_) => json!({"code": 101, "error": "the run panicked", "stderr": captured}),
        };
    }
    let digested = digest.filter(|config| inline && config.is_object()).map(Digested::of);
    let mode = if inline { BatchMode::InlineScene(job_id, digested.as_ref()) } else { BatchMode::Standard };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_with_mode(args, true, mode))) {
        Ok(Ok(code)) => {
            let mut answer = digested.map(|digested| digested.answer.into_inner()).unwrap_or_default();
            answer.insert("code".into(), Json::from(code));
            Json::Object(answer)
        }
        Ok(Err(error)) => {
            eprintln!("r-interface engine: {error}");
            json!({"code": 1, "error": error})
        }
        Err(_) => json!({"code": 101, "error": "the run panicked"}),
    }
}

/// The `R_INTERFACE_*` variables a job asks for; other names in its `env` are ignored.
pub(super) fn job_variables(job: &Json) -> RInterfaceVariables {
    let requested = job["env"].as_object().into_iter().flatten();
    requested
        .filter(|(name, _)| name.starts_with("R_INTERFACE_"))
        .filter_map(|(name, value)| Some((name.into(), value.as_str()?.into())))
        .collect()
}

/// A release job whose variables differ from this process's runs in a child that starts with
/// exactly those variables, so this process's environment never changes.
fn batch_job_process(variables: &RInterfaceVariables, argv: &[String]) -> Json {
    // Answer bad arguments from here, as the in-process path does, without starting a child
    match parse(argv) {
        Ok(args) if args.session => return json!({"code": 2, "error": "live sessions are not batched"}),
        Err(error) => return json!({"code": 2, "error": error}),
        Ok(_) => {}
    }
    match run_job_process(variables, argv) {
        Ok(answer) => answer,
        Err(error) => json!({"code": 1, "error": error.to_string()}),
    }
}

/// Runs the job in a child and returns its answer.
fn run_job_process(variables: &RInterfaceVariables, argv: &[String]) -> std::io::Result<Json> {
    let mut child = spawn_job_child(variables, argv)?;
    // The child ends itself when this pipe closes (see `batch_job_child`), so keep it open until
    // the child has answered. `Child::wait` would close it first.
    let _stdin_held_open = child.stdin.take();
    let answer = read_job_answer(&mut child);
    if answer.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    answer
}

/// Starts `r-interface engine-batch-job <arguments>` with the job's variables and no other `R_INTERFACE_*`
/// variable of this runner. The child finds its state directory and repo itself, as any release
/// process does (`paths::initialize`).
fn spawn_job_child(variables: &RInterfaceVariables, argv: &[String]) -> std::io::Result<std::process::Child> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(std::env::current_exe()?);
    command.arg(BATCH_JOB_COMMAND).args(argv).stdin(Stdio::piped()).stdout(Stdio::piped());
    for name in crate::paths::r_interface_variables().into_keys() {
        command.env_remove(name);
    }
    command.envs(variables);
    // It downloads: the API key this process took out of its environment at startup goes with it
    #[cfg(feature = "native")]
    crate::download::with_api_key(&mut command);
    let child = command.spawn()?;
    #[cfg(feature = "native")]
    crate::process::attach_child(&child);
    Ok(child)
}

/// Waits for the child and returns its answer line. Whatever else it printed goes on to this
/// process's stdout, as the run's own output would in a batch of one process.
fn read_job_answer(child: &mut std::process::Child) -> std::io::Result<Json> {
    use std::io::{BufRead, BufReader};
    let output = child.stdout.take().expect("piped stdout");
    let mut answer = None;
    for line in BufReader::new(output).lines() {
        let line = line?;
        match line.strip_prefix(BATCH_ANSWER) {
            Some(text) => answer = Some(serde_json::from_str::<Json>(text)?),
            None => println!("{line}"),
        }
    }
    let status = child.wait()?;
    // A child that ended without an answer failed, even with exit code 0; a killed one has no code
    let code = status.code().filter(|code| *code != 0).unwrap_or(1);
    Ok(answer.unwrap_or_else(|| json!({"code": code, "error": "batch child exited without a result"})))
}

/// `r-interface engine-batch-job <engine arguments>`: one job of a release batch runner, run here
/// as a process of its own. It answers on stdout as [`batch`] does and exits with the job's code.
fn batch_job_child(argv: &[String]) -> i32 {
    // The runner holds the write end of our stdin and never writes to it, so stdin reaches its end
    // only when the runner exits or is killed. A job that never yields (busy in virtual time, say)
    // cannot be cancelled from inside, so this thread ends the process instead.
    std::thread::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        std::process::exit(1);
    });
    let answer = run_batch_job(argv, false, None, false, None, None);
    println!("{BATCH_ANSWER}{answer}");
    answer["code"].as_i64().unwrap_or(1) as i32
}

/// One render (or live session): returns the process exit code.
pub fn run(args: Args) -> Result<i32, String> {
    run_with_mode(args, false, BatchMode::Standard)
}

/// [`run`], tearing the engine down after it when `free` (a batch's next run follows in this
/// process; a process of its own just exits)
fn run_with_mode(args: Args, free: bool, mode: BatchMode<'_>) -> Result<i32, String> {
    let _memory = crate::memtrace::scope(crate::memtrace::Tag::Script);
    let started = Instant::now();
    // A bad --actions list stops the run before anything is loaded (input/actions.rs names the action)
    if let Some(spec) = &args.actions {
        story::read_actions(spec)?;
    }
    let prepared = prepare(&args)?;
    let spec = project_spec(&args, &prepared)?;
    let server = loopback_server(&args, &prepared, &spec)?;
    let engine = story_engine(&prepared, &server)?;
    // R_INTERFACE_LUAU_PROFILE=<file>: folded Luau stacks (startup, then frames after the first reply)
    let _profile = crate::luau_profile::begin();
    let lua = Lua::new();
    // (a threaded batch job's time limit stops this VM: batch.rs)
    let watched = super::batch::watch_vm(&lua);
    interpret(&lua, &engine);
    crate::luau_profile::install(&lua);
    let result = (|| {
        let project = mount_story_project(&lua, &engine, &args, &spec, started, server)?;
        if args.test_hooks {
            install_test_hooks(&lua, &engine).map_err(|e| e.to_string())?;
        }
        render(&lua, &engine, &args, project, prepared.target, started, mode)
    })();
    drop(watched);
    // Scripts may hold references into the engine; the VM goes first
    drop(lua);
    if free {
        engine.teardown();
    }
    result
}

/// `--test-hooks 1`: a global `rInterface` table for engine-oracle test scripts (tools/tests/*.luau run as
/// fixtures by their .mjs drivers): `rInterface.processId` (release builds only: this process's id, which shows
/// whether a batch job ran in the runner or in a child), `rInterface.layout()` (a layout pass),
/// `rInterface.scene(roots, presentation)`
/// (the scene a fresh retained export cache builds, as Scene.Build with a new cache: clipped-node
/// culling, or presentation fields when `presentation`), `rInterface.id(instance)` (the node id),
/// `rInterface.flush()` (deferred events), `rInterface.input.dispatch(event)` / `snapshot()` /
/// `applyPresentation(packet, phase)` / `enablePresentation(on)`, and `rInterface.emit(prefix, value)`
/// (prints `<prefix> <json>` on stdout).
fn install_test_hooks(lua: &Lua, engine: &Rc<Engine>) -> LuaResult<()> {
    use super::{input, layout, scheduler};
    let shared = engine.lua.borrow().shared_globals().ok_or_else(|| LuaError::runtime("engine not started"))?;
    let r_interface = lua.create_table()?;
    let e = engine.clone();
    if crate::paths::is_standalone() {
        r_interface.set("processId", std::process::id())?;
    }
    r_interface.set("layout", lua.create_function(move |_, ()| {
        layout::update_all(&e);
        Ok(())
    })?)?;
    let e = engine.clone();
    r_interface.set("scene", lua.create_function(move |lua, (roots, presentation): (LuaTable, Option<bool>)| {
        let roots: Vec<_> = roots.sequence_values::<LuaValue>().filter_map(|v| v.ok()).filter_map(|v| super::lua::instance_id(&v)).collect();
        let mut cache = export::retained::Retained::new(&e);
        cache.set_presentation(presentation.unwrap_or(false));
        let update = cache.build(&e, &roots);
        let mut scene = Map::new();
        scene.insert("version".into(), Json::from(1));
        scene.insert("viewport".into(), export::viewport_json(&e));
        scene.insert("nodes".into(), Json::Array(update.nodes));
        scene.insert("layers".into(), update.layers.unwrap_or_else(|| Json::Array(Vec::new())));
        scene.insert("fonts".into(), update.fonts.unwrap_or_else(|| Json::Array(Vec::new())));
        scene.insert("images".into(), Json::Array(update.images.into_iter().map(Json::String).collect()));
        lua.to_value(&Json::Object(scene))
    })?)?;
    let e = engine.clone();
    r_interface.set("id", lua.create_function(move |_, value: LuaValue| {
        let id = super::lua::instance_id(&value).ok_or_else(|| LuaError::runtime("rInterface.id: not an Instance"))?;
        Ok(e.state.borrow().dom.at(id).serial)
    })?)?;
    let e = engine.clone();
    r_interface.set("flush", lua.create_function(move |lua, ()| scheduler::flush_deferred(lua, &e))?)?;
    let hooks = lua.create_table()?;
    let e = engine.clone();
    hooks.set("dispatch", lua.create_function(move |lua, event: LuaValue| {
        let event: Json = lua.from_value(event)?;
        match input::get(&e) {
            Some(handler) => handler.dispatch(lua, &e, &event),
            None => Ok(()),
        }
    })?)?;
    let e = engine.clone();
    hooks.set("snapshot", lua.create_function(move |lua, ()| {
        let snapshot = input::get(&e).and_then(|handler| handler.presentation_snapshot(lua, &e));
        match snapshot {
            Some(snapshot) => lua.to_value(&snapshot),
            None => Ok(LuaValue::Nil),
        }
    })?)?;
    let e = engine.clone();
    hooks.set("applyPresentation", lua.create_function(move |lua, (packet, phase): (LuaValue, String)| {
        let packet: Json = lua.from_value(packet)?;
        match input::get(&e) {
            Some(handler) => handler.apply_presentation(lua, &e, &packet, &phase),
            None => Ok(false),
        }
    })?)?;
    let e = engine.clone();
    hooks.set("enablePresentation", lua.create_function(move |_, enabled: bool| {
        if let Some(handler) = input::get(&e) {
            handler.enable_presentation(&e, enabled);
        }
        Ok(())
    })?)?;
    r_interface.set("input", hooks)?;
    r_interface.set("emit", lua.create_function(|lua, (prefix, value): (String, LuaValue)| {
        let value: Json = lua.from_value(value)?;
        println!("{prefix} {}", serde_json::to_string(&value).map_err(LuaError::external)?);
        Ok(())
    })?)?;
    shared.raw_set("rInterface", r_interface)
}

/// GuiService's top inset in a play run unless `--topbar-inset` or the client profile gives one: the height of a client's
/// top bar (GetGuiInset (0, 58) on a 0.747 client running its core scripts, desktop and touch, every device scale)
pub const TOPBAR_HEIGHT: f64 = 58.0;

/// main.luau's option handling: engine options, roots, snapshots and target size of `args` (the
/// emulator's launch::prepare, with the story's --margin around the viewport and this checkout as the
/// default repo).
pub fn prepare(args: &Args) -> Result<Prepared, String> {
    let mut engine = args.engine.clone();
    // A Rojo project (`--rojo`, as rojo.rs resolve_arguments leaves it): its tree's mounts, which carry what the project
    // files' globIgnorePaths leave out, go before the command line's `--mount`s, beside the roots it names (none unless
    // given): the engine's own `--rojo` would also make the project's folder the place's root
    if let Some(file) = engine.rojo.take() {
        let tree = crate::rojo::tree_with(std::path::Path::new(&file), engine.rojo_at.take().as_deref(), &mut Vec::new(), &mut |path| Ok(path))?;
        engine.mounts = tree.mounts.into_iter().chain(std::mem::take(&mut engine.mounts)).collect();
    }
    // (`--glyph-scale`: the engine lays out at the glyph scale; the picture keeps `--scale`, `draw_scale`)
    if let Some(glyph_scale) = args.glyph_scale {
        engine.scale = Some(glyph_scale);
    }
    let (width, height) = engine.viewport.unwrap_or((1920.0, 1080.0));
    engine.viewport = Some((width + 2.0 * args.margin, height + 2.0 * args.margin));
    #[cfg(feature = "native")]
    select_project(args, &mut engine)?;
    // A threaded batch job's R_INTERFACE_ROTATION_CLIPPING and R_INTERFACE_VERBOSE stand in for the flags as the process's do
    // (launch::prepare reads those of any other run from the environment: env.rs)
    if engine.rotation_clipping.is_none() {
        engine.rotation_clipping = super::env::given("R_INTERFACE_ROTATION_CLIPPING");
    }
    let verbose = super::env::given("R_INTERFACE_VERBOSE").as_deref() == Some("1");
    // A threaded batch job's player (R_INTERFACE_PLAYER, R_INTERFACE_PLAYER_ID, R_INTERFACE_PLAYER_DISPLAY) is the profile layer the engine
    // makes of the process's variables, put where that one lies: under every layer of the command line (env.rs)
    let unlayered = super::env::player_layer(engine.player.is_some()).map(|layer| {
        let unlayered = engine.clone();
        engine.client_profiles.insert(0, layer);
        unlayered
    });
    let prepared = launch::prepare(&engine, &super::default_repo())?;
    let mut options = prepared.options;
    options.verbose |= verbose;
    options.clock_tape = args.clock_tape.clone();
    // What the engine tells apart of a variable and a command line's layer is as without the layer: the profile's
    // sources (a variable is none), and whether the command line names the player (it gives an edit run one)
    if let Some((profile, names_player)) = unlayered.and_then(|engine| launch::client_profile(&engine, &[]).ok()) {
        options.profile.sources = profile.sources;
        if options.run_context == super::RunContext::Edit {
            options.local_player = names_player;
        }
    }
    if let Some(inset) = args.topbar_inset {
        options.profile.device.topbar_inset = Some(inset);
    }
    // (a playing client shows Roblox's top bar: GuiService's inset is its height unless an option or the client profile
    // says otherwise; chrome.rs draws the bar)
    if options.profile.device.topbar_inset.is_none() && !options.edit_mode() && !options.server() {
        options.profile.device.topbar_inset = Some(TOPBAR_HEIGHT);
    }
    // (`r-interface play` is a player's session: Roblox's default player scripts, the PlayerModule's camera and controls and a
    // character's Animate, come with it as with r-engine's own play session, read from the Studio install, unless the client
    // profile's `playerScripts` says not; a host's loopback otherwise gets them only when asked, so stories keep theirs)
    if args.play && options.profile.player_scripts.is_none() {
        options.profile.player_scripts = Some(true);
    }
    // A session of several clients (a --client-profile roster, roster.rs): the same inset rules on every other client, and the
    // story's target sized for the first client's own viewport (its roster entry may give one), less the margin
    let mut target = (width, height);
    if !options.roster.is_empty() {
        let play = !options.edit_mode() && !options.server();
        for profile in &mut options.roster {
            if let Some(inset) = args.topbar_inset {
                profile.device.topbar_inset = Some(inset);
            }
            if profile.device.topbar_inset.is_none() && play {
                profile.device.topbar_inset = Some(TOPBAR_HEIGHT);
            }
        }
        let (viewport_width, viewport_height) = options.profile.device.viewport();
        target = ((viewport_width - 2.0 * args.margin).max(0.0), (viewport_height - 2.0 * args.margin).max(0.0));
    }
    Ok(Prepared { options, roots: prepared.roots, snapshot_dir: prepared.snapshot_dir, target, mounts: prepared.mounts })
}

/// The device scale a run of `args` draws its picture at when it lays out at another (`--glyph-scale`): `--scale`
pub fn draw_scale(args: &Args) -> Option<f64> {
    args.glyph_scale.map(|_| args.engine.scale.filter(|scale| *scale != 0.0 && !scale.is_nan()).unwrap_or(1.5))
}

/// The story source of `args`
fn source_of(args: &Args) -> Option<story::Source> {
    if let Some(story) = &args.story {
        Some(story::Source { kind: story::SourceKind::Story, path: absolute(story) })
    } else if let Some(module) = &args.module {
        Some(story::Source { kind: story::SourceKind::Module, path: absolute(module) })
    } else if let Some(fixture) = &args.fixture {
        Some(story::Source { kind: story::SourceKind::Fixture, path: absolute(fixture) })
    } else {
        args.model.as_ref().map(|model| story::Source { kind: story::SourceKind::Model, path: absolute(model) })
    }
}

/// The moment a run captures for `--time`: the engine frame nearest the requested time (its frames are
/// 1/60 s apart). A frame is never shortened ([`super::scheduler::run_until`] runs whole frames until
/// it reaches its time), so `--time 0.0167` (1/60 to four places, a hair past frame 1) ran to frame 2
/// before, and every third frame of a 1/60 s series written to a few decimals matched its neighbour. A
/// recorded Studio clock (`r-interface compare`) keeps its own frames.
pub fn capture_time(engine: &Engine, requested: f64) -> f64 {
    let state = engine.state.borrow();
    let frame = state.sched.frame_duration;
    if state.sched.has_recorded_clock() || frame.is_nan() || frame <= 0.0 || !requested.is_finite() || requested <= 0.0 {
        return requested;
    }
    (requested / frame).round() * frame
}

/// The story of `args` mounted (its --controls applied first, --load models placed), no time run yet
fn mount_story(
    lua: &Lua,
    engine: &Rc<Engine>,
    project: &story::Project,
    args: &Args,
    source: Option<&story::Source>,
    target: (f64, f64),
) -> Result<story::Story, String> {
    // (every run mounts here, a kept or preloaded VM's too: the draw scale is the run's own)
    super::GuiEngine::gui(&**engine).draw_scale.set(draw_scale(args));
    // --controls (inline JSON or a JSON file): applied to the story's control sources before it mounts
    let controls = match &args.controls {
        Some(spec) => {
            let text = if spec.trim_start().starts_with('{') {
                spec.clone()
            } else {
                std::fs::read_to_string(spec).map_err(|e| format!("{spec}: {e}"))?
            };
            Some(super::lune_json::decode(&text).map_err(|e| format!("--controls: {e}"))?)
        }
        None => None,
    };
    story::load_models(engine, &args.loads)?;
    let mut mounted = story::mount(lua, engine, project, source, args.margin, target, controls.as_ref())?;
    story::add_plugin_widgets(project, &mut mounted);
    Ok(mounted)
}

/// main.luau after the project mount: the story (with --controls), virtual time to --time (or the
/// --actions timeline), pending mounts, the R_INTERFACE_ORDER replay. Returns the story and the run time.
fn mount_and_run(
    lua: &Lua,
    engine: &Rc<Engine>,
    project: &story::Project,
    args: &Args,
    source: Option<&story::Source>,
    target: (f64, f64),
) -> Result<(story::Story, Instant), String> {
    let lua_error = |error: LuaError| error.to_string();
    let mut mounted = mount_story(lua, engine, project, args, source, target)?;
    // (a profile's phase from here: the frames, apart from the mount, as `r-engine run` marks them)
    crate::luau_profile::mark_frames();

    let run_time = capture_time(engine, args.time.unwrap_or(1.0));
    let exec_start = Instant::now();
    // Renderer-side phases (frame loop, layout, export) must not take the whole run down
    let frame_loop = match (&project.roster, &args.actions) {
        // (a session of several clients: one timeline by the server's clock from the join, each action to its client)
        (Some(session), Some(spec)) => story::read_actions(spec).map_err(LuaError::runtime).and_then(|actions| session.run(lua, engine, actions, run_time)),
        (Some(session), None) => session.run_until(lua, engine, run_time),
        (None, Some(spec)) => story::load_actions(lua, spec)
            .map_err(LuaError::runtime)
            .and_then(|actions| story::run_timeline(lua, engine, &actions, run_time, &mut story::input_dispatch)),
        (None, None) => super::scheduler::run_until(lua, engine, run_time),
    };
    mounted.protected(engine, "frame loop", frame_loop);
    mounted.settle(lua, engine).map_err(lua_error)?;
    // Widgets a plugin creates while it runs (after a yield) are exported too
    story::add_plugin_widgets(project, &mut mounted);
    story::apply_order(lua, engine, &mut mounted);
    // (a session of several clients: a harness entry that failed on any side, after a yield too, fails the run, as does a captured
    // client that has left)
    if let Some(failure) = project.roster.as_ref().map(|session| session.finish(lua, engine)).transpose()?.flatten() {
        mounted.status = "error".into();
        mounted.failure.get_or_insert(failure);
    }
    // (after the order replay, which finds the story target in the first root; a session finds the layers again each
    // frame that changed: session.rs)
    if args.all_layers {
        mounted.layers = Some(mounted.roots.clone());
        mounted.find_layers(engine);
    }
    Ok((mounted, exec_start))
}

/// A live session hosted in process (the native app): the engine with its
/// project mounted (a standby can wait for its story here), then the story's [`Session`], whose
/// replies are serde_json values for SceneStore::apply_owned (changed nodes as patches).
/// Drop order: the session and project (Lua references), the VM, then the engine's own cycles
/// ([`Engine::teardown`]).
pub struct Host {
    session: Option<super::session::Session>,
    project: Option<story::Project>,
    pub engine: Rc<Engine>,
    target: (f64, f64),
    background: [f64; 3],
    transparent: bool,
    pub lua: std::mem::ManuallyDrop<Lua>,
}

impl Drop for Host {
    fn drop(&mut self) {
        drop(self.session.take());
        drop(self.project.take());
        // SAFETY: the field is never used again (this is the Host's drop)
        unsafe { std::mem::ManuallyDrop::drop(&mut self.lua) };
        self.engine.teardown();
    }
}

impl Host {
    /// Engine.Start and the project mount of `args` (no story yet).
    pub fn start(args: &Args) -> Result<Host, String> {
        Host::start_with(args, None)
    }

    /// [`Host::start`], `setup` called with a loopback pair's server (its VM and engine) once it is linked, before its scripts
    /// start: a play run's request handler goes in there (play/teleport.rs)
    pub fn start_with(args: &Args, setup: Option<&ServerSetup<'_>>) -> Result<Host, String> {
        Host::start_with_prefetch(args, setup, None)
    }

    /// [`Host::start_with`], also attaching a module [`super::lua::modules::Prefetch`] handle to the server and client
    /// engines so cold boot reads and compiles overlap startup across background threads.
    pub fn start_with_prefetch(args: &Args, setup: Option<&ServerSetup<'_>>, prefetch: Option<std::sync::Arc<super::lua::modules::Prefetch>>) -> Result<Host, String> {
        let _memory = crate::memtrace::scope(crate::memtrace::Tag::Project);
        let started = Instant::now();
        let prepared = prepare(args)?;
        let spec = project_spec(args, &prepared)?;
        let server = loopback_server_with_prefetch(args, &prepared, &spec, prefetch.clone())?;
        let engine = story_engine(&prepared, &server)?;
        if let Some(prefetch) = prefetch {
            super::lua::modules::use_prefetch(&engine, prefetch);
        }
        // (a play run's client loads what a client loads, as the server above)
        if args.play && !args.offline {
            super::animation::enable(&engine, super::animation::Loading { directories: Vec::new(), download: true });
        }
        let lua = Lua::new();
        interpret(&lua, &engine);
        // (a played place's script functions compile to native code once they are hot, counting the work clock's counts as
        // the interpreter does, so os.clock and every result stay the same: the emulator's modules::jit_scripts;
        // R_ENGINE_DISABLE_WORK_JIT=1 keeps them interpreted)
        if args.play {
            super::lua::modules::jit_scripts(&engine);
        }
        let project = mount_story_project_with(&lua, &engine, args, &spec, started, server, setup)?;
        Ok(Host {
            session: None,
            project: Some(project),
            engine,
            target: prepared.target,
            background: args.background.unwrap_or([0.18, 0.18, 0.18]),
            transparent: args.transparent,
            lua: std::mem::ManuallyDrop::new(lua),
        })
    }

    /// Mounts the story of `args` (--story / --time / --controls; the engine options must be the
    /// ones the host started with) and opens its session; returns the ready reply.
    pub fn mount(&mut self, args: &Args) -> Result<Json, String> {
        let project = self.project.take().ok_or("the host already mounted a story")?;
        if project.roster.is_some() {
            return Err(ROSTER_ONE_MOMENT.into());
        }
        let source = source_of(args);
        let (mounted, exec_start) = mount_and_run(&self.lua, &self.engine, &project, args, source.as_ref(), self.target)?;
        let mut session = super::session::Session::new(&self.engine, project, mounted, self.background, true);
        session.transparent = self.transparent;
        session.sky = args.sky;
        session.keep_output = true;
        session.run_time = exec_start.elapsed().as_secs_f64();
        let ready = session.ready(&self.lua).map_err(|e| e.to_string())?;
        self.session = Some(session);
        Ok(ready)
    }

    /// The project's storybooks and the one that holds each of `stories` ([`story::storybook_index`]), before a story is
    /// mounted: the desktop storybook's story list
    pub fn storybooks(&self, stories: &[std::path::PathBuf]) -> Result<story::StorybookIndex, String> {
        let project = self.project.as_ref().ok_or("the host already mounted a story")?;
        story::storybook_index(&self.lua, &self.engine, project, stories)
    }

    /// A frame read as fields ([`super::session::Session::frame_typed`]): `r-interface play`'s window. An error without a
    /// mounted story.
    pub fn frame_typed(&mut self, dt: f64, cadence: Option<&str>, server: Option<f64>, events: &[Json], presentation: Option<&Json>) -> Result<super::session::TypedFrame, String> {
        let lua = &self.lua;
        match self.session.as_mut() {
            Some(session) => session.frame_typed(lua, dt, cadence, server, events, presentation),
            None => Err("no mounted story".into()),
        }
    }

    /// Advances the simulation by one frame without exporting a GUI scene reply ([`super::session::Session::step_no_export`]).
    pub fn step_no_export(&mut self, dt: f64, cadence: Option<&str>, server: Option<f64>, events: &[Json], presentation: Option<&Json>) -> Result<u32, String> {
        let lua = &self.lua;
        match self.session.as_mut() {
            Some(session) => session.step_no_export(lua, dt, cadence, server, events, presentation),
            None => Err("no mounted story".into()),
        }
    }

    /// Exports the accumulated GUI scene delta without advancing the simulation ([`super::session::Session::capture`]).
    pub fn capture_gui(&mut self, frames: u32) -> Result<Json, String> {
        let lua = &self.lua;
        match self.session.as_mut() {
            Some(session) => {
                session.mark_dirty();
                Ok(session.capture(lua, frames))
            }
            None => Err("no mounted story".into()),
        }
    }

    /// One session command (None for "quit").
    pub fn handle(&mut self, command: &Json) -> Option<Json> {
        let lua = &self.lua;
        match self.session.as_mut() {
            Some(session) => session.handle(lua, command),
            None => Some(json!({ "type": "error", "message": "no mounted story" })),
        }
    }
}

fn render(
    lua: &Lua,
    engine: &Rc<Engine>,
    args: &Args,
    project: story::Project,
    target: (f64, f64),
    started: Instant,
    mode: BatchMode<'_>,
) -> Result<i32, String> {
    if args.session {
        let source = source_of(args);
        let (mounted, exec_start) = mount_and_run(lua, engine, &project, args, source.as_ref(), target)?;
        let background = args.background.unwrap_or([0.18, 0.18, 0.18]);
        // Live preview: keep running and answer frame / control / scene commands (session.rs)
        let mut session = super::session::Session::new(engine, project, mounted, background, false);
        session.transparent = args.transparent;
        session.sky = args.sky;
        session.run_time = exec_start.elapsed().as_secs_f64();
        crate::luau_profile::mark_frames();
        match mode {
            BatchMode::SessionCommands(commands, dedup_scenes, digests) => super::session::run_commands(lua, &mut session, commands, dedup_scenes, digests, super::batch::session_tag())?,
            _ => super::session::run_stdio(lua, &mut session)?,
        }
        return Ok(0);
    }
    // (a job answered with its scene's digest writes the scene's text only if it is sent after all,
    // or if `--out` was also requested)
    let digested = match mode {
        BatchMode::InlineScene(_, digested) => digested,
        _ => None,
    };
    let need_text = digested.is_none() || args.dump_scene.is_some();
    let mut output = run_scene(lua, engine, args, &project, target, need_text)?;
    if let BatchMode::InlineScene(job_id, _) = mode {
        if args.dependencies.is_some() || args.dump_scene.is_some() {
            output.save(args)?;
        }
        if let Some(digested) = digested.filter(|digested| !digested.note(&output.scene)) {
            digested.keep(&mut output.scene);
            return Ok(0);
        }
        if digested.is_some() && output.text.is_empty() {
            output.text = serde_json::to_string(&output.scene).map_err(|e| e.to_string())?;
        }
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        match job_id {
            Some(id) => writeln!(out, "{BATCH_SCENE}{id} {}", output.text).map_err(|e| e.to_string())?,
            None => writeln!(out, "{BATCH_SCENE}{}", output.text).map_err(|e| e.to_string())?,
        }
        out.flush().map_err(|e| e.to_string())?;
    } else {
        output.write(args, started)?;
    }
    Ok(0)
}

/// The scene of a one-shot run, as `--out` writes it: sorted keys, empty arrays as objects (the Luau
/// runtime's encoder), plus what the run reports.
pub struct SceneOutput {
    /// The scene JSON as written (sorted keys, `[]` as `{}`)
    pub text: String,
    /// The same scene as a value
    pub scene: Json,
    pub status: String,
    pub nodes: usize,
    /// Output lines (print / warn / error) of the run
    pub lines: usize,
    /// The source files the run required (`--dependencies`)
    pub dependencies: Vec<String>,
    /// The engine frames the run stepped, the virtual seconds they took and the frame rate (a profile's run)
    pub frames: u64,
    pub seconds: f64,
    pub fps: f64,
}

impl SceneOutput {
    /// Writes `--dependencies` and `--out` (else prints the scene) with the CLI's status line.
    pub fn write(&self, args: &Args, started: Instant) -> Result<(), String> {
        self.save(args)?;
        match &args.dump_scene {
            Some(path) => eprintln!("r-interface: {}; {} nodes; {} output lines; {}s -> {path}", self.status, self.nodes, self.lines, started.elapsed().as_secs_f64()),
            None => println!("{}", self.text),
        }
        Ok(())
    }

    /// Writes `--dependencies` and `--out`, for a command that reports the run itself (`r-interface render`)
    pub fn save(&self, args: &Args) -> Result<(), String> {
        if let Some(path) = &args.dependencies {
            std::fs::write(path, serde_json::to_string(&json!({ "files": self.dependencies })).map_err(|e| e.to_string())?)
                .map_err(|e| format!("{path}: {e}"))?;
        }
        if let Some(path) = &args.dump_scene {
            let owned;
            let text = if self.text.is_empty() {
                owned = serde_json::to_string(&self.scene).map_err(|e| e.to_string())?;
                owned.as_str()
            } else {
                self.text.as_str()
            };
            std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
        }
        Ok(())
    }
}

/// A one-shot run in a VM of its own: the engine and the project of `args`, the story, virtual time,
/// layout and export (what `r-interface engine --out` does, without writing anything).
pub fn run_once(args: &Args) -> Result<SceneOutput, String> {
    if let Some(output) = try_run_static_model(args, true)? {
        return Ok(output);
    }
    run_once_with(args, |_| {})
}

/// Fast pure-Rust path for static `--model` renders in edit mode at `--time 0` with empty roots and
/// no scripts, mounts, snapshots, controls, actions, plugin, profile, or special engine hooks: builds the
/// DataModel, standard services, `RInterfaceStory`/`StoryTarget`, loads the `.rbxm`/`.rbxmx`, runs layout
/// and exports the scene without creating a Luau VM. Returns `Ok(None)` whenever any option requires
/// the full Luau VM path so callers fall back seamlessly.
pub fn try_run_static_model(args: &Args, need_text: bool) -> Result<Option<SceneOutput>, String> {
    try_run_static(args, need_text, None)
}

/// [`try_run_static_model`] of a model held in memory: `model` the bytes the `--model` file would hold (`args.model` then
/// only names it, in the scene's `source`), so nothing is read from disk for it. The same scene as the model's file gives.
pub fn try_run_static_model_bytes(args: &Args, model: &[u8], need_text: bool) -> Result<Option<SceneOutput>, String> {
    try_run_static(args, need_text, Some(model))
}

/// A model's instances made in `engine` from its bytes, as `project::load_model` makes a model file's (`name` the file's
/// name in its load notes).
fn load_model_bytes(engine: &Engine, name: &str, bytes: &[u8]) -> Result<Vec<super::InstanceId>, String> {
    let (mut dom, notes) = project::decode_model(bytes)?;
    for note in notes {
        engine.warn(format!("{name}: {note}"));
    }
    project::received::as_received(&mut dom);
    Ok(project::convert_model(engine, &dom, None))
}

fn try_run_static(args: &Args, need_text: bool, model: Option<&[u8]>) -> Result<Option<SceneOutput>, String> {
    if args.model.is_none()
        || args.story.is_some()
        || args.module.is_some()
        || args.fixture.is_some()
        || args.actions.is_some()
        || args.controls.is_some()
        || args.plugin.is_some()
        || args.all_layers
        || args.session
        || !args.loads.is_empty()
        || args.server_harness.is_some()
        || args.latency.is_some()
        || args.render_client.is_some()
        || args.time != Some(0.0)
        || !super::env::var("R_INTERFACE_ORDER").as_deref().unwrap_or("").is_empty()
        || std::env::var_os("R_INTERFACE_ENGINE_DUMP").is_some()
        || std::env::var_os("R_INTERFACE_LUAU_PROFILE").is_some()
        || std::env::var_os("R_INTERFACE_ENGINE_TIMINGS").is_some()
        // (`--profile` / R_ENGINE_PROFILE: the profile's files are read from the VM)
        || super::profiler::active()
    {
        return Ok(None);
    }
    let started = Instant::now();
    let prepared = prepare(args)?;
    let target = prepared.target;
    if !prepared.options.edit_mode()
        || !matches!(prepared.options.run_context, super::RunContext::Client | super::RunContext::Edit)
        || !prepared.mounts.is_empty()
        || !args.snapshots.is_empty()
        || prepared.snapshot_dir.is_some()
        || prepared.options.profile.game.streaming_target_radius.is_some()
        || (args.margin > 0.0 && (target.0.fract() != 0.0 || target.1.fract() != 0.0))
    {
        return Ok(None);
    }
    let empty_roots = prepared.roots.iter().all(|root| std::fs::read_dir(root).ok().and_then(|mut entries| entries.next()).is_none());
    if !empty_roots
        || project::project_setting(&prepared.roots, "clientGui").is_some()
        || project::project_setting(&prepared.roots, "use2022Materials").is_some()
        || project::project_setting(&prepared.roots, "modelAssets").is_some()
        || project::find_hierarchy_snapshot(&prepared.roots).is_some()
        || !project::data_roots(&prepared.roots).is_empty()
    {
        return Ok(None);
    }

    let engine = super::new_engine(prepared.options)?;
    let result = (|| -> Result<SceneOutput, String> {
        super::derived::install(&engine);
        super::services::install_gui_behaviors(&engine);
        for layer in engine.layers() {
            layer.install(&engine);
            engine.clear_member_cache();
        }

        let reflection = engine.reflection.clone();
        let class = |name: &str| reflection.class_id(name).ok_or_else(|| format!("missing class {name}"));
        let game = super::instance::create_named(&mut engine.state.borrow_mut(), &reflection, class("DataModel")?, &engine.options.place_name);
        engine.state.borrow_mut().collection.game = Some(game);
        let workspace = super::services::get_service(&engine, game, "Workspace").map_err(|_| "Workspace".to_string())?;
        {
            let hooks = engine.hooks.borrow();
            let mut state = engine.state.borrow_mut();
            let camera = super::instance::create_named(&mut state, &reflection, class("Camera")?, "Camera");
            super::instance::set_parent(&mut state, &reflection, &hooks, camera, Some(workspace)).map_err(|e| e.message)?;
            super::instance::raw_set_silent(&mut state, &reflection, workspace, super::K::CurrentCamera as super::NameId, super::Value::Instance(camera));
        }
        let players = super::services::get_service(&engine, game, "Players").map_err(|_| "Players".to_string())?;
        if engine.options.local_player {
            let hooks = engine.hooks.borrow();
            let mut state = engine.state.borrow_mut();
            let player = super::instance::create_named(&mut state, &reflection, class("Player")?, engine.options.profile.identity.name());
            for name in ["PlayerScripts", "Backpack"] {
                let child = super::instance::create_named(&mut state, &reflection, class(name)?, name);
                super::instance::set_parent(&mut state, &reflection, &hooks, child, Some(player)).map_err(|e| e.message)?;
            }
            super::instance::set_parent(&mut state, &reflection, &hooks, player, Some(players)).map_err(|e| e.message)?;
        }
        const START_SERVICES: &[&str] = &[
            "ReplicatedStorage",
            "ReplicatedFirst",
            "StarterGui",
            "StarterPlayer",
            "Lighting",
            "CoreGui",
            "RunService",
            "TweenService",
            "UserInputService",
            "GuiService",
            "TextService",
            "HttpService",
            "SoundService",
            "CollectionService",
        ];
        let mut container = None;
        for name in START_SERVICES {
            let service = super::services::get_service(&engine, game, name).map_err(|_| format!("service {name}"))?;
            if *name == "CoreGui" {
                container = Some(service);
            }
        }
        let container = container.ok_or_else(|| "CoreGui".to_string())?;
        let mount_time = started.elapsed().as_secs_f64();

        super::GuiEngine::gui(&*engine).draw_scale.set(draw_scale(args));
        let story_start = Instant::now();
        let set_prop = |id: super::InstanceId, prop: &str, value: super::Value| -> Result<(), String> {
            let name = reflection.name_id(prop).ok_or_else(|| format!("missing property {prop}"))?;
            let hooks = engine.hooks.borrow();
            let mut state = engine.state.borrow_mut();
            super::instance::raw_set(&mut state, &reflection, &hooks, id, name, value);
            Ok(())
        };
        let set_parent = |child: super::InstanceId, parent: Option<super::InstanceId>| -> Result<(), String> {
            let hooks = engine.hooks.borrow();
            let mut state = engine.state.borrow_mut();
            super::instance::set_parent(&mut state, &reflection, &hooks, child, parent).map_err(|e| e.message)
        };
        let gui_id = super::instance::create_named(&mut engine.state.borrow_mut(), &reflection, class("ScreenGui")?, "RInterfaceStory");
        set_prop(gui_id, "IgnoreGuiInset", super::Value::Bool(true))?;
        if let Some(sibling) = reflection.enum_item("ZIndexBehavior", "Sibling") {
            set_prop(gui_id, "ZIndexBehavior", super::Value::EnumItem(sibling))?;
        }
        set_prop(gui_id, "ResetOnSpawn", super::Value::Bool(false))?;

        let target_id = super::instance::create_named(&mut engine.state.borrow_mut(), &reflection, class("Frame")?, "StoryTarget");
        let target_size = if args.margin > 0.0 {
            rbx_dom_weak::types::UDim2::new(rbx_dom_weak::types::UDim::new(0.0, target.0 as i32), rbx_dom_weak::types::UDim::new(0.0, target.1 as i32))
        } else {
            rbx_dom_weak::types::UDim2::new(rbx_dom_weak::types::UDim::new(1.0, 0), rbx_dom_weak::types::UDim::new(1.0, 0))
        };
        let margin = args.margin as i32;
        set_prop(target_id, "Size", super::Value::UDim2(target_size))?;
        set_prop(
            target_id,
            "Position",
            super::Value::UDim2(rbx_dom_weak::types::UDim2::new(rbx_dom_weak::types::UDim::new(0.0, margin), rbx_dom_weak::types::UDim::new(0.0, margin))),
        )?;
        set_prop(target_id, "BackgroundTransparency", super::Value::Number(1.0))?;
        set_prop(target_id, "BorderSizePixel", super::Value::Number(0.0))?;
        set_parent(target_id, Some(gui_id))?;
        set_parent(gui_id, Some(container))?;

        let mut roots = vec![gui_id];
        engine.state.borrow_mut().sched.begin_mount();
        let source = source_of(args).expect("model checked above");
        let model_roots = match model {
            Some(bytes) => load_model_bytes(&engine, &source.path, bytes),
            None => project::load_model(&engine, std::path::Path::new(&source.path)),
        }
        .map_err(|e| format!("{}: {e}", source.path))?;
        let layer_collector = reflection.class_id("LayerCollector");
        let gui_object = reflection.class_id("GuiObject");
        let folder = reflection.class_id("Folder");
        for root in model_roots {
            let root_class = engine.state.borrow().dom.at(root).class;
            let info = reflection.class(root_class);
            if layer_collector.is_some_and(|c| info.is_a(c)) {
                let _ = set_parent(root, Some(container));
                roots.push(root);
            } else if gui_object.is_some_and(|c| info.is_a(c)) || Some(root_class) == folder {
                let _ = set_parent(root, Some(target_id));
            }
        }
        let story_time = story_start.elapsed().as_secs_f64();
        let exec_start = Instant::now();
        let sources = crate::hints::Sources::new(&prepared.roots, &prepared.mounts);
        scene_output_core(
            &engine,
            args,
            &roots,
            "ok",
            None,
            Some(&source),
            None,
            mount_time,
            story_time,
            started,
            None,
            None,
            None,
            &sources,
            exec_start,
            need_text,
        )
    })();
    engine.teardown();
    result.map(Some)
}

/// A one-shot run with the final layout-pass counters and live-DOM hidden-in-shown accounting (`r-interface cost`).
#[cfg(feature = "native")]
pub struct CostRunOutput {
    pub scene: SceneOutput,
    pub layout: super::layout::Stats,
    pub dom_hidden: crate::cost::DomHiddenSummary,
    pub device: String,
    pub waiting_in_loop: bool,
}

/// [`run_once`] for `r-interface cost`: also captures the deterministic full layout-pass counters and walks
/// the live DOM under enabled ScreenGuis to count `Visible = false` subtrees before teardown.
#[cfg(feature = "native")]
pub fn run_once_with_cost(args: &Args) -> Result<CostRunOutput, String> {
    let started = Instant::now();
    if let Some(spec) = &args.actions {
        story::read_actions(spec)?;
    }
    let prepared = prepare(args)?;
    let spec = project_spec(args, &prepared)?;
    let target = prepared.target;
    let server = loopback_server(args, &prepared, &spec)?;
    let engine = story_engine(&prepared, &server)?;
    let lua = Lua::new();
    interpret(&lua, &engine);
    let result = (|| {
        let project = mount_story_project(&lua, &engine, args, &spec, started, server)?;
        let source = source_of(args);
        let (mounted, exec_start) = mount_and_run(&lua, &engine, &project, args, source.as_ref(), target)?;
        let layout_before = super::layout::stats_snapshot(&engine);
        let scene = scene_output(&engine, args, &project, &mounted, source.as_ref(), exec_start, true)?;
        let layout = super::layout::stats_snapshot(&engine).delta_since(&layout_before);
        let dom_hidden = crate::cost::collect_dom_hidden(&engine, &mounted.roots);
        Ok(CostRunOutput {
            scene,
            layout,
            dom_hidden,
            device: engine.options.profile.device.kind().name().to_string(),
            waiting_in_loop: mounted.wait_in_loop,
        })
    })();
    drop(lua);
    engine.teardown();
    result
}

/// [`run_once`], with `ready` given the story's engine before anything mounts in it (a test gives it fonts of its own)
fn run_once_with(args: &Args, ready: impl FnOnce(&Engine)) -> Result<SceneOutput, String> {
    let started = Instant::now();
    if let Some(spec) = &args.actions {
        story::read_actions(spec)?;
    }
    let prepared = prepare(args)?;
    let spec = project_spec(args, &prepared)?;
    let target = prepared.target;
    let server = loopback_server(args, &prepared, &spec)?;
    let engine = story_engine(&prepared, &server)?;
    ready(&engine);
    let lua = Lua::new();
    interpret(&lua, &engine);
    let result = (|| {
        let project = mount_story_project(&lua, &engine, args, &spec, started, server)?;
        // A profile of the run (`r-interface render --profile`, the emulator's profiler) hooks the VM once the project
        // is mounted, as `r-engine record` does, and reads it after the last frame and the export; nothing without one
        super::luau_profile::install(&lua);
        run_scene(&lua, &engine, args, &project, target, true)
    })();
    super::profiler::collect(&lua);
    // The VM, then the engine's own cycles (a process may run many of these: the render service)
    drop(lua);
    engine.teardown();
    result
}

/// How every VM here runs Luau, whatever the host (a one-shot `engine` run, a batch job, `render`, the render
/// service, a sequence, the desktop app), as a playing client and the emulator's `record` run it: every chunk
/// interpreted, in a script environment that is safe as a client's is (a module's imports resolved when it
/// loads, builtins taken as fast calls), and the scripts' own Luau charged on the work clock as a client runs
/// it, a `--!native` module's instructions at native code's prices (the emulator's cost.rs). So `os.clock`
/// moves by the same work in every host, and code that budgets its work by it takes the same frames. Natively
/// compiled code runs unseen by the VM's work counters (the clock would miss it, a profile would read 0
/// instructions) in an unsafe environment; compiling every module cost a one-shot story more than it gained
/// (the golden corpus took 35 % less CPU interpreted). The engine's own Luau (the prelude, services) is not
/// charged either way and is interpreted too: compiling it at every VM start was most of a start. Before the
/// project mounts.
fn interpret(lua: &Lua, engine: &Engine) {
    super::lua::modules::interpret_all(lua, engine);
}

/// A session of several clients renders the moment its run reaches, in a VM of its own: not a live session or sequence
const ROSTER_ONE_MOMENT: &str = "a --client-profile roster of several clients renders one moment (r-interface engine, r-interface render), not a live session or a sequence";

/// A loopback run's server, started before its client, and the run's options as prepared: a roster's other clients start from
/// them (roster.rs)
struct Loopback {
    server: super::Emulator,
    options: Options,
}

/// `--run-context loopback`'s server (the emulator's "Loopback run context"): started before its client, the story's
/// engine, with the project mounted as a server run mounts it; none for any other run. `--server-harness` needs a
/// loopback run, and `--render-client` and the actions' `client` a loopback client (checked before anything boots).
fn loopback_server(args: &Args, prepared: &Prepared, spec: &story::ProjectSpec) -> Result<Option<Loopback>, String> {
    loopback_server_with_prefetch(args, prepared, spec, None)
}

fn loopback_server_with_prefetch(
    args: &Args,
    prepared: &Prepared,
    spec: &story::ProjectSpec,
    prefetch: Option<std::sync::Arc<super::lua::modules::Prefetch>>,
) -> Result<Option<Loopback>, String> {
    check_clients(args, Some(&prepared.options))?;
    if prepared.options.run_context != super::RunContext::Loopback {
        if args.server_harness.is_some() || args.latency.is_some() {
            return Err("--server-harness and --latency need --run-context loopback".into());
        }
        return Ok(None);
    }
    if args.session && !prepared.options.roster.is_empty() {
        return Err(ROSTER_ONE_MOMENT.into());
    }
    let core = super::mount::ProjectSpec {
        roots: spec.roots.clone(),
        snapshots: spec.snapshots.clone(),
        snapshot_dir: spec.snapshot_dir.clone(),
        mounts: spec.mounts.clone(),
        model_assets: spec.model_assets.clone(),
        ..Default::default()
    };
    // (a play run's server loads what a server loads: animations and the other assets the game asks for, downloaded as `r-engine
    // record`'s engines download them)
    let downloads = args.play && !args.offline;
    let server = super::loopback::start_server(&super::new_engine, &prepared.options, &core, &|engine| {
        if let Some(prefetch) = &prefetch {
            super::lua::modules::use_prefetch(engine, prefetch.clone());
        }
        if downloads {
            super::animation::enable(engine, super::animation::Loading { directories: Vec::new(), download: true });
        }
    })?;
    if args.play && args.server_harness.is_none() {
        answer_teleports_as_studio(&server)?;
    }
    Ok(Some(Loopback { server, options: prepared.options.clone() }))
}

/// What a play run's server answers its scripts' teleports with: Studio 0.747's errors for a session that reaches no web
/// (the emulator's `tools/parity` captures `teleport_requests` and `loopback/teleport_failed`). A teleport naming a reserved
/// server (by access code, or a new one) and `ReserveServer` fail to reach it; any other teleport is refused its
/// authorization. A play run has no other place to go, and with no answer the emulator lets a teleport through and the
/// player stays, so a game waits out its own timeout on its teleport screen; refused, it shows its failure at once. A
/// failed teleport that names a reserved server fires `OnTeleport` and `TeleportInitFailed` too, as the emulator's
/// request does. The place's data store, memory store and messaging requests go through as before. r-interface play's own handler
/// (play/teleport.rs) takes its place and falls back on it for a teleport it does not follow.
fn answer_teleports_as_studio(server: &super::Emulator) -> Result<(), String> {
    let Some(on_request) = super::lua::stubs::on_request(&server.lua) else { return Ok(()) };
    on_request.call::<()>(studio_teleports(&server.lua)?).map_err(|error| error.to_string())
}

/// The handler [`answer_teleports_as_studio`] installs, made in `lua` (a server's VM): Studio's answer to a teleport request
/// with no web, nil for any other request
pub fn studio_teleports(lua: &Lua) -> Result<LuaFunction, String> {
    const HANDLER: &str = r#"
local NO_WEB, REFUSED = "HTTP unknown error (HttpError: ConnectFail)", "Failed to send teleport authorization request"
local function Field(Options, Name)
	local Ok, Value = pcall(function() return Options[Name] end)
	return Ok and Value
end
return function(Request)
	if Request.Service ~= "TeleportService" then
		return nil
	end
	if Request.Method ~= "TeleportAsync" then
		return NO_WEB
	end
	local Options = Request.Options
	if typeof(Options) == "Instance" and Options:IsA("TeleportOptions") then
		local Code, Id = Field(Options, "ReservedServerAccessCode"), Field(Options, "ReservedServerId")
		if (type(Code) == "string" and Code ~= "") or (type(Id) == "string" and Id ~= "") or Field(Options, "ShouldReserveServer") == true then
			return NO_WEB
		end
	end
	return REFUSED
end
"#;
    lua.load(HANDLER).set_name("=r-interface play: teleports").eval().map_err(|error| error.to_string())
}

/// `--render-client` and the actions' `client` fields checked against the run's clients before anything runs (roster.rs): with
/// the run's options as prepared (`options`), or prepared here when the run names a client (a run that names none prepares
/// nothing more). A run from the start checks them as its server starts; one that goes on from a loaded project or a kept
/// run checks them first.
fn check_clients(args: &Args, options: Option<&Options>) -> Result<(), String> {
    let actions = args.actions.as_deref().map(story::read_actions).transpose()?;
    let named = actions.as_ref().is_some_and(|list| list.iter().any(|action| action.get("client").is_some()));
    if args.render_client.is_none() && !named {
        return Ok(());
    }
    let prepared;
    let options = match options {
        Some(options) => options,
        None => {
            prepared = prepare(args)?;
            &prepared.options
        }
    };
    super::roster::check_selectors(args.render_client, actions.as_deref(), options)
}

/// Whether `args` run a loopback session of several clients (a `--client-profile` roster of two or more: roster.rs). The
/// render service runs each such run in a VM of its own, never in a standby or from a kept run.
pub fn several_clients(args: &Args) -> bool {
    let roster = |spec: &String| super::client_profile::read_spec(spec).is_ok_and(|layers| layers.iter().any(|(value, _)| value.as_array().is_some_and(|entries| entries.len() > 1)));
    args.run_context.as_deref() == Some("loopback") && args.client_profiles.iter().any(roster)
}

/// The engine a run's story mounts in: [`super::new_engine`] of the run's options, or a loopback pair's client (its
/// own random sequence: the run's seed plus one)
fn story_engine(prepared: &Prepared, server: &Option<Loopback>) -> Result<Rc<Engine>, String> {
    if server.is_none() {
        return super::new_engine(prepared.options.clone());
    }
    let engine = super::new_engine(super::loopback::side_options(&prepared.options, super::loopback::Side::Client))?;
    super::loopback::ready_client(&engine);
    Ok(engine)
}

/// The project of `spec` mounted in the story's VM. A loopback pair's client mounts none (its DataModel comes from the
/// server at the join): it starts the engine alone, links with `server`, whose part of `--server-harness` starts (none:
/// the place's own server scripts), and its player joins before the story mounts. With a roster of several clients the
/// others start and link too, and each client's part of the harness starts after the join (roster.rs).
fn mount_story_project(lua: &Lua, engine: &Rc<Engine>, args: &Args, spec: &story::ProjectSpec, started: Instant, server: Option<Loopback>) -> Result<story::Project, String> {
    mount_story_project_with(lua, engine, args, spec, started, server, None)
}

/// What a host does with a loopback pair's server before its scripts start ([`Host::start_with`])
pub type ServerSetup<'a> = dyn Fn(&Lua, &Rc<Engine>) -> Result<(), String> + 'a;

/// [`mount_story_project`], `setup` given the server once it is linked
fn mount_story_project_with(
    lua: &Lua,
    engine: &Rc<Engine>,
    args: &Args,
    spec: &story::ProjectSpec,
    started: Instant,
    server: Option<Loopback>,
    setup: Option<&ServerSetup<'_>>,
) -> Result<story::Project, String> {
    let Some(Loopback { server, options }) = server else { return story::mount_project(lua, engine, spec, started) };
    let client = story::ProjectSpec { roots: Vec::new(), snapshots: Vec::new(), snapshot_dir: None, mounts: Vec::new(), ..spec.clone() };
    let mut project = story::mount_project(lua, engine, &client, started)?;
    let latency = args.latency.unwrap_or(1);
    super::loopback::link(server, lua, engine, super::loopback::Spec { latency, record_server: false, ..Default::default() })?;
    if let Some(setup) = setup {
        let (server_lua, server) = engine.peer_server().ok_or("the loopback server is gone")?;
        setup(&server_lua, &server)?;
    }
    let harness = args.server_harness.as_deref().map(std::path::Path::new);
    if !options.roster.is_empty() {
        project.roster = Some(super::roster::Session::begin(lua, engine, &options, latency, harness, draw_scale(args), args.render_client)?);
        return Ok(project);
    }
    let frame = engine.state.borrow().sched.frame_duration;
    let frame = if frame > 0.0 { frame } else { 1.0 / 60.0 };
    if args.play {
        super::record::run::begin_session(lua, engine, harness, frame, 600)?;
    } else {
        super::record::run::begin_server(lua, engine, harness, frame, 600)?;
    }
    Ok(project)
}

fn project_spec(args: &Args, prepared: &Prepared) -> Result<story::ProjectSpec, String> {
    Ok(story::ProjectSpec {
        roots: prepared.roots.clone(),
        snapshots: args.snapshots.clone(),
        snapshot_dir: prepared.snapshot_dir.clone(),
        mounts: prepared.mounts.clone(),
        plugin: plugin_settings(args)?,
        model_assets: Default::default(),
    })
}

/// The options of `args` that a VM needs before its story: everything but the source and the run's
/// own options (time, actions, controls, background, output paths). Two runs with equal startup
/// arguments can use the same preloaded project ([`Preloaded`]).
pub fn startup_key(args: &Args) -> String {
    let mut startup = match with_selected_project(args) {
        Ok(selected) => selected,
        Err(error) => return format!("invalid startup: {error}; {args:?}"),
    };
    startup.fixture = None;
    startup.module = None;
    startup.story = None;
    startup.model = None;
    startup.time = None;
    startup.actions = None;
    startup.controls = None;
    startup.background = None;
    startup.transparent = false;
    startup.sky = false;
    startup.dump_scene = None;
    startup.dependencies = None;
    startup.session = false;
    startup.all_layers = false;
    startup.loads = Vec::new();
    format!("{startup:?}")
}

/// A copy of `args` that carries the project, place and roots a run of `args` uses, so a cache key
/// built from the copy tells two runs apart by their resolved project, not by how they spell it.
/// Standalone mode always resolves the project; checkout builds resolve a `--project` whose
/// `r-interface.json` declares places.
///
/// The spelling is not enough because `r-interface.json` can change between two requests that spell the
/// same arguments, and the story's location then picks another place or another root order.
/// Without the resolved project in the key, a standby or a kept run loaded for the old choice
/// would answer the new request.
fn with_selected_project(args: &Args) -> Result<Args, String> {
    #[cfg(feature = "native")]
    {
        let mut selected = args.clone();
        select_project(args, &mut selected.engine)?;
        Ok(selected)
    }
    #[cfg(not(feature = "native"))]
    Ok(args.clone())
}

/// Gives `engine` the project, place and roots that a run of `args` uses: in standalone mode
/// always ([`crate::paths::prepare_project`]), and in a checkout build when `--project <dir>` is
/// given without explicit roots, mounts or `--rojo` (its `r-interface.json` places, else the folder
/// itself). `prepare` runs it before the engine reads its options, and the cache keys run it
/// through [`with_selected_project`].
#[cfg(feature = "native")]
fn select_project(args: &Args, engine: &mut launch::Args) -> Result<(), String> {
    let source = source_of(args);
    let source_path = source.as_ref().map(|source| std::path::Path::new(&source.path));
    if crate::paths::is_standalone() {
        let repo = args.repo.as_ref().map(std::path::PathBuf::from).unwrap_or_else(super::default_repo);
        return crate::paths::prepare_project(engine, &repo, source_path, args.roots_given);
    }
    if args.roots_given || !engine.roots.is_empty() || !engine.mounts.is_empty() || args.engine.rojo.is_some() {
        return Ok(());
    }
    let Some(project) = engine.project.as_deref() else {
        return Ok(());
    };
    let project = std::path::absolute(std::path::Path::new(project)).map_err(|error| error.to_string())?;
    let place = crate::paths::selected_place(&project, engine.place.as_deref(), source_path)?;
    engine.roots = place.roots.iter().map(|root| root.to_string_lossy().into_owned()).collect();
    engine.place = Some(place.name);
    engine.project = Some(project.to_string_lossy().into_owned());
    Ok(())
}

/// The engine and the project of some startup arguments, loaded ahead of one run: the render service
/// keeps these warm, each on a thread of its own (serve.rs Standby). Not Send: it lives on the thread
/// that loaded it. Fields drop in order: the project (Lua references), the VM, then the engine.
pub struct Preloaded {
    project: Option<story::Project>,
    lua: Option<Lua>,
    engine: Rc<Engine>,
    target: (f64, f64),
}

impl Drop for Preloaded {
    /// The project (Lua references) and the VM go first, then the engine's own cycles
    /// ([`Engine::teardown`])
    fn drop(&mut self) {
        drop(self.project.take());
        drop(self.lua.take());
        self.engine.teardown();
    }
}

impl Preloaded {
    /// Engine.Start and the project mount of `args` (their startup part).
    pub fn load(args: &Args) -> Result<Preloaded, String> {
        let started = Instant::now();
        let prepared = prepare(args)?;
        let spec = project_spec(args, &prepared)?;
        let target = prepared.target;
        let server = loopback_server(args, &prepared, &spec)?;
        let engine = story_engine(&prepared, &server)?;
        let lua = Lua::new();
        interpret(&lua, &engine);
        let project = match mount_story_project(&lua, &engine, args, &spec, started, server) {
            Ok(project) => project,
            Err(error) => {
                drop(lua);
                engine.teardown();
                return Err(error);
            }
        };
        // (a profile running on this thread hooks the VM once the project is mounted: `r-interface sequence --profile`;
        // nothing without one)
        super::luau_profile::install(&lua);
        Ok(Preloaded { project: Some(project), lua: Some(lua), engine, target })
    }

    /// The run of `args` (whose startup part must equal the loaded one's): as [`run_once`] would.
    pub fn run(mut self, args: &Args) -> Result<SceneOutput, String> {
        let (Some(project), Some(lua)) = (self.project.as_mut(), self.lua.as_ref()) else {
            return Err("the preloaded VM was released".into());
        };
        // The reported total is the run's own work: the project load plus what follows
        project.started = Instant::now().checked_sub(std::time::Duration::from_secs_f64(project.mount_time)).unwrap_or(project.started);
        if let Some(spec) = &args.actions {
            story::read_actions(spec)?;
        }
        check_clients(args, None)?;
        run_scene(lua, &self.engine, args, project, self.target, true)
    }

    /// The sequence of `args` (whose startup part must equal the loaded one's) in this VM: its frames
    /// and end go to `sink` ([`run_sequence`])
    pub fn sequence(mut self, args: &Args, spec: &SequenceSpec, sink: &mut dyn FnMut(SequenceMessage) -> bool) {
        let (Some(project), Some(lua)) = (self.project.take(), self.lua.as_ref()) else {
            sink(SequenceMessage::End(Err("the preloaded VM was released".into())));
            return;
        };
        if project.roster.is_some() {
            sink(SequenceMessage::End(Err(ROSTER_ONE_MOMENT.into())));
            return;
        }
        // A profile running on this thread reads the VM when the sequence ends, after its last frame (before the end
        // goes out: the sink may write the profile then)
        let mut ending = |message: SequenceMessage| {
            if matches!(message, SequenceMessage::End(_)) {
                super::profiler::collect(lua);
            }
            sink(message)
        };
        let result = match &args.actions {
            Some(actions) => story::read_actions(actions).map(|_| ()),
            None => Ok(()),
        }
        .and_then(|()| check_clients(args, None))
        .and_then(|()| run_sequence(lua, &self.engine, project, args, self.target, spec, &mut ending));
        if let Err(error) = result {
            ending(SequenceMessage::End(Err(error)));
        }
    }

    /// [`Preloaded::run`], keeping the run for a later moment of its story ([`Kept`]). Its
    /// [`Kept::refusal`] says when going on from it would not be a run from the start; the render
    /// service lets such a run go at once.
    pub fn run_kept(mut self, args: &Args) -> Result<(SceneOutput, Kept), String> {
        let (Some(project), Some(lua)) = (self.project.as_mut(), self.lua.as_ref()) else {
            return Err("the preloaded VM was released".into());
        };
        if project.roster.is_some() {
            return Err(ROSTER_ONE_MOMENT.into());
        }
        // The reported total is the run's own work: the project load plus what follows
        project.started = Instant::now().checked_sub(std::time::Duration::from_secs_f64(project.mount_time)).unwrap_or(project.started);
        if let Some(spec) = &args.actions {
            story::read_actions(spec)?;
        }
        check_clients(args, None)?;
        let given = given_files(args);
        let source = source_of(args);
        super::files::start_noting();
        let ran = mount_story(lua, &self.engine, project, args, source.as_ref(), self.target).map(|mut mounted| {
            let actions = args.actions.as_ref().map(|spec| story::load_actions(lua, spec));
            let mut base_roots = mounted.roots.clone();
            let step = run_on(lua, &self.engine, args, project, &mut mounted, &mut base_roots, source.as_ref(), actions.clone());
            (mounted, base_roots, actions, step)
        });
        let noted = super::files::stop_noting();
        let (story, base_roots, actions, step) = ran?;
        let Step { output, reached, mut refusal } = step?;
        if let Some(why) = noted.changed() {
            refusal.get_or_insert(why);
        }
        let kept = Kept {
            story,
            key: run_key(args),
            reached,
            dispatched: actions.and_then(Result::ok).unwrap_or_default(),
            base_roots,
            noted: if noted.len() > 0 { vec![noted] } else { Vec::new() },
            given,
            refusal,
            checked: std::time::Duration::ZERO,
            loaded: self,
        };
        Ok((output, kept))
    }
}

/// The options two renders must share for the later one to go on from the earlier one's run
/// ([`Kept`]): every argument but the moment, the actions (compared apart) and the output paths.
/// Standalone mode adds the resolved project, place and ordered roots, as [`startup_key`] does.
/// The service's fingerprint of the project (serve.rs `fingerprint`) cannot stand in for this: it
/// folds the roots together with xor, so another root order gives the same value, and it never
/// sees the place name.
pub fn run_key(args: &Args) -> String {
    let mut key = match with_selected_project(args) {
        Ok(selected) => selected,
        Err(error) => return format!("invalid run: {error}; {args:?}"),
    };
    key.time = None;
    key.actions = None;
    key.dump_scene = None;
    key.dependencies = None;
    format!("{key:?}")
}

/// A render's run kept for a later moment of its story (the render service keeps the last one,
/// serve.rs): the VM with the story mounted and its clock at the moment the render captured. A
/// render with the same options ([`run_key`]) at that moment or a later one goes on from there
/// ([`Kept::resume`]): the clock runs on, with the actions that come after the ones dispatched,
/// and the scene is laid out and exported as a run from the start exports it at that moment. A
/// loop of `render --time t` over a story's frames then costs a frame each instead of a mount each.
///
/// A run is gone on from only while that is a run from the start ([`Kept::refusal`]): no action
/// ran at the capture instead of at its own later time, the frame loop did not fail, no mount was
/// still yielding, settling, laying out and exporting wrote no output and queued no event, there is
/// no recorded clock or sibling-order replay, and no file a run read has changed since
/// ([`Kept::changed`]; the service checks the project's structure too, serve.rs `fingerprint`).
/// Scripts that read the wall clock (tick, os.time, DateTime) read it from the run's start on, as in
/// a sequence. Fields drop in order: the story (Lua references), then the VM and engine.
pub struct Kept {
    story: story::Story,
    key: String,
    /// The engine moment the clock stands at
    reached: f64,
    /// The `--actions` dispatched so far, in the order they ran (load_actions)
    dispatched: Vec<Json>,
    /// The story's own roots (`--all-layers` exports the ScreenGuis found from them at each render)
    base_roots: Vec<super::InstanceId>,
    /// What the runs read outside the project's listing, and the listings they made, as they were then
    noted: Vec<super::files::Noted>,
    /// The files the arguments name that a run reads itself, as they were before it started
    given: Vec<(String, Option<super::files::Stamp>)>,
    refusal: Option<String>,
    /// How long the last [`Kept::resume`] took to check the files the runs read
    checked: std::time::Duration,
    loaded: Preloaded,
}

/// What [`Kept::resume`] did
pub enum Resumed {
    /// The run went on to the moment asked for (whether it can go on again: [`Kept::refusal`])
    Ran(Result<SceneOutput, String>),
    /// Nothing ran: why this run cannot go on to that render
    Refused(String),
}

impl Kept {
    /// Why going on from this run would not be a run from the start (None: it would be)
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// The engine moment the run's clock stands at
    pub fn reached(&self) -> f64 {
        self.reached
    }

    /// How long the last [`Kept::resume`] took to check that no file the runs read has changed
    pub fn checked(&self) -> std::time::Duration {
        self.checked
    }

    /// The run of `args` from where this one stands, when `args` asks for its story with its
    /// options ([`run_key`]) at its moment or a later one, with the actions dispatched so far first
    /// (in their order) and the others after its moment, and no file it read has changed; else
    /// nothing runs and the answer says why. `roots_unchanged`: the caller knows no file under the
    /// project's roots changed since they were last found unchanged (watch.rs counts), so the project
    /// files the runs required are not stamped again.
    pub fn resume(&mut self, args: &Args, roots_unchanged: bool) -> Resumed {
        if let Some(why) = &self.refusal {
            return Resumed::Refused(why.clone());
        }
        if run_key(args) != self.key {
            return Resumed::Refused("other options".into());
        }
        if let Err(error) = check_clients(args, None) {
            return Resumed::Ran(Err(error));
        }
        let engine = self.loaded.engine.clone();
        let until = capture_time(&engine, args.time.unwrap_or(1.0));
        if until + 1e-9 < self.reached {
            return Resumed::Refused(format!("{until:.4} s is before the {:.4} s it stands at", self.reached));
        }
        let checking = Instant::now();
        let changed = self.changed(roots_unchanged);
        self.checked = checking.elapsed();
        if let Some(why) = changed {
            return Resumed::Refused(why);
        }
        let (Some(project), Some(lua)) = (self.loaded.project.as_mut(), self.loaded.lua.as_ref()) else {
            return Resumed::Refused("the VM was released".into());
        };
        let actions = match args.actions.as_ref().map(|spec| story::load_actions(lua, spec)) {
            None => None,
            Some(Ok(actions)) => Some(actions),
            Some(Err(error)) => return Resumed::Refused(error),
        };
        let done = self.dispatched.len();
        let all = actions.clone().unwrap_or_default();
        if all.len() < done || all[..done] != self.dispatched[..] {
            return Resumed::Refused("other actions".into());
        }
        if all[done..].iter().any(|action| action.get("t").and_then(Json::as_f64).unwrap_or(0.0) <= self.reached + 1e-9) {
            return Resumed::Refused("an action at or before the moment it stands at".into());
        }
        project.started = Instant::now().checked_sub(std::time::Duration::from_secs_f64(project.mount_time)).unwrap_or(project.started);
        let source = source_of(args);
        super::files::start_noting();
        let step = run_on(lua, &engine, args, project, &mut self.story, &mut self.base_roots, source.as_ref(), actions.map(|actions| Ok(actions[done..].to_vec())));
        let noted = super::files::stop_noting();
        match step {
            Ok(Step { output, reached, refusal }) => {
                self.reached = reached;
                self.dispatched = all;
                self.refusal = refusal.or_else(|| noted.changed());
                if noted.len() > 0 {
                    self.noted.push(noted);
                }
                Resumed::Ran(Ok(output))
            }
            Err(error) => {
                self.refusal = Some(error.clone());
                Resumed::Ran(Err(error))
            }
        }
    }

    /// The first file a run read that is not as it was then, as a reason (None: none changed): the
    /// files the arguments name, what it read outside the project's listing, and (unless
    /// `roots_unchanged`) the project files it required, against the listing (taken before the VM read
    /// any of them)
    fn changed(&self, roots_unchanged: bool) -> Option<String> {
        if let Some((path, _)) = self.given.iter().find(|(path, was)| super::files::stamp(std::path::Path::new(path)) != *was) {
            return Some(format!("{path} changed"));
        }
        if let Some(why) = self.noted.iter().find_map(super::files::Noted::changed) {
            return Some(why);
        }
        if roots_unchanged {
            return None;
        }
        let engine = &self.loaded.engine;
        let read = super::lua::modules::read_files(engine);
        let state = engine.state.borrow();
        read.iter()
            .find(|path| state.project.stamps.get(path.as_str()).is_some_and(|listed| super::files::stamp(std::path::Path::new(path.as_str())) != Some(*listed)))
            .map(|path| format!("{path} changed"))
    }
}

/// The files `args` names that a run reads itself rather than through the project's listing (the
/// source: a fixture's, or a story's outside the roots; a --controls file; --load models), with their stamps
fn given_files(args: &Args) -> Vec<(String, Option<super::files::Stamp>)> {
    let mut paths: Vec<String> = [&args.story, &args.module, &args.fixture, &args.model].into_iter().flatten().map(|path| absolute(path)).collect();
    if let Some(controls) = args.controls.as_ref().filter(|spec| !spec.trim_start().starts_with('{')) {
        paths.push(absolute(controls));
    }
    paths.extend(args.loads.iter().filter_map(|spec| spec.split_once('=')).map(|(_, file)| absolute(file)));
    paths
        .into_iter()
        .map(|path| {
            let stamp = super::files::stamp(std::path::Path::new(&path));
            (path, stamp)
        })
        .collect()
}

/// A step of a kept run besides its output
struct Step {
    output: SceneOutput,
    reached: f64,
    refusal: Option<String>,
}

/// One render of a kept run from where its clock stands: the clock to `args`' moment (`actions`:
/// the ones to dispatch on the way, loaded; None without `--actions`), then what mount_and_run does
/// after its frame loop and the export ([`scene_output`]), noting what would make going on from
/// here differ from a run from the start ([`Kept`]).
#[allow(clippy::too_many_arguments)]
fn run_on(
    lua: &Lua,
    engine: &Rc<Engine>,
    args: &Args,
    project: &story::Project,
    mounted: &mut story::Story,
    base_roots: &mut Vec<super::InstanceId>,
    source: Option<&story::Source>,
    actions: Option<Result<Vec<Json>, String>>,
) -> Result<Step, String> {
    let lua_error = |error: LuaError| error.to_string();
    let mut refusal: Option<String> = None;
    let reached = capture_time(engine, args.time.unwrap_or(1.0));
    let exec_start = Instant::now();
    let frame_loop = match actions {
        None => super::scheduler::run_until(lua, engine, reached),
        Some(Err(error)) => Err(LuaError::runtime(error)),
        Some(Ok(actions)) => {
            let mut timeline = story::Timeline::new(actions);
            let advanced = timeline.advance(lua, engine, reached, true, &mut story::input_dispatch, &mut |lua, engine, at| super::scheduler::run_until(lua, engine, at));
            if timeline.clamped() {
                refusal.get_or_insert_with(|| "an action ran at the capture instead of at its own later time".into());
            }
            advanced.and_then(|()| timeline.finish())
        }
    };
    if !mounted.protected(engine, "frame loop", frame_loop) {
        refusal.get_or_insert_with(|| "the frame loop failed".into());
    }
    // What a run from the start would not have done by this moment, and going on from here would
    // keep: output written, an unemulated member used, an event queued for the scripts
    let said = |engine: &Rc<Engine>| {
        let state = engine.state.borrow();
        (state.output.entries.len(), state.output.missing.iter().map(|(_, count)| *count).sum::<u64>(), state.sched.deferred_len())
    };
    let before = said(engine);
    mounted.settle(lua, engine).map_err(lua_error)?;
    if mounted.status == "yielded" {
        refusal.get_or_insert_with(|| "the story's mount still yields".into());
    }
    // Widgets a plugin creates while it runs (after a yield) are exported too
    mounted.roots = base_roots.clone();
    story::add_plugin_widgets(project, mounted);
    *base_roots = mounted.roots.clone();
    story::apply_order(lua, engine, mounted);
    if super::env::var("R_INTERFACE_ORDER").is_some_and(|file| !file.is_empty()) {
        refusal.get_or_insert_with(|| "R_INTERFACE_ORDER replays a sibling order".into());
    }
    if args.all_layers {
        mounted.roots = super::layers::screen_layers(engine, base_roots);
    }
    let output = scene_output(engine, args, project, mounted, source, exec_start, true)?;
    if said(engine) != before {
        refusal.get_or_insert_with(|| "settling, laying out or exporting wrote output or queued an event".into());
    }
    if engine.state.borrow().sched.has_recorded_clock() {
        refusal.get_or_insert_with(|| "a recorded clock".into());
    }
    Ok(Step { output, reached, refusal })
}

/// What a sequence captures (`r-interface sequence`, sequence.rs): `frames` frames `1 / fps` s apart, the first at
/// `from` s (the engine frame nearest it, as `--time`).
///
/// When `client_hz` is `Some(hz)` (`r-interface cost`, defaulting to `60.0`), the client clock always advances
/// in whole `1 / hz` s frames and `fps` only controls how often samples are captured. When `None`
/// (`r-interface sequence`), legacy cadence applies (whole 60 Hz engine frames when `fps` divides 60, else
/// display-cadence steps of `1 / fps`).
#[derive(Clone, Debug)]
pub struct SequenceSpec {
    pub from: f64,
    pub frames: u32,
    pub fps: f64,
    pub client_hz: Option<f64>,
    /// Collect per-frame `Layout.Stats` deltas and live-DOM hidden-in-shown counts (`r-interface cost`, `r-interface sequence --cost`)
    pub collect_cost: bool,
    /// Capture per-frame pointer position and cursor state (`r-interface sequence --cursor`); skipped when false so `--profile` hit counters stay untouched.
    pub collect_cursor: bool,
}

/// One captured moment of a sequence: the session's reply (the first, "ready", holds the whole scene and
/// the mount's diagnostics; the rest deltas, or `unchanged`) and the virtual time it shows
pub struct SequenceFrame {
    pub index: u32,
    pub time: f64,
    pub reply: Json,
    pub layout: super::layout::Stats,
    /// Number of client simulation steps executed to reach this sample (`0`, `1`, `2`, ...).
    pub client_frames: u32,
    /// Effective simulation rate in Hz for this sequence (`60.0`, `--client-hz`, or `fps` in display cadence).
    pub client_hz: f64,
    /// `"client"` for fixed client frames (`1 / client_hz`) or `"display"` for display-cadence steps (`1 / fps`).
    pub cadence_kind: &'static str,
    /// Actual device the engine ran with (the client profile's device kind, e.g. `"desktop"`, `"touch"`, `"gamepad"`, `"phone"`).
    pub device: String,
    pub layout_churn: Vec<super::layout::LayoutChurnEntry>,
    /// Pointer position and cursor state at this frame (`r-interface sequence --cursor`).
    pub pointer: Option<super::input::PointerState>,
    #[cfg(feature = "native")]
    pub dom_hidden: Option<crate::cost::DomHiddenSummary>,
}

/// What a sequence's engine half sends its draw half, in order: every frame, then the end
pub enum SequenceMessage {
    /// (boxed: a frame is far larger than an end)
    Frame(Box<SequenceFrame>),
    /// `{status, failure, diagnostics}` of the story after the last frame (its script output in full),
    /// or why the sequence could not run
    End(Result<Json, String>),
}

/// A sequence's engine half in a loaded VM: the story is mounted once, its clock run to the first
/// frame's moment as `render --time` runs it (with the `--actions` due by then), then for each further
/// frame the clock runs on to that frame's moment and the frame is captured. The capture is a live
/// session's (session.rs: layout and the retained export's delta), so a frame costs its own simulation,
/// not a run from 0. Each frame shows an exact moment: `from + index / fps` s on the engine's 60 Hz grid
/// when `fps` divides 60 (whole engine frames, as `render --time` steps them: frame `i` is `--time` at its
/// moment), else one display-cadence render step of `1 / fps` s per frame (a high-refresh display: the
/// edit-mode Heartbeats keep their own 240 Hz deadlines). Actions run when the clock reaches their time
/// (story::Timeline); later ones wait for later frames. `sink` returns false when nobody takes frames
/// any more (the draw half failed or restarts): the run stops there.
fn run_sequence(
    lua: &Lua,
    engine: &Rc<Engine>,
    project: story::Project,
    args: &Args,
    target: (f64, f64),
    spec: &SequenceSpec,
    sink: &mut dyn FnMut(SequenceMessage) -> bool,
) -> Result<(), String> {
    let lua_error = |error: LuaError| error.to_string();
    if !(spec.fps > 0.0 && spec.fps.is_finite()) || spec.frames == 0 {
        return Err(format!("a sequence needs frames (got {}) and a positive fps (got {})", spec.frames, spec.fps));
    }
    if let Some(hz) = spec.client_hz
        && !(hz > 0.0 && hz <= 1000.0 && hz.is_finite())
    {
        return Err(format!("--client-hz must be above 0 and at most 1000 (got {hz})"));
    }
    let run_started = Instant::now();
    if spec.collect_cost {
        super::layout::set_track_churn(engine, true);
    }
    let layout_start = super::layout::stats_snapshot(engine);
    let source = source_of(args);
    let mut mounted = mount_story(lua, engine, &project, args, source.as_ref(), target)?;
    // (a profile's phase from here: the frames, apart from the mount, as `r-engine run` marks them)
    crate::luau_profile::mark_frames();
    let actions = match &args.actions {
        Some(actions) => story::load_actions(lua, actions)?,
        None => Vec::new(),
    };
    let fixed_client_hz = spec.client_hz;
    if let Some(hz) = fixed_client_hz {
        engine.state.borrow_mut().sched.frame_duration = 1.0 / hz;
    }
    let frame = engine.state.borrow().sched.frame_duration;
    let first = (spec.from.max(0.0) / frame).round();
    // Engine frames per captured frame: whole ones when the rate divides the engine's
    let ratio = 1.0 / (spec.fps * frame);
    let whole = fixed_client_hz.is_some() || (ratio.round() >= 1.0 && (ratio - ratio.round()).abs() < 1e-6);
    let effective_hz = fixed_client_hz.unwrap_or_else(|| if whole { 1.0 / frame } else { spec.fps });
    let cadence_kind: &'static str = if fixed_client_hz.is_some() || whole { "client" } else { "display" };
    let moment = |index: u32| {
        if fixed_client_hz.is_some() {
            first * frame + f64::from(index) / spec.fps
        } else if whole {
            (first + f64::from(index) * ratio.round()) * frame
        } else {
            first * frame + f64::from(index) / spec.fps
        }
    };
    let mut timeline = story::Timeline::new(actions);
    let mut whole_frames = |lua: &Lua, engine: &Rc<Engine>, at: f64| super::scheduler::run_until(lua, engine, at);
    let mut fixed_client_frames = |lua: &Lua, engine: &Rc<Engine>, at: f64| -> LuaResult<()> {
        loop {
            let current = engine.state.borrow().sched.now;
            if current + frame <= at + 1e-9 {
                super::scheduler::step(lua, engine, Some(frame))?;
            } else {
                break;
            }
        }
        Ok(())
    };
    let start = if fixed_client_hz.is_some() {
        timeline.advance(lua, engine, moment(0), spec.frames == 1, &mut story::input_dispatch, &mut fixed_client_frames)
    } else {
        timeline.advance(lua, engine, moment(0), spec.frames == 1, &mut story::input_dispatch, &mut whole_frames)
    };
    mounted.protected(engine, "frame loop", start);
    mounted.settle(lua, engine).map_err(lua_error)?;
    story::add_plugin_widgets(&project, &mut mounted);
    story::apply_order(lua, engine, &mut mounted);
    let base_roots = mounted.roots.clone();
    if args.all_layers {
        mounted.roots = super::layers::screen_layers(engine, &base_roots);
    }
    let background = args.background.unwrap_or([0.18, 0.18, 0.18]);
    let mut session = super::session::Session::new(engine, project, mounted, background, true);
    session.transparent = args.transparent;
    session.sky = args.sky;
    session.run_time = run_started.elapsed().as_secs_f64();
    let ready = session.ready(lua).map_err(lua_error)?;
    let layout_0 = super::layout::stats_snapshot(engine).delta_since(&layout_start);
    let layout_churn_0 = if spec.collect_cost { super::layout::take_churn(engine) } else { Vec::new() };
    let steps_0 = engine.state.borrow().sched.frame as u32;
    #[cfg(feature = "native")]
    let dom_hidden_0 = spec.collect_cost.then(|| crate::cost::collect_dom_hidden(engine, &session.story.roots));
    let now = |engine: &Rc<Engine>| engine.state.borrow().sched.now;
    let pointer_0 = spec.collect_cursor.then(|| super::input::get(engine).map(|input| input.pointer_state(engine))).flatten();
    if !sink(SequenceMessage::Frame(Box::new(SequenceFrame {
        index: 0,
        time: now(engine),
        reply: ready,
        layout: layout_0,
        client_frames: steps_0,
        client_hz: effective_hz,
        cadence_kind,
        device: engine.options.profile.device.kind().name().to_string(),
        layout_churn: layout_churn_0,
        pointer: pointer_0,
        #[cfg(feature = "native")]
        dom_hidden: dom_hidden_0,
    }))) {
        return Ok(());
    }
    // The frames' own work (stepping and capturing), apart from the time the drawing kept them waiting
    let frames_started = Instant::now();
    let mut blocked = std::time::Duration::ZERO;
    for index in 1..spec.frames {
        if spec.collect_cursor
            && let Some(input) = super::input::get(engine)
        {
            input.clear_frame_click();
        }
        let until = moment(index);
        let last = index + 1 == spec.frames;
        let layout_before = super::layout::stats_snapshot(engine);
        let steps_before = engine.state.borrow().sched.frame;
        let result = if fixed_client_hz.is_some() {
            timeline.advance(lua, engine, until, last, &mut story::input_dispatch, &mut fixed_client_frames)
        } else if whole {
            timeline.advance(lua, engine, until, last, &mut story::input_dispatch, &mut whole_frames)
        } else {
            // One render step from the previous frame's moment to this one's, however many actions fall
            // between them (they run at this frame)
            let mut display = |lua: &Lua, engine: &Rc<Engine>, at: f64| {
                let current = engine.state.borrow().sched.now;
                if at > current + 1e-9 {
                    super::scheduler::step_display_duration(lua, engine, until - current)?;
                }
                Ok(())
            };
            timeline.advance(lua, engine, until, last, &mut story::input_dispatch, &mut display)
        };
        session.story.protected(engine, "frame loop", result);
        if args.all_layers {
            session.story.roots = super::layers::screen_layers(engine, &base_roots);
        }
        let steps = engine.state.borrow().sched.frame.saturating_sub(steps_before) as u32;
        let reply = session.capture(lua, steps);
        let layout_delta = super::layout::stats_snapshot(engine).delta_since(&layout_before);
        let layout_churn = if spec.collect_cost { super::layout::take_churn(engine) } else { Vec::new() };
        let pointer = spec.collect_cursor.then(|| super::input::get(engine).map(|input| input.pointer_state(engine))).flatten();
        let unchanged = reply["unchanged"] == true;
        #[cfg(feature = "native")]
        let dom_hidden = (spec.collect_cost && !unchanged)
            .then(|| crate::cost::collect_dom_hidden(engine, &session.story.roots));
        let sent = Instant::now();
        if !sink(SequenceMessage::Frame(Box::new(SequenceFrame {
            index,
            time: now(engine),
            reply,
            layout: layout_delta,
            client_frames: steps,
            client_hz: effective_hz,
            cadence_kind,
            device: engine.options.profile.device.kind().name().to_string(),
            layout_churn,
            pointer,
            #[cfg(feature = "native")]
            dom_hidden,
        }))) {
            return Ok(());
        }
        blocked += sent.elapsed();
    }
    let failed = timeline.finish();
    session.story.protected(engine, "frame loop", failed);
    let mut end = session.end_report(lua);
    end["engine"] = json!({
        "mount": session.run_time,
        "frames": frames_started.elapsed().saturating_sub(blocked).as_secs_f64(),
        "blocked": blocked.as_secs_f64(),
    });
    sink(SequenceMessage::End(Ok(end)));
    Ok(())
}

/// The run after the project mount: the story, virtual time (or the --actions timeline), layout and
/// the export. `text`: whether the scene's text is written too ([`scene_output`]).
fn run_scene(
    lua: &Lua,
    engine: &Rc<Engine>,
    args: &Args,
    project: &story::Project,
    target: (f64, f64),
    text: bool,
) -> Result<SceneOutput, String> {
    let source = source_of(args);
    let (mounted, exec_start) = mount_and_run(lua, engine, project, args, source.as_ref(), target)?;
    scene_output(engine, args, project, &mounted, source.as_ref(), exec_start, text)
}

/// The scene of a run's story as it stands after its frame loop: a full layout pass and the export
/// (`exec_start`: when the frame loop began)
fn scene_output(
    engine: &Rc<Engine>,
    args: &Args,
    project: &story::Project,
    mounted: &story::Story,
    source: Option<&story::Source>,
    exec_start: Instant,
    text: bool,
) -> Result<SceneOutput, String> {
    if let Some(session) = &project.roster {
        return session_scene_output(engine, session, args, project, mounted, source, exec_start, text);
    }
    scene_output_core(
        engine,
        args,
        &mounted.roots,
        &mounted.status,
        mounted.failure.as_deref(),
        source,
        project.hierarchy.as_deref(),
        project.mount_time,
        mounted.story_time,
        project.started,
        mounted.order.as_ref(),
        mounted.wait_cause.as_ref(),
        mounted.source.as_deref(),
        &project.sources,
        exec_start,
        text,
    )
}

/// [`scene_output`] of a session of several clients (roster.rs): the captured client's screen (`--render-client`; another
/// client's is every enabled ScreenGui of its PlayerGui and CoreGui, laid out at its own viewport), with the session's status,
/// its output (every side's lines with `side` and `userId`) and the story's required files
#[allow(clippy::too_many_arguments)]
fn session_scene_output(
    engine: &Rc<Engine>,
    session: &super::roster::Session,
    args: &Args,
    project: &story::Project,
    mounted: &story::Story,
    source: Option<&story::Source>,
    exec_start: Instant,
    text: bool,
) -> Result<SceneOutput, String> {
    let view = session.view(engine);
    let (shown, roots) = match &view {
        Some(other) => (other, super::layers::screen_layers(other, &[])),
        None => (engine, mounted.roots.clone()),
    };
    let mut output = scene_output_core(
        shown,
        args,
        &roots,
        &mounted.status,
        mounted.failure.as_deref(),
        source,
        project.hierarchy.as_deref(),
        project.mount_time,
        mounted.story_time,
        project.started,
        mounted.order.as_ref(),
        mounted.wait_cause.as_ref(),
        mounted.source.as_deref(),
        &project.sources,
        exec_start,
        false,
    )?;
    if let Some(diagnostics) = output.scene.get_mut("diagnostics").and_then(Json::as_object_mut) {
        diagnostics.insert("output".into(), super::roster::output(engine));
    }
    output.lines = engine.state.borrow().output.entries.len();
    output.dependencies = super::lua::modules::required_files(engine);
    if text {
        output.text = serde_json::to_string(&output.scene).map_err(|e| e.to_string())?;
    }
    Ok(output)
}

#[allow(clippy::too_many_arguments)]
fn scene_output_core(
    engine: &Rc<Engine>,
    args: &Args,
    roots: &[super::InstanceId],
    status: &str,
    failure: Option<&str>,
    source: Option<&story::Source>,
    hierarchy: Option<&str>,
    mount_time: f64,
    story_time: f64,
    started: Instant,
    order: Option<&Json>,
    wait_cause: Option<&crate::hints::WaitCause>,
    story_source: Option<&std::path::Path>,
    sources: &crate::hints::Sources,
    exec_start: Instant,
    text: bool,
) -> Result<SceneOutput, String> {
    let run_time = args.time.unwrap_or(1.0);
    let background = args.background.unwrap_or([0.18, 0.18, 0.18]);

    // main.luau: Layout.Invalidate() then Layout.UpdateAll(Game) (a full pass) before the export
    super::layout::invalidate(engine);
    let records = story::layout(engine, roots);
    let exec_time = exec_start.elapsed().as_secs_f64();

    let mut extra = Map::new();
    let mut source_map = Map::new();
    if let Some(source) = source {
        let path = json!(source.path);
        match source.kind {
            story::SourceKind::Story => source_map.insert("story".into(), path),
            story::SourceKind::Model => source_map.insert("model".into(), path),
            story::SourceKind::Module => source_map.insert("module".into(), path),
            story::SourceKind::Fixture => {
                source_map.insert("module".into(), path.clone());
                source_map.insert("fixture".into(), path)
            }
        };
    }
    source_map.insert("time".into(), export::number(run_time));
    source_map.insert("mode".into(), json!(engine.options.mode));
    extra.insert("source".into(), Json::Object(source_map));
    // A transparent run's scene has none: the frame is cleared to alpha 0 (render/scene_draw.rs)
    let background = if args.transparent { Json::Null } else { Json::Array(background.iter().map(|v| export::number(*v)).collect()) };
    extra.insert("background".into(), background);
    if args.sky {
        extra.insert("sky".into(), super::sky::descriptor(engine));
    }
    extra.insert("status".into(), json!(status));
    if let Some(failure) = failure {
        extra.insert("failure".into(), json!(failure));
    }
    let export_start = Instant::now();
    extra.insert(
        "diagnostics".into(),
        story::diagnostics_fields(engine, hierarchy, mount_time, story_time, started, exec_time, order, status, failure, wait_cause, story_source, sources),
    );
    let mut scene = export::build(engine, roots, &records, extra);
    if let Some(timings) = scene.pointer_mut("/diagnostics/timings").and_then(Json::as_object_mut) {
        timings.insert("export".into(), export::number(export_start.elapsed().as_secs_f64()));
    }
    empty_arrays_as_objects(&mut scene);
    let nodes = scene.get("nodes").and_then(Json::as_array).map_or(0, Vec::len);
    let (lines, frames, seconds, fps) = {
        let state = engine.state.borrow();
        (state.output.entries.len(), state.sched.frame, state.sched.now, 1.0 / state.sched.frame_duration)
    };
    let status = status.to_string();
    // serde_json::Map is backed by BTreeMap (no preserve_order), so every object's keys are already sorted.
    // (`text` false: a caller that may not need the text writes it itself, a batch job answered with the scene's digest)
    let text = if text { serde_json::to_string(&scene).map_err(|e| e.to_string())? } else { String::new() };
    Ok(SceneOutput { text, scene, status, nodes, lines, dependencies: super::lua::modules::required_files(engine), frames, seconds, fps })
}

/// Lune's JSON encoder writes an empty table as `{}`.
fn empty_arrays_as_objects(value: &mut Json) {
    match value {
        Json::Array(items) if items.is_empty() => *value = Json::Object(Map::new()),
        Json::Array(items) => items.iter_mut().for_each(empty_arrays_as_objects),
        Json::Object(map) => map.values_mut().for_each(empty_arrays_as_objects),
        _ => {}
    }
}


#[cfg(test)]
mod lifetime_tests {
    use super::*;

    /// A finished run frees its engine: nothing the Luau VM keeps (closures, userdata, registry
    /// values) holds the engine after the VM is dropped (the render service runs thousands of VMs)
    #[test]
    fn a_dropped_vm_frees_its_engine() {
        let repo = crate::engine::default_repo();
        let args = parse(&[
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
            "--fixture".into(), repo.join("fixtures/canvasgroup.luau").to_string_lossy().into_owned(),
            "--viewport".into(), "400x300".into(), "--time".into(), "0.1".into(), "--no-snapshots".into(),
        ]).unwrap();
        let preloaded = Preloaded::load(&args).unwrap();
        let weak = Rc::downgrade(&preloaded.engine);
        let weak_lua = preloaded.lua.as_ref().unwrap().weak();
        let output = preloaded.run(&args).unwrap();
        assert_eq!(output.status, "ok");
        assert!(weak_lua.try_upgrade().is_none(), "the Luau VM outlived its run");
        assert!(weak.upgrade().is_none(), "the engine outlived its VM ({} strong references)", weak.strong_count());
    }

    /// `scene_output` relies on `serde_json::Map` using `BTreeMap` (no `preserve_order` feature)
    /// so JSON keys serialize in sorted lexicographical order without a separate sort pass.
    #[test]
    fn serde_json_serializes_object_keys_in_sorted_order() {
        let mut inner = Map::new();
        inner.insert("z".into(), json!(1));
        inner.insert("a".into(), json!(2));
        inner.insert("m".into(), json!(3));
        let mut outer = Map::new();
        outer.insert("zeta".into(), Json::Object(inner));
        outer.insert("alpha".into(), json!(true));
        outer.insert("beta".into(), json!([1, 2]));
        assert_eq!(
            serde_json::to_string(&Json::Object(outer)).unwrap(),
            r#"{"alpha":true,"beta":[1,2],"zeta":{"a":2,"m":3,"z":1}}"#,
            "serde_json must serialize object keys in sorted order (do not enable preserve_order)"
        );
    }

    /// `--frozen` keeps the first-read cached module source across jobs in a batch worker, while
    /// default `engine-batch` observes edits between jobs.
    #[test]
    fn frozen_batch_mode_keeps_first_read_while_default_reloads_edits() {
        if let Some(mode) = std::env::var_os("R_INTERFACE_TEST_FROZEN_CHILD") {
            let frozen = mode == "frozen";
            let dir = std::path::PathBuf::from(std::env::var_os("R_INTERFACE_TEST_FROZEN_DIR").unwrap());
            let root = dir.join("root");
            let mod_file = root.join("ReplicatedStorage/Val.luau");
            let fixture = dir.join("fix.luau");
            let run_one = || {
                let repo = crate::engine::default_repo();
                let args = parse(&[
                    "--repo".into(), repo.to_string_lossy().into_owned(),
                    "--roots".into(), root.to_string_lossy().into_owned(),
                    "--fixture".into(), fixture.to_string_lossy().into_owned(),
                    "--viewport".into(), "200x100".into(), "--time".into(), "0.05".into(), "--no-snapshots".into(),
                ]).unwrap();
                let out = run_once(&args).unwrap();
                out.scene["nodes"].as_array().unwrap().iter()
                    .find_map(|n| n["props"]["text"].as_str().map(str::to_string))
                    .unwrap_or_default()
            };
            super::super::lua::modules::reuse_compiled_modules();
            super::super::lua::modules::set_batch_frozen(frozen);
            let first = run_one();
            std::fs::write(&mod_file, "return \"edited-v2-longer\"").unwrap();
            let second = run_one();
            super::super::lua::modules::set_batch_frozen(false);
            if frozen {
                assert_eq!(first, "initial-v1");
                assert_eq!(second, "initial-v1", "--frozen must keep the first-read cached module");
            } else {
                assert_eq!(first, "initial-v1");
                assert_eq!(second, "edited-v2-longer", "default mode must reload edited modules");
            }
            return;
        }
        let dir = crate::test_dirs::unique("r-interface-frozen-test");
        let root = dir.join("root");
        std::fs::create_dir_all(root.join("ReplicatedStorage")).unwrap();
        let fixture = dir.join("fix.luau");
        std::fs::write(
            &fixture,
            "return function(Target)\n\tlocal L = Instance.new('TextLabel')\n\tL.Size = UDim2.fromOffset(100, 30)\n\tL.Text = require(game:GetService('ReplicatedStorage').Val)\n\tL.Parent = Target\nend\n",
        ).unwrap();
        let exe = std::env::current_exe().unwrap();
        for mode in ["default", "frozen"] {
            std::fs::write(root.join("ReplicatedStorage/Val.luau"), "return \"initial-v1\"").unwrap();
            let output = std::process::Command::new(&exe)
                .args(["engine::cli::lifetime_tests::frozen_batch_mode_keeps_first_read_while_default_reloads_edits", "--exact", "--nocapture", "--test-threads=1"])
                .env("R_INTERFACE_TEST_FROZEN_CHILD", mode)
                .env("R_INTERFACE_TEST_FROZEN_DIR", &dir)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "frozen child ({mode}) failed:\n{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Closing a story and opening it again (the desktop app's story switch, Reload and Restart:
    /// a new Host each time, the old one dropped) starts from nothing and leaves nothing: every
    /// closed story's VM and engine are freed, with every instance it made. (The process's memory
    /// over reopens is measured by tools/native-app/scroll-bench.mjs --script reopen: other tests
    /// share this test process.)
    #[test]
    fn reopening_a_story_frees_the_previous_one() {
        let repo = crate::engine::default_repo();
        let args = parse(&[
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
            "--fixture".into(), repo.join("fixtures/live-scroll.luau").to_string_lossy().into_owned(),
            "--viewport".into(), "400x300".into(), "--time".into(), "0.1".into(), "--no-snapshots".into(),
            "--session".into(), "1".into(),
        ]).unwrap();
        let mut instances = Vec::new();
        for _ in 0..40 {
            let mut host = Host::start(&args).unwrap();
            let ready = host.mount(&args).unwrap();
            assert_eq!(ready["type"], "ready", "{ready}");
            let mut last = Json::Null;
            for _ in 0..4 {
                last = host.handle(&json!({ "cmd": "frame", "dt": 1.0 / 60.0, "events": [] })).unwrap();
            }
            instances.push(last["timings"]["instances"].as_u64().unwrap());
            let (engine, lua) = (Rc::downgrade(&host.engine), host.lua.weak());
            drop(host);
            assert!(lua.try_upgrade().is_none(), "the Luau VM outlived its story");
            assert!(engine.upgrade().is_none(), "the engine outlived its story ({} strong references)", engine.strong_count());
        }
        assert!(instances.iter().all(|&count| count == instances[0] && count > 900), "every open starts from the same instances: {instances:?}");
    }
}

#[cfg(test)]
mod kept_tests {
    use super::*;

    fn args(fixture: &std::path::Path, roots: &std::path::Path, extra: &[&str]) -> Args {
        let repo = crate::engine::default_repo();
        let mut argv: Vec<String> = vec![
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), roots.to_string_lossy().into_owned(),
            "--fixture".into(), fixture.to_string_lossy().into_owned(),
            "--viewport".into(), "800x520".into(), "--no-snapshots".into(),
        ];
        argv.extend(extra.iter().map(|arg| arg.to_string()));
        parse(&argv).unwrap()
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        crate::engine::default_repo().join("fixtures").join(name)
    }

    fn oracle_root() -> std::path::PathBuf {
        crate::engine::default_repo().join("tools/tests/oracle-root")
    }

    /// The scene as two runs of one moment must both write it: all of it but the wall-clock timings
    fn comparable(output: &SceneOutput) -> String {
        let mut scene = output.scene.clone();
        if let Some(diagnostics) = scene.get_mut("diagnostics").and_then(Json::as_object_mut) {
            diagnostics.remove("timings");
        }
        serde_json::to_string(&scene).unwrap()
    }

    /// Where two scenes first differ (a node's path or a top-level field), for the assertion message
    fn first_difference(a: &str, b: &str) -> String {
        let (a, b): (Json, Json) = (serde_json::from_str(a).unwrap(), serde_json::from_str(b).unwrap());
        let (nodes_a, nodes_b) = (a["nodes"].as_array().cloned().unwrap_or_default(), b["nodes"].as_array().cloned().unwrap_or_default());
        if let Some((x, y)) = nodes_a.iter().zip(&nodes_b).find(|(x, y)| x != y) {
            return format!("node {}: {x} vs {y}", x["path"]);
        }
        if nodes_a.len() != nodes_b.len() {
            return format!("{} nodes vs {}", nodes_a.len(), nodes_b.len());
        }
        let keys: Vec<&String> = a.as_object().unwrap().keys().filter(|key| a[key.as_str()] != b[key.as_str()]).collect();
        format!("fields {keys:?}")
    }

    fn resumed(kept: &mut Kept, args: &Args) -> SceneOutput {
        match kept.resume(args, false) {
            Resumed::Ran(output) => output.unwrap(),
            Resumed::Refused(why) => panic!("refused: {why}"),
        }
    }

    /// A kept run gone on to later moments writes the scene a run from the start writes at each of them:
    /// nodes, layers, fonts, images, status, script output and diagnostics (timings apart), with tweens,
    /// springs and Vide springs moving in between; the same moment again is the same scene, an earlier one
    /// is refused
    #[test]
    fn a_kept_run_goes_on_as_a_run_from_the_start() {
        let root = oracle_root();
        for name in ["anim-tweens.luau", "anim-mount.luau"] {
            let at = |time: &str| args(&fixture(name), &root, &["--time", time]);
            let (first, mut kept) = Preloaded::load(&at("0.1")).unwrap().run_kept(&at("0.1")).unwrap();
            assert_eq!(kept.refusal(), None, "{name}");
            let fresh = comparable(&run_once(&at("0.1")).unwrap());
            assert!(comparable(&first) == fresh, "{name} at 0.1: {}", first_difference(&comparable(&first), &fresh));
            for time in ["0.1167", "0.5", "0.5", "1.25", "2.0167"] {
                let output = comparable(&resumed(&mut kept, &at(time)));
                let fresh = comparable(&run_once(&at(time)).unwrap());
                assert!(output == fresh, "{name} at {time}: {}", first_difference(&output, &fresh));
                assert_eq!(kept.refusal(), None, "{name} at {time}");
            }
            assert!(matches!(kept.resume(&at("1.0"), false), Resumed::Refused(why) if why.contains("before")), "{name}: an earlier moment");
        }
    }

    /// Other options (controls, viewport, background) are refused; the run is left as it was
    #[test]
    fn other_options_are_refused() {
        let root = oracle_root();
        let at = |extra: &[&str]| args(&fixture("anim-tweens.luau"), &root, extra);
        let (_, mut kept) = Preloaded::load(&at(&["--time", "0.2"])).unwrap().run_kept(&at(&["--time", "0.2"])).unwrap();
        for other in [&["--time", "0.5", "--background", "10,20,30"][..], &["--time", "0.5", "--controls", "{\"A\":1}"], &["--time", "0.5", "--scale", "2"]] {
            assert!(matches!(kept.resume(&at(other), false), Resumed::Refused(why) if why == "other options"), "{other:?}");
        }
        let output = comparable(&resumed(&mut kept, &at(&["--time", "0.5"])));
        assert_eq!(output, comparable(&run_once(&at(&["--time", "0.5"])).unwrap()));
    }

    /// With --actions: a later render lists the actions dispatched so far first and adds later ones,
    /// which run as the clock reaches them, as in a run from the start; a list that changes a
    /// dispatched one, or adds one at or before the moment the run stands at, is refused; a run whose
    /// timeline ran an action at the capture instead of at its own later time is not gone on from
    #[test]
    fn a_kept_run_goes_on_with_later_actions() {
        let root = oracle_root();
        let text = std::fs::read_to_string(fixture("interaction-textbox.actions.json")).unwrap();
        let all: Vec<Json> = serde_json::from_str(&text).unwrap();
        let until = |time: f64| serde_json::to_string(&all.iter().filter(|action| action["t"].as_f64().unwrap() <= time).collect::<Vec<_>>()).unwrap();
        let at = |time: &str, actions: &str| args(&fixture("interaction-textbox.luau"), &root, &["--time", time, "--actions", actions]);
        let (first, mut kept) = Preloaded::load(&at("0.2", &until(0.2))).unwrap().run_kept(&at("0.2", &until(0.2))).unwrap();
        assert_eq!(kept.refusal(), None);
        assert_eq!(comparable(&first), comparable(&run_once(&at("0.2", &until(0.2))).unwrap()));
        let changed = until(0.2).replacen("400", "401", 1);
        assert!(matches!(kept.resume(&at("0.3", &changed), false), Resumed::Refused(why) if why == "other actions"));
        let early = serde_json::to_string(&[all[0].clone(), all[1].clone(), all[2].clone(), all[3].clone(), json!({"t": 0.2000000001, "type": "move", "x": 10, "y": 10})]).unwrap();
        assert!(matches!(kept.resume(&at("0.3", &early), false), Resumed::Refused(why) if why.contains("at or before")));
        for time in [0.3, 0.45, 0.7] {
            let actions = until(time);
            let output = comparable(&resumed(&mut kept, &at(&time.to_string(), &actions)));
            let fresh = comparable(&run_once(&at(&time.to_string(), &actions)).unwrap());
            assert!(output == fresh, "at {time}: {}", first_difference(&output, &fresh));
        }
        // 0.0167 is a hair past frame 1, where the capture runs it: a later run would run it at frame 2
        let clamped = at("0.0167", "[{\"t\":0.0167,\"type\":\"move\",\"x\":5,\"y\":5}]");
        let (_, kept) = Preloaded::load(&clamped).unwrap().run_kept(&clamped).unwrap();
        assert!(kept.refusal().is_some_and(|why| why.contains("its own later time")), "{:?}", kept.refusal());
    }

    /// A run is not gone on from once a file it read changed: the fixture itself (read by the mount)
    /// or a module it required
    #[test]
    fn a_changed_file_ends_a_kept_run() {
        let directory = crate::test_dirs::unique("r-interface-kept");
        let root = directory.join("root");
        std::fs::create_dir_all(root.join("ReplicatedStorage")).unwrap();
        let module = root.join("ReplicatedStorage").join("KeptText.luau");
        std::fs::write(&module, "return \"one\"\n").unwrap();
        let shown = directory.join("shown.luau");
        std::fs::write(&shown, "return function(Target)\n\tlocal Label = Instance.new(\"TextLabel\")\n\tLabel.Size = UDim2.fromOffset(200, 40)\n\tLabel.Text = require(game:GetService(\"ReplicatedStorage\").KeptText)\n\tLabel.Parent = Target\nend\n").unwrap();
        let at = |time: &str| args(&shown, &root, &["--time", time]);
        let (_, mut kept) = Preloaded::load(&at("0.1")).unwrap().run_kept(&at("0.1")).unwrap();
        resumed(&mut kept, &at("0.2"));
        std::fs::write(&module, "return \"two!\"\n").unwrap();
        assert!(matches!(kept.resume(&at("0.3"), false), Resumed::Refused(why) if why.contains("KeptText.luau changed")));
        let (_, mut kept) = Preloaded::load(&at("0.1")).unwrap().run_kept(&at("0.1")).unwrap();
        resumed(&mut kept, &at("0.2"));
        std::fs::write(&shown, format!("{}\n-- edited\n", std::fs::read_to_string(&shown).unwrap())).unwrap();
        // (the fixture is no project file: it is checked even when the roots are known unchanged)
        assert!(matches!(kept.resume(&at("0.3"), true), Resumed::Refused(why) if why.contains("shown.luau changed")));
        let _ = std::fs::remove_dir_all(directory);
    }
}

#[cfg(test)]
mod work_clock_tests {
    use super::*;

    /// The same loop in a plain module and a `--!native` one, timed with os.clock on a Heartbeat (the work before
    /// the first frame is not charged)
    const LOOP: &str = "local Data = {}\nfor Index = 1, 64 do\n\tData[Index] = { Value = Index }\nend\nreturn function()\n\tlocal Sum = 0\n\tfor _ = 1, 400 do\n\t\tfor Index = 1, 64 do\n\t\t\tSum += Data[Index].Value\n\t\tend\n\tend\n\treturn Sum\nend\n";
    const FIXTURE: &str = "return function(Target)\n\tlocal ReplicatedStorage = game:GetService(\"ReplicatedStorage\")\n\tlocal Plain = require(ReplicatedStorage.Plain)\n\tlocal Native = require(ReplicatedStorage.Native)\n\tgame:GetService(\"RunService\").Heartbeat:Once(function()\n\t\tlocal Start = os.clock()\n\t\tPlain()\n\t\tlocal Middle = os.clock()\n\t\tNative()\n\t\tlocal Finish = os.clock()\n\t\tprint(string.format(\"plain %.9f native %.9f\", Middle - Start, Finish - Middle))\n\tend)\nend\n";

    fn timed(output: &[Json]) -> String {
        let line = output.iter().filter_map(|entry| entry["message"].as_str()).find(|message| message.starts_with("plain "));
        line.unwrap_or_else(|| panic!("no timing printed: {output:?}")).to_string()
    }

    /// Every host runs a script's Luau as a client and the emulator's `record` do, charged on the work clock: a
    /// one-shot `engine` run (and so a batch job), `render` and the render service, a standby VM and the desktop
    /// app's session read the same os.clock for the same loop, and a `--!native` module's copy of it costs less
    /// (native code's prices). Natively compiled modules were charged nothing (both readings 0)
    #[test]
    fn every_host_charges_a_scripts_luau_alike() {
        let directory = crate::test_dirs::unique("r-interface-clock");
        let root = directory.join("root");
        std::fs::create_dir_all(root.join("ReplicatedStorage")).unwrap();
        std::fs::write(root.join("ReplicatedStorage").join("Plain.luau"), LOOP).unwrap();
        std::fs::write(root.join("ReplicatedStorage").join("Native.luau"), format!("--!native\n{LOOP}")).unwrap();
        let fixture = directory.join("clock.luau");
        std::fs::write(&fixture, FIXTURE).unwrap();
        let repo = crate::engine::default_repo();
        let argv = |extra: &[&str]| -> Args {
            let mut list: Vec<String> = vec![
                "--repo".into(), repo.to_string_lossy().into_owned(),
                "--roots".into(), root.to_string_lossy().into_owned(),
                "--fixture".into(), fixture.to_string_lossy().into_owned(),
                "--viewport".into(), "400x300".into(), "--time".into(), "0.1".into(), "--no-snapshots".into(),
            ];
            list.extend(extra.iter().map(|arg| arg.to_string()));
            parse(&list).unwrap()
        };
        let output = |scene: &Json| scene["diagnostics"]["output"].as_array().cloned().unwrap_or_default();

        let once = timed(&output(&run_once(&argv(&[])).unwrap().scene));
        let standby = timed(&output(&Preloaded::load(&argv(&[])).unwrap().run(&argv(&[])).unwrap().scene));
        let file = directory.join("scene.json");
        assert_eq!(run(argv(&["--out", &file.to_string_lossy()])).unwrap(), 0);
        let engine_run = timed(&output(&serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap()));
        let session = argv(&["--session", "1"]);
        let mut host = Host::start(&session).unwrap();
        host.mount(&session).unwrap();
        for _ in 0..6 {
            host.handle(&json!({ "cmd": "frame", "dt": 1.0 / 60.0, "events": [] })).unwrap();
        }
        let lines: Vec<Json> = host.engine.state.borrow().output.entries.iter().map(|entry| json!({ "message": entry.message })).collect();
        let app = timed(&lines);
        drop(host);
        let _ = std::fs::remove_dir_all(&directory);

        let numbers: Vec<f64> = once.split_whitespace().filter_map(|word| word.parse().ok()).collect();
        let (plain, native) = (numbers[0], numbers[1]);
        assert!(plain > 50e-6 && native > 0.0 && native < plain / 1.5, "plain {plain} s, native {native} s");
        assert_eq!(standby, once, "a standby VM");
        assert_eq!(engine_run, once, "r-interface engine");
        assert_eq!(app, once, "the desktop app's session");
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;

    fn probe(extra: &[&str]) -> Result<String, String> {
        let repo = crate::engine::default_repo();
        let mut list: Vec<String> = vec![
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
            "--fixture".into(), repo.join("fixtures/device-probe.luau").to_string_lossy().into_owned(),
            "--viewport".into(), "400x300".into(), "--time".into(), "0".into(), "--no-snapshots".into(),
        ];
        list.extend(extra.iter().map(|arg| arg.to_string()));
        let args = parse(&list)?;
        Ok(run_once(&args)?.text)
    }

    /// `--device` and `--topbar-inset` reach the scripts: UserInputService reports the device's
    /// input and GuiService:GetGuiInset() the inset, and a default ScreenGui (CoreUISafeInsets)
    /// starts below the inset while the story's (IgnoreGuiInset) does not. Scripts read
    /// AbsolutePosition measured from below the inset, as in Roblox: the story's gui at -inset, the
    /// default one at 0 and the inset shorter. Without them a run is Studio's edit-mode desktop.
    #[test]
    fn the_device_and_inset_reach_the_scripts() {
        let desktop = probe(&[]).unwrap();
        // (the label draws the device's and the story's values; the session's are printed: fixtures/device-probe.luau)
        assert!(desktop.contains("touch=false mouse=true keyboard=true inset=0 story=0 gui=0"), "{desktop}");
        assert!(desktop.contains("gamepad=false last=Focus gui height=300"), "{desktop}");
        let phone = probe(&["--device", "touch", "--topbar-inset", "58"]).unwrap();
        assert!(phone.contains("touch=true mouse=false keyboard=false inset=58 story=-58 gui=0"), "{phone}");
        assert!(phone.contains("gamepad=false last=Touch gui height=242"), "{phone}");
        let pad = probe(&["--device", "gamepad"]).unwrap();
        assert!(pad.contains("gamepad=true last=Gamepad1"), "{pad}");
        // (a phone is the engine's touch device with a phone's work-clock prices: r-engine --device phone)
        let handset = probe(&["--device", "phone"]).unwrap();
        assert!(handset.contains("touch=true mouse=false keyboard=false inset="), "{handset}");
        assert!(handset.contains("gamepad=false last=Touch"), "{handset}");
        assert!(probe(&["--device", "console"]).unwrap_err().contains("--device"));
    }

    fn flow(device: &str) -> String {
        let repo = crate::engine::default_repo();
        let list: Vec<String> = vec![
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
            "--fixture".into(), repo.join("fixtures/input-device-flow.luau").to_string_lossy().into_owned(),
            "--viewport".into(), "400x300".into(), "--time".into(), "0.2".into(), "--no-snapshots".into(),
            "--device".into(), device.into(),
        ];
        run_once(&parse(&list).unwrap()).unwrap().text
    }

    /// PreferredInput and the glyph lookup follow the device; ContextActionService runs by priority,
    /// Pass goes on and Sink stops (gameProcessedEvent), a bind cancels the top binding of its inputs,
    /// and the selected button takes ButtonA before any binding (measured, U01); GuiService:Select takes
    /// a selectable descendant; a finger is one Touch InputObject.
    #[test]
    fn controller_and_touch_input_reach_the_scripts() {
        let pad = flow("gamepad");
        assert!(pad.contains("preferred=Gamepad glyph=rbxasset://textures/ui/Controls/XboxController/ButtonRT@2x.png"), "{pad}");
        // (High's and Under's binds cancel Low and Sinks, the top bindings of their keys: r-engine's measured rule; then
        // GuiService:Select's selection cancels Low, ButtonA's top binding, as a 0.747 client's start does: U-CAS-NAV-CANCEL)
        assert!(pad.contains("low:Cancel sinks low:Cancel selected=First"), "{pad}");
        assert!(pad.contains("high:Begin:Gamepad1 low:Begin down=true high:End:Gamepad1 low:End"), "{pad}");
        assert!(pad.contains("sinks processed=true sinks"), "{pad}");
        // (ButtonA is the selected button's, Low never gets it; UnbindAction("Low") calls Low with Cancel, as a 0.747
        // client does: notes/interaction.md "ContextActionService delivery")
        assert!(pad.contains("sinks activated low:Cancel activated activated"), "{pad}");
        let phone = flow("touch");
        assert!(phone.contains("preferred=Touch"), "{phone}");
        assert!(phone.contains("touch=Touch same=true"), "{phone}");
        let handset = flow("phone");
        assert!(handset.contains("preferred=Touch"), "{handset}");
        assert!(handset.contains("touch=Touch same=true"), "{handset}");
        assert!(flow("desktop").contains("preferred=KeyboardAndMouse glyph= "), "desktop");
    }

    /// Runs on different devices or insets never share a standby VM.
    #[test]
    fn the_device_and_inset_are_startup_options() {
        let base = parse(&["--viewport".into(), "400x300".into()]).unwrap();
        let touch = parse(&["--viewport".into(), "400x300".into(), "--device".into(), "touch".into()]).unwrap();
        let inset = parse(&["--viewport".into(), "400x300".into(), "--topbar-inset".into(), "58".into()]).unwrap();
        assert_ne!(startup_key(&base), startup_key(&touch));
        assert_ne!(startup_key(&base), startup_key(&inset));
    }
}

#[cfg(test)]
mod background_tests {
    use super::*;

    /// `--background transparent` exports no background (render.png keeps the UI's coverage as
    /// alpha); a colour still exports its channels. The background is a run's own option: both
    /// runs share a preloaded VM.
    #[test]
    fn a_transparent_background_exports_none() {
        let repo = crate::engine::default_repo();
        let args = |background: &str| {
            parse(&[
                "--repo".into(), repo.to_string_lossy().into_owned(),
                "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
                "--fixture".into(), repo.join("fixtures/corners.luau").to_string_lossy().into_owned(),
                "--viewport".into(), "400x300".into(), "--time".into(), "0".into(), "--no-snapshots".into(),
                "--background".into(), background.into(),
            ])
            .unwrap()
        };
        let transparent = args("transparent");
        assert!(transparent.transparent && transparent.background.is_none());
        assert_eq!(run_once(&transparent).unwrap().scene["background"], Json::Null);
        let colour = args("51,102,153");
        assert!(!colour.transparent && colour.background.is_some());
        assert_eq!(run_once(&colour).unwrap().scene["background"].as_array().map(Vec::len), Some(3));
        assert_eq!(startup_key(&transparent), startup_key(&colour));
    }

    /// `--background sky` carries the sky's descriptor (sky.rs): the place's Lighting with every property Studio saves
    /// (ClockTime left out: r-object reads it before TimeOfDay, and r-engine keeps the time in TimeOfDay) and what is under it, seen
    /// from a new Camera; r-object reads its instances as a ViewportFrame snapshot's. A Grey (colour) run's scene has no `sky`:
    /// it costs nothing new. The backdrop is the run's own option: both runs share a preloaded VM.
    #[test]
    fn a_sky_background_carries_the_place_s_lighting() {
        let repo = crate::engine::default_repo();
        let args = |extra: &[&str]| {
            let mut argv: Vec<String> = vec![
                "--repo".into(), repo.to_string_lossy().into_owned(),
                "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
                "--fixture".into(), repo.join("fixtures/corners.luau").to_string_lossy().into_owned(),
                "--viewport".into(), "400x300".into(), "--time".into(), "0".into(), "--no-snapshots".into(),
            ];
            argv.extend(extra.iter().map(|arg| arg.to_string()));
            parse(&argv).unwrap()
        };
        let sky = args(&["--background", "sky", "--instance", "Lighting/Sky=Sky"]);
        assert!(sky.sky && !sky.transparent);
        let scene = run_once(&sky).unwrap().scene;
        let descriptor = &scene["sky"];
        assert_eq!(descriptor["version"], super::super::sky::VERSION);
        assert_eq!(descriptor["camera"], super::super::sky::default_camera());
        let instances = descriptor["instances"].as_array().unwrap();
        let lighting = instances.iter().find(|instance| instance["class"] == "Lighting").expect("Lighting");
        assert_eq!(lighting["parent"], 0);
        for name in ["TimeOfDay", "Ambient", "OutdoorAmbient", "Brightness", "GeographicLatitude", "EnvironmentSpecularScale"] {
            assert!(lighting["properties"].get(name).is_some(), "Lighting.{name}: {lighting}");
        }
        assert!(lighting["properties"].get("ClockTime").is_none(), "{lighting}");
        let own = instances.iter().find(|instance| instance["class"] == "Sky").expect("the place's Sky");
        assert_eq!(own["parent"], lighting["id"]);
        // rbx-dom's database 741 migrates Sky's ContentId faces (SkyboxBk, ...) to Content ones; r-object draws either name
        assert!(own["properties"].get("SkyboxBackContent").is_some() && own["properties"].get("StarCount").is_some(), "{own}");
        #[cfg(feature = "desktop")]
        for instance in instances {
            serde_json::from_value::<r_object::viewport::Instance>(instance.clone()).unwrap_or_else(|error| panic!("{error}: {instance}"));
        }
        // the sky alone tells a backdrop from another (the Grey fill stays the frame's clear colour)
        let grey = args(&["--background", "51,102,153"]);
        assert!(!grey.sky);
        assert!(run_once(&grey).unwrap().scene.get("sky").is_none());
        let plain_sky = args(&["--background", "sky"]);
        assert_eq!(startup_key(&plain_sky), startup_key(&grey));
        assert!(args(&["--background", "sky", "--background", "transparent"]).transparent);
    }
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    fn args(fixture: &std::path::Path, extra: &[&str]) -> Args {
        let repo = crate::engine::default_repo();
        let mut argv: Vec<String> = vec![
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
            "--fixture".into(), fixture.to_string_lossy().into_owned(),
            "--viewport".into(), "300x240".into(), "--time".into(), "0".into(), "--no-snapshots".into(),
        ];
        argv.extend(extra.iter().map(|s| s.to_string()));
        parse(&argv).unwrap()
    }

    /// The exported layers in draw order (the renderer's: pass, then DisplayOrder, stable) by root name.
    fn drawn(scene: &Json) -> Vec<String> {
        let names: std::collections::HashMap<u64, &str> = scene["nodes"].as_array().into_iter().flatten()
            .filter_map(|n| Some((n["id"].as_u64()?, n["name"].as_str()?))).collect();
        let mut layers: Vec<&Json> = scene["layers"].as_array().into_iter().flatten().collect();
        layers.sort_by(|a, b| crate::scene::layer_pass(a).cmp(&crate::scene::layer_pass(b))
            .then(a["displayOrder"].as_f64().unwrap_or(0.).total_cmp(&b["displayOrder"].as_f64().unwrap_or(0.))));
        layers.iter().map(|l| names.get(&l["root"].as_u64().unwrap()).copied().unwrap_or("?").to_string()).collect()
    }

    /// `--all-layers` draws the PlayerGui pass under CoreGui's, then by DisplayOrder, ties by when a
    /// ScreenGui was last parented or enabled (fixtures/screen-layers.luau: Low was re-enabled last),
    /// looking through Folders and leaving out disabled ScreenGuis and SurfaceGuis. Without it only the
    /// story gui is exported, as before.
    #[test]
    fn all_layers_draw_in_roblox_order() {
        let fixture = crate::engine::default_repo().join("fixtures/screen-layers.luau");
        let all = run_once(&args(&fixture, &["--all-layers", "1"])).unwrap();
        assert_eq!(all.status, "ok");
        assert_eq!(drawn(&all.scene), ["Mid", "Nested", "Low", "High", "Core", "RInterfaceStory"]);
        let player_gui: Vec<bool> = all.scene["layers"].as_array().unwrap().iter().map(|l| l["playerGui"] == Json::Bool(true)).collect();
        assert_eq!(player_gui.iter().filter(|&&p| p).count(), 4);
        let story = run_once(&args(&fixture, &[])).unwrap();
        assert_eq!(drawn(&story.scene), ["RInterfaceStory"]);
        assert!(story.scene["layers"][0].get("playerGui").is_none());
        let all_args = args(&fixture, &["--all-layers", "1"]);
        assert_eq!(startup_key(&all_args), startup_key(&args(&fixture, &[])));
    }

    /// A live `--all-layers` session finds the screen's layers again each frame that changed: a ScreenGui parented into the
    /// PlayerGui after the mount and one enabled after it are exported and drawn, as a client draws them (`r-interface play` draws a
    /// client's PlayerGui as it comes: StarterGui's copies at the spawn, a game's HUD built later). Before, the layers were
    /// the mount's for the whole session.
    #[test]
    fn a_session_draws_screen_guis_that_come_after_the_mount() {
        const FIXTURE: &str = r#"return function(_Target)
	local PlayerGui = game:GetService("Players").LocalPlayer.PlayerGui
	local function Layer(Name)
		local Gui = Instance.new("ScreenGui")
		Gui.Name = Name
		local Box = Instance.new("Frame")
		Box.Name = Name .. "Box"
		Box.Size = UDim2.fromOffset(40, 40)
		Box.Parent = Gui
		return Gui
	end
	local Off = Layer("Off")
	Off.Enabled = false
	Off.Parent = PlayerGui
	Layer("Early").Parent = PlayerGui
	task.delay(0.05, function()
		Layer("Late").Parent = PlayerGui
		Off.Enabled = true
	end)
end
"#;
        let directory = crate::test_dirs::unique("r-interface-late-layers");
        std::fs::create_dir_all(&directory).unwrap();
        let fixture = directory.join("late.luau");
        std::fs::write(&fixture, FIXTURE).unwrap();
        let session = args(&fixture, &["--all-layers", "1", "--session", "1"]);
        let mut host = Host::start(&session).unwrap();
        host.mount(&session).unwrap();
        let mut sent = Vec::new();
        for _ in 0..6 {
            let reply = host.handle(&json!({ "cmd": "frame", "dt": 1.0 / 60.0, "events": [] })).unwrap();
            sent.extend(reply["delta"]["nodes"].as_array().into_iter().flatten().filter_map(|node| node["name"].as_str().map(str::to_string)));
        }
        let scene = host.handle(&json!({ "cmd": "scene" })).unwrap();
        drop(host);
        let _ = std::fs::remove_dir_all(&directory);
        assert!(["LateBox", "OffBox"].iter().all(|name| sent.iter().any(|item| item.as_str() == *name)), "the frames sent {sent:?}");
        let drawn = drawn(&scene["scene"]);
        assert!(["Early", "Late", "Off", "RInterfaceStory"].iter().all(|name| drawn.iter().any(|layer| layer.as_str() == *name)), "{drawn:?}");
    }

    /// A tab is four spaces of its run's face and size, drawn as nothing (a 0.747 client: fixtures/text-probe-tabs.luau):
    /// plain, several, alone, in a rich run of another size and in a TextBox. The test font stands in for Studio's (beside
    /// "|", which it kerns with no space: a tab beside a letter a face kerns with a space is not measured).
    #[test]
    fn a_tab_is_four_spaces() {
        let directory = crate::test_dirs::unique("r-interface-tabs");
        std::fs::create_dir_all(&directory).unwrap();
        let fixture = directory.join("tabs.luau");
        std::fs::write(&fixture, r#"return function(Target)
	local function Width(Text, Rich, Class)
		local L = Instance.new(Class or "TextLabel")
		L.Size = UDim2.fromOffset(280, 60)
		L.TextSize = 24
		L.RichText = Rich or false
		L.Text = Text
		L.Parent = Target
		return L.TextBounds.X
	end
	local Same = {}
	for _, Pair in { { "|\t|", "|    |" }, { "\t|", "    |" }, { "Hello\t\t|", "Hello        |" } } do
		table.insert(Same, tostring(Width(Pair[1]) == Width(Pair[2])))
	end
	table.insert(Same, tostring(Width("A<font size=\"40\">\t</font>B", true) == Width("A<font size=\"40\">    </font>B", true)))
	table.insert(Same, tostring(Width("|\t|", false, "TextBox") == Width("|    |", false, "TextBox")))
	table.insert(Same, tostring(Width("A\tB") > Width("AB") + 10))
	print("tabs " .. table.concat(Same, " "))
end
"#).unwrap();
        let output = run_once_with_fonts(&args(&fixture, &[]), &own_fonts(&directory, &crate::engine::default_repo())).unwrap();
        assert!(output.text.contains("tabs true true true true true true"), "{}", output.text);
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// `--load Service/Name=<file.rbxm>` puts a model's top-level instances (two ScreenGuis here, as a
    /// SerializationService blob of a PlayerGui's children holds) in a Folder at that path for the
    /// fixture to clone; a path that does not start with a service is an error.
    #[test]
    fn load_puts_a_model_in_a_folder() {
        use rbx_dom_weak::{InstanceBuilder, WeakDom, types::{UDim, UDim2}};
        let directory = crate::test_dirs::unique("r-interface-load");
        std::fs::create_dir_all(&directory).unwrap();
        let frame = |name: &str| InstanceBuilder::new("Frame").with_name(name).with_property("Size", UDim2::new(UDim::new(0., 50), UDim::new(0., 40)));
        let dom = WeakDom::new(InstanceBuilder::new("DataModel")
            .with_child(InstanceBuilder::new("ScreenGui").with_name("First").with_child(frame("A")))
            .with_child(InstanceBuilder::new("ScreenGui").with_name("Second").with_child(frame("B"))));
        let model = directory.join("blob.rbxm");
        let mut bytes = Vec::new();
        rbx_binary::to_writer(&mut bytes, &dom, dom.root().children()).unwrap();
        std::fs::write(&model, bytes).unwrap();
        let fixture = directory.join("clone.luau");
        std::fs::write(&fixture, "return function()\n\tlocal Blob = game:GetService('ServerStorage').Saved.Blob\n\tassert(Blob:IsA('Folder') and #Blob:GetChildren() == 2)\n\tfor _, Gui in Blob:GetChildren() do Gui:Clone().Parent = game:GetService('Players').LocalPlayer.PlayerGui end\nend\n").unwrap();
        let load = format!("ServerStorage/Saved/Blob={}", model.to_string_lossy());
        let output = run_once(&args(&fixture, &["--all-layers", "1", "--load", &load])).unwrap();
        assert_eq!(output.status, "ok", "{}", output.text);
        assert_eq!(drawn(&output.scene), ["First", "Second", "RInterfaceStory"]);
        let bad = format!("Saved/Blob={}", model.to_string_lossy());
        assert!(run_once(&args(&fixture, &["--load", &bad])).err().unwrap().contains("not a service"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// `--load` and `--model` read a Roblox archive (.rbx) as the model it holds, with the values its writer kept outside
    /// the scene put back (here a label's long Text, which the stored scene alone reads as empty). The label draws with
    /// the test's own font, so it draws on a machine with no Studio install too.
    #[test]
    fn load_and_model_read_an_archive_with_its_values() {
        use rbx_dom_weak::{InstanceBuilder, WeakDom, types::{UDim, UDim2}};
        let directory = crate::test_dirs::unique("r-interface-load-archive");
        std::fs::create_dir_all(&directory).unwrap();
        let text = "abcdefghij".repeat(30);
        let label = || InstanceBuilder::new("TextLabel").with_name("Long").with_property("Text", text.clone()).with_property("Size", UDim2::new(UDim::new(0., 300), UDim::new(0., 40)));
        let archive = |dom: WeakDom, file: &str| {
            let mut bytes = Vec::new();
            rbx_binary::to_writer(&mut bytes, &dom, dom.root().children()).unwrap();
            let file = directory.join(file);
            std::fs::write(&file, r_object_archive::Builder::model(bytes).externalize(256).build().unwrap()).unwrap();
            file
        };
        let model = archive(WeakDom::new(InstanceBuilder::new("DataModel").with_child(InstanceBuilder::new("ScreenGui").with_name("Saved").with_child(label()))), "blob.rbx");
        let alone = archive(WeakDom::new(InstanceBuilder::new("DataModel").with_child(label())), "label.rbx");
        let fixture = directory.join("check.luau");
        std::fs::write(&fixture, format!("return function()
	local Long = game:GetService('ServerStorage').Saved.Blob.Saved.Long
	assert(#Long.Text == {}, 'Text read as ' .. #Long.Text .. ' characters')
end
", text.len())).unwrap();
        let load = format!("ServerStorage/Saved/Blob={}", model.to_string_lossy());
        let output = run_once(&args(&fixture, &["--load", &load])).unwrap();
        assert_eq!(output.status, "ok", "{}", output.text);
        let mut model_args = args(&fixture, &[]);
        (model_args.fixture, model_args.model) = (None, Some(alone.to_string_lossy().into_owned()));
        let output = run_once_with_fonts(&model_args, &own_fonts(&directory, &crate::engine::default_repo())).unwrap();
        assert_eq!(output.status, "ok", "{}", output.text);
        let glyphs: usize = output.scene["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|node| node["path"].as_str().is_some_and(|path| path.ends_with(".Long")))
            .flat_map(|node| node["text"]["lines"].as_array().cloned().unwrap_or_default())
            .map(|line| line["glyphs"].as_array().map_or(0, Vec::len))
            .sum();
        assert!(glyphs > 0, "the label draws its text: {}", output.text);
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// `--glyph-scale`: the GUI is laid out and its text rasterized at the glyph scale, the picture drawn at `--scale`
    /// (a 0.747 client draws a SurfaceGui's text so, from one texel per canvas pixel: notes/text.md "Text on a
    /// SurfaceGui in a client"). The scene's text is the text of a run at the glyph scale; its header names both scales.
    #[test]
    fn a_glyph_scale_lays_text_out_at_that_scale() {
        let directory = crate::test_dirs::unique("r-interface-glyph-scale");
        std::fs::create_dir_all(&directory).unwrap();
        let fixture = directory.join("labels.luau");
        std::fs::write(&fixture, r#"return function(Target)
	for Index, Size in { 4, 7, 12 } do
		local L = Instance.new("TextLabel")
		L.Name = `T{Size}`
		L.Position = UDim2.fromOffset(2, Index * 16)
		L.Size = UDim2.fromOffset(60, Size + 1)
		L.TextSize = Size
		L.Font = Enum.Font.SourceSans
		L.TextXAlignment = Enum.TextXAlignment.Right
		L.Text = "HIl|Ag wide"
		L.Parent = Target
	end
end
"#).unwrap();
        let fonts = own_fonts(&directory, &crate::engine::default_repo());
        let text = |output: &SceneOutput| -> Vec<Json> {
            output.scene["nodes"].as_array().unwrap().iter().filter(|node| node["text"].is_object()).map(|node| node["text"].clone()).collect()
        };
        let scaled = run_once_with_fonts(&args(&fixture, &["--scale", "6", "--glyph-scale", "1"]), &fonts).unwrap();
        let at_one = run_once_with_fonts(&args(&fixture, &["--scale", "1"]), &fonts).unwrap();
        let at_six = run_once_with_fonts(&args(&fixture, &["--scale", "6"]), &fonts).unwrap();
        assert_eq!(scaled.scene["viewport"], json!({"width": 300, "height": 240, "scale": 6, "glyphScale": 1}));
        assert_eq!(at_six.scene["viewport"], json!({"width": 300, "height": 240, "scale": 6}));
        assert_eq!(text(&scaled).len(), 3);
        assert_eq!(text(&scaled), text(&at_one));
        assert_ne!(text(&scaled), text(&at_six));
        assert_eq!(text(&scaled).iter().map(|text| text["size"].clone()).collect::<Vec<_>>(), [json!(4), json!(7), json!(12)]);
        assert!(text(&scaled).iter().all(|text| text["lines"][0]["glyphs"].as_array().is_some_and(|glyphs| !glyphs.is_empty())));
        assert!(parse(&["--glyph-scale".into(), "0".into()]).unwrap_err().contains("--glyph-scale"));
        // (a preloaded VM's run, as the render service runs one, draws at the run's own scales too)
        let both = args(&fixture, &["--scale", "6", "--glyph-scale", "1"]);
        let (kept, _) = Preloaded::load(&both).unwrap().run_kept(&both).unwrap();
        assert_eq!(kept.scene["viewport"], scaled.scene["viewport"]);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

/// Fonts of a test's own under `directory`: a frozen font set (as R_INTERFACE_FONT_ROOT names one) whose only face is the
/// test font in the place of the face every family without files of its own falls back to (Source Sans Pro Regular),
/// so a test's labels draw the same glyphs on a machine with no Studio install
#[cfg(test)]
pub(crate) fn own_fonts(directory: &std::path::Path, repo: &std::path::Path) -> crate::engine::text::FontPaths {
    let font = crate::assets::tests::test_font().expect("the labels need a TrueType font: set R_INTERFACE_TEST_FONT");
    let fonts = directory.join("fonts");
    let faces = fonts.join("studio").join("content").join("fonts");
    std::fs::create_dir_all(&faces).unwrap();
    std::fs::copy(font, faces.join("SourceSansPro-Regular.ttf")).unwrap();
    let fonts = Some(fonts.to_string_lossy().replace('\\', "/"));
    crate::engine::text::FontPaths { fonts, ..crate::engine::text::FontPaths::for_repo(&repo.to_string_lossy()) }
}

/// [`run_once`], its text engine reading `fonts` instead of the machine's
#[cfg(test)]
pub(crate) fn run_once_with_fonts(args: &Args, fonts: &crate::engine::text::FontPaths) -> Result<SceneOutput, String> {
    use crate::engine::{GuiEngine, text::TextEngine};
    run_once_with(args, |engine| *engine.text().borrow_mut() = Some(TextEngine::new(fonts.clone())))
}

#[cfg(test)]
mod loopback_tests {
    use super::*;

    const SERVER: &str = "return {\n\tServer = function(Context)\n\t\tlocal Storage = game:GetService(\"ReplicatedStorage\")\n\t\tlocal Greeting = Instance.new(\"StringValue\")\n\t\tGreeting.Name = \"Greeting\"\n\t\tGreeting.Value = \"hello from the server\"\n\t\tGreeting.Parent = Storage\n\t\tlocal Count = Instance.new(\"RemoteEvent\")\n\t\tCount.Name = \"Count\"\n\t\tCount.Parent = Storage\n\t\ttask.wait(0.2)\n\t\tGreeting.Value = \"changed by the server\"\n\t\tCount:FireAllClients(42)\n\tend,\n}\n";
    // (each label says what it shows as it is set: a scene holds glyphs, not text)
    const FIXTURE: &str = "return function(Target)\n\tlocal Storage = game:GetService(\"ReplicatedStorage\")\n\tlocal RunService = game:GetService(\"RunService\")\n\tlocal function Set(Label, Text)\n\t\tLabel.Text = Text\n\t\tprint(Label.Name .. \": \" .. Text)\n\tend\n\tlocal function Label(Name, Y, Text)\n\t\tlocal Made = Instance.new(\"TextLabel\")\n\t\tMade.Name = Name\n\t\tMade.Position = UDim2.fromOffset(10, Y)\n\t\tMade.Size = UDim2.fromOffset(380, 40)\n\t\tMade.Parent = Target\n\t\tSet(Made, Text)\n\t\treturn Made\n\tend\n\tLabel(\"Side\", 10, (RunService:IsClient() and \"client\" or \"server\") .. \" \" .. tostring(Storage:FindFirstChild(\"Greeting\") ~= nil))\n\tlocal Greeting = Label(\"Greeting\", 60, Storage.Greeting.Value)\n\tlocal Count = Label(\"Count\", 110, \"nothing yet\")\n\tStorage.Greeting.Changed:Connect(function(Value)\n\t\tSet(Greeting, Value)\n\tend)\n\tStorage.Count.OnClientEvent:Connect(function(Value)\n\t\tSet(Count, \"the server sent \" .. Value)\n\tend)\nend\n";

    /// What a run printed, and each label's glyph count (its path's last part)
    fn shown(output: &SceneOutput) -> (Vec<String>, Vec<(String, usize)>) {
        let scene = &output.scene;
        let printed = scene["diagnostics"]["output"].as_array().into_iter().flatten().filter_map(|line| line["message"].as_str().map(str::to_string)).collect();
        let glyphs = scene["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| {
                let name = node["path"].as_str()?.rsplit('.').next()?.to_string();
                let count = node["text"]["lines"].as_array()?.iter().map(|line| line["glyphs"].as_array().map_or(0, Vec::len)).sum();
                Some((name, count))
            })
            .collect();
        (printed, glyphs)
    }

    /// The glyphs a label of `text` draws (one a character but spaces)
    fn glyphs_of(text: &str) -> usize {
        text.chars().filter(|c| !c.is_whitespace()).count()
    }

    /// `--run-context loopback --server-harness`: the story is the client's, its DataModel the server's replicated
    /// containers (the emulator's "Loopback run context"); the server's harness makes a value before the join, then
    /// changes it and fires a remote at 0.2 s, and the client's labels draw what arrived. `--server-harness` without the
    /// loopback context is refused.
    #[test]
    fn a_story_on_a_loopback_client_shows_what_the_server_sent() {
        let directory = crate::test_dirs::unique("r-interface-loopback");
        let root = directory.join("root");
        std::fs::create_dir_all(root.join("ReplicatedStorage")).unwrap();
        let (server, fixture) = (directory.join("server.luau"), directory.join("labels.luau"));
        std::fs::write(&server, SERVER).unwrap();
        std::fs::write(&fixture, FIXTURE).unwrap();
        let repo = crate::engine::default_repo();
        let argv = |time: &str, extra: &[&str]| -> Args {
            let mut list: Vec<String> = vec![
                "--repo".into(), repo.to_string_lossy().into_owned(),
                "--roots".into(), root.to_string_lossy().into_owned(),
                "--fixture".into(), fixture.to_string_lossy().into_owned(),
                "--viewport".into(), "400x200".into(), "--time".into(), time.into(), "--no-snapshots".into(),
                "--mode".into(), "play".into(),
            ];
            list.extend(extra.iter().map(|arg| arg.to_string()));
            parse(&list).unwrap()
        };
        let server_path = server.to_string_lossy().into_owned();
        let fonts = own_fonts(&directory, &repo);
        let with_server = |time: &str| run_once_with_fonts(&argv(time, &["--run-context", "loopback", "--server-harness", &server_path]), &fonts).unwrap();

        let (printed, glyphs) = shown(&with_server("0.1"));
        for (label, text) in [("Side", "client true"), ("Greeting", "hello from the server"), ("Count", "nothing yet")] {
            assert!(printed.contains(&format!("{label}: {text}")), "{printed:?}");
            assert!(glyphs.contains(&(label.to_string(), glyphs_of(text))), "{label} draws {text:?}: {glyphs:?}");
        }
        assert!(!printed.iter().any(|line| line.contains("changed by the server")), "{printed:?}");

        let (printed, glyphs) = shown(&with_server("0.5"));
        for (label, text) in [("Greeting", "changed by the server"), ("Count", "the server sent 42")] {
            assert!(printed.contains(&format!("{label}: {text}")), "{printed:?}");
            assert!(glyphs.contains(&(label.to_string(), glyphs_of(text))), "{label} draws {text:?}: {glyphs:?}");
        }

        let refused = run_once(&argv("0.1", &["--server-harness", &server_path]));
        assert!(refused.is_err_and(|error| error.contains("--run-context loopback")));
        let _ = std::fs::remove_dir_all(&directory);
    }
}

#[cfg(test)]
mod font_tests {
    use super::*;
    use crate::engine::{
        GuiEngine,
        text::{FontPaths, TextEngine},
    };
    use crate::js::Json as Value;

    const FAMILY: &str = "rbxasset://fonts/families/Ubuntu.json";
    const FIXTURE: &str = "return function(Target)\n\tlocal Button = Instance.new(\"TextButton\")\n\tButton.Name = \"Play\"\n\tButton.Size = UDim2.fromOffset(200, 50)\n\tButton.FontFace = Font.new(\"rbxasset://fonts/families/Ubuntu.json\")\n\tButton.Text = \"Play\"\n\tButton.Parent = Target\nend\n";

    /// The button's text node: what it says and how many lines it draws
    fn button(output: &SceneOutput) -> (String, usize) {
        let node = output.scene["nodes"].as_array().into_iter().flatten().find(|node| node["path"].as_str().is_some_and(|path| path.ends_with(".Play"))).expect("the button");
        (node["props"]["text"].as_str().unwrap_or("").to_string(), node["text"]["lines"].as_array().map_or(0, Vec::len))
    }

    /// With no font file to read (no Studio fonts, no cached cloud fonts: a machine without Studio and
    /// R_INTERFACE_ROBLOX_CONTENT unset) a button's family and the Source Sans Pro fallback have no face, so its text is not
    /// drawn. The scene names the family (`diagnostics.unavailableFonts`, and a font diagnostic saying so), the summary
    /// `r-interface render` writes lists it in `missingFonts` and the button's note says why it is blank, instead of a summary
    /// with nothing missing. With the fallback face to read, the same button draws and nothing is unavailable.
    #[test]
    fn text_with_no_face_to_draw_with_is_a_missing_font() {
        let directory = crate::test_dirs::unique("r-interface-no-fonts");
        let (fixture, fonts, out) = (directory.join("button.luau"), directory.join("fonts"), directory.join("out"));
        std::fs::create_dir_all(&fonts).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(&fixture, FIXTURE).unwrap();
        let repo = crate::engine::default_repo();
        let args = parse(&[
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--fixture".into(), fixture.to_string_lossy().into_owned(),
            "--viewport".into(), "400x200".into(), "--time".into(), "0.1".into(), "--no-snapshots".into(),
        ])
        .unwrap();
        // (a frozen font set, as R_INTERFACE_FONT_ROOT names one, with nothing in it)
        let paths = FontPaths { fonts: Some(fonts.to_string_lossy().replace('\\', "/")), ..FontPaths::for_repo(&repo.to_string_lossy()) };
        let run = |paths: &FontPaths| run_once_with(&args, |engine| *engine.text().borrow_mut() = Some(TextEngine::new(paths.clone()))).unwrap();

        let output = run(&paths);
        let diagnostics = &output.scene["diagnostics"];
        assert_eq!(button(&output), ("Play".to_string(), 0));
        assert_eq!(diagnostics["unavailableFonts"], serde_json::json!([FAMILY]), "{diagnostics}");
        let said = diagnostics["fonts"].as_array().into_iter().flatten().find(|entry| entry["key"] == FAMILY).and_then(|entry| entry["message"].as_str()).unwrap_or("");
        assert!(said.contains("is not drawn") && !said.contains("using Source Sans Pro metrics"), "{diagnostics}");
        std::fs::write(out.join("scene.json"), &output.text).unwrap();
        let summary = crate::summary::render_summary(&out, false, &Value::parse(r#"{"status": "ok", "renderErrors": []}"#).unwrap(), 0.0, None).unwrap();
        assert!(summary.get("missingFonts").items().contains(&Value::from(FAMILY)), "{}", summary.stringify(0));
        assert_eq!(summary.get("missingGlyphs").items().len(), 0, "(no glyph was laid out to be missing)");
        let notes = crate::summary::scene_diagnostics(&Value::parse(&output.text).unwrap()).notes;
        assert!(notes.values().flatten().any(|note| note.starts_with("text not drawn") && note.contains(FAMILY)), "{notes:?}");

        if let Some(font) = crate::assets::tests::test_font() {
            let faces = fonts.join("studio").join("content").join("fonts");
            std::fs::create_dir_all(&faces).unwrap();
            std::fs::copy(font, faces.join("SourceSansPro-Regular.ttf")).unwrap();
            let output = run(&paths);
            assert_eq!(button(&output), ("Play".to_string(), 1));
            assert!(output.scene["diagnostics"].get("unavailableFonts").is_none(), "{}", output.scene["diagnostics"]);
        }
        let _ = std::fs::remove_dir_all(&directory);
    }
}

#[cfg(test)]
mod text_measure_tests {
    use super::*;

    const FIXTURE: &str = r#"return function(Target)
	local function Label(Props, Parent)
		local L = Instance.new(Props.Class or "TextLabel")
		L.FontFace = Font.new("rbxasset://fonts/families/SourceSansPro.json")
		Props.Class = nil
		for Key, Value in Props do
			L[Key] = Value
		end
		L.Parent = Parent or Target
		return L
	end
	local Scaled = Instance.new("Frame")
	Scaled.Size = UDim2.fromOffset(300, 200)
	Scaled.Parent = Target
	local UIScale = Instance.new("UIScale")
	UIScale.Scale = 0.885
	UIScale.Parent = Scaled
	local Cut = Label({ RichText = true, Text = "Hello", TextSize = 17, TextTruncate = Enum.TextTruncate.AtEnd, Size = UDim2.fromOffset(1, 30) }, Scaled)
	local Whole = Label({ RichText = true, Text = "Hello", TextSize = 17, TextTruncate = Enum.TextTruncate.AtEnd, Size = UDim2.fromOffset(200, 30) }, Scaled)
	local Tiny = Label({ RichText = true, Text = "Hi", TextSize = 1, Size = UDim2.fromOffset(100, 30) })
	local TinyPlain = Label({ Text = "Hi", TextSize = 1, Size = UDim2.fromOffset(100, 30) })
	local TinyLines = Label({ RichText = true, Text = "a\nb", TextSize = 1, Size = UDim2.fromOffset(100, 30) })
	Label({ Class = "TextBox", Name = "Placeholder", Text = "", PlaceholderText = "Search here", MaxVisibleGraphemes = 4, Size = UDim2.fromOffset(200, 30) })
	Label({ Class = "TextBox", Name = "RichPlaceholder", RichText = true, Text = "", PlaceholderText = "<b>Hi</b>", Size = UDim2.fromOffset(200, 30) })
	task.spawn(function()
		task.wait(0.05)
		print(string.format("cut %.3f whole %.3f tiny %.3f plain %.3f lines %.3f", Cut.TextBounds.Y, Whole.TextBounds.Y, Tiny.TextBounds.Y, TinyPlain.TextBounds.Y, TinyLines.TextBounds.Y))
	end)
end
"#;

    /// Measured in a Roblox 0.747 client at 1.5x (fixtures/text-probe-richtrunc-scaled.luau, text-probe-placeholder.luau,
    /// the tiny-size probes in notes/text.md): rich text whose truncation keeps no glyph reports TextBounds.Y = E x UIScale
    /// (15 x 0.885 = 13.275, rounded up to 14, where its line is 14.667, 15); a rich line of 1 px glyphs is 2 px tall (a
    /// plain one 1 px); an empty TextBox's placeholder is cut by MaxVisibleGraphemes and laid out as plain text, tags
    /// and all, under RichText.
    #[test]
    fn truncated_rich_text_tiny_rich_lines_and_placeholders_measure_as_the_client() {
        let directory = crate::test_dirs::unique("r-interface-text-measure");
        std::fs::create_dir_all(&directory).unwrap();
        let fixture = directory.join("labels.luau");
        std::fs::write(&fixture, FIXTURE).unwrap();
        let repo = crate::engine::default_repo();
        let args = parse(&[
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--fixture".into(), fixture.to_string_lossy().into_owned(),
            "--viewport".into(), "400x300".into(), "--time".into(), "0.2".into(), "--no-snapshots".into(),
        ])
        .unwrap();
        let output = run_once_with_fonts(&args, &own_fonts(&directory, &repo)).unwrap();
        assert_eq!(output.status, "ok", "{}", output.text);
        let scene = &output.scene;
        let printed: Vec<&str> = scene["diagnostics"]["output"].as_array().into_iter().flatten().filter_map(|line| line["message"].as_str()).collect();
        assert_eq!(printed, vec!["cut 14.000 whole 15.000 tiny 2.000 plain 1.000 lines 3.000"], "{}", output.text);
        let text = |name: &str| scene["nodes"].as_array().into_iter().flatten().find(|node| node["path"].as_str().is_some_and(|path| path.ends_with(name))).map(|node| node["text"].clone()).unwrap_or_default();
        let placeholder = text(".Placeholder");
        assert_eq!(placeholder["lines"][0]["shown"], serde_json::json!(4), "{placeholder}");
        let rich = text(".RichPlaceholder");
        let glyphs = rich["lines"].as_array().into_iter().flatten().map(|line| line["glyphs"].as_array().map_or(0, Vec::len)).sum::<usize>();
        assert_eq!((glyphs, rich["runs"].is_null()), ("<b>Hi</b>".len(), true), "{rich}");
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// When inline, digest, --dependencies, and --out are requested together, `--out` must never be
    /// written as an empty file: both `--out` and `--dependencies` get complete valid JSON.
    #[test]
    fn inline_digest_with_out_and_dependencies_never_writes_empty_out_file() {
        let directory = crate::test_dirs::unique("r-interface-inline-out");
        std::fs::create_dir_all(&directory).unwrap();
        let fixture = directory.join("simple.luau");
        std::fs::write(&fixture, "return function(Target)\n\tlocal F = Instance.new(\"Frame\")\n\tF.Size = UDim2.fromOffset(10, 10)\n\tF.Parent = Target\nend\n").unwrap();
        let out_file = directory.join("scene.json");
        let deps_file = directory.join("deps.json");
        let repo = crate::engine::default_repo();
        let argv = vec![
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--fixture".into(), fixture.to_string_lossy().into_owned(),
            "--viewport".into(), "100x100".into(),
            "--time".into(), "0".into(),
            "--no-snapshots".into(),
            "--out".into(), out_file.to_string_lossy().into_owned(),
            "--dependencies".into(), deps_file.to_string_lossy().into_owned(),
        ];
        let digest_cfg = json!({ "folders": [], "literals": [] });
        let answer = run_batch_job(&argv, true, None, false, Some(77), Some(&digest_cfg));
        assert_eq!(answer["code"], json!(0), "batch job failed: {answer}");
        assert!(answer["digest"].as_str().is_some_and(|d| d.len() == 64), "missing digest: {answer}");
        let written_out = std::fs::read_to_string(&out_file).expect("--out file must exist");
        assert!(!written_out.is_empty(), "--out file must not be empty");
        let parsed_out: Json = serde_json::from_str(&written_out).expect("--out file must be valid JSON");
        assert_eq!(parsed_out["status"], json!("ok"));
        let written_deps = std::fs::read_to_string(&deps_file).expect("--dependencies file must exist");
        let parsed_deps: Json = serde_json::from_str(&written_deps).expect("--dependencies must be valid JSON");
        assert!(parsed_deps["files"].is_array());

        // SceneOutput::save must also refuse to write empty text when `text` wasn't pre-serialized.
        let empty_text_out = directory.join("fallback.json");
        let args = parse(&["--out".into(), empty_text_out.to_string_lossy().into_owned()]).unwrap();
        let synthetic = SceneOutput {
            text: String::new(),
            scene: json!({"status": "ok"}),
            status: "ok".into(),
            nodes: 0,
            lines: 0,
            dependencies: Vec::new(),
            frames: 0,
            seconds: 0.0,
            fps: 0.0,
        };
        synthetic.save(&args).unwrap();
        assert_eq!(std::fs::read_to_string(&empty_text_out).unwrap(), r#"{"status":"ok"}"#);
        let _ = std::fs::remove_dir_all(directory);
    }

    /// Static `--model` fast path without a Luau VM must produce the exact same scene JSON (nodes,
    /// IDs, layers, viewport, props, diagnostics apart from timings) as the full Luau VM path.
    #[test]
    fn static_model_fast_path_matches_full_lua_run() {
        use rbx_dom_weak::{InstanceBuilder, WeakDom, types::{Color3, Enum, UDim, UDim2}};

        let dir = crate::test_dirs::unique("r-interface-static-model");
        let empty = dir.join("empty-root");
        std::fs::create_dir_all(&empty).unwrap();

        let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
        let screen = dom.insert(
            dom.root_ref(),
            InstanceBuilder::new("ScreenGui")
                .with_name("AtlasGui0")
                .with_property("IgnoreGuiInset", true)
                .with_property("ResetOnSpawn", false)
                .with_property("DisplayOrder", 2i32)
                .with_property("ZIndexBehavior", Enum::from_u32(1)),
        );
        let frame = dom.insert(
            screen,
            InstanceBuilder::new("Frame")
                .with_name("Card")
                .with_property("Position", UDim2::new(UDim::new(0.0, 12), UDim::new(0.0, 8)))
                .with_property("Size", UDim2::new(UDim::new(0.0, 180), UDim::new(0.0, 72)))
                .with_property("BackgroundColor3", Color3::new(0.2, 0.4, 0.8))
                .with_property("BorderSizePixel", 0i32),
        );
        dom.insert(frame, InstanceBuilder::new("UICorner").with_property("CornerRadius", UDim::new(0.0, 8)));
        dom.insert(
            frame,
            InstanceBuilder::new("TextLabel")
                .with_name("Title")
                .with_property("Size", UDim2::new(UDim::new(1.0, 0), UDim::new(1.0, 0)))
                .with_property("BackgroundTransparency", 1.0f32)
                .with_property("Text", "Hello 123")
                .with_property("TextSize", 20.0f32)
                .with_property("TextColor3", Color3::new(1.0, 1.0, 1.0)),
        );
        let loose = dom.insert(
            dom.root_ref(),
            InstanceBuilder::new("Frame")
                .with_name("DirectChild")
                .with_property("Size", UDim2::new(UDim::new(0.5, 0), UDim::new(0.5, 0)))
                .with_property("BackgroundColor3", Color3::new(0.8, 0.2, 0.2)),
        );
        let model_path = dir.join("atlas.rbxm");
        let mut bytes = Vec::new();
        rbx_binary::to_writer(&mut bytes, &dom, &[screen, loose]).unwrap();
        std::fs::write(&model_path, &bytes).unwrap();

        let repo = crate::engine::default_repo();
        let strip_timings = |mut scene: Json| {
            if let Some(diag) = scene.get_mut("diagnostics").and_then(Json::as_object_mut) {
                diag.remove("timings");
            }
            scene
        };

        let cases: &[&[&str]] = &[
            &["--viewport", "431x687", "--scale", "1.5", "--glyph-scale", "1", "--background", "transparent", "--time", "0"],
            &["--viewport", "430x686", "--scale", "2", "--margin", "8", "--background", "10,20,30", "--time", "0"],
        ];
        for extra in cases {
            let mut argv = vec![
                "--repo".to_string(), repo.to_string_lossy().into_owned(),
                "--roots".to_string(), empty.to_string_lossy().into_owned(),
                "--model".to_string(), model_path.to_string_lossy().into_owned(),
                "--no-snapshots".to_string(),
            ];
            argv.extend(extra.iter().map(|s| s.to_string()));
            let args = parse(&argv).unwrap();
            let fast = try_run_static_model(&args, true).unwrap().expect("static model fast path must activate");
            // (the model's bytes in memory give the scene its file gives: r-interface play's world GUI atlases, play/guis.rs)
            let in_memory = try_run_static_model_bytes(&args, &bytes, true).unwrap().expect("static model fast path must activate");
            assert_eq!(in_memory.nodes, fast.nodes);
            assert_eq!(in_memory.lines, fast.lines);
            assert_eq!(strip_timings(in_memory.scene), strip_timings(fast.scene.clone()), "in memory for {extra:?}");
            let full = run_once_with(&args, |_| {}).unwrap();
            assert_eq!(fast.status, full.status);
            assert_eq!(fast.nodes, full.nodes);
            assert_eq!(fast.lines, full.lines);
            assert_eq!(fast.frames, full.frames);
            assert_eq!(strip_timings(fast.scene), strip_timings(full.scene), "mismatch for {extra:?}");
            // A profiled run goes through the VM: that is where its profile's files come from
            let kinds = crate::engine::profiler::Kinds::parse("work").unwrap();
            let session = crate::engine::profiler::Session::begin(crate::engine::profiler::Config::new(kinds, dir.join("profile")));
            assert!(try_run_static_model(&args, true).unwrap().is_none(), "a profiled run needs the VM");
            drop(session);
        }

        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod rojo_tests {
    use super::*;

    /// A `--rojo` run mounts the project's tree as the engine reads it: what the project's globIgnorePaths match makes
    /// nothing (a folder's init file, which Rojo opens by path, stays), and the project's mounts come before the command
    /// line's `--mount`s, as rojo build 7.6.1 and `r-engine run --rojo` leave them out
    #[test]
    fn a_rojo_runs_glob_ignore_paths_leave_out_what_they_match() {
        let dir = std::env::temp_dir().join(format!("r-interface-rojo-globs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let write = |file: &str, text: &str| {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "default.project.json",
            r#"{"name":"g","globIgnorePaths":["**/*.spec.luau","src/tests","src/Deep/init.luau"],"tree":{"$className":"DataModel","ReplicatedStorage":{"Shared":{"$path":"src"}}}}"#,
        );
        for file in ["src/Card.luau", "src/Card.spec.luau", "src/tests/Run.luau", "src/Deep/init.luau", "src/Deep/Inner.spec.luau", "src/Deep/Kept.luau", "extra/Extra.spec.luau"] {
            write(file, "return {}");
        }
        let repo = crate::engine::default_repo();
        let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        let argv = vec![
            "--repo".to_string(), text(repo.clone()),
            "--rojo".into(), text(dir.join("default.project.json")),
            "--mount".into(), format!("ReplicatedStorage/Extra={}", text(dir.join("extra"))),
            "--fixture".into(), text(repo.join("fixtures/canvasgroup.luau")),
            "--viewport".into(), "400x300".into(), "--time".into(), "0".into(), "--no-snapshots".into(),
        ];
        let args = parse_command(&with_rojo_project(&argv).unwrap()).unwrap();
        let prepared = prepare(&args).unwrap();
        let order: Vec<String> = prepared.mounts.iter().map(|mount| mount.segments.join("/")).collect();
        assert_eq!(order, ["ReplicatedStorage/Shared", "ReplicatedStorage/Extra"]);
        let preloaded = Preloaded::load(&args).unwrap();
        let names: Vec<String> = {
            let state = preloaded.engine.state.borrow();
            (0..state.dom.slot_count())
                .filter_map(|index| state.dom.id_at_slot(index as u32))
                .map(|id| format!("{} {}", preloaded.engine.reflection.class(state.dom.at(id).class).name, state.dom.full_name(&preloaded.engine.reflection, id)))
                .filter(|line| line.contains(" ReplicatedStorage."))
                .collect()
        };
        for kept in ["ModuleScript ReplicatedStorage.Shared.Card", "ModuleScript ReplicatedStorage.Shared.Deep", "ModuleScript ReplicatedStorage.Shared.Deep.Kept", "ModuleScript ReplicatedStorage.Extra.Extra.spec"] {
            assert!(names.iter().any(|name| name == kept), "{kept} is mounted: {names:?}");
        }
        for left_out in ["Shared.Card.spec", "Shared.tests", "Inner.spec"] {
            assert!(!names.iter().any(|name| name.contains(left_out)), "{left_out} is left out: {names:?}");
        }
        drop(preloaded);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `--rojo` run's `.server` / `.client` files mount as rojo build 7.6.1 makes them for the project's emitLegacyScripts:
    /// false gives Scripts of RunContext Server and Client; a folder's own default.project.json without the setting is true
    /// inside it (a Script of RunContext Legacy and a LocalScript)
    #[test]
    fn a_rojo_runs_emit_legacy_scripts_decides_its_script_classes() {
        let dir = std::env::temp_dir().join(format!("r-interface-rojo-emit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let write = |file: &str, text: &str| {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "default.project.json",
            r#"{"name":"e","emitLegacyScripts":false,"tree":{"$className":"DataModel","ReplicatedStorage":{"Shared":{"$path":"src"}}}}"#,
        );
        write("src/Main.client.luau", "return nil");
        write("src/Run.server.luau", "return nil");
        write("src/Kit/default.project.json", r#"{"name":"Kit","tree":{"$path":"lib"}}"#);
        write("src/Kit/lib/Inner.client.luau", "return nil");
        write("src/Kit/lib/Boot.server.luau", "return nil");
        let repo = crate::engine::default_repo();
        let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        let argv = vec![
            "--repo".to_string(), text(repo.clone()),
            "--rojo".into(), text(dir.join("default.project.json")),
            "--fixture".into(), text(repo.join("fixtures/canvasgroup.luau")),
            "--viewport".into(), "400x300".into(), "--time".into(), "0".into(), "--no-snapshots".into(),
        ];
        let args = parse_command(&with_rojo_project(&argv).unwrap()).unwrap();
        let preloaded = Preloaded::load(&args).unwrap();
        let lines: Vec<String> = {
            let state = preloaded.engine.state.borrow();
            let reflection = &preloaded.engine.reflection;
            let run_context = reflection.name_id("RunContext").unwrap();
            (0..state.dom.slot_count())
                .filter_map(|index| state.dom.id_at_slot(index as u32))
                .filter(|&id| state.dom.full_name(reflection, id).starts_with("ReplicatedStorage.Shared."))
                .map(|id| {
                    let context = match state.dom.raw_get(id, run_context) {
                        Some(crate::engine::value::Value::EnumItem(item)) => format!(" {}", reflection.enum_item_info(*item).name),
                        _ => String::new(),
                    };
                    format!("{} {}{context}", reflection.class(state.dom.at(id).class).name, state.dom.full_name(reflection, id))
                })
                .collect()
        };
        for expected in [
            "Script ReplicatedStorage.Shared.Main Client",
            "Script ReplicatedStorage.Shared.Run Server",
            "LocalScript ReplicatedStorage.Shared.Kit.Inner Legacy",
            "Script ReplicatedStorage.Shared.Kit.Boot Legacy",
        ] {
            assert!(lines.iter().any(|line| line == expected), "{expected}: {lines:?}");
        }
        drop(preloaded);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `--rojo` run gives a node's `$properties` and `$attributes` to its instance, as rojo build 7.6.1 writes them (the
    /// engine's rojo::Tree::read_with carries them to its mounts)
    #[test]
    fn a_rojo_runs_properties_and_attributes_apply() {
        let dir = std::env::temp_dir().join(format!("r-interface-rojo-values-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/Card.luau"), "return {}").unwrap();
        std::fs::write(
            dir.join("default.project.json"),
            r#"{"name":"v","tree":{"$className":"DataModel","ReplicatedStorage":{"Shared":{"$path":"src","$attributes":{"Tier":3}},"Label":{"$className":"StringValue","$properties":{"Value":"kept"}}}}}"#,
        )
        .unwrap();
        let repo = crate::engine::default_repo();
        let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        let argv = vec![
            "--repo".to_string(), text(repo.clone()),
            "--rojo".into(), text(dir.join("default.project.json")),
            "--fixture".into(), text(repo.join("fixtures/canvasgroup.luau")),
            "--viewport".into(), "400x300".into(), "--time".into(), "0".into(), "--no-snapshots".into(),
        ];
        let args = parse_command(&with_rojo_project(&argv).unwrap()).unwrap();
        let preloaded = Preloaded::load(&args).unwrap();
        {
            let state = preloaded.engine.state.borrow();
            let reflection = &preloaded.engine.reflection;
            let find = |name: &str| {
                (0..state.dom.slot_count())
                    .filter_map(|index| state.dom.id_at_slot(index as u32))
                    .find(|&id| state.dom.full_name(reflection, id) == name)
                    .unwrap_or_else(|| panic!("{name} is mounted"))
            };
            let label = find("ReplicatedStorage.Label");
            let value = state.dom.raw_get(label, reflection.name_id("Value").unwrap());
            assert!(matches!(value, Some(crate::engine::value::Value::String(text)) if text.as_bytes() == b"kept"), "{value:?}");
            let shared = find("ReplicatedStorage.Shared");
            assert_eq!(state.dom.at(shared).attribute(b"Tier").and_then(crate::engine::value::Value::as_number), Some(3.0));
        }
        drop(preloaded);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod style_link_tests {
    use super::*;
    use crate::js::Json as Value;

    const FIXTURE: &str = r#"return function(Target)
	local Root = Instance.new("Frame")
	Root.Name = "Root"
	Root.Parent = Target
	local Empty = Instance.new("StyleLink")
	Empty.Name = "Empty"
	Empty.Parent = Root
	local Holder = Instance.new("Frame")
	Holder.Name = "Holder"
	Holder.Parent = Target
	local Away = Instance.new("StyleLink")
	Away.Name = "Away"
	shared.Loose = Instance.new("StyleSheet")
	Away.StyleSheet = shared.Loose
	Away.Parent = Holder
	local Sheet = Instance.new("StyleSheet")
	Sheet.Parent = Target
	local Linked = Instance.new("Frame")
	Linked.Name = "Linked"
	Linked.Parent = Target
	local Fine = Instance.new("StyleLink")
	Fine.StyleSheet = Sheet
	Fine.Parent = Linked
	local Stored = Instance.new("StyleLink")
	Stored.Parent = game:GetService("ReplicatedStorage")
end
"#;

    /// A StyleLink with no StyleSheet, or whose sheet is not in the DataModel, styles nothing, and the scene names it
    /// (`diagnostics.styleLinks`, carried into the summary): why a story whose project does not mount its sheet draws
    /// unstyled. A link to a sheet in the DataModel says nothing, nor does one outside the services styles reach.
    #[test]
    fn a_style_link_that_styles_nothing_is_named() {
        let directory = crate::test_dirs::unique("r-interface-style-links");
        let (fixture, out) = (directory.join("links.luau"), directory.join("out"));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(&fixture, FIXTURE).unwrap();
        let repo = crate::engine::default_repo();
        let args = parse(&[
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--fixture".into(), fixture.to_string_lossy().into_owned(),
            "--viewport".into(), "400x200".into(), "--time".into(), "0.1".into(), "--no-snapshots".into(),
        ])
        .unwrap();
        let output = run_once(&args).unwrap();
        assert_eq!(output.scene["status"], "ok", "{}", output.scene["failure"]);
        assert_eq!(
            output.scene["diagnostics"]["styleLinks"],
            serde_json::json!([
                "StyleLink CoreGui.RInterfaceStory.StoryTarget.Root.Empty has no StyleSheet, so it styles nothing",
                "StyleLink CoreGui.RInterfaceStory.StoryTarget.Holder.Away links StyleSheet StyleSheet, which is not in the DataModel, so it styles nothing",
            ])
        );
        std::fs::write(out.join("scene.json"), &output.text).unwrap();
        let summary = crate::summary::render_summary(&out, false, &Value::parse(r#"{"status": "ok", "renderErrors": []}"#).unwrap(), 0.0, None).unwrap();
        assert_eq!(summary.get("styleLinks").items().len(), 2, "{}", summary.stringify(0));
        let _ = std::fs::remove_dir_all(&directory);
    }
}
