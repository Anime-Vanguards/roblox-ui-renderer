//! `r-interface play`: a place played live, as a Roblox client plays it (docs/play.md).
//!
//! The emulated engine runs the place as a loopback server and client in this process, from the place's own scripts (the
//! engine CLI's `--mode play --run-context loopback`, its client's scripts started as a loopback run starts them). Each
//! frame:
//!
//! 1. the window's input (or a session's) goes to the client through r-interface's input layer, then the engine steps a frame
//!    (a client's Heartbeat and one render step), lays the client's PlayerGui out and exports it ([`engine::session`]);
//! 2. the engine's recorder, streaming, hands over what the frame changed in the world (the emulator's
//!    `Recorder::take`), and r-object's live scene takes it ([`r_object::scene::live::Live`]): the world is
//!    drawn as `r-object video` draws a recording of the same run at that moment, from `Workspace.CurrentCamera`;
//! 3. r-interface draws the PlayerGui and Roblox's own GUI (the top bar, the player list) over it, as `r-interface render --mode play`
//!    draws them.
//!
//! r-object draws the world GUIs (SurfaceGuis, BillboardGuis, name tags) as it draws them for a clip, through r-interface in this
//! process ([`guis`]). One GPU device draws everything: r-object's ([`r_object::render::gpu::Gpu`]), which the window takes too.
//!
//! The world and the GUI are drawn on threads of their own, beside each other. A window's frame draws the frame stepped
//! last while the engine steps the next one ([`Play::step_drawing`]), so it shows the engine's frame before the one just
//! stepped, and takes the longest of the three rather than their sum (`R_INTERFACE_PLAY_PIPELINE=0`: steps, then draws).
//!
//! [`Play`] is the library's way in: open a place, give it input, step it, draw it.

pub mod clock_tape;
pub mod console;
pub mod desktop;
mod direct;
pub mod flag;
pub mod guis;
pub mod keys;
pub mod left_out;
pub mod overlay;
pub mod profile;
pub mod stdio;
pub mod teleport;
pub mod window;

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};

use crate::{
    assets::AssetStore,
    engine::{self, Engine},
    presentation::ScrollPresentation,
    render::{DrawPreparer, gpu::GpuRenderer},
    scene::SceneStore,
};

/// What a play run is given: the engine's options (the place, `--device`, `--client-profile`, `--viewport` and `--scale`,
/// `--player`, `--physics`, `--offline`, the project options) and the graphics quality the world and the GUI's ViewportFrames are drawn at.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The engine's command-line options, the place's among them (`r-interface play`'s own taken out: [`Options::parse`])
    pub engine: Vec<String>,
    /// `--quality <1-21>`: what a Roblox client draws at that graphics quality level (r-object's `--quality`); none: level 21
    pub quality: Option<u32>,
    /// `--headless`: no window; frames step `1 / fps` of virtual time each, whatever the wall clock says
    pub headless: bool,
    /// `--session`: r-interface's live-session commands on stdin, replies on stdout ([`stdio`])
    pub session: bool,
    /// `--fps <n>`: a headless run's frame rate (60)
    pub fps: f64,
    /// `--out <dir>`: where screenshots and recordings go (the current folder's `play/`)
    pub out: PathBuf,
    /// `--vsync off`: present uncapped (the window's frames otherwise come at the display's rate)
    pub vsync: bool,
    /// `--fullscreen`: the window covers the screen (F11 toggles it)
    pub fullscreen: bool,
    /// `--flags <dir>`: where the flag key's bundles go (`<out>/flags`)
    pub flags: Option<PathBuf>,
    /// `--replay <bundle>`: play a flag's bundle again, headless, to its moment ([`flag::replay`])
    pub replay: Option<PathBuf>,
    /// `--requests <module.luau>`: a Luau module whose handler, `function(Request)`, answers the server's requests first (its
    /// HttpService calls, say), as the emulator's `Context.OnRequest` handler does ([`teleport`])
    pub requests: Option<PathBuf>,
    /// `--snapshot <place>=<file>`: the snapshots of the project's places by name, for the place the run starts in
    /// (`--place`) or a teleport goes to ([`teleport`])
    pub place_snapshots: Vec<(String, String)>,
    /// The client profile layer the run arrived with by a teleport (its JSON, the last `--client-profile`), which the next
    /// teleport's replaces
    pub arrived: Option<String>,
    /// `--warm-assets`: pre-populate the asset and module caches across boot frames without opening a window, then exit
    pub warm_assets: bool,
    /// `--warm-frames <n>`: frames to step under `--warm-assets` (default 200)
    pub warm_frames: u64,
    /// `--boot-frames <n>`: fixed frames (`1 / fps`) stepped without drawing or VSync during `Play::open` before presenting
    pub boot_frames: u64,
    /// `--boot-ready <file.luau>`: optional read-only client readiness predicate; fast-boot stops once it returns truthy
    pub boot_ready: Option<PathBuf>,
    /// `--boot-max-frames <n>`: upper frame cap for `--boot-ready` fast-boot (default 300)
    pub boot_max_frames: u64,
    /// `--boot-pack <file.r-interface-boot>`: single-file memory-mapped project boot pack (`R_INTERFACE_BOOT_PACK=0` disables)
    pub boot_pack: Option<PathBuf>,
    /// `--cook-boot-pack <file.r-interface-boot>`: cook a single-file `.r-interface-boot` pack for this place and exit
    pub cook_boot_pack: Option<PathBuf>,
    /// `--play-profile`: a window records a profile from its first frame, as the profile key (F7) starts one ([`profile`])
    pub play_profile: bool,
    /// `--play-profile-dir <dir>`: where profiles go, each in a folder of its own (`<out>/profiles`)
    pub play_profile_dir: Option<PathBuf>,
    /// `--play-profile-pc-status <file.json>`: a JSON file another program keeps current about the PC, copied into a
    /// profile's PC samples while it records
    pub play_profile_pc_status: Option<PathBuf>,
    /// A profile's replay: the opening's clock reads given back to the place's engines ([`clock_tape`]); none, a run keeps
    /// its own
    pub clocks: Option<clock_tape::Sides>,
    /// A profile's replay: the module files the run's opening prefetched (the list the run before it left), prefetched
    /// again and no list saved; none, the list in the repo's state is read and the opening's own saved for the next run
    pub prefetch: Option<Vec<String>>,
}

/// The engine options a play run takes unless its command line gives them.
const DEFAULT_VIEWPORT: &str = "1600x900";

impl Options {
    /// `r-interface play [<place>] [options]`: `<place>` a Rojo project file, a folder with a `default.project.json`, or a place file
    /// (`.rbxl`, `.rbxlx`), and the engine's options.
    pub fn parse(argv: &[String]) -> Result<Options> {
        let mut options = Options { fps: 60.0, out: PathBuf::from("play"), vsync: true, warm_frames: 200, boot_max_frames: 300, ..Default::default() };
        let mut engine: Vec<String> = Vec::new();
        let mut place: Option<String> = None;
        let mut words = argv.iter().peekable();
        while let Some(word) = words.next() {
            let mut value = |name: &str| words.next().cloned().ok_or_else(|| anyhow!("{name} needs a value"));
            match word.as_str() {
                "--headless" => options.headless = true,
                "--session" => options.session = true,
                "--quality" => {
                    let level: u32 = value("--quality")?.parse().map_err(|_| anyhow!("--quality is a graphics quality level, 1 to 21"))?;
                    if !(1..=21).contains(&level) {
                        bail!("--quality is a graphics quality level, 1 to 21");
                    }
                    options.quality = Some(level);
                }
                "--fps" => options.fps = value("--fps")?.parse().ok().filter(|fps: &f64| fps.is_finite() && *fps > 0.0).ok_or_else(|| anyhow!("--fps is a frame rate"))?,
                "--out" => options.out = PathBuf::from(value("--out")?),
                "--vsync" => options.vsync = value("--vsync")? != "off",
                "--fullscreen" => options.fullscreen = true,
                "--flags" => options.flags = Some(PathBuf::from(value("--flags")?)),
                "--replay" => options.replay = Some(PathBuf::from(value("--replay")?)),
                "--requests" => options.requests = Some(PathBuf::from(value("--requests")?)),
                "--warm-assets" => options.warm_assets = true,
                "--warm-frames" => {
                    options.warm_frames = value("--warm-frames")?
                        .parse()
                        .ok()
                        .filter(|frames: &u64| *frames > 0)
                        .ok_or_else(|| anyhow!("--warm-frames is a positive frame count"))?;
                }
                "--boot-frames" => {
                    options.boot_frames = value("--boot-frames")?
                        .parse()
                        .map_err(|_| anyhow!("--boot-frames is a non-negative frame count"))?;
                }
                "--boot-ready" => options.boot_ready = Some(PathBuf::from(value("--boot-ready")?)),
                "--boot-max-frames" => {
                    options.boot_max_frames = value("--boot-max-frames")?
                        .parse()
                        .ok()
                        .filter(|frames: &u64| *frames > 0)
                        .ok_or_else(|| anyhow!("--boot-max-frames is a positive frame count"))?;
                }
                "--boot-pack" => options.boot_pack = Some(PathBuf::from(value("--boot-pack")?)),
                "--cook-boot-pack" => options.cook_boot_pack = Some(PathBuf::from(value("--cook-boot-pack")?)),
                "--play-profile" => options.play_profile = true,
                "--play-profile-dir" => options.play_profile_dir = Some(PathBuf::from(value("--play-profile-dir")?)),
                "--play-profile-pc-status" => options.play_profile_pc_status = Some(PathBuf::from(value("--play-profile-pc-status")?)),
                "--snapshot" => {
                    let file = value("--snapshot")?;
                    match teleport::place_snapshot(&file) {
                        Some(named) => options.place_snapshots.push(named),
                        None => engine.extend(["--snapshot".to_string(), file]),
                    }
                }
                other if !other.starts_with('-') && place.is_none() && engine.last().is_none_or(|last: &String| !takes_value(last)) => place = Some(other.to_string()),
                other => engine.push(other.to_string()),
            }
        }
        // (the snapshots of the place the run starts in)
        let start = engine.windows(2).rev().find(|pair| pair[0] == "--place").map(|pair| pair[1].clone());
        for (name, file) in &options.place_snapshots {
            if start.as_ref() == Some(name) {
                engine.extend(["--snapshot".to_string(), file.clone()]);
            }
        }
        let mut args = Vec::new();
        if let Some(place) = place {
            let path = PathBuf::from(&place);
            let extension = path.extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if extension == "rbxl" || extension == "rbxlx" {
                args.extend(["--snapshot".to_string(), place.clone(), "--roots".to_string(), String::new()]);
            } else if path.is_dir() {
                let project = path.join("default.project.json");
                if !project.is_file() {
                    bail!("{place} has no default.project.json: give a Rojo project file, a folder with one, or a place file");
                }
                args.extend(["--rojo".to_string(), project.to_string_lossy().into_owned()]);
            } else if place.ends_with(".json") {
                args.extend(["--rojo".to_string(), place.clone()]);
            } else {
                bail!("{place}: give a Rojo project file, a folder with a default.project.json, or a place file (.rbxl, .rbxlx)");
            }
        }
        args.extend(engine);
        let given = |args: &[String], name: &str| args.iter().any(|arg| arg == name || arg.starts_with(&format!("{name}=")));
        if let Some(name) = ["--mode", "--run-context", "--story", "--module", "--fixture", "--model", "--time", "--session", "--background", "--all-layers"].into_iter().find(|name| given(&args, name)) {
            bail!("r-interface play sets {name} itself");
        }
        for (name, value) in [("--viewport", DEFAULT_VIEWPORT), ("--scale", "1"), ("--physics", "on")] {
            if !given(&args, name) {
                args.extend([name.to_string(), value.to_string()]);
            }
        }
        // a playing client of a loopback pair, every ScreenGui of its PlayerGui drawn over a transparent background
        args.extend(["--mode", "play", "--run-context", "loopback", "--all-layers", "1", "--background", "transparent", "--time", "0"].map(str::to_string));
        options.engine = args;
        Ok(options)
    }
}

/// Refuses the command lines [`Options::parse`] refuses (a blank place, a folder without a `default.project.json`), for
/// startup to check before the state directory is made ([`crate::paths::initialize`]).
pub(crate) fn validate_arguments(argv: &[String]) -> Result<(), String> {
    Options::parse(argv).map(|_| ()).map_err(|error| format!("r-interface play: {error:#}"))
}

/// Whether an engine option takes a value (so a word after it is the value, not the place).
fn takes_value(option: &str) -> bool {
    !matches!(option, "--offline" | "--verbose" | "--no-snapshots" | "--headless" | "--session" | "--warm-assets" | "--play-profile") && option.starts_with("--") && !option.contains('=')
}

/// Where a frame's time went, in milliseconds (the speed report's and the stats overlay's split). The five parts (`r-engine`,
/// `bridge`, `r-object`, `r-interface`, `present`) add up to the frame; `input`, `step` and `gui` are `r-engine`'s parts. `live`, `draw`
/// and `gui_drawn` are the world's and the GUI's threads' own times, beside the engine's step in a window's pipelined
/// frame ([`Play::step_drawing`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FrameTimes {
    /// The engine's frame: input, the step (server and client), layout and the GUI's export
    pub r_engine: f64,
    /// The recorder's sample and take, and r-object's live scene taking it
    pub bridge: f64,
    /// r-object: the world's draw on its thread (`live`, `draw`), the part of it the frame waited for: past the engine's step
    /// in a window's pipelined frame
    pub r_object: f64,
    /// r-interface: the GUI's scene made ready for its draw, then the part of the draw on its thread (`gui_drawn`) the frame
    /// waited for past the world's
    pub r_interface: f64,
    /// The window's composite and present (the window's own; 0 headless): with vsync on, the wait for the display too
    pub present: f64,
    /// r-engine: the input events dispatched to the client
    pub input: f64,
    /// r-engine: the step, the server's frame then the client's (their scripts, physics, deferred work)
    pub step: f64,
    /// r-engine: the client's GUI laid out and exported to r-interface
    pub gui: f64,
    /// r-object: the live scene of the frame (the recording resolved at its moment, the world extracted), on the world's thread
    pub live: f64,
    /// r-object: the world drawn from it, on the world's thread
    pub draw: f64,
    /// r-interface: the GUI prepared and drawn, on its thread
    pub gui_drawn: f64,
}

/// What the engine's frame reply says of a frame beyond its time (its parts in [`FrameTimes`]): where the step's time
/// went by the engine's buckets, and its counts.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FrameDetail {
    /// The step's time by the engine's buckets (`heartbeat`, `renderEvents`, `deferred`, `timers`, `tweens`, ...), in
    /// milliseconds, largest first
    pub step_parts: Vec<(String, f64)>,
    /// Deferred jobs the frame ran (task.defer, deferred signal handlers)
    pub deferred_jobs: u64,
    /// The client's live instances
    pub instances: u64,
    /// The client's Luau heap, bytes
    pub luau_heap: u64,
    /// The process's private bytes, where measured
    pub process_bytes: Option<u64>,
}

impl FrameDetail {
    /// [`FrameDetail::from_reply`] of a clean frame read as fields: the same parts in the same order (the JSON's map
    /// holds them by name, a value JSON cannot hold left out).
    fn from_typed(typed: &engine::session::TypedFrame) -> FrameDetail {
        let mut step_parts: Vec<(String, f64)> = typed.parts.iter().filter(|(_, seconds)| seconds.is_finite()).map(|(name, seconds)| (name.to_string(), seconds * 1000.0)).filter(|(_, ms)| *ms > 0.0).collect();
        step_parts.sort_by(|a, b| a.0.cmp(&b.0));
        step_parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        FrameDetail { step_parts, deferred_jobs: typed.deferred_jobs, instances: typed.instances, luau_heap: typed.luau_heap, process_bytes: typed.process_bytes }
    }

    /// Reads a frame reply's `timings` and `counters` (engine::session's frame reply).
    fn from_reply(reply: &Value) -> FrameDetail {
        let timings = &reply["timings"];
        let mut step_parts: Vec<(String, f64)> = timings["simulationParts"]
            .as_object()
            .map(|parts| parts.iter().filter_map(|(name, seconds)| Some((name.clone(), seconds.as_f64()? * 1000.0))).filter(|(_, ms)| *ms > 0.0).collect())
            .unwrap_or_default();
        step_parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        FrameDetail {
            step_parts,
            deferred_jobs: reply["counters"]["simulationDetail"]["deferredJobs"].as_u64().unwrap_or(0),
            instances: timings["instances"].as_u64().unwrap_or(0),
            luau_heap: timings["luauHeapBytes"].as_u64().unwrap_or(0),
            process_bytes: timings["processBytes"].as_u64(),
        }
    }
}

/// Counts the stats overlay reads only while it is open ([`Play::gauges`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Gauges {
    pub client_instances: u64,
    /// None without a server (a place played with no loopback server)
    pub server_instances: Option<u64>,
    pub server_heap: Option<u64>,
}

/// One frame as the player stepped it: the time it covered, how it stepped and the input that went in before it. A run's
/// frames from the first, in order, step it again the same way ([`flag`]'s replay).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoggedFrame {
    /// Seconds of the engine's clock the frame covered
    pub dt: f64,
    /// Stepped as a window presents (the Heartbeats the time holds and one render step), else whole fixed frames
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub display: bool,
    /// The loopback server's step in a window that kept a live server's rate ([`Play::keep_server_rate`]): 0 it stood, else
    /// the seconds it stepped; absent, it stepped with the frame. A replay steps it the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<f64>,
    /// The input events given before it (live session shapes)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Value>,
    /// Luau run before the frame by a session's `eval` (`[side, source]`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evals: Vec<(String, String)>,
    /// The world was drawn after it (a window draws every frame; a session when it takes a screenshot). The live scene
    /// takes up its history from the frame it last drew, so a replay draws where the run drew.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drawn: bool,
    /// The work its clocks took in, the client's and the server's ([`clock_tape`]): what a profile's replay gives back
    #[serde(default, skip_serializing_if = "clock_tape::is_empty")]
    pub clocks: clock_tape::Sides,
}

/// A place played live (module docs).
pub struct Play {
    host: engine::cli::Host,
    recorder: engine::record::Recorder,
    /// The frames sampled so far (the next one's number)
    frames: u32,
    /// What draws the world, and the GUI: each here between frames, on its thread while a frame draws
    /// ([`Play::draw_beside`])
    world: Option<WorldDraw>,
    /// Only a live window can show material maps as they arrive. A replay always resolves them.
    stream_maps: bool,
    image_history: PathBuf,
    gui: Option<GuiDraw>,
    /// What the frames left out so far, by reason ([`left_out`])
    left_out: left_out::LeftOut,
    /// The threads the world and the GUI are drawn on, kept for the run (their thread-locals stay warm)
    world_thread: Worker,
    gui_thread: Worker,
    gpu: Arc<r_object::render::gpu::Gpu>,
    scene: SceneStore,
    presentation: ScrollPresentation,
    /// Input waiting for the next frame
    pending: Vec<Value>,
    /// The GUI's size in logical pixels and the device pixels per GUI pixel
    viewport: [f64; 2],
    /// The size the window asked for last ([`Play::resize`]), until a later one
    asked_size: Option<[f64; 2]>,
    scale: f64,
    quality: Option<u32>,
    /// The frame's times so far
    pub times: FrameTimes,
    /// What the engine's reply said of the frame last stepped
    pub detail: FrameDetail,
    /// Whether the engine's reply to the frame last stepped left its screen GUI clean (`unchanged`)
    pub screen_clean: bool,
    /// Whether the frame last drawn kept the GUI's last texture (nothing of it to draw anew)
    pub gui_kept: bool,
    /// Every frame stepped so far, from the first: what a replay steps again
    log: Vec<LoggedFrame>,
    /// The time the loopback server has gathered since it last stepped, when the window keeps a live server's rate for it
    /// ([`Play::keep_server_rate`]); None, it steps with every frame
    server_time: Option<f64>,
    /// The server's step a replay gives the next frame ([`Play::replay_server`])
    replayed_server: Option<f64>,
    /// Luau a session ran since the last frame (logged with the next)
    evals: Vec<(String, String)>,
    /// The last frames' times ([`Play::finish_frame`]): the overlay's graph and a flag's timings
    history: flag::History,
    /// The options the run was opened with (a flag's bundle keeps them)
    options: Options,
    /// The output of the run so far that was not reported yet (print, warn, error)
    reported: usize,
    /// A recording asked for (`record start`): its first frame's moment
    recording: Option<f64>,
    /// `R_INTERFACE_LUAU_PROFILE`: the client's Luau stacks sampled, written when the run ends
    _profile: Option<crate::luau_profile::ProfileGuard>,
    /// Why the engine steps no more (its scripts ran away), with the frames that overran in a row so far and where the
    /// output was looked at last
    halted: Option<String>,
    overruns: (u32, usize),
    /// The teleports the server lets through, the one to follow among them ([`teleport`])
    teleports: Rc<teleport::Teleports>,
    /// Output of the places the run left by a teleport, not reported yet
    carried: Vec<Value>,
    /// World frames drawn so far (used to trigger background pipeline-cache saves on frames 1 and 10)
    drawn_world_frames: u64,
    /// Background thread saving the Vulkan pipeline cache without stalling render frames
    pipeline_save: Option<std::thread::JoinHandle<()>>,
    /// Keeps Frame-0 `MaterialBinding`s alive in `Renderer`'s weak material map across the first draw
    warmup_kept: Option<r_object::render::ClipKept>,
    /// Keeps `modules::set_batch_frozen(true)` active for this play session's lifetime
    _frozen: FrozenBatchGuard,
    /// Keeps an activated single-file `.r-interface-boot` pack registered for this play session's lifetime
    _boot_pack: Option<engine::boot_pack::ActiveGuard>,
    /// Reusable typed delta buffer for zero-alloc steady-state bridge handoff to `r_object::scene::live::Live`
    delta_scratch: r_object::scene::typed_delta::TypedDeltaFrame,
    /// The places the run went to by a teleport before this one (0: the place it started in). A profile's segments
    pub segment: u32,
    /// The frames the place's opening stepped before its first window frame (its fast boot): the first of its log
    boot_frames: usize,
    /// How long the place took to open, ms
    open_ms: f64,
    /// The places the run left by a teleport, the first first: their input logs, so a profile replays from the run's
    /// first frame ([`profile::Closed`])
    earlier: Vec<profile::Closed>,
    /// The clocks the place's opening read (its mount and fast boot), both sides' ([`clock_tape`])
    open_clocks: clock_tape::Sides,
    /// A replay's first difference between the clocks given back and those read ([`Play::clock_difference`])
    clock_difference: Option<String>,
    /// The module files the opening prefetched ([`Options::prefetch`])
    prefetched: Vec<String>,
}

/// The next run decodes cached bundles in the background. Save the list once,
/// after the player has also opened menus and visited other parts of the scene.
/// Saving at boot first would overwrite the last visit's list, even when this
/// visit ends with exactly the same imports (the engine skips unchanged lists).
fn remember_after_play() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_PLAY_BUNDLE_HISTORY").as_deref() != Ok("0"))
}

fn remember_bundles(engine: &Engine) {
    engine::project::model_assets::remember(engine);
    if let Some((_, server)) = engine.peer_server() {
        engine::project::model_assets::remember(&server);
    }
}

impl Drop for Play {
    fn drop(&mut self) {
        if remember_after_play() && !std::thread::panicking() {
            remember_bundles(&self.host.engine);
        }
        if self.stream_maps && warm_world_enabled()
            && let Some(world) = &self.world
        {
            let images = world.kept.streamed_images();
            if !images.is_empty() {
                let older = load_prefetch_list(&self.image_history).unwrap_or_default();
                save_prefetch_list(&self.image_history, &recent_images(images, older));
            }
        }
        if let Some(handle) = self.pipeline_save.take() {
            let _ = handle.join();
        }
    }
}

/// A frame whose deferred queue still held work after the engine's per-flush budget (a chain of scripts' signals that
/// never ends) says so in the output with this; a play run stops stepping after [`RUNAWAY_FRAMES`] in a row, before
/// the queue takes the machine's memory.
const RUNAWAY: &str = "deferred queue exceeded its per-flush budget";
const RUNAWAY_FRAMES: u32 = 3;

/// [`Play::world`] and [`Play::gui`] are taken only while a frame draws.
const BACK: &str = "the world's and the GUI's draws are back between frames";

/// A live Roblox server's frame: it steps 60 times a second whatever its clients draw at ([`Play::keep_server_rate`])
const SERVER_FRAME: f64 = 1.0 / 60.0;

/// The server's step in a window's frame of `dt` while the window keeps a live server's rate ([`Play::keep_server_rate`]):
/// 0 while less than [`SERVER_FRAME`] has gathered since its last step (`gathered`), else all of it.
fn server_frame(gathered: &mut f64, dt: f64) -> f64 {
    // (the engine's display step takes at most a quarter second of a frame: engine::session Stepper)
    *gathered += dt.clamp(0.0, 0.25);
    if *gathered < SERVER_FRAME - 1e-9 { 0.0 } else { std::mem::take(gathered) }
}

/// r-object: what draws the world.
struct WorldDraw {
    live: r_object::scene::live::Live,
    renderer: r_object::render::Renderer,
    /// What r-object keeps of the world's last frame for the next ([`r_object::render::Renderer::render_kept`])
    kept: r_object::render::ClipKept,
    /// The world texture last drawn, given back to r-object once the next one is drawn
    texture: Option<wgpu::Texture>,
    /// What its last frame drew without: world GUIs skipped for a fault and assets that did not load ([`left_out`])
    left: Vec<(left_out::Kind, String, Option<String>)>,
}

impl WorldDraw {
    /// The live scene's frame (the one last sampled) drawn into a texture kept on the GPU, the ms of its live scene and
    /// of its draw.
    fn draw(&mut self, view: r_object::render::ViewRequest, stream_maps: bool) -> (Result<()>, f64, f64) {
        let Self { live, renderer, kept, texture, left } = self;
        let started = Instant::now();
        // r-object's live scene, kept from frame to frame: without the ScreenGuis and Roblox's own GUI, which r-interface draws
        let live_scene = {
            let _scope = crate::microprofile::scope("live scene");
            live.frame()
        };
        let live_ms = ms(started);
        let drawing = Instant::now();
        let drawn = live_scene.and_then(|live_scene| {
            let _scope = crate::microprofile::scope("r-object draw");
            let (mut images, stats) = if stream_maps {
                renderer.render_interactive(live_scene, &[view], kept)?
            } else {
                renderer.render_kept(live_scene, &[view], kept)?
            };
            left_of(&stats, left);
            let drawn = images.pop().and_then(|image| image.texture).context("r-object drew no texture")?;
            if let Some(old) = texture.replace(drawn) {
                renderer.give_back(old);
            }
            Ok(())
        });
        (drawn, live_ms, ms(drawing))
    }
}

/// What a world frame `stats` drew without, into `left` (its reason, and the GUI it was): the world GUIs r-object skipped for a
/// fault, not for where the camera is ([`left_out::ordinary_gui_skip`]), and the assets that did not load.
fn left_of(stats: &r_object::render::RenderStats, left: &mut Vec<(left_out::Kind, String, Option<String>)>) {
    left.clear();
    for skip in stats.gui_report.skipped.iter().filter(|skip| !left_out::ordinary_gui_skip(&skip.reason)) {
        left.push((left_out::Kind::WorldGui, skip.reason.clone(), Some(skip.path.clone())));
    }
    for missing in &stats.missing {
        left.push((left_out::Kind::Asset, missing.clone(), None));
    }
}

/// r-interface: what draws the GUI over the world.
struct GuiDraw {
    assets: AssetStore,
    preparer: DrawPreparer,
    renderer: GpuRenderer,
    /// r-interface's frame texture as last drawn (its view, size and generation): what a frame with nothing to draw anew shows
    /// again ([`GuiDraw::unchanged`])
    last: Option<(wgpu::TextureView, u32, u32, u64)>,
    /// The error of the text the last frame drew without its glyphs, if one did ([`GuiDraw::text_failed`])
    text_error: Option<String>,
}

/// A text whose glyphs are missing with none on the way draws nothing for the frame, and its glyphs are asked for
/// again, instead of failing the GUI's frame (the window then shows its last frame, GUI and world, for as long as the
/// text is on screen). `R_INTERFACE_PLAY_TEXT_SKIP=0`: such a text fails the frame, as before.
fn text_skip_enabled() -> bool {
    std::env::var("R_INTERFACE_PLAY_TEXT_SKIP").map_or(true, |value| value != "0")
}

/// The longest a GUI frame waits for glyphs still on the glyph worker ([`frame_glyphs`]): a last resort, 2 ms at most, as a
/// wait trades a blank text for a missed frame.
const GLYPH_WAIT: Duration = Duration::from_millis(2);

/// The glyphs this frame's texts asked for ([`present_gui`]): a few are rasterized in the frame that asks
/// (assets.rs `AssetStore::rasterize_now`), as a client rasterizes a text's glyphs before it draws it; a batch on the glyph
/// worker is waited for up to [`GLYPH_WAIT`]. A text drew nothing while its glyphs were on the way, so a label whose TextSize
/// a hover tween changes every frame, needing new glyph sizes each frame, was blank all through the tween.
/// `R_INTERFACE_PLAY_GLYPH_WAIT=0`: no wait.
fn frame_glyphs(assets: &mut AssetStore, wait: bool) {
    if wait {
        let _scope = crate::microprofile::scope("glyph wait");
        assets.wait_for_glyphs(GLYPH_WAIT);
    }
}

fn glyph_wait_enabled() -> bool {
    static WAIT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| std::env::var("R_INTERFACE_PLAY_GLYPH_WAIT").map_or(true, |value| value != "0"))
}

fn resize_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_PLAY_RESIZE").map_or(true, |value| value != "0"))
}

impl GuiDraw {
    /// The GUI's scene as the frame shows it ([`present_gui`]) drawn into r-interface's frame texture.
    fn draw(&mut self, presented: &SceneStore) -> Result<crate::render::gpu::RenderedFrame> {
        self.last = None;
        frame_glyphs(&mut self.assets, glyph_wait_enabled());
        let packet = self.preparer.prepare(presented, &self.assets)?;
        self.text_failed();
        let frame = self.renderer.render(&packet)?;
        self.last = Some((frame.view.clone(), frame.width, frame.height, frame.generation));
        Ok(frame)
    }

    /// After a frame that drew a text without its glyphs, none on the way: the store looks every text's glyphs up again
    /// on the next frame and asks for the missing ones (AssetStore::recheck_text). Said once until a frame has none.
    fn text_failed(&mut self) {
        let stats = self.preparer.last_stats();
        if stats.texts_failed == 0 {
            self.text_error = None;
            return;
        }
        let error = stats.text_error.clone().unwrap_or_default();
        self.assets.recheck_text();
        if self.text_error.as_ref() != Some(&error) {
            eprintln!("r-interface play: {} text(s) drawn without their glyphs, asked for again: {error}", stats.texts_failed);
            self.text_error = Some(error);
        }
    }

    /// The frame last drawn when `presented` has nothing to draw anew (the preparer's packet would be `unchanged`, and
    /// the renderer would answer it with the frame it holds): the frame needs no draw on the GUI's thread. Never under
    /// `R_INTERFACE_PLAY_GUI_REUSE=0`.
    fn unchanged(&self, presented: &SceneStore) -> Option<crate::render::gpu::RenderedFrame> {
        static REUSE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*REUSE.get_or_init(|| std::env::var("R_INTERFACE_PLAY_GUI_REUSE").map_or(true, |value| value != "0")) {
            return None;
        }
        let (view, width, height, generation) = self.last.as_ref()?;
        let (device_width, device_height) = presented.viewport().device_size();
        let same = (device_width, device_height) == (*width, *height) && self.preparer.unchanged(presented, &self.assets);
        same.then(|| crate::render::gpu::RenderedFrame { view: view.clone(), width: *width, height: *height, generation: *generation, stats: Default::default() })
    }
}

/// A thread kept for the run that runs the jobs given to it in order.
struct Worker {
    jobs: Option<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    /// `name`'s thread (the microprofiler's too).
    fn new(name: &'static str) -> Result<Worker> {
        let (jobs, given) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let thread = std::thread::Builder::new().name(name.into()).spawn(move || {
            crate::microprofile::register_thread(name);
            for job in given {
                job();
            }
        })?;
        Ok(Worker { jobs: Some(jobs), thread: Some(thread) })
    }

    /// Runs `job` on the thread (here if the thread is gone); its result comes on the channel returned, a panic as the
    /// panic's payload.
    fn run<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static) -> std::sync::mpsc::Receiver<std::thread::Result<T>> {
        let (done, result) = std::sync::mpsc::sync_channel(1);
        let job: Box<dyn FnOnce() + Send> = Box::new(move || {
            let _ = done.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)));
        });
        if let Err(std::sync::mpsc::SendError(job)) = self.jobs.as_ref().expect("a worker's jobs go until it drops").send(job) {
            job();
        }
        result
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A job's result ([`Worker::run`]), its panic carried on here.
fn joined<T>(result: &std::sync::mpsc::Receiver<std::thread::Result<T>>) -> T {
    match result.recv() {
        Ok(Ok(value)) => value,
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(_) => panic!("a worker's job ended without a result"),
    }
}

/// Monotonic boot phase logs (`R_INTERFACE_BOOT_TIMINGS=1`), zero overhead when unset.
pub(crate) fn boot_timings_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_BOOT_TIMINGS").as_deref() == Ok("1"))
}

/// Overlaps `Gpu::new` + `Renderer::new` + `GpuRenderer::new` with `Host::start_with` (`R_INTERFACE_PARALLEL_BOOT=0` disables).
fn parallel_boot_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_PARALLEL_BOOT").as_deref() != Ok("0"))
}

/// Avoids blocking Frame 1 waiting for async asset downloads (`R_INTERFACE_BOOT_NONBLOCKING_ASSETS=0` settles synchronously).
fn boot_nonblocking_assets_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_BOOT_NONBLOCKING_ASSETS").as_deref() != Ok("0"))
}

/// Enables `KIND_SOURCE_STAT` stamp-only module loads and cross-side bytecode sharing in `r-interface play` (`R_INTERFACE_PLAY_STAT_CACHE=0` disables).
fn play_stat_cache_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_PLAY_STAT_CACHE").as_deref() != Ok("0"))
}

/// Overlaps boot module reads and compiles across worker threads in `r-interface play` (`R_INTERFACE_PLAY_PREFETCH=0` disables).
fn play_prefetch_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_PLAY_PREFETCH").as_deref() != Ok("0"))
}

/// Steps `--boot-frames` / `--boot-ready` silently without drawing intermediate frames (`R_INTERFACE_FAST_BOOT=0` disables).
fn fast_boot_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_FAST_BOOT").as_deref() != Ok("0"))
}

/// Pre-warms `r_object::Renderer` (meshes, materials, textures, residency, Vulkan pipelines) from Frame 0 on
/// `world_thread` in parallel with `fast_boot` (`R_INTERFACE_WARM_GPU_DURING_BOOT=0` disables).
fn warm_gpu_during_boot_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_WARM_GPU_DURING_BOOT").as_deref() != Ok("0"))
}

/// Reuses Frame-0 warmup `ClipKept` (LightGrid, geometry buffers, residency) directly in `WorldDraw`
/// instead of rebuilding from scratch on Frame `N_boot` (`R_INTERFACE_WARM_GPU_REUSE_KEPT=0` disables).
fn warm_gpu_reuse_kept_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_WARM_GPU_REUSE_KEPT").as_deref() != Ok("0"))
}

static PLAY_FROZEN_REFS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Reference-counted guard that keeps `engine::lua::modules::set_batch_frozen(true)` active while a `Play`
/// session (or `--warm-assets`) runs, restoring `false` when the last guard drops so unit tests stay isolated.
struct FrozenBatchGuard {
    active: bool,
}

impl FrozenBatchGuard {
    fn acquire() -> Self {
        if !play_stat_cache_enabled() {
            return Self { active: false };
        }
        if PLAY_FROZEN_REFS.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 0 {
            engine::lua::modules::set_batch_frozen(true);
        }
        Self { active: true }
    }
}

impl Drop for FrozenBatchGuard {
    fn drop(&mut self) {
        if self.active && PLAY_FROZEN_REFS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
            engine::lua::modules::set_batch_frozen(false);
        }
    }
}

/// Deterministic cache file path storing the `.luau`/`.lua`/`.json` files read during a place's boot.
fn prefetch_list_path(repo: &Path, engine_args: &[String]) -> PathBuf {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |text: &str| {
        for &byte in text.as_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let mut idx = 0;
    while idx < engine_args.len() {
        let key = engine_args[idx].as_str();
        if matches!(key, "--rojo" | "--project" | "--place" | "--snapshot" | "--roots") {
            feed(key);
            if let Some(val) = engine_args.get(idx + 1) {
                feed(val);
            }
            idx += 2;
        } else {
            idx += 1;
        }
    }
    engine::state_dir(repo).join(format!("play-prefetch-{hash:016x}.txt"))
}

fn load_prefetch_list(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let files: Vec<String> = text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect();
    (!files.is_empty()).then_some(files)
}

fn collect_boot_sources(engine: &Rc<Engine>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut take = |eng: &Engine| {
        for path in engine::lua::modules::read_files(eng) {
            if (path.ends_with(".luau") || path.ends_with(".lua") || path.ends_with(".json")) && seen.insert(path.clone()) {
                out.push(path);
            }
        }
    };
    if let Some((_, server)) = engine.peer_server() {
        take(&server);
    }
    take(engine);
    out
}

fn save_prefetch_list(path: &Path, files: &[String]) {
    if files.is_empty() {
        return;
    }
    if let Ok(existing) = std::fs::read_to_string(path) {
        let existing_count = existing.lines().filter(|line| !line.trim().is_empty()).count();
        if existing_count > files.len() {
            return;
        }
        let body = files.join("\n");
        if existing == body {
            return;
        }
    }
    let body = files.join("\n");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&tmp, body.as_bytes()).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::write(path, body.as_bytes());
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Compiled `--boot-ready` predicate running in its own isolated read-only Luau VM so polling it
/// never allocates in the game's VM heap, shifts its GC threshold, or mutates work/cold-touch state.
struct BootReady {
    func: mlua::Function,
    _lua: mlua::Lua,
}

#[derive(Clone)]
struct ReadOnlyInstance {
    engine: Rc<Engine>,
    id: engine::InstanceId,
}

#[derive(Clone)]
struct ReadOnlyEnumRoot {
    reflection: Arc<engine::Reflection>,
}

#[derive(Clone)]
struct ReadOnlyEnumType {
    reflection: Arc<engine::Reflection>,
    name: String,
}

#[derive(Clone)]
struct ReadOnlyEnumItem {
    reflection: Arc<engine::Reflection>,
    id: engine::reflection::EnumItemId,
}

fn readonly_wrap(lua: &mlua::Lua, engine: &Rc<Engine>, id: Option<engine::InstanceId>) -> mlua::Result<mlua::Value> {
    match id {
        Some(found) => Ok(mlua::Value::UserData(lua.create_userdata(ReadOnlyInstance { engine: engine.clone(), id: found })?)),
        None => Ok(mlua::Value::Nil),
    }
}

fn readonly_vec2(lua: &mlua::Lua, x: f64, y: f64) -> mlua::Result<mlua::Value> {
    let tbl = lua.create_table_with_capacity(0, 2)?;
    tbl.raw_set("X", x)?;
    tbl.raw_set("Y", y)?;
    Ok(mlua::Value::Table(tbl))
}

fn readonly_value_to_lua(lua: &mlua::Lua, engine: &Rc<Engine>, dom: &engine::dom::Dom, value: Option<&engine::Value>) -> mlua::Result<mlua::Value> {
    match value {
        None | Some(engine::Value::Nil | engine::Value::NoInstance) => Ok(mlua::Value::Nil),
        Some(engine::Value::Bool(b)) => Ok(mlua::Value::Boolean(*b)),
        Some(engine::Value::Number(n)) => Ok(mlua::Value::Number(*n)),
        Some(engine::Value::String(s)) => Ok(mlua::Value::String(lua.create_string(s.as_bytes())?)),
        Some(engine::Value::EnumItem(id)) => Ok(mlua::Value::UserData(lua.create_userdata(ReadOnlyEnumItem {
            reflection: engine.reflection.clone(),
            id: *id,
        })?)),
        Some(engine::Value::Instance(target)) => {
            if dom.get(*target).is_some() {
                Ok(mlua::Value::UserData(lua.create_userdata(ReadOnlyInstance { engine: engine.clone(), id: *target })?))
            } else {
                Ok(mlua::Value::Nil)
            }
        }
        Some(engine::Value::Vector2(v)) => readonly_vec2(lua, f64::from(v.x), f64::from(v.y)),
        Some(engine::Value::Vector3(v)) => {
            let tbl = lua.create_table_with_capacity(0, 3)?;
            tbl.raw_set("X", f64::from(v.x))?;
            tbl.raw_set("Y", f64::from(v.y))?;
            tbl.raw_set("Z", f64::from(v.z))?;
            Ok(mlua::Value::Table(tbl))
        }
        Some(engine::Value::Color3(c)) => {
            let tbl = lua.create_table_with_capacity(0, 3)?;
            tbl.raw_set("R", f64::from(c.r))?;
            tbl.raw_set("G", f64::from(c.g))?;
            tbl.raw_set("B", f64::from(c.b))?;
            Ok(mlua::Value::Table(tbl))
        }
        Some(engine::Value::UDim(u)) => {
            let tbl = lua.create_table_with_capacity(0, 2)?;
            tbl.raw_set("Scale", f64::from(u.scale))?;
            tbl.raw_set("Offset", u.offset)?;
            Ok(mlua::Value::Table(tbl))
        }
        Some(engine::Value::UDim2(u)) => {
            let x = lua.create_table_with_capacity(0, 2)?;
            x.raw_set("Scale", f64::from(u.x.scale))?;
            x.raw_set("Offset", u.x.offset)?;
            let y = lua.create_table_with_capacity(0, 2)?;
            y.raw_set("Scale", f64::from(u.y.scale))?;
            y.raw_set("Offset", u.y.offset)?;
            let tbl = lua.create_table_with_capacity(0, 2)?;
            tbl.raw_set("X", x)?;
            tbl.raw_set("Y", y)?;
            Ok(mlua::Value::Table(tbl))
        }
        Some(engine::Value::Content(content)) => match content.uri() {
            Some(uri) => Ok(mlua::Value::String(lua.create_string(uri.as_bytes())?)),
            None => Ok(mlua::Value::Nil),
        },
        Some(_) => Ok(mlua::Value::Nil),
    }
}

fn readonly_find_recursive(
    dom: &engine::dom::Dom,
    root: engine::InstanceId,
    matches: &impl Fn(&engine::dom::Instance) -> bool,
) -> Option<engine::InstanceId> {
    let mut stack: Vec<engine::InstanceId> = Vec::new();
    if let Some(inst) = dom.get(root) {
        for &child in inst.children.iter().rev() {
            stack.push(child);
        }
    }
    while let Some(cur) = stack.pop() {
        let Some(inst) = dom.get(cur) else { continue };
        if matches(inst) {
            return Some(cur);
        }
        for &child in inst.children.iter().rev() {
            stack.push(child);
        }
    }
    None
}

impl mlua::UserData for ReadOnlyEnumRoot {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::Index, |lua, this, name: String| {
            if this.reflection.enum_id(&name).is_some() {
                Ok(mlua::Value::UserData(lua.create_userdata(ReadOnlyEnumType {
                    reflection: this.reflection.clone(),
                    name,
                })?))
            } else {
                Ok(mlua::Value::Nil)
            }
        });
    }
}

impl mlua::UserData for ReadOnlyEnumType {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::Index, |lua, this, item: String| {
            if let Some(id) = this.reflection.enum_item(&this.name, &item) {
                Ok(mlua::Value::UserData(lua.create_userdata(ReadOnlyEnumItem {
                    reflection: this.reflection.clone(),
                    id,
                })?))
            } else {
                Ok(mlua::Value::Nil)
            }
        });
    }
}

impl mlua::UserData for ReadOnlyEnumItem {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::Eq, |_, this, other: mlua::AnyUserData| {
            Ok(other.borrow::<ReadOnlyEnumItem>().is_ok_and(|o| o.id == this.id))
        });
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, this, ()| Ok(this.reflection.enum_item_path(this.id)));
        methods.add_meta_method(mlua::MetaMethod::Index, |lua, this, key: String| {
            let info = this.reflection.enum_item_info(this.id);
            match key.as_str() {
                "Name" => Ok(mlua::Value::String(lua.create_string(info.name.as_bytes())?)),
                "Value" => Ok(mlua::Value::Number(info.value)),
                "EnumType" => Ok(mlua::Value::UserData(lua.create_userdata(ReadOnlyEnumType {
                    reflection: this.reflection.clone(),
                    name: this.reflection.enum_item_type_name(this.id).to_string(),
                })?)),
                _ => Ok(mlua::Value::Nil),
            }
        });
    }
}

impl mlua::UserData for ReadOnlyInstance {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("GetService", |lua, this, class_name: String| {
            let state = this.engine.state.borrow();
            let found = state.dom.get(this.id).and_then(|inst| {
                inst.children.iter().copied().find(|&child| {
                    state.dom.get(child).is_some_and(|c| {
                        this.engine.reflection.class(c.class).name.as_ref() == class_name || c.name.as_bytes() == class_name.as_bytes()
                    })
                })
            });
            readonly_wrap(lua, &this.engine, found)
        });
        methods.add_method("FindService", |lua, this, class_name: String| {
            let state = this.engine.state.borrow();
            let found = state.dom.get(this.id).and_then(|inst| {
                inst.children.iter().copied().find(|&child| {
                    state.dom.get(child).is_some_and(|c| {
                        this.engine.reflection.class(c.class).name.as_ref() == class_name || c.name.as_bytes() == class_name.as_bytes()
                    })
                })
            });
            readonly_wrap(lua, &this.engine, found)
        });
        methods.add_method("FindFirstChild", |lua, this, (name, recursive): (String, Option<bool>)| {
            let state = this.engine.state.borrow();
            let found = if state.dom.get(this.id).is_none() {
                None
            } else if recursive.unwrap_or(false) {
                readonly_find_recursive(&state.dom, this.id, &|inst| inst.name.as_bytes() == name.as_bytes())
            } else {
                state.dom.find_child(this.id, name.as_bytes())
            };
            readonly_wrap(lua, &this.engine, found)
        });
        methods.add_method("FindFirstChildOfClass", |lua, this, class_name: String| {
            let state = this.engine.state.borrow();
            let found = if state.dom.get(this.id).is_none() {
                None
            } else {
                this.engine.reflection.class_id(&class_name).and_then(|cid| state.dom.find_child_of_class(this.id, cid))
            };
            readonly_wrap(lua, &this.engine, found)
        });
        methods.add_method("FindFirstChildWhichIsA", |lua, this, (class_name, recursive): (String, Option<bool>)| {
            let state = this.engine.state.borrow();
            let found = if state.dom.get(this.id).is_none() {
                None
            } else if recursive.unwrap_or(false) {
                readonly_find_recursive(&state.dom, this.id, &|inst| this.engine.reflection.is_a(inst.class, &class_name))
            } else {
                state.dom.at(this.id).children.iter().copied().find(|&child| {
                    state.dom.get(child).is_some_and(|inst| this.engine.reflection.is_a(inst.class, &class_name))
                })
            };
            readonly_wrap(lua, &this.engine, found)
        });
        methods.add_method("FindFirstAncestor", |lua, this, name: String| {
            let state = this.engine.state.borrow();
            let mut cur = state.dom.get(this.id).and_then(|inst| inst.parent);
            while let Some(node) = cur {
                if state.dom.get(node).is_some_and(|inst| inst.name.as_bytes() == name.as_bytes()) {
                    return readonly_wrap(lua, &this.engine, Some(node));
                }
                cur = state.dom.get(node).and_then(|inst| inst.parent);
            }
            Ok(mlua::Value::Nil)
        });
        methods.add_method("FindFirstAncestorOfClass", |lua, this, class_name: String| {
            let state = this.engine.state.borrow();
            let mut cur = state.dom.get(this.id).and_then(|inst| inst.parent);
            while let Some(node) = cur {
                if state.dom.get(node).is_some_and(|inst| this.engine.reflection.class(inst.class).name.as_ref() == class_name) {
                    return readonly_wrap(lua, &this.engine, Some(node));
                }
                cur = state.dom.get(node).and_then(|inst| inst.parent);
            }
            Ok(mlua::Value::Nil)
        });
        methods.add_method("FindFirstAncestorWhichIsA", |lua, this, class_name: String| {
            let state = this.engine.state.borrow();
            let mut cur = state.dom.get(this.id).and_then(|inst| inst.parent);
            while let Some(node) = cur {
                if state.dom.get(node).is_some_and(|inst| this.engine.reflection.is_a(inst.class, &class_name)) {
                    return readonly_wrap(lua, &this.engine, Some(node));
                }
                cur = state.dom.get(node).and_then(|inst| inst.parent);
            }
            Ok(mlua::Value::Nil)
        });
        methods.add_method("GetChildren", |lua, this, ()| {
            let state = this.engine.state.borrow();
            let children = state.dom.get(this.id).map_or(&[][..], |inst| inst.children.slice());
            let tbl = lua.create_table_with_capacity(children.len(), 0)?;
            for (idx, &child) in children.iter().enumerate() {
                tbl.raw_set(idx + 1, lua.create_userdata(ReadOnlyInstance { engine: this.engine.clone(), id: child })?)?;
            }
            Ok(tbl)
        });
        methods.add_method("GetDescendants", |lua, this, ()| {
            let state = this.engine.state.borrow();
            let descendants = if state.dom.get(this.id).is_some() { state.dom.descendants(this.id) } else { Vec::new() };
            let tbl = lua.create_table_with_capacity(descendants.len(), 0)?;
            for (idx, child) in descendants.into_iter().enumerate() {
                tbl.raw_set(idx + 1, lua.create_userdata(ReadOnlyInstance { engine: this.engine.clone(), id: child })?)?;
            }
            Ok(tbl)
        });
        methods.add_method("IsA", |_, this, class_name: String| {
            let state = this.engine.state.borrow();
            Ok(state.dom.get(this.id).is_some_and(|inst| this.engine.reflection.is_a(inst.class, &class_name)))
        });
        methods.add_method("IsDescendantOf", |_, this, other: Option<mlua::AnyUserData>| {
            let Some(other) = other else { return Ok(true) };
            let Ok(ancestor) = other.borrow::<ReadOnlyInstance>() else { return Ok(false) };
            let state = this.engine.state.borrow();
            let mut cur = state.dom.get(this.id).and_then(|inst| inst.parent);
            while let Some(node) = cur {
                if node == ancestor.id {
                    return Ok(true);
                }
                cur = state.dom.get(node).and_then(|inst| inst.parent);
            }
            Ok(false)
        });
        methods.add_method("IsAncestorOf", |_, this, other: Option<mlua::AnyUserData>| {
            let Some(other) = other else { return Ok(false) };
            let Ok(descendant) = other.borrow::<ReadOnlyInstance>() else { return Ok(false) };
            let state = this.engine.state.borrow();
            let mut cur = state.dom.get(descendant.id).and_then(|inst| inst.parent);
            while let Some(node) = cur {
                if node == this.id {
                    return Ok(true);
                }
                cur = state.dom.get(node).and_then(|inst| inst.parent);
            }
            Ok(false)
        });
        methods.add_method("GetFullName", |_, this, ()| {
            let state = this.engine.state.borrow();
            Ok(if state.dom.get(this.id).is_some() { state.dom.full_name(&this.engine.reflection, this.id) } else { String::new() })
        });
        methods.add_method("GetAttribute", |lua, this, name: String| {
            let state = this.engine.state.borrow();
            let val = state.dom.get(this.id).and_then(|inst| inst.attribute(name.as_bytes()));
            readonly_value_to_lua(lua, &this.engine, &state.dom, val)
        });
        methods.add_method("GetAttributes", |lua, this, ()| {
            let state = this.engine.state.borrow();
            let tbl = lua.create_table()?;
            if let Some(inst) = state.dom.get(this.id) {
                for (key, val) in inst.cold().attributes.iter() {
                    tbl.raw_set(lua.create_string(key.as_bytes())?, readonly_value_to_lua(lua, &this.engine, &state.dom, Some(val))?)?;
                }
            }
            Ok(tbl)
        });
        methods.add_method("HasTag", |_, this, tag: String| {
            let state = this.engine.state.borrow();
            Ok(state.dom.get(this.id).is_some_and(|inst| inst.cold().tags.iter().any(|t| t.as_bytes() == tag.as_bytes())))
        });
        methods.add_method("GetTags", |lua, this, ()| {
            let state = this.engine.state.borrow();
            let tbl = lua.create_table()?;
            if let Some(inst) = state.dom.get(this.id) {
                for (idx, tag) in inst.cold().tags.iter().enumerate() {
                    tbl.raw_set(idx + 1, lua.create_string(tag.as_bytes())?)?;
                }
            }
            Ok(tbl)
        });
        methods.add_meta_method(mlua::MetaMethod::Eq, |_, this, other: mlua::AnyUserData| {
            Ok(other.borrow::<ReadOnlyInstance>().is_ok_and(|o| o.id == this.id && Rc::ptr_eq(&o.engine, &this.engine)))
        });
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, this, ()| {
            let state = this.engine.state.borrow();
            Ok(state.dom.get(this.id).map_or_else(|| "Instance".to_string(), |inst| inst.name.to_string()))
        });
        methods.add_meta_method(mlua::MetaMethod::NewIndex, |_, _, (_key, _val): (mlua::Value, mlua::Value)| -> mlua::Result<()> {
            Err(mlua::Error::runtime("--boot-ready predicate is read-only"))
        });
        methods.add_meta_method(mlua::MetaMethod::Index, |lua, this, key: String| {
            let state = this.engine.state.borrow();
            let Some(inst) = state.dom.get(this.id) else {
                return Ok(mlua::Value::Nil);
            };
            match key.as_str() {
                "Name" => return Ok(mlua::Value::String(lua.create_string(inst.name.as_bytes())?)),
                "ClassName" => return Ok(mlua::Value::String(lua.create_string(this.engine.reflection.class(inst.class).name.as_bytes())?)),
                "Parent" => return readonly_wrap(lua, &this.engine, inst.parent),
                "LocalPlayer" | "localPlayer" if this.engine.reflection.is_a(inst.class, "Players") => {
                    return readonly_wrap(lua, &this.engine, this.engine.world().local_player);
                }
                "CurrentCamera" if this.engine.reflection.is_a(inst.class, "Workspace") => {
                    let world = this.engine.world();
                    let cam = match state.dom.at(world.workspace).stored(engine::K::CurrentCamera as engine::NameId) {
                        Some(engine::Value::Instance(id)) if state.dom.get(*id).is_some() => Some(*id),
                        _ if this.engine.options.edit_mode() => state.dom.get(world.camera).is_some().then_some(world.camera),
                        _ => None,
                    };
                    return readonly_wrap(lua, &this.engine, cam);
                }
                "DistributedGameTime" if this.engine.reflection.is_a(inst.class, "Workspace") => {
                    return Ok(mlua::Value::Number(state.sched.game_time.unwrap_or_else(|| state.sched.time())));
                }
                "AbsolutePosition" | "AbsoluteSize" | "AbsoluteRotation" => {
                    let layout = this.engine.layout().borrow();
                    if let Some(record) = layout.as_ref().and_then(|l| l.record(this.id)) {
                        return match key.as_str() {
                            "AbsolutePosition" => {
                                let (x, y) = engine::layout::absolute_position(record);
                                readonly_vec2(lua, x, y)
                            }
                            "AbsoluteSize" => readonly_vec2(lua, record.w, record.h),
                            _ => Ok(mlua::Value::Number(record.rotation)),
                        };
                    }
                }
                _ => {}
            }
            if let Some(name_id) = this.engine.reflection.name_id(&key)
                && this.engine.reflection.class_property(inst.class, name_id).is_some()
            {
                return readonly_value_to_lua(lua, &this.engine, &state.dom, state.dom.raw_get_of(inst, name_id));
            }
            readonly_wrap(lua, &this.engine, state.dom.find_child(this.id, key.as_bytes()))
        });
    }
}

/// Compiles a `--boot-ready` Luau predicate in an isolated read-only VM so polling it adds zero
/// allocations, GC threshold drift, or work/cold-touch perturbation to the game's VM.
fn compile_boot_ready(engine: &Rc<Engine>, path: &Path) -> Result<BootReady> {
    let source = std::fs::read_to_string(path).with_context(|| format!("reading --boot-ready {}", path.display()))?;
    let lua = mlua::Lua::new();
    let game_id = engine.state.borrow().collection.game.unwrap_or_else(|| engine.world().game);
    let workspace_id = engine.world().workspace;
    let globals = lua.globals();
    globals
        .set("game", ReadOnlyInstance { engine: engine.clone(), id: game_id })
        .map_err(|error| anyhow!("--boot-ready {}: {error}", path.display()))?;
    globals
        .set("workspace", ReadOnlyInstance { engine: engine.clone(), id: workspace_id })
        .map_err(|error| anyhow!("--boot-ready {}: {error}", path.display()))?;
    globals
        .set("Enum", ReadOnlyEnumRoot { reflection: engine.reflection.clone() })
        .map_err(|error| anyhow!("--boot-ready {}: {error}", path.display()))?;
    let func = lua
        .load(&source)
        .set_name(format!("=r-interface.play.boot_ready:{}", path.display()))
        .into_function()
        .map_err(|error| anyhow!("--boot-ready {}: {error}", path.display()))?;
    Ok(BootReady { func, _lua: lua })
}

/// Evaluates a compiled `--boot-ready` predicate in its isolated read-only VM.
fn eval_boot_ready(pred: &BootReady) -> Result<bool> {
    let value: mlua::Value = pred.func.call(()).map_err(|error| anyhow!("--boot-ready: {error}"))?;
    Ok(!matches!(value, mlua::Value::Nil | mlua::Value::Boolean(false)))
}

fn watch_runaway_state(engine: &Rc<Engine>, overruns: &mut (u32, usize), halted: &mut Option<String>) {
    let state = engine.state.borrow();
    let entries = &state.output.entries;
    let overran = entries.iter().skip(overruns.1).any(|entry| entry.message.contains(RUNAWAY));
    *overruns = (if overran { overruns.0 + 1 } else { 0 }, entries.len());
    if overruns.0 >= RUNAWAY_FRAMES {
        *halted = Some(format!(
            "the game's scripts ran away: {RUNAWAY_FRAMES} frames in a row ended with work still queued past the engine's budget (a chain of signals that never ends), so the engine steps no more and the frame stays as it is"
        ));
    }
}

/// Logs elapsed ms from `R_INTERFACE_LAUNCH_QPC` (set by `r-interface-launch`) to `main()` entry when `R_INTERFACE_BOOT_TIMINGS=1`.
#[cfg(windows)]
pub fn log_launch_to_main() {
    if !boot_timings_enabled() {
        return;
    }
    let Ok(raw) = std::env::var("R_INTERFACE_LAUNCH_QPC") else { return };
    let Ok(launch_qpc) = raw.trim().parse::<i64>() else { return };
    unsafe extern "system" {
        fn QueryPerformanceCounter(counter: *mut i64) -> i32;
        fn QueryPerformanceFrequency(freq: *mut i64) -> i32;
    }
    let mut now = 0i64;
    let mut freq = 1i64;
    // SAFETY: valid out-pointers to stack locals; Win32 QPC always succeeds on XP+.
    unsafe {
        QueryPerformanceCounter(&mut now);
        QueryPerformanceFrequency(&mut freq);
    }
    let elapsed_ms = ((now - launch_qpc) as f64) * 1000.0 / (freq.max(1) as f64);
    eprintln!("[boot] {{\"phase\":\"launcher_to_main\",\"ms\":{elapsed_ms:.3}}}");
}

#[cfg(not(windows))]
pub fn log_launch_to_main() {}

/// Configures `r-object`'s state directory beside `repo`'s cache before `Gpu::new()` so Vulkan's
/// `gpu.json` and `pipelines/` lookup see the right directory from the start.
fn configure_r_object_state_dir(repo: &Path) {
    if std::env::var_os("R_OBJECT_STATE_DIR").is_none() {
        r_object::output::set_state_dir(engine::state_dir(repo).join("r-object"));
    }
}

enum GpuBoot {
    Existing(Arc<r_object::render::gpu::Gpu>),
    Create,
}

struct GpuInit {
    gpu: Arc<r_object::render::gpu::Gpu>,
    renderer: r_object::render::Renderer,
    gui: GpuRenderer,
    gpu_new_ms: f64,
    renderer_new_ms: f64,
    gui_renderer_new_ms: f64,
    gpu_join_wait_ms: f64,
}

struct WarmWorld {
    live: r_object::scene::live::Live,
    renderer: r_object::render::Renderer,
    kept: r_object::render::ClipKept,
    warmup_kept: Option<r_object::render::ClipKept>,
    warm_gpu_ms: f64,
}

/// Resolves the project directory for `--boot-pack` activation (`--project <dir>` or the parent of `--rojo <file>`).
fn boot_pack_project_root(engine_args: &[String]) -> Option<PathBuf> {
    engine_args
        .windows(2)
        .find(|pair| pair[0] == "--project")
        .map(|pair| PathBuf::from(&pair[1]))
        .or_else(|| engine_args.windows(2).find(|pair| pair[0] == "--rojo").and_then(|pair| Path::new(&pair[1]).parent().map(Path::to_path_buf)))
}

fn activate_boot_pack(options: &Options, boot_t: bool) -> Option<engine::boot_pack::ActiveGuard> {
    let pack_path = options.boot_pack.as_deref()?;
    let project_root = boot_pack_project_root(&options.engine)?;
    match engine::boot_pack::activate(pack_path, &project_root) {
        Ok((guard, stats)) => {
            if boot_t {
                eprintln!(
                    "[boot] {{\"phase\":\"boot_pack\",\"open_ms\":{:.2},\"dirs\":{},\"luau\":{},\"bjson\":{},\"raw\":{},\"engine\":{},\"bytes\":{},\"mapped\":{}}}",
                    stats.open_ms, stats.dirs, stats.luau, stats.bjson, stats.raw, stats.engine_chunks, stats.file_bytes, stats.mapped
                );
            }
            Some(guard)
        }
        Err(reason) => {
            if boot_t || !engine::boot_pack::disabled() {
                eprintln!("r-interface play: boot pack skipped ({reason}), reading loose files");
            }
            None
        }
    }
}

impl Play {
    /// Opens `options`' place, creating the GPU device in parallel with engine boot unless
    /// `R_INTERFACE_PARALLEL_BOOT=0`.
    pub fn open_parallel(options: &Options) -> Result<Play> {
        Self::open_inner(options, GpuBoot::Create)
    }

    /// Opens `options`' place on `gpu` (the device the window draws on too): the engine starts, the server's scripts start,
    /// the player joins and the client's scripts start; the world's first frame is sampled.
    pub fn open(options: &Options, gpu: Arc<r_object::render::gpu::Gpu>) -> Result<Play> {
        Self::open_inner(options, GpuBoot::Existing(gpu))
    }

    fn open_inner(options: &Options, gpu_boot: GpuBoot) -> Result<Play> {
        let boot_t = boot_timings_enabled();
        let t_open = Instant::now();
        if boot_t {
            engine::timing::begin(t_open);
        }
        let _frozen = FrozenBatchGuard::acquire();
        let boot_pack_guard = activate_boot_pack(options, boot_t);
        let stamp_loads_before = engine::lua::modules::stamp_loads();
        let t_parse = Instant::now();
        let mut args = engine::cli::parse_command(&engine::cli::with_rojo_project(&options.engine).map_err(anyhow::Error::msg)?).map_err(anyhow::Error::msg)?;
        args.play = true;
        args.clock_tape = clock_tape::start(options.clocks.as_ref());
        let parse_args_ms = ms(t_parse);
        let (width, height) = args.engine.viewport.context("a viewport")?;
        let scale = args.engine.scale.unwrap_or(1.0);
        let repo = args.repo.as_ref().map(PathBuf::from).unwrap_or_else(engine::default_repo);
        // Set r-object's state dir BEFORE Gpu::new() so gpu.json and pipeline cache lookup hit the right dir.
        configure_r_object_state_dir(&repo);

        let prefetch_path = prefetch_list_path(&repo, &options.engine);
        // (which modules a run prefetches moves what its VMs hold, and so when their collectors run: a replay takes the
        // run's list, play::profile)
        let prefetch_list = if play_prefetch_enabled() && boot_pack_guard.is_none() {
            options.prefetch.clone().or_else(|| load_prefetch_list(&prefetch_path))
        } else {
            None
        };
        let (prefetch, prefetch_files) = if play_prefetch_enabled() && boot_pack_guard.is_none() {
            match prefetch_list.clone() {
                Some(paths) => {
                    let count = paths.len();
                    (Some(engine::lua::modules::Prefetch::start_in(&repo, paths)), count)
                }
                None => (None, 0),
            }
        } else {
            (None, 0)
        };

        let parallel_gpu = match gpu_boot {
            GpuBoot::Create if parallel_boot_enabled() => {
                let repo_bg = repo.clone();
                let offline_bg = args.offline;
                let handle = std::thread::Builder::new().name("r-interface-gpu-init".into()).spawn(move || -> Result<GpuInit> {
                    let t_gpu = Instant::now();
                    let gpu = Arc::new(r_object::render::gpu::Gpu::new()?);
                    let gpu_new_ms = ms(t_gpu);
                    if boot_timings_enabled() {
                        let cache_present = gpu.pipeline_cache.is_some();
                        eprintln!(
                            "[boot] {{\"phase\":\"gpu_new\",\"ms\":{gpu_new_ms:.2},\"adapter\":{},\"pipeline_cache\":{cache_present}}}",
                            serde_json::to_string(&gpu.adapter_info.name).unwrap_or_else(|_| "\"?\"".into())
                        );
                    }
                    let t_ren = Instant::now();
                    guis::install(&repo_bg, gpu.clone());
                    let r_object_assets = r_object::r_object_assets::Assets::new(r_object::output::asset_config(r_object::output::state_dir(), offline_bg));
                    let renderer = r_object::render::Renderer::new(gpu.clone(), r_object_assets)?;
                    let renderer_new_ms = ms(t_ren);
                    let t_gui = Instant::now();
                    let gui = GpuRenderer::new_with_cache(Arc::new(gpu.device.clone()), Arc::new(gpu.queue.clone()), gpu.pipeline_cache.as_ref())?;
                    if gpu.pipeline_cache.is_some() {
                        gpu.note_pipeline_made();
                    }
                    let gui_renderer_new_ms = ms(t_gui);
                    Ok(GpuInit { gpu, renderer, gui, gpu_new_ms, renderer_new_ms, gui_renderer_new_ms, gpu_join_wait_ms: 0.0 })
                })?;
                Ok(handle)
            }
            GpuBoot::Create => {
                let t_gpu = Instant::now();
                let gpu = Arc::new(r_object::render::gpu::Gpu::new()?);
                let gpu_ms = ms(t_gpu);
                if boot_t {
                    let cache_present = gpu.pipeline_cache.is_some();
                    eprintln!(
                        "[boot] {{\"phase\":\"gpu_new\",\"ms\":{gpu_ms:.2},\"adapter\":{},\"pipeline_cache\":{cache_present}}}",
                        serde_json::to_string(&gpu.adapter_info.name).unwrap_or_else(|_| "\"?\"".into())
                    );
                }
                Err(gpu)
            }
            GpuBoot::Existing(gpu) => Err(gpu),
        };

        eprintln!("r-interface play: starting the place (its server, the player's join, its client)");
        let started = Instant::now();
        let profile = crate::luau_profile::begin();
        // (the server's request handler goes in before its scripts start: the launcher's --requests, then the teleports)
        let teleports = teleport::Teleports::new(options);
        let install: &engine::cli::ServerSetup = &|lua, server| teleports.install(lua, server);
        let t_host = Instant::now();
        let mut host = engine::cli::Host::start_with_prefetch(&args, Some(install), prefetch).map_err(anyhow::Error::msg)?;
        let host_start_ms = ms(t_host);
        crate::luau_profile::install(&host.lua);
        let t_mount = Instant::now();
        let ready = host.mount(&args).map_err(anyhow::Error::msg)?;
        let host_mount_ms = ms(t_mount);
        let t_scene = Instant::now();
        let mut assets = AssetStore::new(repo.clone(), args.offline);
        if let Some(level) = options.quality {
            assets.set_viewport_quality(level);
        }
        let mut scene = SceneStore::default();
        scene.apply(&ready).map_err(anyhow::Error::msg)?;
        if let Some(diagnostics) = ready.get("diagnostics") {
            assets.request_fonts(diagnostics);
        }
        assets.begin_scene(&scene);
        let mut presentation = ScrollPresentation::default();
        presentation.update(&scene, None);
        let recorder = engine::record::Recorder::install(&host.engine, options.fps);
        recorder.stream_with(engine::record::StreamOptions { skip_screen_gui: typed_delta_active() });
        recorder.sample(&host.engine, 0);
        let mut frames: u32 = 1;
        let scene_assets_ms = ms(t_scene);

        let mut log: Vec<LoggedFrame> = Vec::new();
        let mut halted: Option<String> = None;
        let mut overruns: (u32, usize) = (0, 0);
        let mut fast_boot_ms = 0.0;
        let mut fast_boot_frames: u64 = 0;

        let wants_fast_boot = fast_boot_enabled() && options.replay.is_none() && (options.boot_frames > 0 || options.boot_ready.is_some());
        let world_thread = Worker::new("r-object world")?;
        let gui_thread = Worker::new("r-interface GUI")?;

        let join_gpu = |parallel_gpu: Result<std::thread::JoinHandle<Result<GpuInit>>, Arc<r_object::render::gpu::Gpu>>| -> Result<GpuInit> {
            let t_gpu_join = Instant::now();
            let mut init = match parallel_gpu {
                Ok(handle) => match handle.join() {
                    Ok(res) => res?,
                    Err(panic) => std::panic::resume_unwind(panic),
                },
                Err(gpu) => {
                    let t_ren = Instant::now();
                    guis::install(&repo, gpu.clone());
                    let r_object_assets = r_object::r_object_assets::Assets::new(r_object::output::asset_config(r_object::output::state_dir(), args.offline));
                    let renderer = r_object::render::Renderer::new(gpu.clone(), r_object_assets)?;
                    let renderer_new_ms = ms(t_ren);
                    let t_gui = Instant::now();
                    let gui = GpuRenderer::new_with_cache(Arc::new(gpu.device.clone()), Arc::new(gpu.queue.clone()), gpu.pipeline_cache.as_ref())?;
                    if gpu.pipeline_cache.is_some() {
                        gpu.note_pipeline_made();
                    }
                    let gui_renderer_new_ms = ms(t_gui);
                    GpuInit { gpu, renderer, gui, gpu_new_ms: 0.0, renderer_new_ms, gui_renderer_new_ms, gpu_join_wait_ms: 0.0 }
                }
            };
            init.gpu_join_wait_ms = ms(t_gpu_join);
            Ok(init)
        };

        // When fast-booting, hand Frame 0 (static place geometry) to `world_thread` right away so
        // mesh/material/texture decode, residency, and Vulkan pipeline compilation overlap `fast_boot`
        // while keeping `live` and `kept` untouched for bit-exact parity at `N_boot`.
        let mut gpu_ready: Option<(Arc<r_object::render::gpu::Gpu>, GpuRenderer, f64, f64, f64, f64)> = None;
        let mut warm_world_rx = None;
        let mut deferred_gpu = Some(parallel_gpu);
        if wants_fast_boot
            && warm_gpu_during_boot_enabled()
            && let Some(taken0) = take_recorder_sample(&recorder)
        {
            let init = join_gpu(deferred_gpu.take().expect("gpu boot"))?;
            gpu_ready = Some((init.gpu, init.gui, init.gpu_new_ms, init.renderer_new_ms, init.gui_renderer_new_ms, init.gpu_join_wait_ms));
            let renderer = init.renderer;
            let aspect = (width / height) as f32;
            let px_w = (width * scale).round() as u32;
            let px_h = (height * scale).round() as u32;
            let quality = options.quality;
            warm_world_rx = Some(world_thread.run(move || -> Result<WarmWorld> {
                let t_warm = Instant::now();
                let mut live = r_object::scene::live::Live::new().without_screen();
                live.set_aspect(aspect);
                let mut kept = r_object::render::ClipKept::live();
                let mut warmup_kept = None;
                if warm_gpu_reuse_kept_enabled() {
                    match taken0 {
                        TakenSample::Typed(frame0) => {
                            let mut live_delta = r_object::scene::typed_delta::TypedDeltaFrame::default();
                            convert_typed_delta_into(frame0, &mut live_delta);
                            live.push_typed_reuse(&mut live_delta)?;
                        }
                        TakenSample::Serialized(taken0) => {
                            let frame0 = r_object::scene::live::LiveFrame {
                                scene: taken0.scene.as_deref(),
                                parents: &taken0.parents,
                                refs: &taken0.refs,
                                playback: &taken0.playback,
                                camera: &taken0.camera,
                            };
                            live.push(frame0)?;
                        }
                    }
                    let camera = live.camera();
                    if let Ok(warm_scene) = live.frame() {
                        let view = world_view([px_w, px_h], camera, true, quality, scale);
                        if let Ok((mut imgs, _)) = renderer.render_kept(warm_scene, &[view], &kept)
                            && let Some(tex) = imgs.pop().and_then(|img| img.texture)
                        {
                            renderer.give_back(tex);
                        }
                    }
                } else {
                    let mut warm_live = r_object::scene::live::Live::new().without_screen();
                    warm_live.set_aspect(aspect);
                    let warm_ok = match taken0 {
                        TakenSample::Typed(frame0) => {
                            let (mut live_delta, mut warm_delta) = convert_typed_delta_pair(frame0);
                            live.push_typed_reuse(&mut live_delta)?;
                            warm_live.push_typed_reuse(&mut warm_delta).is_ok()
                        }
                        TakenSample::Serialized(taken0) => {
                            let frame0 = r_object::scene::live::LiveFrame {
                                scene: taken0.scene.as_deref(),
                                parents: &taken0.parents,
                                refs: &taken0.refs,
                                playback: &taken0.playback,
                                camera: &taken0.camera,
                            };
                            live.push(frame0)?;
                            warm_live.push(frame0).is_ok()
                        }
                    };
                    if warm_ok {
                        let camera = warm_live.camera();
                        if let Ok(warm_scene) = warm_live.frame() {
                            let temp_kept = r_object::render::ClipKept::live();
                            let view = world_view([px_w, px_h], camera, true, quality, scale);
                            if let Ok((mut imgs, _)) = renderer.render_kept(warm_scene, &[view], &temp_kept) {
                                if let Some(tex) = imgs.pop().and_then(|img| img.texture) {
                                    renderer.give_back(tex);
                                }
                                warmup_kept = Some(temp_kept);
                            }
                        }
                    }
                    kept = r_object::render::ClipKept::live();
                }
                Ok(WarmWorld { live, renderer, kept, warmup_kept, warm_gpu_ms: ms(t_warm) })
            }));
        }

        if wants_fast_boot {
            let t_fast = Instant::now();
            let dt = 1.0 / options.fps;
            let max_frames = options.boot_max_frames.max(options.boot_frames);
            let pred = options.boot_ready.as_deref().map(|path| compile_boot_ready(&host.engine, path)).transpose()?;
            let mut ready_hit = false;
            for step_idx in 1..=max_frames {
                let pres = presentation.snapshot();
                host.step_no_export(dt, None, None, &[], Some(&pres)).map_err(anyhow::Error::msg)?;
                log.push(LoggedFrame { dt, display: false, server: None, events: Vec::new(), evals: Vec::new(), drawn: false, clocks: Default::default() });
                engine::timing::time("fast_boot: sample", || recorder.sample(&host.engine, frames));
                frames += 1;
                fast_boot_frames = step_idx;
                watch_runaway_state(&host.engine, &mut overruns, &mut halted);
                if halted.is_some() || teleports.ready().is_some() {
                    break;
                }
                if step_idx >= options.boot_frames {
                    match &pred {
                        None => break,
                        Some(func) => {
                            if engine::timing::time("fast_boot: ready_pred", || eval_boot_ready(func))? {
                                ready_hit = true;
                                break;
                            }
                        }
                    }
                }
            }
            let t_gui_cap = Instant::now();
            if fast_boot_frames > 0 {
                let mut reply = host.capture_gui(1).map_err(anyhow::Error::msg)?;
                if reply.get("type").and_then(Value::as_str) == Some("error") {
                    bail!("{}", reply["message"].as_str().unwrap_or("fast boot capture failed"));
                }
                scene.apply_owned(&mut reply).map_err(anyhow::Error::msg)?;
                presentation.update(&scene, reply.get("presentation"));
                assets.request_missing(&scene);
                assets.poll();
            }
            let gui_capture_ms = ms(t_gui_cap);
            fast_boot_ms = ms(t_fast);
            if boot_t {
                let stamp_loads = engine::lua::modules::stamp_loads().saturating_sub(stamp_loads_before);
                eprintln!(
                    "[boot] {{\"phase\":\"fast_boot\",\"frames\":{fast_boot_frames},\"ms\":{fast_boot_ms:.2},\"gui_capture_ms\":{gui_capture_ms:.2},\"ready_hit\":{ready_hit},\"stamp_loads\":{stamp_loads}}}"
                );
            }
        }

        if !remember_after_play() {
            remember_bundles(&host.engine);
        }
        if play_prefetch_enabled() && boot_pack_guard.is_none() && options.prefetch.is_none() {
            let boot_sources = collect_boot_sources(&host.engine);
            save_prefetch_list(&prefetch_path, &boot_sources);
        }

        let (gpu, live, renderer, kept, gui, warmup_kept, gpu_new_ms, renderer_new_ms, gui_renderer_new_ms, gpu_join_wait_ms, warm_gpu_ms) = if let Some(rx) = warm_world_rx {
            let t_warm_join = Instant::now();
            let warm = joined(&rx)?;
            let warm_wait = ms(t_warm_join);
            let (gpu, gui, gpu_new_ms, renderer_new_ms, gui_renderer_new_ms, gpu_join_wait_ms) = gpu_ready.expect("gpu ready");
            (gpu, warm.live, warm.renderer, warm.kept, gui, warm.warmup_kept, gpu_new_ms, renderer_new_ms, gui_renderer_new_ms, gpu_join_wait_ms + warm_wait, warm.warm_gpu_ms)
        } else {
            let init = join_gpu(deferred_gpu.take().expect("gpu boot"))?;
            // (the ScreenGuis are r-interface's to draw: the live scene leaves them out)
            let mut live = r_object::scene::live::Live::new().without_screen();
            live.set_aspect((width / height) as f32);
            (init.gpu, live, init.renderer, r_object::render::ClipKept::live(), init.gui, None, init.gpu_new_ms, init.renderer_new_ms, init.gui_renderer_new_ms, init.gpu_join_wait_ms, 0.0)
        };

        let mut play = Play {
            host,
            recorder,
            frames,
            stream_maps: false,
            image_history: prefetch_path.with_extension("images"),
            world: Some(WorldDraw { live, renderer, kept, texture: None, left: Vec::new() }),
            gui: Some(GuiDraw { assets, preparer: DrawPreparer::new().skipping_failed_text(text_skip_enabled()), renderer: gui, last: None, text_error: None }),
            world_thread,
            gui_thread,
            left_out: left_out::LeftOut::default(),
            gpu,
            scene,
            presentation,
            pending: Vec::new(),
            viewport: [width, height],
            asked_size: None,
            scale,
            quality: options.quality,
            times: FrameTimes::default(),
            detail: FrameDetail::default(),
            screen_clean: false,
            gui_kept: false,
            log,
            server_time: None,
            replayed_server: None,
            evals: Vec::new(),
            history: flag::History::default(),
            options: options.clone(),
            reported: 0,
            recording: None,
            _profile: profile,
            halted,
            overruns,
            teleports,
            carried: Vec::new(),
            drawn_world_frames: 0,
            pipeline_save: None,
            warmup_kept,
            _frozen,
            _boot_pack: boot_pack_guard,
            delta_scratch: r_object::scene::typed_delta::TypedDeltaFrame::default(),
            segment: 0,
            boot_frames: 0,
            open_ms: 0.0,
            earlier: Vec::new(),
            open_clocks: clock_tape::Sides::default(),
            clock_difference: None,
            prefetched: prefetch_list.unwrap_or_default(),
        };
        play.boot_frames = play.log.len();
        let t_bridge = Instant::now();
        play.push_pending_sample()?;
        let initial_bridge_ms = ms(t_bridge);
        if boot_t {
            let stamp_loads = engine::lua::modules::stamp_loads().saturating_sub(stamp_loads_before);
            eprintln!(
                "[boot] {{\"phase\":\"play_open\",\"total_ms\":{:.2},\"parse_args_ms\":{:.2},\"host_start_ms\":{:.2},\"host_mount_ms\":{:.2},\"scene_assets_ms\":{:.2},\"fast_boot_ms\":{:.2},\"fast_boot_frames\":{},\"gpu_new_ms\":{:.2},\"renderer_new_ms\":{:.2},\"gui_renderer_new_ms\":{:.2},\"gpu_join_wait_ms\":{:.2},\"warm_gpu_ms\":{:.2},\"initial_bridge_ms\":{:.2},\"prefetch_files\":{},\"stamp_loads\":{}}}",
                ms(t_open),
                parse_args_ms,
                host_start_ms,
                host_mount_ms,
                scene_assets_ms,
                fast_boot_ms,
                fast_boot_frames,
                gpu_new_ms,
                renderer_new_ms,
                gui_renderer_new_ms,
                gpu_join_wait_ms,
                warm_gpu_ms,
                initial_bridge_ms,
                prefetch_files,
                stamp_loads,
            );
            if let Some(tree) = engine::timing::finish() {
                eprintln!("{tree}");
            }
        }
        eprintln!("r-interface play: the place started in {:.1} s", started.elapsed().as_secs_f64());
        play.open_ms = started.elapsed().as_secs_f64() * 1000.0;
        // (the clocks the opening read, kept with the place; a replay's checked against the run's)
        play.open_clocks = play.take_clocks();
        Ok(play)
    }

    /// Triggers an asynchronous pipeline-cache save right after Frame 1 and Frame 10 (after
    /// background GUI shader variants finish), never blocking the render thread.
    fn note_world_drawn(&mut self) {
        self.drawn_world_frames += 1;
        if self.drawn_world_frames == 1 {
            self.warmup_kept = None;
        }
        if self.drawn_world_frames == 1 || self.drawn_world_frames == 10 {
            if let Some(prev) = self.pipeline_save.take() {
                if prev.is_finished() {
                    let _ = prev.join();
                } else {
                    self.pipeline_save = Some(prev);
                    return;
                }
            }
            let gpu = self.gpu.clone();
            if let Ok(handle) = std::thread::Builder::new().name("r-interface-pipeline-save".into()).spawn(move || {
                let _ = gpu.save_pipeline_cache();
            }) {
                self.pipeline_save = Some(handle);
            }
        }
    }

    /// The GPU device everything is drawn on.
    pub fn gpu(&self) -> &Arc<r_object::render::gpu::Gpu> {
        &self.gpu
    }

    /// The client's engine.
    pub fn engine(&self) -> &Rc<Engine> {
        &self.host.engine
    }

    /// The GUI's size in logical pixels.
    pub fn viewport(&self) -> [f64; 2] {
        self.viewport
    }

    /// The device pixels the frame is drawn at (the viewport at the device scale).
    pub fn pixels(&self) -> [u32; 2] {
        [(self.viewport[0] * self.scale).round() as u32, (self.viewport[1] * self.scale).round() as u32]
    }

    /// The device pixels per GUI pixel.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// The moment of the frame last stepped, seconds after the first.
    pub fn time(&self) -> f64 {
        f64::from(self.world.as_ref().expect(BACK).live.time())
    }

    /// Input for the next frame: a live session's event (docs/live-preview.md "Input event shapes").
    pub fn input(&mut self, event: Value) {
        self.pending.push(event);
    }

    /// The window's size changed: the screen it shows is `size` GUI pixels from the next frame on (a `resize` event, logged and
    /// replayed with the frame's input: the engine takes the size in that frame, engine/session.rs, and the world and the GUI are
    /// drawn at it). A client's window resized lays its GUI out again and fills the window at its new shape; before, the frame
    /// kept its first size and the window showed it letterboxed. Nothing when the size is the one asked for last.
    /// `R_INTERFACE_PLAY_RESIZE=0`: the frame keeps its size, letterboxed, as before.
    pub fn resize(&mut self, size: [f64; 2]) {
        if !resize_enabled() || size[0] < 1.0 || size[1] < 1.0 || size == self.asked_size.unwrap_or(self.viewport) {
            return;
        }
        self.asked_size = Some(size);
        self.pending.push(json!({"type": "resize", "width": size[0], "height": size[1]}));
    }

    /// The input given since the last frame, for the engine's frame: every frame path takes it here, so a `resize` among it
    /// sizes the frame drawn from this one on (the world at the new size, as the engine lays the GUI out at it). The
    /// window's frame (step_typed) took the input on its own and kept the old size: the GUI was drawn at the new size and
    /// the world at the first.
    fn take_events(&mut self) -> Vec<Value> {
        let events = std::mem::take(&mut self.pending);
        for event in events.iter().filter(|event| event.get("type").and_then(Value::as_str) == Some("resize")) {
            let size = [event["width"].as_f64().unwrap_or(0.0), event["height"].as_f64().unwrap_or(0.0)];
            if size[0] >= 1.0 && size[1] >= 1.0 {
                self.viewport = size;
            }
        }
        events
    }

    /// Steps a frame: the input given since the last, then `dt` seconds of the engine's clock; `display`: as a window
    /// presents, the Heartbeats the time holds and one render step (else whole frames of the engine's fixed step).
    pub fn step(&mut self, dt: f64, display: bool) -> Result<Value> {
        if let Some(reason) = &self.halted {
            bail!("{reason}");
        }
        let started = Instant::now();
        let presentation = self.presentation.snapshot();
        let mut reply = self.step_engine(dt, display, presentation)?;
        self.take_reply(&mut reply, dt, ms(started))?;
        let started = Instant::now();
        {
            let _scope = crate::microprofile::scope("bridge");
            self.sample()?;
        }
        self.times.bridge = ms(started);
        self.log_clocks();
        self.follow_teleport(&mut reply)?;
        Ok(reply)
    }

    /// The engine's frame ([`Play::step`]), the GUI's scrolling as the frame before left it given in (`presentation`):
    /// its reply, not taken in yet ([`Play::take_reply`]).
    fn step_engine(&mut self, dt: f64, display: bool, presentation: Value) -> Result<Value> {
        let _scope = crate::microprofile::scope("r-engine");
        let events = self.take_events();
        let server = self.server_step(dt, display);
        self.log.push(LoggedFrame { dt, display, server, events: events.clone(), evals: std::mem::take(&mut self.evals), drawn: false, clocks: Default::default() });
        let mut command = json!({"cmd": "frame", "dt": dt, "events": events, "presentation": presentation});
        if display {
            command["cadence"] = json!("display");
        }
        if let Some(server) = server {
            command["server"] = json!(server);
        }
        let reply = self.host.handle(&command).context("the session ended")?;
        if reply.get("type").and_then(Value::as_str) == Some("error") {
            bail!("{}", reply["message"].as_str().unwrap_or("the frame failed"));
        }
        Ok(reply)
    }

    /// The window keeps a live server's rate for the loopback server: it steps once a 60th of a second has gathered, by all
    /// of it, and stands in the frames between (the emulator's loopback::step_sides). At frames of a 60th of a second or
    /// longer every frame steps it, as before; a faster window stops paying for a server frame in each of its own.
    pub fn keep_server_rate(&mut self) {
        self.server_time = Some(0.0);
    }

    /// The server's step for the next frame as a logged frame says it ([`LoggedFrame::server`]): a flag's replay.
    pub fn replay_server(&mut self, server: Option<f64>) {
        self.replayed_server = server;
    }

    /// The server's step in a frame of `dt` ([`LoggedFrame::server`]): a replay's, else the window's rate's, else None.
    fn server_step(&mut self, dt: f64, display: bool) -> Option<f64> {
        if let Some(server) = self.replayed_server.take() {
            return Some(server);
        }
        let gathered = self.server_time.as_mut().filter(|_| display && dt > 0.0)?;
        Some(server_frame(gathered, dt))
    }

    /// The clocks the frame just stepped read, kept with its logged frame ([`clock_tape`]); taken before a teleport replaces
    /// the place's engines
    fn log_clocks(&mut self) {
        let clocks = self.take_clocks();
        if let Some(frame) = self.log.last_mut() {
            frame.clocks = clocks;
        }
    }

    /// Takes in the engine's reply to a frame of `dt` stepped in `spent` ms: the GUI's scene and its scrolling, the
    /// frame's times and what the reply says of it.
    fn take_reply(&mut self, reply: &mut Value, dt: f64, spent: f64) -> Result<()> {
        let started = Instant::now();
        let _scope = crate::microprofile::scope("r-engine");
        self.scene.apply_owned(reply).map_err(anyhow::Error::msg)?;
        self.presentation.update(&self.scene, reply.get("presentation"));
        self.times.r_engine = spent + ms(started);
        self.times.input = reply["timings"]["input"].as_f64().unwrap_or(0.0) * 1000.0;
        self.times.step = reply["timings"]["simulation"].as_f64().unwrap_or(0.0) * 1000.0;
        self.times.gui = (self.times.r_engine - self.times.input - self.times.step).max(0.0);
        self.detail = FrameDetail::from_reply(reply);
        self.screen_clean = reply.get("unchanged") == Some(&Value::Bool(true));
        if profile_enabled() {
            let parts: Vec<String> = self.detail.step_parts.iter().take(10).map(|(name, ms)| format!("{name} {ms:.2}")).collect();
            let line = format!("profile: r-engine step {:.2} ms dt {:.4} frames {} gui {:.2}: {}", self.times.step, dt, reply["frames"], self.times.gui, parts.join(", "));
            eprintln!("{line}");
        }
        self.watch_runaway();
        Ok(())
    }

    /// Follows a teleport the frame just stepped let through ([`Play::follow`]), if any: the frame's reply says where it went
    fn follow_teleport(&mut self, reply: &mut Value) -> Result<bool> {
        let Some(teleport) = self.teleports.ready() else {
            return Ok(false);
        };
        reply["teleport"] = json!({ "placeId": teleport.place_id, "place": teleport.place, "privateServerId": teleport.private_server_id });
        self.follow(&teleport)?;
        Ok(true)
    }

    /// Follows a teleport the server let through: this place closes and the teleport's opens, the player arriving as a teleport
    /// brings it ([`Options::teleported`]); the output of this place not reported yet comes before the new place's
    fn follow(&mut self, teleport: &teleport::Teleport) -> Result<()> {
        let game = self.host.engine.profile().game.clone();
        let options = self.options.teleported(teleport, game.place_id(), game.game_id());
        eprintln!("r-interface play: teleporting to {} (place {})", teleport.place, teleport.place_id);
        let mut carried = std::mem::take(&mut self.carried);
        carried.extend(self.output());
        self._profile = None;
        let mut next = Play::open(&options, self.gpu.clone()).with_context(|| format!("the teleport to {} (place {})", teleport.place, teleport.place_id))?;
        next.stream_maps = self.stream_maps;
        next.carried = carried;
        next.segment = self.segment + 1;
        next.earlier = std::mem::take(&mut self.earlier);
        if profile::enabled() {
            next.earlier.push(self.close());
        }
        *self = next;
        Ok(())
    }

    /// [`Play::step_engine`] of a window's frame read as fields ([`engine::session::TypedFrame`]): the JSON reply only
    /// when the frame is not clean.
    fn step_typed(&mut self, dt: f64, presentation: Value) -> Result<Reply> {
        let _scope = crate::microprofile::scope("r-engine");
        let events = self.take_events();
        let server = self.server_step(dt, true);
        self.log.push(LoggedFrame { dt, display: true, server, events, evals: std::mem::take(&mut self.evals), drawn: false, clocks: Default::default() });
        let events = &self.log.last().expect("pushed above").events;
        let typed = self.host.frame_typed(dt, Some("display"), server, events, Some(&presentation)).map_err(|message| anyhow!("{message}"))?;
        Ok(match typed.reply {
            Some(reply) => {
                if reply.get("type").and_then(Value::as_str) == Some("error") {
                    bail!("{}", reply["message"].as_str().unwrap_or("the frame failed"));
                }
                Reply::Json(reply)
            }
            None => Reply::Clean(typed),
        })
    }

    /// [`Play::take_reply`] of a reply [`Play::step_typed`] gave: a clean frame's fields as its JSON's would be taken in
    /// (no scene change, the scrolling, the frame's times and detail).
    fn take_typed(&mut self, reply: &mut Reply, dt: f64, spent: f64) -> Result<()> {
        let typed = match reply {
            Reply::Json(reply) => return self.take_reply(reply, dt, spent),
            Reply::Clean(typed) => typed,
        };
        let started = Instant::now();
        let _scope = crate::microprofile::scope("r-engine");
        self.presentation.update(&self.scene, typed.presentation.as_ref());
        self.times.r_engine = spent + ms(started);
        self.times.input = json_seconds(typed.input) * 1000.0;
        self.times.step = json_seconds(typed.simulation) * 1000.0;
        self.times.gui = (self.times.r_engine - self.times.input - self.times.step).max(0.0);
        self.detail = FrameDetail::from_typed(typed);
        self.screen_clean = true;
        if profile_enabled() {
            let parts: Vec<String> = self.detail.step_parts.iter().take(10).map(|(name, ms)| format!("{name} {ms:.2}")).collect();
            let line = format!("profile: r-engine step {:.2} ms dt {:.4} frames {} gui {:.2}: {}", self.times.step, dt, typed.frames, self.times.gui, parts.join(", "));
            eprintln!("{line}");
        }
        self.watch_runaway();
        Ok(())
    }

    /// Closes the frame last stepped and drawn: `interval` is the whole frame in ms (a window's from this frame's start to
    /// the next's; headless, the step), and in a window the time its parts leave is the present's. Kept in the history.
    pub fn finish_frame(&mut self, interval: f64, window: bool) -> &flag::FrameRecord {
        if window {
            self.times.present = (interval - (self.times.r_engine + self.times.bridge + self.times.r_object + self.times.r_interface)).max(0.0);
        }
        self.history.push(flag::FrameRecord { frame: self.frame(), time: self.time(), interval, times: self.times, detail: self.detail.clone() });
        self.history.frames().back().expect("pushed above")
    }

    /// The last frames' records ([`Play::finish_frame`]).
    pub fn history(&self) -> &flag::History {
        &self.history
    }

    /// The frames stepped so far, from the first ([`LoggedFrame`]).
    pub fn log(&self) -> &[LoggedFrame] {
        &self.log
    }

    /// The options the run was opened with.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// The frames stepped so far.
    pub fn frame(&self) -> usize {
        self.log.len()
    }

    /// The client's and the server's live instances, and the server's Luau heap (bytes): the overlay's gauges, read when
    /// it is open.
    pub fn gauges(&self) -> Gauges {
        let server = self.host.engine.peer_server();
        Gauges {
            client_instances: self.host.engine.state.borrow().dom.live_count() as u64,
            server_instances: server.as_ref().map(|(_, engine)| engine.state.borrow().dom.live_count() as u64),
            server_heap: server.as_ref().map(|(lua, _)| lua.used_memory() as u64),
        }
    }

    /// Why the engine steps no more, if it was stopped ([`Play::step`]).
    pub fn halted(&self) -> Option<&str> {
        self.halted.as_deref()
    }

    /// Stops the engine once its deferred queue overran [`RUNAWAY_FRAMES`] frames in a row.
    fn watch_runaway(&mut self) {
        watch_runaway_state(&self.host.engine, &mut self.overruns, &mut self.halted);
    }

    /// Hands any already-sampled recorder frames to the live scene without sampling a new frame.
    fn push_pending_sample(&mut self) -> Result<()> {
        let started = Instant::now();
        let taken = take_recorder_sample(&self.recorder);
        let took = ms(started);
        match taken {
            Some(taken) => self.push_sample(taken, [0.0, took]),
            None => Ok(()),
        }
    }

    /// The recorder's sample of the frame just stepped, handed to the live scene.
    fn sample(&mut self) -> Result<()> {
        match self.take_sample() {
            (Some(taken), spent) => self.push_sample(taken, spent),
            (None, _) => Ok(()),
        }
    }

    /// The recorder's sample of the frame just stepped, taken ([`Play::push_sample`] hands it to the live scene), with
    /// the ms of its sample and of its take.
    fn take_sample(&mut self) -> (Option<TakenSample>, [f64; 2]) {
        let started = Instant::now();
        self.recorder.sample(&self.host.engine, self.frames);
        self.frames += 1;
        let sampled = ms(started);
        let taken = take_recorder_sample(&self.recorder);
        (taken, [sampled, ms(started) - sampled])
    }

    /// A sample taken ([`Play::take_sample`]) handed to the live scene.
    fn push_sample(&mut self, taken: TakenSample, [sampled, took]: [f64; 2]) -> Result<()> {
        let started = Instant::now();
        let world = self.world.as_mut().expect(BACK);
        taken.push(&mut world.live, &mut self.delta_scratch)?;
        if profile_enabled() {
            let pushed = ms(started);
            eprintln!("profile: bridge {:.3} ms: sample {sampled:.3}, take {took:.3}, push {pushed:.3}", sampled + took + pushed);
        }
        Ok(())
    }

    /// The world's view of this frame: the client's CurrentCamera, at the frame's device pixels ([`world_view`]); `texture`:
    /// kept on the GPU.
    fn view(&self, texture: bool) -> r_object::render::ViewRequest {
        world_view(self.pixels(), self.world.as_ref().expect(BACK).live.camera(), texture, self.quality, self.scale)
    }

    /// The frame last stepped is drawn (its log's).
    fn mark_drawn(&mut self) {
        if let Some(last) = self.log.last_mut() {
            last.drawn = true;
        }
    }

    /// Draws the frame last stepped on the GPU: the world (r-object) and the GUI (r-interface), each a texture of the frame's device
    /// pixels holding sRGB values with straight alpha, the GUI's transparent where it draws nothing.
    pub fn draw(&mut self) -> Result<Drawn<'_>> {
        let ((), gui) = self.draw_beside(|_| ());
        self.drawn(gui)
    }

    /// A window's frame, pipelined: the frame stepped last drawn ([`Play::draw`]) while the engine steps the next of `dt`
    /// as a window presents ([`Play::step`]'s reply), which the next frame draws.
    pub fn step_drawing(&mut self, dt: f64) -> (Result<Value>, Result<Drawn<'_>>) {
        if let Some(reason) = &self.halted {
            let halted = anyhow!("{reason}");
            return (Err(halted), self.draw());
        }
        // (the reply taken in beside the draws: neither reads the GUI's scene or scrolling, the GUI's thread draws the copy
        // presented before; after them under R_INTERFACE_PLAY_JSON_REPLY=1)
        let beside = reply_beside();
        // (the GUI's scrolling given in is as the drawn frame's projection left it, as in a frame stepped after its draw)
        let (stepped, gui) = self.draw_beside(|play| {
            let started = Instant::now();
            let presentation = play.presentation.snapshot();
            let mut reply = if beside { play.step_typed(dt, presentation)? } else { Reply::Json(play.step_engine(dt, true, presentation)?) };
            let spent = ms(started);
            let (taken, sampling) = play.take_sample();
            if beside {
                play.take_typed(&mut reply, dt, spent)?;
            }
            anyhow::Ok((reply, spent, taken, sampling))
        });
        // the frame stepped taken in once its draw is done, as Play::step takes it in
        let stepped = stepped.and_then(|(mut reply, spent, taken, sampling)| {
            let started = Instant::now();
            let pushed = taken.map_or(Ok(()), |taken| self.push_sample(taken, sampling));
            self.times.bridge = sampling[0] + sampling[1] + ms(started);
            if !beside {
                self.take_typed(&mut reply, dt, spent)?;
            }
            pushed?;
            self.log_clocks();
            Ok(match reply {
                Reply::Json(reply) => reply,
                Reply::Clean(_) => Value::Null,
            })
        });
        // (a teleport the frame let through: the frame drawn is the teleport's place, as it opened)
        let followed = match stepped {
            Ok(mut reply) => self.follow_teleport(&mut reply).map(|followed| (reply, followed)),
            Err(error) => Err(error),
        };
        match followed {
            Ok((reply, true)) => (Ok(reply), self.draw()),
            Ok((reply, false)) => (Ok(reply), self.drawn(gui)),
            Err(error) => (Err(error), self.drawn(gui)),
        }
    }

    /// Draws the frame last stepped ([`Play::draw`]): the world on its thread and the GUI on its, while `beside` runs here
    /// (what it gives back, with r-interface's frame).
    fn draw_beside<T>(&mut self, beside: impl FnOnce(&mut Play) -> T) -> (T, Result<crate::render::gpu::RenderedFrame>) {
        let started = Instant::now();
        self.mark_drawn();
        let view = self.view(true);
        // neither draw reads what the other writes (r-object its world texture, r-interface its frame), and the window composites both
        // once both are drawn
        let mut world = self.world.take().expect(BACK);
        let stream_maps = self.stream_maps;
        let world_drawn = self.world_thread.run(move || {
            let drawn = world.draw(view, stream_maps);
            (world, drawn)
        });
        let mut gui = self.gui.take().expect(BACK);
        let settle_boot = self.drawn_world_frames == 0 && !boot_nonblocking_assets_enabled();
        let presented = present_gui(&mut gui.assets, &self.scene, &mut self.presentation, settle_boot, false);
        // (a GUI with nothing to draw anew shows its last frame: no draw on its thread)
        let gui_drawn = match gui.unchanged(&presented) {
            Some(frame) => {
                self.gui = Some(gui);
                Err(frame)
            }
            None => Ok(self.gui_thread.run(move || {
                let started = Instant::now();
                let _scope = crate::microprofile::scope("r-interface GUI");
                let frame = gui.draw(&presented);
                (gui, frame, ms(started))
            })),
        };
        let preparing = ms(started);
        let value = beside(self);
        let waiting = Instant::now();
        let (mut world, (drawn, live, draw)) = joined(&world_drawn);
        let left = std::mem::take(&mut world.left);
        self.world = Some(world);
        self.note_left(&left);
        self.note_world_drawn();
        self.times.r_object = ms(waiting);
        let waiting = Instant::now();
        self.gui_kept = gui_drawn.is_err();
        let (frame, gui_drawn) = match gui_drawn {
            Ok(gui_drawn) => {
                let (gui, frame, gui_drawn) = joined(&gui_drawn);
                self.gui = Some(gui);
                (frame, gui_drawn)
            }
            Err(frame) => (Ok(frame), 0.0),
        };
        self.times.r_interface = preparing + ms(waiting);
        (self.times.live, self.times.draw, self.times.gui_drawn) = (live, draw, gui_drawn);
        if boot_timings_enabled() && self.drawn_world_frames == 1 {
            eprintln!(
                "[boot] {{\"phase\":\"first_frame\",\"r_object_live_ms\":{live:.2},\"r_object_draw_ms\":{draw:.2},\"r_interface_gui_ms\":{gui_drawn:.2},\"r_object_wait_ms\":{:.2},\"r_interface_wait_ms\":{:.2}}}",
                self.times.r_object,
                self.times.r_interface,
            );
        }
        if let Some(reason) = left_out::frame_failure(drawn.as_ref().err(), frame.as_ref().err())
            && let Some(line) = self.left_out.note(left_out::Kind::Frame, &reason, None)
        {
            eprintln!("{line}");
        }
        for line in self.left_out.due(Instant::now()) {
            eprintln!("{line}");
        }
        (value, drawn.and(frame))
    }

    /// What a world frame drew without ([`WorldDraw::left`]), counted.
    fn note_left(&mut self, left: &[(left_out::Kind, String, Option<String>)]) {
        for (kind, reason, about) in left {
            if let Some(line) = self.left_out.note(*kind, reason, about.as_deref()) {
                eprintln!("{line}");
            }
        }
    }

    /// What the frames left out so far, by reason ([`left_out`]).
    pub fn left_out(&self) -> &left_out::LeftOut {
        &self.left_out
    }

    /// The frame just drawn ([`Play::draw_beside`]) as the window shows it.
    fn drawn(&self, gui: Result<crate::render::gpu::RenderedFrame>) -> Result<Drawn<'_>> {
        let gui = gui?;
        let world = self.world.as_ref().expect(BACK).texture.as_ref().context("r-object drew no world")?;
        Ok(Drawn { world, gui: gui.view, gui_generation: gui.generation })
    }

    /// The frame as the window shows it, read back: straight-alpha RGBA rows of its device pixels, the GUI over the world
    /// (its images and glyphs waited for).
    /// Whether the GUI's images are all in (drawn or failed), its ViewportFrames' renders aside, and no glyph job is in
    /// flight: a screenshot drawn now waits for nothing to download (profile/mod.rs `deferred_shot`). Asks for what the
    /// scene misses, as a frame does, and takes in what has come; waits for nothing.
    pub fn gui_images_settled(&mut self) -> bool {
        let Some(gui) = self.gui.as_mut() else { return false };
        gui.assets.request_missing(&self.scene);
        gui.assets.poll();
        gui.assets.images_settled()
    }

    pub fn screenshot(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        let started = Instant::now();
        self.mark_drawn();
        let view = self.view(false);
        let world = self.world.as_mut().expect(BACK);
        let (mut images, stats) = world.renderer.render_kept(world.live.frame()?, &[view], &world.kept)?;
        let mut left = Vec::new();
        left_of(&stats, &mut left);
        self.note_left(&left);
        let world = images.pop().context("r-object drew no image")?;
        self.note_world_drawn();
        self.times.r_object = ms(started);
        let started = Instant::now();
        self.draw_gui(true)?;
        let renderer = &mut self.gui.as_mut().expect(BACK).renderer;
        renderer.wait_idle()?;
        let gui = renderer.readback_png_rgba()?;
        self.times.r_interface = ms(started);
        Self::blend_screenshot(world, gui)
    }

    /// Submit both images before either frame target can change. The profile writer
    /// waits for just these submissions and blends the same rows as a normal capture.
    fn begin_screenshot(&mut self) -> Result<profile::ReadShot> {
        self.mark_drawn();
        let view = self.view(false);
        let world = self.world.as_mut().expect(BACK);
        let (read_world, stats) = world.renderer.capture_kept(world.live.frame()?, view, &world.kept)?;
        let mut left = Vec::new();
        left_of(&stats, &mut left);
        self.note_left(&left);
        self.note_world_drawn();
        self.draw_gui(true)?;
        let gui = self.gui.as_ref().expect(BACK).renderer.begin_readback(None)?;
        Ok(Box::new(move || Self::blend_screenshot(read_world()?, gui.finish()?)))
    }

    fn blend_screenshot(world: r_object::render::ViewImage, gui: Vec<u8>) -> Result<(u32, u32, Vec<u8>)> {
        let mut rgba = world.rgba;
        if gui.len() != rgba.len() {
            bail!("the GUI is {} bytes, the world {}", gui.len(), rgba.len());
        }
        for (pixel, over) in rgba.chunks_exact_mut(4).zip(gui.chunks_exact(4)) {
            let alpha = u32::from(over[3]);
            for channel in 0..3 {
                pixel[channel] = ((u32::from(over[channel]) * alpha + u32::from(pixel[channel]) * (255 - alpha) + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
        Ok((world.width, world.height, rgba))
    }

    /// The GUI alone as r-interface draws it over the world, read back: straight-alpha RGBA rows of the frame's device pixels,
    /// transparent where it draws nothing (its images and glyphs waited for).
    pub fn gui_rgba(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        let frame = self.draw_gui(true)?;
        let renderer = &mut self.gui.as_mut().expect(BACK).renderer;
        renderer.wait_idle()?;
        Ok((frame.width, frame.height, renderer.readback_png_rgba()?))
    }

    /// The GUI's scene as r-interface's session exports it whole (`{"cmd":"scene"}`), for drawing it elsewhere.
    pub fn gui_scene(&mut self) -> Result<Value> {
        self.host.handle(&json!({"cmd": "scene"})).context("the session ended")
    }

    /// The world alone as r-object draws it, read back (straight-alpha RGBA rows of the frame's device pixels).
    pub fn world_rgba(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        self.mark_drawn();
        let view = self.view(false);
        let world = self.world.as_mut().expect(BACK);
        let (mut images, stats) = world.renderer.render_kept(world.live.frame()?, &[view], &world.kept)?;
        let mut left = Vec::new();
        left_of(&stats, &mut left);
        self.note_left(&left);
        let world = images.pop().context("r-object drew no image")?;
        self.note_world_drawn();
        Ok((world.width, world.height, world.rgba))
    }

    /// Runs Luau on the client or the server (`side`) at a game script's identity, as a harness's own code runs: the
    /// values it returns as JSON (an Instance, a function and the like as their `tostring`), or why it failed.
    pub fn eval(&mut self, side: &str, source: &str) -> Result<Value> {
        // (a replay runs it before the same frame)
        self.evals.push((side.to_string(), source.to_string()));
        match side {
            "client" => eval_on(&self.host.lua, &self.host.engine.clone(), source),
            "server" => {
                let (lua, server) = self.host.engine.peer_server().context("no server")?;
                eval_on(&lua, &server, source)
            }
            other => bail!("eval: side {other:?} is client or server"),
        }
    }

    /// `record start`: the recording `record stop` writes begins at this frame.
    pub fn record_start(&mut self) {
        self.recording = Some(self.time());
    }

    /// `record stop`: writes the recording into `out` (scene.rbxm, playback.json, events.json, camera.json, summary.json,
    /// as `r-engine record` writes them). A streaming recorder's holds the run from its first frame: `from` is the moment
    /// `record start` was asked at (`r-object video <out>/scene.rbxm --playback <out>/playback.json --camera-track
    /// <out>/camera.json --start <from>` draws it).
    pub fn record_stop(&mut self, out: &Path) -> Result<Value> {
        let from = self.recording.take().context("record stop without record start")?;
        let mut extra = Map::new();
        extra.insert("from".into(), json!(from));
        extra.insert("to".into(), json!(self.time()));
        let summary = self.recorder.write(&self.host.engine, out, extra).map_err(anyhow::Error::msg)?;
        Ok(json!({"out": out.to_string_lossy(), "from": from, "to": self.time(), "summary": summary}))
    }

    /// The output lines (print, warn, error) since the last call, each as `r-engine run` writes it (`kind`, `message`, `time`,
    /// `trace`, `side`), as a live session's `output` carries them.
    pub fn output(&mut self) -> Vec<Value> {
        let state = self.host.engine.state.borrow();
        let entries = &state.output.entries;
        let mut lines = std::mem::take(&mut self.carried);
        lines.extend(entries.iter().skip(self.reported).map(engine::output::Entry::json));
        self.reported = entries.len();
        lines
    }

    /// The GUI drawn into r-interface's frame texture (waiting for its images and glyphs when `settle`).
    fn draw_gui(&mut self, settle: bool) -> Result<crate::render::gpu::RenderedFrame> {
        let gui = self.gui.as_mut().expect(BACK);
        let presented = present_gui(&mut gui.assets, &self.scene, &mut self.presentation, settle, settle);
        gui.draw(&presented)
    }
}

/// Whether `R_OBJECT_PROFILE` logging is active, cached once to avoid per-frame env lookups.
fn profile_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("R_OBJECT_PROFILE").is_some())
}

/// Whether both sides of the typed delta bridge (`r-engine` and `r-object`) are enabled.
/// Kill switches: `R_ENGINE_TYPED_DELTA=0` or `R_OBJECT_LIVE_TYPED_DELTA=0` fall back to serialized `.rbxm` + JSON takes.
fn typed_delta_active() -> bool {
    engine::record::typed_delta_enabled() && r_object::scene::typed_delta::enabled()
}

/// One frame's recorder sample: typed delta by default, serialized fallback when a kill switch disables it.
enum TakenSample {
    Typed(engine::record::LiveDeltaFrame),
    Serialized(engine::record::Streamed),
}

impl TakenSample {
    fn push(self, live: &mut r_object::scene::live::Live, scratch: &mut r_object::scene::typed_delta::TypedDeltaFrame) -> Result<()> {
        match self {
            TakenSample::Typed(frame) => {
                convert_typed_delta_into(frame, scratch);
                live.push_typed_reuse(scratch)?;
            }
            TakenSample::Serialized(taken) => {
                let frame = r_object::scene::live::LiveFrame {
                    scene: taken.scene.as_deref(),
                    parents: &taken.parents,
                    refs: &taken.refs,
                    playback: &taken.playback,
                    camera: &taken.camera,
                };
                live.push(frame)?;
            }
        }
        Ok(())
    }
}

/// Takes the pending recorder sample using the active bridge mode.
fn take_recorder_sample(recorder: &engine::record::Recorder) -> Option<TakenSample> {
    if typed_delta_active() {
        recorder.take_typed().map(TakenSample::Typed)
    } else {
        recorder.take().map(TakenSample::Serialized)
    }
}

/// Converts an `r-engine` [`engine::record::LiveDeltaFrame`] into a reusable `r-object` [`r_object::scene::typed_delta::TypedDeltaFrame`],
/// keeping vector allocations warm across steady-state frames.
fn convert_typed_delta_into(frame: engine::record::LiveDeltaFrame, dst: &mut r_object::scene::typed_delta::TypedDeltaFrame) {
    use r_object::scene::typed_delta as td;
    dst.frame = frame.frame;
    dst.time = frame.time;
    dst.instances.clear();
    if frame.instances.is_empty() && dst.instances.capacity() > 512 {
        dst.instances = Vec::new();
    } else {
        dst.instances.extend(frame.instances.into_iter().map(|inst| td::TypedDeltaInstance {
            record_id: inst.record_id,
            parent_record: inst.parent_record,
            parent_folder: inst.parent_folder,
            create_folder: inst.create_folder.map(|f| td::TypedDeltaFolder { class_name: f.class_name, name: f.name }),
            class_name: inst.class_name,
            name: inst.name,
            path: inst.path,
            properties: inst.properties,
            inline_refs: inst.inline_refs,
        }));
    }
    dst.file_roots.clear();
    dst.file_roots.extend(frame.file_roots);
    dst.refs.clear();
    dst.refs.extend(frame.refs.into_iter().map(|r| td::TypedDeltaRef {
        source_record: r.source_record,
        property: r.property,
        target_record: r.target_record,
    }));
    dst.actions.clear();
    dst.actions.extend(frame.actions.into_iter().map(|action| match action {
        engine::record::DeltaAction::Set { at, target, property, value } => td::TypedDeltaAction::Set {
            at,
            target: match target {
                engine::record::DeltaTarget::Record(id) => td::TypedDeltaTarget::Record(id),
                engine::record::DeltaTarget::Lighting => td::TypedDeltaTarget::Lighting,
                engine::record::DeltaTarget::Clouds => td::TypedDeltaTarget::Clouds,
                engine::record::DeltaTarget::StarterGui => td::TypedDeltaTarget::StarterGui,
            },
            property,
            value: match value {
                engine::record::DeltaValue::Null => td::TypedDeltaValue::Null,
                engine::record::DeltaValue::Bool(b) => td::TypedDeltaValue::Bool(b),
                engine::record::DeltaValue::Int(i) => td::TypedDeltaValue::Int(i),
                engine::record::DeltaValue::Uint(u) => td::TypedDeltaValue::Uint(u),
                engine::record::DeltaValue::Float(f) => td::TypedDeltaValue::Float(f),
                engine::record::DeltaValue::String(s) => td::TypedDeltaValue::String(s),
                engine::record::DeltaValue::Json(v) => td::TypedDeltaValue::Json(v),
            },
        },
        engine::record::DeltaAction::SetRef { at, record_id, property, target_record } => td::TypedDeltaAction::SetRef { at, record_id, property, target_record },
        engine::record::DeltaAction::Enabled { at, record_id, class, enabled } => td::TypedDeltaAction::Enabled { at, record_id, class, enabled },
        engine::record::DeltaAction::TimeScale { at, record_id, class, time_scale } => td::TypedDeltaAction::TimeScale { at, record_id, class, time_scale },
        engine::record::DeltaAction::Emit { at, record_id, class, emit, cframe, part_size } => td::TypedDeltaAction::Emit { at, record_id, class, emit, cframe, part_size },
        engine::record::DeltaAction::Clear { at, record_id, class } => td::TypedDeltaAction::Clear { at, record_id, class },
        engine::record::DeltaAction::Parent { at, record_id, parent_record, parent_path } => td::TypedDeltaAction::Parent { at, record_id, parent_record, parent_path },
        engine::record::DeltaAction::Stage { at, class, shown } => td::TypedDeltaAction::Stage { at, class, shown },
    }));
    dst.motion.clear();
    dst.motion.extend(frame.motion.into_iter().map(|m| td::TypedDeltaMotion {
        record_id: m.record_id,
        physics_from: m.physics_from,
        keys_start: m.keys_start,
        keys_len: m.keys_len,
    }));
    dst.motion_keys.clear();
    dst.motion_keys.extend(frame.motion_keys.into_iter().map(|k| td::TypedDeltaMotionKey { at: k.at, cframe: k.cframe }));
    dst.camera.clear();
    dst.camera.extend(frame.camera.into_iter().map(|c| td::TypedDeltaCameraKey { at: c.at, cframe: c.cframe, fov: c.fov }));
    dst.frames.clear();
    dst.frames.extend(frame.frames);
}

/// Duplicates an `InstanceBuilder` tree (preserving referents, properties, and child order) so
/// fast-boot GPU warmup can feed Frame 0 into both `live` and `warm_live`.
fn clone_instance_builder(builder: rbx_dom_weak::InstanceBuilder) -> (rbx_dom_weak::InstanceBuilder, rbx_dom_weak::InstanceBuilder) {
    fn rebuild(dom: &rbx_dom_weak::WeakDom, referent: rbx_dom_weak::types::Ref) -> rbx_dom_weak::InstanceBuilder {
        let inst = dom.get_by_ref(referent).expect("inserted builder");
        let mut out = rbx_dom_weak::InstanceBuilder::new(inst.class)
            .with_referent(inst.referent())
            .with_name(inst.name.clone())
            .with_properties(inst.properties.iter().map(|(&k, v)| (k, v.clone())));
        for &child in inst.children() {
            out = out.with_child(rebuild(dom, child));
        }
        out
    }
    let dom = rbx_dom_weak::WeakDom::new(builder);
    let root = dom.root_ref();
    (rebuild(&dom, root), rebuild(&dom, root))
}

/// Produces two identical `TypedDeltaFrame`s from Frame 0 for fast-boot parallel GPU warmup.
fn convert_typed_delta_pair(frame: engine::record::LiveDeltaFrame) -> (r_object::scene::typed_delta::TypedDeltaFrame, r_object::scene::typed_delta::TypedDeltaFrame) {
    use r_object::scene::typed_delta as td;
    let mut first = td::TypedDeltaFrame::default();
    convert_typed_delta_into(frame, &mut first);
    let mut first_roots = Vec::with_capacity(first.file_roots.len());
    let mut second_roots = Vec::with_capacity(first.file_roots.len());
    for root in first.file_roots.drain(..) {
        let (a, b) = clone_instance_builder(root);
        first_roots.push(a);
        second_roots.push(b);
    }
    first.file_roots = first_roots;
    let second = td::TypedDeltaFrame {
        frame: first.frame,
        time: first.time,
        instances: first
            .instances
            .iter()
            .map(|inst| td::TypedDeltaInstance {
                record_id: inst.record_id,
                parent_record: inst.parent_record,
                parent_folder: inst.parent_folder,
                create_folder: inst.create_folder,
                class_name: inst.class_name.clone(),
                name: inst.name.clone(),
                path: inst.path.clone(),
                properties: inst.properties.clone(),
                inline_refs: inst.inline_refs.clone(),
            })
            .collect(),
        file_roots: second_roots,
        refs: first.refs.clone(),
        actions: first.actions.clone(),
        motion: first.motion.clone(),
        motion_keys: first.motion_keys.clone(),
        camera: first.camera.clone(),
        frames: first.frames.clone(),
    };
    (first, second)
}

/// The engine's reply to a window's frame: its JSON, or a clean frame's fields ([`Play::step_typed`]).
enum Reply {
    Json(Value),
    Clean(engine::session::TypedFrame),
}

/// Seconds as a JSON reply carries them and `as_f64().unwrap_or(0.0)` reads them back: a value JSON cannot hold is 0.
fn json_seconds(seconds: f64) -> f64 {
    if seconds.is_finite() { seconds } else { 0.0 }
}

/// Whether a pipelined frame's reply is read as fields ([`Play::step_typed`]) and taken in beside the draws
/// ([`Play::step_drawing`]): unless `R_INTERFACE_PLAY_JSON_REPLY=1`, which builds every frame's JSON reply and takes it in after
/// the draws, as before.
fn reply_beside() -> bool {
    static BESIDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BESIDE.get_or_init(|| std::env::var("R_INTERFACE_PLAY_JSON_REPLY").map_or(true, |value| value != "1"))
}

/// The GUI's scene as a frame shows it: its images and glyphs asked for (waited for when `settle`; with `current_viewports`,
/// a screenshot's, each moving ViewportFrame's snapshot of this frame too), its scrollers where
/// they are drawn.
fn present_gui(assets: &mut AssetStore, scene: &SceneStore, presentation: &mut ScrollPresentation, settle: bool, current_viewports: bool) -> SceneStore {
    assets.request_missing(scene);
    if settle {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            assets.poll();
            // (a moving ViewportFrame's snapshot is asked for only once the one before it is drawn: asked again until
            // none is missing, a settled frame shows this frame's snapshot, not whichever finished last)
            if current_viewports {
                assets.request_missing(scene);
            }
            if assets.pending_count() == 0 || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    } else {
        assets.poll();
    }
    presentation.project(scene)
}

/// A frame drawn on the GPU ([`Play::draw`]).
pub struct Drawn<'a> {
    /// The world: r-object's texture (Rgba8Unorm holding sRGB values)
    pub world: &'a wgpu::Texture,
    /// The GUI: r-interface's frame
    pub gui: wgpu::TextureView,
    /// Changes when r-interface's frame texture is replaced
    pub gui_generation: u64,
}

/// [`Play::eval`] on one side's engine.
fn eval_on(lua: &mlua::Lua, engine: &Rc<Engine>, source: &str) -> Result<Value> {
    use mlua::prelude::*;
    let environment = engine.lua.borrow().shared.clone().context("the engine's script environment")?;
    let function = lua.load(source).set_name("=r-interface.play.eval").set_environment(environment).into_function().map_err(|error| anyhow!("{error}"))?;
    let call = engine::lua::globals::call(lua, engine, function, LuaMultiValue::new()).map_err(|error| anyhow!("{error}"))?;
    match call.outcome().map_err(|error| anyhow!("{error}"))? {
        engine::lua::globals::CallOutcome::Finished(values) => {
            let tostring: LuaFunction = lua.globals().get("tostring").map_err(|error| anyhow!("{error}"))?;
            let values: Vec<Value> = values.into_iter().map(|value| lua.from_value::<Value>(value.clone()).unwrap_or_else(|_| tostring.call::<String>(value).map(Value::String).unwrap_or(Value::Null))).collect();
            Ok(json!({"status": "ok", "values": values}))
        }
        engine::lua::globals::CallOutcome::Pending => Ok(json!({"status": "yielded"})),
        engine::lua::globals::CallOutcome::Failed(message, trace) => Ok(json!({"status": "error", "message": message, "trace": trace})),
    }
}

/// Keep images from a shorter visit too. The next update can warm several places
/// without accumulating an unbounded list of images that have left the game.
fn recent_images(mut latest: Vec<String>, older: Vec<String>) -> Vec<String> {
    const LIMIT: usize = 4096;
    let seen: std::collections::HashSet<_> = latest.iter().cloned().collect();
    latest.extend(older.into_iter().filter(|uri| !seen.contains(uri)));
    latest.truncate(LIMIT);
    latest
}

fn warm_world_enabled() -> bool {
    std::env::var("R_INTERFACE_PLAY_WARM_WORLD").as_deref() != Ok("0")
}

/// Use the same scene conversion and map selection as play. An image from a model
/// loaded later in the last window may no longer be present at the end of boot.
fn warm_world(engine: &Rc<Engine>, fps: f64, history: &Path) -> Result<()> {
    use r_object::r_object_assets::{Assets, Download, Transcode};

    let recorder = engine::record::Recorder::install(engine, fps);
    recorder.stream_with(engine::record::StreamOptions { skip_screen_gui: typed_delta_active() });
    recorder.sample(engine, 0);
    let mut live = r_object::scene::live::Live::new().without_screen();
    let frame = take_recorder_sample(&recorder).context("no world sample to warm")?;
    frame.push(&mut live, &mut Default::default())?;
    let mut downloads = r_object::render::downloads(live.frame()?);
    if let Some(images) = load_prefetch_list(history) {
        downloads.extend(images.into_iter().map(|uri| Download::Transcode(uri, Transcode::Image)));
    }
    let assets = Assets::new(r_object::output::asset_config(r_object::output::state_dir(), false));
    let report = assets.warm(&downloads, &r_object::render::transcode_packs);
    eprintln!("r-interface play: world assets, {} cached, {} downloaded, {} unavailable", report.cached, report.downloaded, report.failed);
    Ok(())
}

/// Pre-populates `repo/.cache` (module bytecode, animations, sounds, model bundles, fonts, GUI images)
/// across boot frames without opening a window or initializing a GPU, for `Update.ps1` / CI warming.
fn warm_assets(options: &Options) -> Result<()> {
    let started = Instant::now();
    let _frozen = FrozenBatchGuard::acquire();
    let _boot_pack = activate_boot_pack(options, boot_timings_enabled());
    let mut args = engine::cli::parse_command(&engine::cli::with_rojo_project(&options.engine).map_err(anyhow::Error::msg)?).map_err(anyhow::Error::msg)?;
    args.play = true;
    let repo = args.repo.as_ref().map(PathBuf::from).unwrap_or_else(engine::default_repo);
    configure_r_object_state_dir(&repo);
    let prefetch_path = prefetch_list_path(&repo, &options.engine);
    let prefetch = if play_prefetch_enabled() && _boot_pack.is_none() {
        load_prefetch_list(&prefetch_path).map(|paths| engine::lua::modules::Prefetch::start_in(&repo, paths))
    } else {
        None
    };
    let teleports = teleport::Teleports::new(options);
    let install: &engine::cli::ServerSetup = &|lua, server| teleports.install(lua, server);
    let mut host = engine::cli::Host::start_with_prefetch(&args, Some(install), prefetch).map_err(anyhow::Error::msg)?;
    let ready = host.mount(&args).map_err(anyhow::Error::msg)?;
    let mut assets = AssetStore::new(repo, args.offline);
    let mut scene = SceneStore::default();
    scene.apply(&ready).map_err(anyhow::Error::msg)?;
    if let Some(diagnostics) = ready.get("diagnostics") {
        assets.request_fonts(diagnostics);
    }
    assets.begin_scene(&scene);
    let mut presentation = ScrollPresentation::default();
    presentation.update(&scene, None);
    let dt = 1.0 / options.fps;
    for step_idx in 1..=options.warm_frames {
        let pres = presentation.snapshot();
        host.step_no_export(dt, None, None, &[], Some(&pres)).map_err(anyhow::Error::msg)?;
        if step_idx % 30 == 0 || step_idx == options.warm_frames {
            let mut reply = host.capture_gui(1).map_err(anyhow::Error::msg)?;
            if reply.get("unchanged").and_then(Value::as_bool) != Some(true) {
                scene.apply_owned(&mut reply).map_err(anyhow::Error::msg)?;
                assets.request_missing(&scene);
            }
            presentation.update(&scene, reply.get("presentation"));
            assets.poll();
        }
    }
    if !args.offline && warm_world_enabled()
        && let Err(error) = warm_world(&host.engine, options.fps, &prefetch_path.with_extension("images"))
    {
        eprintln!("r-interface play: warming world assets: {error:#}");
    }
    remember_bundles(&host.engine);
    if play_prefetch_enabled() && _boot_pack.is_none() {
        let boot_sources = collect_boot_sources(&host.engine);
        save_prefetch_list(&prefetch_path, &boot_sources);
    }
    assets.request_missing(&scene);
    let deadline = Instant::now() + Duration::from_secs(60);
    while assets.pending_count() > 0 && Instant::now() < deadline {
        assets.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!("r-interface play: warmed assets across {} frames in {:.2} s", options.warm_frames, started.elapsed().as_secs_f64());
    Ok(())
}

/// Cooks a single-file `.r-interface-boot` pack for this place's project tree and exits without opening a window.
fn cook_boot_pack(options: &Options) -> Result<()> {
    let out_path = options.cook_boot_pack.clone().context("--cook-boot-pack needs a path")?;
    let mut args = engine::cli::parse_command(&engine::cli::with_rojo_project(&options.engine).map_err(anyhow::Error::msg)?).map_err(anyhow::Error::msg)?;
    args.play = true;
    let prepared = engine::cli::prepare(&args).map_err(anyhow::Error::msg)?;
    let project_root = prepared
        .options
        .project
        .clone()
        .or_else(|| args.project.as_ref().map(PathBuf::from))
        .or_else(|| prepared.roots.first().and_then(|root| Path::new(root).parent().map(Path::to_path_buf)))
        .context("--cook-boot-pack requires a project directory (--project)")?;
    let repo = args.repo.as_ref().map(PathBuf::from).or_else(|| Some(engine::default_repo()));
    let stats = engine::boot_pack::cook(&engine::boot_pack::CookOptions {
        project_root,
        roots: prepared.roots,
        repo,
        out_path: out_path.clone(),
    })
    .map_err(anyhow::Error::msg)?;
    eprintln!(
        "r-interface play: cooked boot pack {} ({} dirs, {} luau [{} cached], {} bjson [{} cached], {} raw, {} engine, {:.1} MiB in {:.0} ms)",
        out_path.display(),
        stats.dirs,
        stats.luau,
        stats.luau_from_store,
        stats.bjson,
        stats.bjson_from_store,
        stats.raw,
        stats.engine_chunks,
        stats.total_bytes as f64 / 1048576.0,
        stats.elapsed_ms,
    );
    Ok(())
}

/// `r-interface play [<place>] [options]` (docs/play.md): the window, or with `--headless` a session on stdin and stdout;
/// returns the exit code.
pub fn cli(argv: &[String]) -> i32 {
    log_launch_to_main();
    let mut options = match Options::parse(argv) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("r-interface play: {error:#}");
            return 2;
        }
    };
    if play_stat_cache_enabled() {
        engine::lua::modules::share_compiled_modules();
    }
    let result = if options.replay.is_some() {
        flag::replay(&options)
    } else if options.cook_boot_pack.is_some() {
        cook_boot_pack(&options)
    } else if options.warm_assets {
        warm_assets(&options)
    } else if options.headless {
        options.session = true;
        stdio::run(&options)
    } else {
        window::run(options)
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("r-interface play: {error:#}");
            1
        }
    }
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// The world drawn at `pixels` device pixels from `camera`, its world GUIs at `scale` device pixels per GUI pixel (the GUI's
/// own, [`Play::scale`]), as a client draws a BillboardGui's offsets and name tags in its GUI pixels: r-object's default, the
/// view's height over its 744-pixel capture height, drew them 1.21 times too big in a 900-pixel view at scale 1 (1.45
/// times full screen at 1080).
fn world_view(pixels: [u32; 2], camera: r_object::render::camera::CameraSpec, texture: bool, quality: Option<u32>, scale: f64) -> r_object::render::ViewRequest {
    let [width, height] = pixels;
    r_object::render::ViewRequest { width, height, camera, texture, quality, gui_scale: Some(scale as f32), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::Options;

    fn parse(words: &[&str]) -> anyhow::Result<Options> {
        Options::parse(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    }

    /// A hover tween that changes a label's TextSize needs new glyph sizes on every frame. Play drew each frame as soon as
    /// it had asked the glyph worker for them, and a text whose glyphs were on the way drew nothing, so the label was blank
    /// all through the tween. Its few glyphs are now rasterized in the frame that asks: the label is drawn on each of the
    /// tween's 30 frames, and no frame waits (the glyph worker alone drew it on fewer; waiting 50 ms for the worker, as a
    /// first fix did, drew it on every frame but held some frames for the worker). The frame path's times are printed
    /// (`cargo test ... -- --nocapture`).
    #[test]
    fn a_label_whose_text_size_tweens_is_drawn_on_every_frame() {
        use serde_json::json;
        use std::time::{Duration, Instant};
        let Some(font) = crate::assets::tests::test_font() else {
            return;
        };
        let label = |size: f64| json!({"id":1,"rect":[0,0,200,60],"text":{"weight":400,"color":[1,1,1],"lines":[{"glyphs":[[0,41,0,size],[0,42,24,size],[0,43,48,size],[0,44,72,size]]}]}});
        // (frames drawn, each frame's path in ms: asked, polled, waited, prepared)
        let tween = |rasterize_now: bool, wait: Duration| {
            let mut scene = crate::scene::SceneStore::default();
            scene.apply(&json!({"viewport":{"width":200,"height":60,"scale":1.5},"fonts":[{"file":font,"weight":400}],"images":[],"nodes":[label(18.0)],"layers":[{"draw":[1]}]})).unwrap();
            let mut assets = crate::assets::AssetStore::new(std::env::temp_dir().join("r-interface-no-node-helper-here"), true);
            assets.set_sync_glyphs(rasterize_now);
            assets.begin_scene(&scene);
            let mut preparer = crate::render::DrawPreparer::new().skipping_failed_text(true);
            let (mut drawn, mut times) = (0, Vec::new());
            for frame in 0..30 {
                scene.apply(&json!({"delta":{"nodes":[label(18.0 + frame as f64 * 0.37)]}})).unwrap();
                let started = Instant::now();
                // (as a window's frame: present_gui asks for the frame's glyphs and polls, then GuiDraw::draw)
                assets.request_missing(&scene);
                assets.poll();
                if !wait.is_zero() {
                    assets.wait_for_glyphs(wait);
                }
                preparer.prepare(&scene, &assets).unwrap();
                times.push(started.elapsed().as_secs_f64() * 1000.0);
                let stats = preparer.last_stats();
                // (a text cache lookup is counted only for a text whose glyphs were all there)
                if stats.texts_failed == 0 && stats.text_cache_misses + stats.text_cache_hits + stats.text_node_hits > 0 {
                    drawn += 1;
                }
            }
            (drawn, times)
        };
        let summary = |times: &[f64]| {
            let mut sorted = times.to_vec();
            sorted.sort_by(f64::total_cmp);
            let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
            format!("p50 {:.2} ms, p99 {:.2} ms, worst {:.2} ms", at(0.5), at(0.99), sorted[sorted.len() - 1])
        };
        let (now, now_times) = tween(true, super::GLYPH_WAIT);
        let (waited, waited_times) = tween(false, Duration::from_millis(50));
        let (blank, blank_times) = tween(false, Duration::ZERO);
        eprintln!("TextSize tween, 30 frames: rasterized in the frame: {now} drawn, {}", summary(&now_times));
        eprintln!("TextSize tween, 30 frames: glyph worker, 50 ms wait: {waited} drawn, {}", summary(&waited_times));
        eprintln!("TextSize tween, 30 frames: glyph worker, no wait: {blank} drawn, {}", summary(&blank_times));
        assert_eq!(now, 30, "the label is drawn on every frame of its tween");
        assert!(blank < 30, "the glyph worker alone leaves the label blank while its glyphs are on the way");
    }

    #[test]
    fn a_window_steps_its_server_once_a_60th_of_a_second_has_gathered() {
        let steps = |dt: f64, frames: usize| {
            let mut gathered = 0.0;
            (0..frames).map(|_| super::server_frame(&mut gathered, dt)).collect::<Vec<_>>()
        };
        // 250 frames a second: the server stands four frames and steps the fifth by all five
        let fast = steps(0.004, 10);
        assert_eq!(fast.iter().filter(|&&step| step > 0.0).count(), 2, "{fast:?}");
        assert!(fast[..4].iter().all(|&step| step == 0.0) && (fast[4] - 0.02).abs() < 1e-12, "{fast:?}");
        // a 60th of a second or longer: every frame steps it by the frame, as a window that kept no rate
        for dt in [1.0 / 60.0, 0.025, 0.04] {
            assert_eq!(steps(dt, 4), vec![dt; 4]);
        }
        // no time is lost: 7 ms frames step the server every third frame by the three
        let odd = steps(0.007, 6);
        assert!(odd[2] > 0.0 && odd[5] > 0.0 && odd.iter().filter(|&&step| step > 0.0).count() == 2, "{odd:?}");
        assert!((odd[2] - 0.021).abs() < 1e-12 && (odd[5] - 0.021).abs() < 1e-12, "{odd:?}");
    }

    #[test]
    fn a_place_runs_as_a_playing_loopback_client_with_physics() {
        let options = parse(&["game.project.json", "--device", "touch"]).unwrap();
        let engine = options.engine.join(" ");
        assert!(engine.starts_with("--rojo game.project.json --device touch"), "{engine}");
        for words in ["--mode play", "--run-context loopback", "--all-layers 1", "--background transparent", "--physics on", "--viewport 1600x900", "--scale 1"] {
            assert!(engine.contains(words), "{words} missing from {engine}");
        }
        assert!(!options.headless && !options.session && options.fps == 60.0);
    }

    #[test]
    fn a_place_file_is_its_snapshot_and_the_options_given_stay() {
        let options = parse(&["lobby.rbxl", "--physics", "off", "--viewport", "1920x1080", "--headless", "--quality", "10"]).unwrap();
        let engine = options.engine.join(" ");
        assert!(engine.starts_with("--snapshot lobby.rbxl --roots "), "{engine}");
        assert!(engine.contains("--physics off") && !engine.contains("--physics on"), "{engine}");
        assert!(engine.contains("--viewport 1920x1080") && !engine.contains("1600x900"), "{engine}");
        assert!(options.headless && options.quality == Some(10));
    }

    #[test]
    fn what_play_sets_itself_is_refused() {
        for words in [&["--mode", "edit"][..], &["--story", "x.story.luau"], &["--time", "3"]] {
            let error = parse(words).unwrap_err().to_string();
            assert!(error.contains("r-interface play sets"), "{error}");
        }
        assert!(parse(&["--quality", "30"]).is_err());
        assert!(parse(&["notes.txt"]).is_err());
    }

    #[test]
    fn startup_refuses_a_blank_place() {
        let error = super::validate_arguments(&[String::new()]).unwrap_err();
        assert!(error.starts_with("r-interface play: "), "{error}");
        assert!(super::validate_arguments(&["game.project.json".to_string(), "--device".to_string(), "touch".to_string()]).is_ok());
    }

    #[test]
    fn a_short_visit_keeps_the_recent_images_of_both_places() {
        let older = vec!["a".into(), "b".into(), "c".into()];
        let images = super::recent_images(vec!["b".into(), "d".into()], older);
        assert_eq!(images, ["b", "d", "a", "c"]);
    }

    #[test]
    fn warm_assets_options_parse_cleanly() {
        let options = parse(&["game.project.json", "--warm-assets", "--warm-frames", "120"]).unwrap();
        assert!(options.warm_assets);
        assert_eq!(options.warm_frames, 120);
        assert!(parse(&["game.project.json", "--warm-frames", "0"]).is_err());
    }

    #[test]
    fn boot_options_parse_cleanly() {
        let options = parse(&["game.project.json", "--boot-frames", "184", "--boot-ready", "ready.luau", "--boot-max-frames", "400"]).unwrap();
        assert_eq!(options.boot_frames, 184);
        assert_eq!(options.boot_ready.as_deref(), Some(std::path::Path::new("ready.luau")));
        assert_eq!(options.boot_max_frames, 400);
        let zero = parse(&["game.project.json", "--boot-frames", "0"]).unwrap();
        assert_eq!(zero.boot_frames, 0);
        assert!(parse(&["game.project.json", "--boot-max-frames", "0"]).is_err());
    }

    #[test]
    fn fast_boot_step_no_export_and_ready_predicate_preserve_work_clock_and_scene() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("r-interface-fast-boot-test-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let client_dir = dir.join("src").join("StarterPlayer").join("StarterPlayerScripts");
        std::fs::create_dir_all(&client_dir).unwrap();
        std::fs::write(
            dir.join("default.project.json"),
            r#"{"name":"FastBootTest","tree":{"$className":"DataModel","StarterPlayer":{"$className":"StarterPlayer","StarterPlayerScripts":{"$className":"StarterPlayerScripts","$path":"src/StarterPlayer/StarterPlayerScripts"}}}}"#,
        )
        .unwrap();
        std::fs::write(
            client_dir.join("Boot.client.luau"),
            r#"
local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local gui = Instance.new("ScreenGui")
gui.Name = "BootHud"
gui.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
local label = Instance.new("TextLabel")
label.Name = "Counter"
label.Size = UDim2.fromOffset(120, 40)
label.Text = "frame:0"
label.Parent = gui
local n = 0
RunService.Heartbeat:Connect(function()
    n += 1
    label.Text = "frame:" .. tostring(n)
    if n >= 5 then
        local ready = Instance.new("Frame")
        ready.Name = "ReadyCard"
        ready.Size = UDim2.fromOffset(200, 100)
        ready.Parent = gui
    end
end)
"#,
        )
        .unwrap();
        let ready_file = dir.join("boot-ready.luau");
        std::fs::write(
            &ready_file,
            r#"
local Players = game:GetService("Players")
local lp = Players.LocalPlayer
local pg = lp and lp:FindFirstChild("PlayerGui")
local hud = pg and pg:FindFirstChild("BootHud")
local counter = hud and hud:FindFirstChild("Counter")
return hud ~= nil
    and hud.Enabled == true
    and counter ~= nil
    and counter.Text == "frame:5"
    and Enum.CameraType.Scriptable.Name == "Scriptable"
    and hud:FindFirstChild("ReadyCard") ~= nil
"#,
        )
        .unwrap();

        let repo_dir = dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let run_pair = |player_scripts_off: bool| {
            let configure = |args: &mut crate::engine::cli::Args| {
                args.play = true;
                args.engine.repo = Some(repo_dir.to_string_lossy().into_owned());
                if player_scripts_off {
                    args.engine.client_profiles.push(r#"{"playerScripts":false}"#.into());
                }
            };
            let run_normal = || -> (f64, serde_json::Value, Vec<u64>) {
                let options = Options::parse(&[dir.to_string_lossy().into_owned(), "--offline".into()]).unwrap();
                let mut args = crate::engine::cli::parse_command(&crate::engine::cli::with_rojo_project(&options.engine).unwrap()).unwrap();
                configure(&mut args);
                let mut host = crate::engine::cli::Host::start_with(&args, None).unwrap();
                let _ = host.mount(&args).unwrap();
                let mut last = serde_json::Value::Null;
                for _ in 0..5 {
                    last = host.handle(&serde_json::json!({"cmd": "frame", "dt": 1.0 / 60.0, "events": []})).unwrap();
                }
                let st = host.engine.state.borrow();
                let work = st.sched.work_total();
                let words = st
                    .sched
                    .vm_counters
                    .map(|ptr| unsafe { std::slice::from_raw_parts(ptr as *const u64, std::mem::size_of::<crate::engine::cost::VmCounters>() / 8) }.to_vec())
                    .unwrap_or_default();
                drop(st);
                let full = host.handle(&serde_json::json!({"cmd": "scene"})).unwrap();
                assert_ne!(last, serde_json::Value::Null);
                (work, full["scene"]["nodes"].clone(), words)
            };

            let run_fast = || -> (f64, serde_json::Value, u64, Vec<u64>) {
                let options = Options::parse(&[dir.to_string_lossy().into_owned(), "--offline".into()]).unwrap();
                let mut args = crate::engine::cli::parse_command(&crate::engine::cli::with_rojo_project(&options.engine).unwrap()).unwrap();
                configure(&mut args);
                let mut host = crate::engine::cli::Host::start_with(&args, None).unwrap();
                let _ = host.mount(&args).unwrap();
                let pred = super::compile_boot_ready(&host.engine, &ready_file).unwrap();
                let mut stepped = 0u64;
                for i in 1..=20 {
                    host.step_no_export(1.0 / 60.0, None, None, &[], None).unwrap();
                    stepped = i;
                    if super::eval_boot_ready(&pred).unwrap() {
                        break;
                    }
                }
                let captured = host.capture_gui(1).unwrap();
                assert_ne!(captured.get("unchanged").and_then(serde_json::Value::as_bool), Some(true));
                let st = host.engine.state.borrow();
                let work = st.sched.work_total();
                let words = st
                    .sched
                    .vm_counters
                    .map(|ptr| unsafe { std::slice::from_raw_parts(ptr as *const u64, std::mem::size_of::<crate::engine::cost::VmCounters>() / 8) }.to_vec())
                    .unwrap_or_default();
                drop(st);
                let full = host.handle(&serde_json::json!({"cmd": "scene"})).unwrap();
                (work, full["scene"]["nodes"].clone(), stepped, words)
            };

            let (work_normal, nodes_normal, words_normal) = run_normal();
            let (work_fast, nodes_fast, stepped, words_fast) = run_fast();
            assert_eq!(stepped, 5, "boot-ready predicate should stop right at frame 5 (player_scripts_off={player_scripts_off})");
            assert_eq!(
                work_normal.to_bits(),
                work_fast.to_bits(),
                "step_no_export + isolated boot-ready must not perturb work_total (player_scripts_off={player_scripts_off})"
            );
            assert_eq!(
                words_normal, words_fast,
                "isolated boot-ready must not perturb any game VM counter (player_scripts_off={player_scripts_off})"
            );
            assert_eq!(nodes_normal, nodes_fast, "final GUI scene must be identical");
        };

        // Run both CI-like (no Studio default player scripts, empty repo) and default host mode.
        run_pair(true);
        run_pair(false);

        // Verify the isolated predicate rejects mutations while supporting property & Enum reads.
        let write_file = dir.join("boot-ready-write.luau");
        std::fs::write(&write_file, r#"game:GetService("Players").Name = "Mutated"; return true"#).unwrap();
        let options = Options::parse(&[dir.to_string_lossy().into_owned(), "--offline".into()]).unwrap();
        let mut args = crate::engine::cli::parse_command(&crate::engine::cli::with_rojo_project(&options.engine).unwrap()).unwrap();
        args.play = true;
        args.engine.repo = Some(repo_dir.to_string_lossy().into_owned());
        args.engine.client_profiles.push(r#"{"playerScripts":false}"#.into());
        let mut host = crate::engine::cli::Host::start_with(&args, None).unwrap();
        let _ = host.mount(&args).unwrap();
        let bad = super::compile_boot_ready(&host.engine, &write_file).unwrap();
        let err = super::eval_boot_ready(&bad).unwrap_err().to_string();
        assert!(err.contains("read-only"), "expected read-only error, got {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn world_guis_are_drawn_at_the_guis_own_scale() {
        // (a BillboardGui 544 GUI pixels wide is 544 device pixels at scale 1 and 816 at 1.5, whatever the view's height)
        for (pixels, scale) in [([1600, 900], 1.0), ([1920, 1080], 1.0), ([2400, 1350], 1.5)] {
            let view = super::world_view(pixels, r_object::render::camera::CameraSpec::default(), true, None, scale);
            assert_eq!((view.width, view.height, view.gui_scale), (pixels[0], pixels[1], Some(scale as f32)));
        }
    }

    #[test]
    fn boot_pack_options_parse_and_strip_from_engine_args() {
        let opts = parse(&["--project", "game", "--place", "lobby", "--boot-pack", "boot.r-interface-boot", "--cook-boot-pack", "out.r-interface-boot"]).unwrap();
        assert_eq!(opts.boot_pack.as_deref(), Some(std::path::Path::new("boot.r-interface-boot")));
        assert_eq!(opts.cook_boot_pack.as_deref(), Some(std::path::Path::new("out.r-interface-boot")));
        assert!(!opts.engine.iter().any(|arg| arg == "--boot-pack" || arg == "--cook-boot-pack"));
    }
}
