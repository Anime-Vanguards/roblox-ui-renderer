//! `rur play`: a place played live, as a Roblox client plays it (docs/play.md).
//!
//! The emulated engine runs the place as a loopback server and client in this process, from the place's own scripts (the
//! engine CLI's `--mode play --run-context loopback`, its client's scripts started as a loopback run starts them). Each
//! frame:
//!
//! 1. the window's input (or a session's) goes to the client through rur's input layer, then the engine steps a frame
//!    (a client's Heartbeat and one render step), lays the client's PlayerGui out and exports it ([`engine::session`]);
//! 2. the engine's recorder, streaming, hands over what the frame changed in the world (the emulator's
//!    `Recorder::take`), and roblox-object-renderer's live scene takes it ([`ror::scene::live::Live`]): the world is
//!    drawn as `ror video` draws a recording of the same run at that moment, from `Workspace.CurrentCamera`;
//! 3. rur draws the PlayerGui and Roblox's own GUI (the top bar, the player list) over it, as `rur render --mode play`
//!    draws them.
//!
//! ror draws the world GUIs (SurfaceGuis, BillboardGuis, name tags) as it draws them for a clip, through rur in this
//! process ([`guis`]). One GPU device draws everything: ror's ([`ror::render::gpu::Gpu`]), which the window takes too.
//!
//! The world and the GUI are drawn on threads of their own, beside each other. A window's frame draws the frame stepped
//! last while the engine steps the next one ([`Play::step_drawing`]), so it shows the engine's frame before the one just
//! stepped, and takes the longest of the three rather than their sum (`RUR_PLAY_PIPELINE=0`: steps, then draws).
//!
//! [`Play`] is the library's way in: open a place, give it input, step it, draw it.

pub mod console;
mod direct;
pub mod flag;
pub mod guis;
pub mod keys;
pub mod overlay;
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
/// `--player`, `--physics`, `--offline`, the project options) and the graphics quality the world is drawn at.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The engine's command-line options, the place's among them (`rur play`'s own taken out: [`Options::parse`])
    pub engine: Vec<String>,
    /// `--quality <1-21>`: what a Roblox client draws at that graphics quality level (ror's `--quality`); none: level 21
    pub quality: Option<u32>,
    /// `--headless`: no window; frames step `1 / fps` of virtual time each, whatever the wall clock says
    pub headless: bool,
    /// `--session`: rur's live-session commands on stdin, replies on stdout ([`stdio`])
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
}

/// The engine options a play run takes unless its command line gives them.
const DEFAULT_VIEWPORT: &str = "1600x900";

impl Options {
    /// `rur play [<place>] [options]`: `<place>` a Rojo project file, a folder with a `default.project.json`, or a place file
    /// (`.rbxl`, `.rbxlx`), and the engine's options.
    pub fn parse(argv: &[String]) -> Result<Options> {
        let mut options = Options { fps: 60.0, out: PathBuf::from("play"), vsync: true, ..Default::default() };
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
            bail!("rur play sets {name} itself");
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
    Options::parse(argv).map(|_| ()).map_err(|error| format!("rur play: {error:#}"))
}

/// Whether an engine option takes a value (so a word after it is the value, not the place).
fn takes_value(option: &str) -> bool {
    !matches!(option, "--offline" | "--verbose" | "--no-snapshots" | "--headless" | "--session") && option.starts_with("--") && !option.contains('=')
}

/// Where a frame's time went, in milliseconds (the speed report's and the stats overlay's split). The five parts (`ree`,
/// `bridge`, `ror`, `rur`, `present`) add up to the frame; `input`, `step` and `gui` are `ree`'s parts. `live`, `draw`
/// and `gui_drawn` are the world's and the GUI's threads' own times, beside the engine's step in a window's pipelined
/// frame ([`Play::step_drawing`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FrameTimes {
    /// The engine's frame: input, the step (server and client), layout and the GUI's export
    pub ree: f64,
    /// The recorder's sample and take, and ror's live scene taking it
    pub bridge: f64,
    /// ror: the world's draw on its thread (`live`, `draw`), the part of it the frame waited for: past the engine's step
    /// in a window's pipelined frame
    pub ror: f64,
    /// rur: the GUI's scene made ready for its draw, then the part of the draw on its thread (`gui_drawn`) the frame
    /// waited for past the world's
    pub rur: f64,
    /// The window's composite and present (the window's own; 0 headless): with vsync on, the wait for the display too
    pub present: f64,
    /// ree: the input events dispatched to the client
    pub input: f64,
    /// ree: the step, the server's frame then the client's (their scripts, physics, deferred work)
    pub step: f64,
    /// ree: the client's GUI laid out and exported to rur
    pub gui: f64,
    /// ror: the live scene of the frame (the recording resolved at its moment, the world extracted), on the world's thread
    pub live: f64,
    /// ror: the world drawn from it, on the world's thread
    pub draw: f64,
    /// rur: the GUI prepared and drawn, on its thread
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
    gui: Option<GuiDraw>,
    /// The threads the world and the GUI are drawn on, kept for the run (their thread-locals stay warm)
    world_thread: Worker,
    gui_thread: Worker,
    gpu: Arc<ror::render::gpu::Gpu>,
    scene: SceneStore,
    presentation: ScrollPresentation,
    /// Input waiting for the next frame
    pending: Vec<Value>,
    /// The GUI's size in logical pixels and the device pixels per GUI pixel
    viewport: [f64; 2],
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
    /// `RUR_LUAU_PROFILE`: the client's Luau stacks sampled, written when the run ends
    _profile: Option<crate::luau_profile::ProfileGuard>,
    /// Why the engine steps no more (its scripts ran away), with the frames that overran in a row so far and where the
    /// output was looked at last
    halted: Option<String>,
    overruns: (u32, usize),
    /// The teleports the server lets through, the one to follow among them ([`teleport`])
    teleports: Rc<teleport::Teleports>,
    /// Output of the places the run left by a teleport, not reported yet
    carried: Vec<Value>,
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

/// ror: what draws the world.
struct WorldDraw {
    live: ror::scene::live::Live,
    renderer: ror::render::Renderer,
    /// What ror keeps of the world's last frame for the next ([`ror::render::Renderer::render_kept`])
    kept: ror::render::ClipKept,
    /// The world texture last drawn, given back to ror once the next one is drawn
    texture: Option<wgpu::Texture>,
}

impl WorldDraw {
    /// The live scene's frame (the one last sampled) drawn into a texture kept on the GPU, the ms of its live scene and
    /// of its draw.
    fn draw(&mut self, view: ror::render::ViewRequest) -> (Result<()>, f64, f64) {
        let Self { live, renderer, kept, texture } = self;
        let started = Instant::now();
        // ror's live scene, kept from frame to frame: without the ScreenGuis and Roblox's own GUI, which rur draws
        let live_scene = {
            let _scope = crate::microprofile::scope("live scene");
            live.frame()
        };
        let live_ms = ms(started);
        let drawing = Instant::now();
        let drawn = live_scene.and_then(|live_scene| {
            let _scope = crate::microprofile::scope("ror draw");
            let (mut images, _) = renderer.render_kept(live_scene, &[view], kept)?;
            let drawn = images.pop().and_then(|image| image.texture).context("ror drew no texture")?;
            if let Some(old) = texture.replace(drawn) {
                renderer.give_back(old);
            }
            Ok(())
        });
        (drawn, live_ms, ms(drawing))
    }
}

/// rur: what draws the GUI over the world.
struct GuiDraw {
    assets: AssetStore,
    preparer: DrawPreparer,
    renderer: GpuRenderer,
    /// rur's frame texture as last drawn (its view, size and generation): what a frame with nothing to draw anew shows
    /// again ([`GuiDraw::unchanged`])
    last: Option<(wgpu::TextureView, u32, u32, u64)>,
}

impl GuiDraw {
    /// The GUI's scene as the frame shows it ([`present_gui`]) drawn into rur's frame texture.
    fn draw(&mut self, presented: &SceneStore) -> Result<crate::render::gpu::RenderedFrame> {
        self.last = None;
        let packet = self.preparer.prepare(presented, &self.assets)?;
        let frame = self.renderer.render(&packet)?;
        self.last = Some((frame.view.clone(), frame.width, frame.height, frame.generation));
        Ok(frame)
    }

    /// The frame last drawn when `presented` has nothing to draw anew (the preparer's packet would be `unchanged`, and
    /// the renderer would answer it with the frame it holds): the frame needs no draw on the GUI's thread. Never under
    /// `RUR_PLAY_GUI_REUSE=0`.
    fn unchanged(&self, presented: &SceneStore) -> Option<crate::render::gpu::RenderedFrame> {
        static REUSE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*REUSE.get_or_init(|| std::env::var("RUR_PLAY_GUI_REUSE").map_or(true, |value| value != "0")) {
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

impl Play {
    /// Opens `options`' place on `gpu` (the device the window draws on too): the engine starts, the server's scripts start,
    /// the player joins and the client's scripts start; the world's first frame is sampled.
    pub fn open(options: &Options, gpu: Arc<ror::render::gpu::Gpu>) -> Result<Play> {
        let mut args = engine::cli::parse_command(&engine::cli::with_rojo_project(&options.engine).map_err(anyhow::Error::msg)?).map_err(anyhow::Error::msg)?;
        args.play = true;
        let (width, height) = args.engine.viewport.context("a viewport")?;
        let scale = args.engine.scale.unwrap_or(1.0);
        eprintln!("rur play: starting the place (its server, the player's join, its client)");
        let started = Instant::now();
        let profile = crate::luau_profile::begin();
        // (the server's request handler goes in before its scripts start: the launcher's --requests, then the teleports)
        let teleports = teleport::Teleports::new(options);
        let install: &engine::cli::ServerSetup = &|lua, server| teleports.install(lua, server);
        let mut host = engine::cli::Host::start_with(&args, Some(install)).map_err(anyhow::Error::msg)?;
        crate::luau_profile::install(&host.lua);
        let ready = host.mount(&args).map_err(anyhow::Error::msg)?;
        let repo = args.repo.as_ref().map(PathBuf::from).unwrap_or_else(engine::default_repo);
        let mut assets = AssetStore::new(repo.clone(), args.offline);
        let mut scene = SceneStore::default();
        scene.apply(&ready).map_err(anyhow::Error::msg)?;
        if let Some(diagnostics) = ready.get("diagnostics") {
            assets.request_fonts(diagnostics);
        }
        assets.begin_scene(&scene);
        let recorder = engine::record::Recorder::install(&host.engine, options.fps);
        recorder.stream();
        // ror's caches (its GUIs, pipelines, textures) beside rur's: the content store all builds share holds the assets
        if std::env::var_os("ROR_STATE_DIR").is_none() {
            ror::output::set_state_dir(engine::state_dir(&repo).join("ror"));
        }
        guis::install(&repo, gpu.clone());
        let ror_assets = ror::ror_assets::Assets::new(ror::output::asset_config(ror::output::state_dir(), args.offline));
        let renderer = ror::render::Renderer::new(gpu.clone(), ror_assets)?;
        let gui = GpuRenderer::new(Arc::new(gpu.device.clone()), Arc::new(gpu.queue.clone()))?;
        // (the ScreenGuis are rur's to draw: the live scene leaves them out)
        let mut live = ror::scene::live::Live::new().without_screen();
        live.set_aspect((width / height) as f32);
        let mut play = Play {
            host,
            recorder,
            frames: 0,
            world: Some(WorldDraw { live, renderer, kept: ror::render::ClipKept::live(), texture: None }),
            gui: Some(GuiDraw { assets, preparer: DrawPreparer::new(), renderer: gui, last: None }),
            world_thread: Worker::new("ror world")?,
            gui_thread: Worker::new("rur GUI")?,
            gpu,
            scene,
            presentation: ScrollPresentation::default(),
            pending: Vec::new(),
            viewport: [width, height],
            scale,
            quality: options.quality,
            times: FrameTimes::default(),
            detail: FrameDetail::default(),
            screen_clean: false,
            gui_kept: false,
            log: Vec::new(),
            server_time: None,
            replayed_server: None,
            evals: Vec::new(),
            history: flag::History::default(),
            options: options.clone(),
            reported: 0,
            recording: None,
            _profile: profile,
            halted: None,
            overruns: (0, 0),
            teleports,
            carried: Vec::new(),
        };
        play.presentation.update(&play.scene, None);
        play.sample()?;
        eprintln!("rur play: the place started in {:.1} s", started.elapsed().as_secs_f64());
        Ok(play)
    }

    /// The GPU device everything is drawn on.
    pub fn gpu(&self) -> &Arc<ror::render::gpu::Gpu> {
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
        self.follow_teleport(&mut reply)?;
        Ok(reply)
    }

    /// The engine's frame ([`Play::step`]), the GUI's scrolling as the frame before left it given in (`presentation`):
    /// its reply, not taken in yet ([`Play::take_reply`]).
    fn step_engine(&mut self, dt: f64, display: bool, presentation: Value) -> Result<Value> {
        let _scope = crate::microprofile::scope("ree");
        let events = std::mem::take(&mut self.pending);
        let server = self.server_step(dt, display);
        self.log.push(LoggedFrame { dt, display, server, events: events.clone(), evals: std::mem::take(&mut self.evals), drawn: false });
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

    /// Takes in the engine's reply to a frame of `dt` stepped in `spent` ms: the GUI's scene and its scrolling, the
    /// frame's times and what the reply says of it.
    fn take_reply(&mut self, reply: &mut Value, dt: f64, spent: f64) -> Result<()> {
        let started = Instant::now();
        let _scope = crate::microprofile::scope("ree");
        self.scene.apply_owned(reply).map_err(anyhow::Error::msg)?;
        self.presentation.update(&self.scene, reply.get("presentation"));
        self.times.ree = spent + ms(started);
        self.times.input = reply["timings"]["input"].as_f64().unwrap_or(0.0) * 1000.0;
        self.times.step = reply["timings"]["simulation"].as_f64().unwrap_or(0.0) * 1000.0;
        self.times.gui = (self.times.ree - self.times.input - self.times.step).max(0.0);
        self.detail = FrameDetail::from_reply(reply);
        self.screen_clean = reply.get("unchanged") == Some(&Value::Bool(true));
        if std::env::var_os("ROR_PROFILE").is_some() {
            let parts: Vec<String> = self.detail.step_parts.iter().take(10).map(|(name, ms)| format!("{name} {ms:.2}")).collect();
            let line = format!("profile: ree step {:.2} ms dt {:.4} frames {} gui {:.2}: {}", self.times.step, dt, reply["frames"], self.times.gui, parts.join(", "));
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
        eprintln!("rur play: teleporting to {} (place {})", teleport.place, teleport.place_id);
        let mut carried = std::mem::take(&mut self.carried);
        carried.extend(self.output());
        let mut next = Play::open(&options, self.gpu.clone()).with_context(|| format!("the teleport to {} (place {})", teleport.place, teleport.place_id))?;
        next.carried = carried;
        *self = next;
        Ok(())
    }

    /// [`Play::step_engine`] of a window's frame read as fields ([`engine::session::TypedFrame`]): the JSON reply only
    /// when the frame is not clean.
    fn step_typed(&mut self, dt: f64, presentation: Value) -> Result<Reply> {
        let _scope = crate::microprofile::scope("ree");
        let events = std::mem::take(&mut self.pending);
        let server = self.server_step(dt, true);
        self.log.push(LoggedFrame { dt, display: true, server, events, evals: std::mem::take(&mut self.evals), drawn: false });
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
        let _scope = crate::microprofile::scope("ree");
        self.presentation.update(&self.scene, typed.presentation.as_ref());
        self.times.ree = spent + ms(started);
        self.times.input = json_seconds(typed.input) * 1000.0;
        self.times.step = json_seconds(typed.simulation) * 1000.0;
        self.times.gui = (self.times.ree - self.times.input - self.times.step).max(0.0);
        self.detail = FrameDetail::from_typed(typed);
        self.screen_clean = true;
        if std::env::var_os("ROR_PROFILE").is_some() {
            let parts: Vec<String> = self.detail.step_parts.iter().take(10).map(|(name, ms)| format!("{name} {ms:.2}")).collect();
            let line = format!("profile: ree step {:.2} ms dt {:.4} frames {} gui {:.2}: {}", self.times.step, dt, typed.frames, self.times.gui, parts.join(", "));
            eprintln!("{line}");
        }
        self.watch_runaway();
        Ok(())
    }

    /// Closes the frame last stepped and drawn: `interval` is the whole frame in ms (a window's from this frame's start to
    /// the next's; headless, the step), and in a window the time its parts leave is the present's. Kept in the history.
    pub fn finish_frame(&mut self, interval: f64, window: bool) -> &flag::FrameRecord {
        if window {
            self.times.present = (interval - (self.times.ree + self.times.bridge + self.times.ror + self.times.rur)).max(0.0);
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
        let state = self.host.engine.state.borrow();
        let entries = &state.output.entries;
        let overran = entries.iter().skip(self.overruns.1).any(|entry| entry.message.contains(RUNAWAY));
        self.overruns = (if overran { self.overruns.0 + 1 } else { 0 }, entries.len());
        if self.overruns.0 >= RUNAWAY_FRAMES {
            self.halted = Some(format!(
                "the game's scripts ran away: {RUNAWAY_FRAMES} frames in a row ended with work still queued past the engine's budget (a chain of signals that never ends), so the engine steps no more and the frame stays as it is"
            ));
        }
    }

    /// The recorder's sample of the frame just stepped, handed to the live scene.
    fn sample(&mut self) -> Result<()> {
        match self.take_sample() {
            (Some(taken), spent) => self.push_sample(&taken, spent),
            (None, _) => Ok(()),
        }
    }

    /// The recorder's sample of the frame just stepped, taken ([`Play::push_sample`] hands it to the live scene), with
    /// the ms of its sample and of its take.
    fn take_sample(&mut self) -> (Option<engine::record::Streamed>, [f64; 2]) {
        let started = Instant::now();
        self.recorder.sample(&self.host.engine, self.frames);
        self.frames += 1;
        let sampled = ms(started);
        let taken = self.recorder.take();
        (taken, [sampled, ms(started) - sampled])
    }

    /// A sample taken ([`Play::take_sample`]) handed to the live scene.
    fn push_sample(&mut self, taken: &engine::record::Streamed, [sampled, took]: [f64; 2]) -> Result<()> {
        let started = Instant::now();
        let frame = ror::scene::live::LiveFrame { scene: taken.scene.as_deref(), parents: &taken.parents, refs: &taken.refs, playback: &taken.playback, camera: &taken.camera };
        self.world.as_mut().expect(BACK).live.push(frame)?;
        if std::env::var_os("ROR_PROFILE").is_some() {
            let pushed = ms(started);
            eprintln!("profile: bridge {:.3} ms: sample {sampled:.3}, take {took:.3}, push {pushed:.3}", sampled + took + pushed);
        }
        Ok(())
    }

    /// The world's view of this frame: the client's CurrentCamera, at the frame's device pixels; `texture`: kept on the GPU.
    fn view(&self, texture: bool) -> ror::render::ViewRequest {
        let [width, height] = self.pixels();
        ror::render::ViewRequest { width, height, camera: self.world.as_ref().expect(BACK).live.camera(), texture, quality: self.quality, ..Default::default() }
    }

    /// The frame last stepped is drawn (its log's).
    fn mark_drawn(&mut self) {
        if let Some(last) = self.log.last_mut() {
            last.drawn = true;
        }
    }

    /// Draws the frame last stepped on the GPU: the world (ror) and the GUI (rur), each a texture of the frame's device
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
        // presented before; after them under RUR_PLAY_JSON_REPLY=1)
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
            let pushed = taken.as_ref().map_or(Ok(()), |taken| self.push_sample(taken, sampling));
            self.times.bridge = sampling[0] + sampling[1] + ms(started);
            if !beside {
                self.take_typed(&mut reply, dt, spent)?;
            }
            pushed?;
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
    /// (what it gives back, with rur's frame).
    fn draw_beside<T>(&mut self, beside: impl FnOnce(&mut Play) -> T) -> (T, Result<crate::render::gpu::RenderedFrame>) {
        let started = Instant::now();
        self.mark_drawn();
        let view = self.view(true);
        // neither draw reads what the other writes (ror its world texture, rur its frame), and the window composites both
        // once both are drawn
        let mut world = self.world.take().expect(BACK);
        let world_drawn = self.world_thread.run(move || {
            let drawn = world.draw(view);
            (world, drawn)
        });
        let mut gui = self.gui.take().expect(BACK);
        let presented = present_gui(&mut gui.assets, &self.scene, &mut self.presentation, false);
        // (a GUI with nothing to draw anew shows its last frame: no draw on its thread)
        let gui_drawn = match gui.unchanged(&presented) {
            Some(frame) => {
                self.gui = Some(gui);
                Err(frame)
            }
            None => Ok(self.gui_thread.run(move || {
                let started = Instant::now();
                let _scope = crate::microprofile::scope("rur GUI");
                let frame = gui.draw(&presented);
                (gui, frame, ms(started))
            })),
        };
        let preparing = ms(started);
        let value = beside(self);
        let waiting = Instant::now();
        let (world, (drawn, live, draw)) = joined(&world_drawn);
        self.world = Some(world);
        self.times.ror = ms(waiting);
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
        self.times.rur = preparing + ms(waiting);
        (self.times.live, self.times.draw, self.times.gui_drawn) = (live, draw, gui_drawn);
        (value, drawn.and(frame))
    }

    /// The frame just drawn ([`Play::draw_beside`]) as the window shows it.
    fn drawn(&self, gui: Result<crate::render::gpu::RenderedFrame>) -> Result<Drawn<'_>> {
        let gui = gui?;
        let world = self.world.as_ref().expect(BACK).texture.as_ref().context("ror drew no world")?;
        Ok(Drawn { world, gui: gui.view, gui_generation: gui.generation })
    }

    /// The frame as the window shows it, read back: straight-alpha RGBA rows of its device pixels, the GUI over the world
    /// (its images and glyphs waited for).
    pub fn screenshot(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        let started = Instant::now();
        self.mark_drawn();
        let view = self.view(false);
        let world = self.world.as_mut().expect(BACK);
        let (mut images, _) = world.renderer.render_kept(world.live.frame()?, &[view], &world.kept)?;
        let world = images.pop().context("ror drew no image")?;
        self.times.ror = ms(started);
        let started = Instant::now();
        self.draw_gui(true)?;
        let renderer = &mut self.gui.as_mut().expect(BACK).renderer;
        renderer.wait_idle()?;
        let gui = renderer.readback_png_rgba()?;
        self.times.rur = ms(started);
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

    /// The GUI alone as rur draws it over the world, read back: straight-alpha RGBA rows of the frame's device pixels,
    /// transparent where it draws nothing (its images and glyphs waited for).
    pub fn gui_rgba(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        let frame = self.draw_gui(true)?;
        let renderer = &mut self.gui.as_mut().expect(BACK).renderer;
        renderer.wait_idle()?;
        Ok((frame.width, frame.height, renderer.readback_png_rgba()?))
    }

    /// The GUI's scene as rur's session exports it whole (`{"cmd":"scene"}`), for drawing it elsewhere.
    pub fn gui_scene(&mut self) -> Result<Value> {
        self.host.handle(&json!({"cmd": "scene"})).context("the session ended")
    }

    /// The world alone as ror draws it, read back (straight-alpha RGBA rows of the frame's device pixels).
    pub fn world_rgba(&mut self) -> Result<(u32, u32, Vec<u8>)> {
        self.mark_drawn();
        let view = self.view(false);
        let world = self.world.as_mut().expect(BACK);
        let (mut images, _) = world.renderer.render_kept(world.live.frame()?, &[view], &world.kept)?;
        let world = images.pop().context("ror drew no image")?;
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
    /// as `ree record` writes them). A streaming recorder's holds the run from its first frame: `from` is the moment
    /// `record start` was asked at (`ror video <out>/scene.rbxm --playback <out>/playback.json --camera-track
    /// <out>/camera.json --start <from>` draws it).
    pub fn record_stop(&mut self, out: &Path) -> Result<Value> {
        let from = self.recording.take().context("record stop without record start")?;
        let mut extra = Map::new();
        extra.insert("from".into(), json!(from));
        extra.insert("to".into(), json!(self.time()));
        let summary = self.recorder.write(&self.host.engine, out, extra).map_err(anyhow::Error::msg)?;
        Ok(json!({"out": out.to_string_lossy(), "from": from, "to": self.time(), "summary": summary}))
    }

    /// The output lines (print, warn, error) since the last call, each as `ree run` writes it (`kind`, `message`, `time`,
    /// `trace`, `side`), as a live session's `output` carries them.
    pub fn output(&mut self) -> Vec<Value> {
        let state = self.host.engine.state.borrow();
        let entries = &state.output.entries;
        let mut lines = std::mem::take(&mut self.carried);
        lines.extend(entries.iter().skip(self.reported).map(engine::output::Entry::json));
        self.reported = entries.len();
        lines
    }

    /// The GUI drawn into rur's frame texture (waiting for its images and glyphs when `settle`).
    fn draw_gui(&mut self, settle: bool) -> Result<crate::render::gpu::RenderedFrame> {
        let gui = self.gui.as_mut().expect(BACK);
        let presented = present_gui(&mut gui.assets, &self.scene, &mut self.presentation, settle);
        gui.draw(&presented)
    }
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
/// ([`Play::step_drawing`]): unless `RUR_PLAY_JSON_REPLY=1`, which builds every frame's JSON reply and takes it in after
/// the draws, as before.
fn reply_beside() -> bool {
    static BESIDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BESIDE.get_or_init(|| std::env::var("RUR_PLAY_JSON_REPLY").map_or(true, |value| value != "1"))
}

/// The GUI's scene as a frame shows it: its images and glyphs asked for (waited for when `settle`), its scrollers where
/// they are drawn.
fn present_gui(assets: &mut AssetStore, scene: &SceneStore, presentation: &mut ScrollPresentation, settle: bool) -> SceneStore {
    assets.request_missing(scene);
    if settle {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            assets.poll();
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
    /// The world: ror's texture (Rgba8Unorm holding sRGB values)
    pub world: &'a wgpu::Texture,
    /// The GUI: rur's frame
    pub gui: wgpu::TextureView,
    /// Changes when rur's frame texture is replaced
    pub gui_generation: u64,
}

/// [`Play::eval`] on one side's engine.
fn eval_on(lua: &mlua::Lua, engine: &Rc<Engine>, source: &str) -> Result<Value> {
    use mlua::prelude::*;
    let environment = engine.lua.borrow().shared.clone().context("the engine's script environment")?;
    let function = lua.load(source).set_name("=rur.play.eval").set_environment(environment).into_function().map_err(|error| anyhow!("{error}"))?;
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

/// `rur-native play [<place>] [options]` (docs/play.md): the window, or with `--headless` a session on stdin and stdout;
/// returns the exit code.
pub fn cli(argv: &[String]) -> i32 {
    let mut options = match Options::parse(argv) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("rur play: {error:#}");
            return 2;
        }
    };
    let result = if options.replay.is_some() {
        flag::replay(&options)
    } else if options.headless {
        options.session = true;
        stdio::run(&options)
    } else {
        window::run(options)
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("rur play: {error:#}");
            1
        }
    }
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::Options;

    fn parse(words: &[&str]) -> anyhow::Result<Options> {
        Options::parse(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>())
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
            assert!(error.contains("rur play sets"), "{error}");
        }
        assert!(parse(&["--quality", "30"]).is_err());
        assert!(parse(&["notes.txt"]).is_err());
    }

    #[test]
    fn startup_refuses_a_blank_place() {
        let error = super::validate_arguments(&[String::new()]).unwrap_err();
        assert!(error.starts_with("rur play: "), "{error}");
        assert!(super::validate_arguments(&["game.project.json".to_string(), "--device".to_string(), "touch".to_string()]).is_ok());
    }
}
