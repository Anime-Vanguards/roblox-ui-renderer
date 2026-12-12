//! Profiles: the profile key (F7) in a play window starts recording one and stops it, `--play-profile` starts one at
//! launch, and closing the window ends it. A profile is a folder of its own in `--play-profile-dir` (`<out>/profiles`),
//! named by its UTC start (`20261208-141502`), with `latest.txt` there naming the newest. It is written as it goes, so a
//! run that crashes or is killed leaves one that replays up to its last written frame (docs/play.md "Profiles").
//!
//! | File | |
//! |---|---|
//! | `play-profile.json` | the start (frame, time, why), the run's command line, options, working folder, build, engine settings, how it ended (none: cut short) |
//! | `segments.jsonl` | each place of the run (a teleport opens the next): its opening frames, its wall clock and zone, its random seed |
//! | `inputs.jsonl` | every frame from the run's first, each place's from its first: what [`replay`] steps again |
//! | `frames.jsonl` | every frame of the span: its time and split ([`super::FrameTimes`], [`super::FrameDetail`]), the wall clock since the start, the profiler's own time in it |
//! | `checkpoints.jsonl` | the state each second of the engine's clock: counts, heaps, the camera, a hash of the GUI's scene |
//! | `shots.jsonl`, `shots/` | the frame as shown, every 60 s, after a few of the worst frames and at the end |
//! | `pc.jsonl` | what the PC was doing ([`pc`]) |
//! | `output.jsonl`, `unemulated.json` | the output lines and the engine members the run used that r-interface doesn't emulate |
//! | `recording/` | with `R_INTERFACE_PROFILE_RECORDING=1`, the last place's recording (`r-object video`), at the end (about 2 MB a second) |
//! | `README.txt` | the commands to read and replay it |
//!
//! `r-interface profile report <dir>` summarises one, `r-interface profile replay <dir>` plays it again headless from the run's first frame
//! and checks every checkpoint and screenshot, `r-interface profile compare <a> <b>` sets two runs' times side by side.
//!
//! Switches: `R_INTERFACE_PROFILE=0` (no profiles: the key and `--play-profile` do nothing), `R_INTERFACE_PROFILE_PC=0` (no PC samples),
//! `R_INTERFACE_PROFILE_SHOTS=0` (no screenshots), `R_INTERFACE_PROFILE_SHOT_SECONDS` (60), `R_INTERFACE_PROFILE_RECORDING=1` (the recording too),
//! `R_INTERFACE_PROFILE_GPU=0` (no GPU samples).

pub mod pc;
mod replay;
mod report;

use std::{
    collections::VecDeque,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

pub use replay::cli as replay_cli;
pub use report::{compare_cli, is_play_profile, report_cli};

use super::{LoggedFrame, Play, flag};
use crate::scene::SceneStore;

/// The format's version (`play-profile.json` `version`)
const VERSION: u32 = 1;

/// The file that makes a folder a play profile
pub const MANIFEST: &str = "play-profile.json";

/// Whether profiles can be recorded at all (`R_INTERFACE_PROFILE=0`: no)
pub fn enabled() -> bool {
    switch("R_INTERFACE_PROFILE")
}

fn switch(name: &str) -> bool {
    std::env::var(name).as_deref() != Ok("0")
}

/// Seconds between a profile's screenshots (`R_INTERFACE_PROFILE_SHOT_SECONDS`, 60): each draws the frame again and reads it back,
/// 100-300 ms on a busy GPU, so they are few; a replay writes any frame's (`--frames`)
fn shot_seconds() -> f64 {
    std::env::var("R_INTERFACE_PROFILE_SHOT_SECONDS").ok().and_then(|text| text.trim().parse().ok()).filter(|seconds: &f64| *seconds > 0.0).unwrap_or(60.0)
}

/// A frame this much longer than the recent median (and at least [`HITCH_MS`]) is a hitch: the frame after it is
/// screenshot, at most once in [`HITCH_COOLDOWN`] and [`HITCH_SHOTS`] times a profile.
const HITCH_FACTOR: f64 = 4.0;
const HITCH_MS: f64 = 50.0;
const HITCH_COOLDOWN: Duration = Duration::from_secs(30);
const HITCH_SHOTS: u32 = 10;

/// How long a due screenshot waits for the GUI's images before it is dropped ([`deferred_shot`])
const SHOT_WAIT: Duration = Duration::from_secs(10);

/// What a frame does with a screenshot due for `waited` ([`Recorder::frame`])
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShotStep {
    /// The GUI's images are in: taken now, with nothing to wait for
    Take,
    /// Not yet: asked again next frame
    Wait,
    /// Still loading after [`SHOT_WAIT`]: dropped, its line in shots.jsonl says so
    Drop,
}

/// A due screenshot is taken in the first frame whose GUI images are all in, never by holding a frame until they are.
/// The screenshot's draw waits for every image the GUI shows (`present_gui` with `settle`, up to 120 s), so a shot after
/// a hitch, as the login rewards closed and the lobby asked for its images, held that frame until they had downloaded:
/// 30.1 s in a window's recording (frame 3797), the process idle in the frame's present. A shot taken once they are in
/// shows what a replay's settled shot of that frame shows.
fn deferred_shot(settled: bool, waited: Duration) -> ShotStep {
    if settled {
        ShotStep::Take
    } else if waited >= SHOT_WAIT {
        ShotStep::Drop
    } else {
        ShotStep::Wait
    }
}

/// The wall clock, zone and random seed a place's engines started with: what a replay gives them again.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Clock {
    /// The Unix milliseconds the client's wall clock (os.time, tick, DateTime) starts from: the hour it opened
    pub client_epoch_ms: f64,
    /// The server's (none without one)
    pub server_epoch_ms: Option<f64>,
    /// The zone's standard offset from UTC, and the smaller of January's and July's (os.date, DateTime's local time)
    pub zone_seconds: f64,
    pub zone_min_seconds: f64,
    /// math.random's seed (`R_ENGINE_RANDOM_SEED`)
    pub random_seed: f64,
}

/// A place of the run: the n-th (`seg`, 0 the one it started in), the frames its opening stepped (its fast boot), how
/// long it took to open, the clock it started with and the options it was opened with (a replay opens the first place
/// with its options, and checks each later one's against those its teleport gave).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Segment {
    pub seg: u32,
    pub place: Option<String>,
    pub boot_frames: usize,
    pub open_ms: f64,
    pub clock: Clock,
    pub options: Value,
    /// The clocks its opening read, the client's and the server's ([`super::clock_tape`]): a replay gives them back
    #[serde(skip_serializing_if = "super::clock_tape::is_empty")]
    pub open_clocks: super::clock_tape::Sides,
    /// The module files its opening prefetched: a replay prefetches the same ([`super::Options::prefetch`])
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefetch: Option<Vec<String>>,
}

/// A place the run left by a teleport: its input log and what it was ([`Play::follow`] keeps them, so a profile started
/// after a teleport still replays from the run's first frame).
#[derive(Clone, Debug, Default)]
pub struct Closed {
    pub segment: Segment,
    pub log: Vec<LoggedFrame>,
    pub unemulated: Vec<Value>,
}

/// One line of `inputs.jsonl`: a logged frame of the place `seg`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Input {
    pub seg: u32,
    #[serde(flatten)]
    pub frame: LoggedFrame,
}

impl Play {
    /// The clock this place's engines started with ([`Clock`]).
    pub fn clock(&self) -> Clock {
        let engine = &self.host.engine;
        let (client_epoch_ms, random_seed) = {
            let state = engine.state.borrow();
            (state.sched.epoch_millis, state.sched.random_seed)
        };
        Clock {
            client_epoch_ms,
            server_epoch_ms: engine.peer_server().map(|(_, server)| server.state.borrow().sched.epoch_millis),
            zone_seconds: crate::engine::scheduler::standard_offset_seconds(),
            zone_min_seconds: crate::engine::scheduler::standard_offset_min_seconds(),
            random_seed,
        }
    }

    /// This place as a profile's `segments.jsonl` names it.
    pub fn segment_info(&self) -> Segment {
        let place = self.options.engine.windows(2).rev().find(|pair| pair[0] == "--place").map(|pair| pair[1].clone());
        Segment { seg: self.segment, place, boot_frames: self.boot_frames, open_ms: self.open_ms, clock: self.clock(), options: flag::options_json(&self.options), open_clocks: self.open_clocks.clone(), prefetch: Some(self.prefetched.clone()) }
    }

    /// The places the run left by a teleport, the first first.
    pub fn earlier(&self) -> &[Closed] {
        &self.earlier
    }

    /// This place closing for a teleport ([`Play::follow`]): its log taken, the rest of it described.
    pub(super) fn close(&mut self) -> Closed {
        Closed { segment: self.segment_info(), unemulated: self.unemulated(), log: std::mem::take(&mut self.log) }
    }

    /// The engine members this place's client and server used that r-interface doesn't emulate (r-engine's `unemulated` list).
    pub fn unemulated(&self) -> Vec<Value> {
        let engine = &self.host.engine;
        let mut sides = vec![engine.state.borrow().output.unemulated()];
        if let Some((_, server)) = engine.peer_server() {
            sides.push(server.state.borrow().output.unemulated());
        }
        match crate::engine::output::unemulated(&sides) {
            Some(Value::Array(list)) => list,
            _ => Vec::new(),
        }
    }

    /// The state a checkpoint compares, after the frame last stepped: its place and number, the engine's time, the
    /// client's and the server's instances and Luau heaps, the output so far and the camera. The GUI's scene is hashed
    /// apart ([`scene_hash`]: on the writer's thread while recording).
    pub fn checkpoint(&self) -> Value {
        let gauges = self.gauges();
        let output = self.host.engine.state.borrow().output.entries.len();
        let camera = format!("{:?}", self.world.as_ref().map(|world| world.live.camera()));
        // (the Luau work each VM ran, at the collector's fixed prices: where it differs, the VMs ran other code, and their collectors
        // step elsewhere)
        // SAFETY: the counters are the VM's own, alive while its engine is
        let luau_work = |engine: &crate::engine::Engine| engine.state.borrow().sched.vm_counters.map(|counters| crate::engine::cost::collector_work(unsafe { &*counters }));
        let server_work = self.host.engine.peer_server().and_then(|(_, server)| luau_work(&server));
        json!({
            "seg": self.segment,
            "frame": self.frame(),
            "time": self.time(),
            "instances": gauges.client_instances,
            "heap": self.host.lua.used_memory() as u64,
            "serverInstances": gauges.server_instances,
            "serverHeap": gauges.server_heap,
            "luauWork": luau_work(&self.host.engine),
            "serverLuauWork": server_work,
            "output": output,
            "camera": format!("{:016x}", fnv(camera.as_bytes())),
        })
    }

    /// The GUI's scene as the frame last stepped left it.
    pub fn scene(&self) -> &SceneStore {
        &self.scene
    }
}

/// FNV-1a over bytes, 64-bit: a checkpoint's hashes (stable across builds and machines).
fn fnv(bytes: &[u8]) -> u64 {
    let mut hash = Fnv::default();
    hash.write_all(bytes).expect("hashing never fails");
    hash.0
}

struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
}

impl Write for Fnv {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A hash of the GUI's scene: its nodes in their order, its header, layers, fonts and images, as JSON.
pub fn scene_hash(scene: &SceneStore) -> String {
    let mut hash = Fnv::default();
    for node in scene.ordered_nodes() {
        let _ = serde_json::to_writer(&mut hash, node);
    }
    let _ = serde_json::to_writer(&mut hash, scene.header());
    let _ = serde_json::to_writer(&mut hash, scene.layers());
    let _ = serde_json::to_writer(&mut hash, scene.fonts());
    let _ = serde_json::to_writer(&mut hash, scene.images());
    format!("{:016x}", hash.0)
}

/// A checkpoint with its GUI hash: what a replay compares.
pub fn full_checkpoint(play: &Play) -> Value {
    let mut checkpoint = play.checkpoint();
    checkpoint["gui"] = json!(scene_hash(play.scene()));
    checkpoint
}

/// The first checkpoints whose GUI scene a profile keeps whole (`scenes/`): the opening's, where a replay that differs
/// usually differs first
const SCENES_KEPT: u64 = 2;

/// The GUI's scene as JSON, its nodes in their order (a profile's `scenes/`, a replay's scene where it first differs).
pub fn write_scene(file: &Path, scene: &SceneStore) {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let nodes: Vec<&Value> = scene.ordered_nodes().collect();
    let value = json!({"header": scene.header(), "layers": scene.layers(), "fonts": scene.fonts(), "images": scene.images(), "nodes": nodes});
    if let Err(error) = std::fs::write(file, value.to_string()) {
        eprintln!("r-interface play: the profile's scene {}: {error}", file.display());
    }
}

/// The files a profile streams into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stream {
    Segments,
    Inputs,
    Frames,
    Checkpoints,
    Shots,
    Pc,
    Output,
}

impl Stream {
    const ALL: [Stream; 7] = [Stream::Segments, Stream::Inputs, Stream::Frames, Stream::Checkpoints, Stream::Shots, Stream::Pc, Stream::Output];

    fn file(self) -> &'static str {
        match self {
            Stream::Segments => "segments.jsonl",
            Stream::Inputs => "inputs.jsonl",
            Stream::Frames => "frames.jsonl",
            Stream::Checkpoints => "checkpoints.jsonl",
            Stream::Shots => "shots.jsonl",
            Stream::Pc => "pc.jsonl",
            Stream::Output => "output.jsonl",
        }
    }
}

pub(super) type ReadShot = Box<dyn FnOnce() -> Result<(u32, u32, Vec<u8>)> + Send>;

enum Message {
    Line(Stream, String),
    /// A checkpoint whose GUI hash the writer adds; with a file, the GUI's scene written there too (the first
    /// [`SCENES_KEPT`] checkpoints', which a replay that differs there compares node by node)
    Checkpoint(Value, SceneStore, Option<PathBuf>),
    Shot(PathBuf, ReadShot, Value),
    Finish,
}

/// The writer's thread: each line appended to its file, the files flushed twice a second (what a killed run leaves).
fn write_loop(dir: PathBuf, messages: Receiver<Message>) -> u32 {
    let mut shots = 0;
    let mut files: Vec<Option<BufWriter<File>>> =
        Stream::ALL.iter().map(|stream| std::fs::OpenOptions::new().create(true).append(true).open(dir.join(stream.file())).ok().map(|file| BufWriter::with_capacity(1 << 16, file))).collect();
    let index = |stream: Stream| Stream::ALL.iter().position(|each| *each == stream).expect("every stream is listed");
    let mut flushed = Instant::now();
    loop {
        let message = messages.recv_timeout(Duration::from_millis(250));
        let line = |files: &mut Vec<Option<BufWriter<File>>>, stream: Stream, text: &str| {
            if let Some(file) = &mut files[index(stream)] {
                let _ = writeln!(file, "{text}");
            }
        };
        match message {
            Ok(Message::Line(stream, text)) => line(&mut files, stream, &text),
            Ok(Message::Checkpoint(mut checkpoint, scene, file)) => {
                checkpoint["gui"] = json!(scene_hash(&scene));
                if let Some(file) = file {
                    write_scene(&file, &scene);
                }
                line(&mut files, Stream::Checkpoints, &checkpoint.to_string());
            }
            Ok(Message::Shot(file, read, mut entry)) => {
                match read().and_then(|(width, height, rgba)| crate::story_render::write_png(&file, &rgba, width, height)) {
                    Ok(()) => shots += 1,
                    Err(error) => {
                        eprintln!("r-interface play: the profile's screenshot {}: {error:#}", file.display());
                        entry.as_object_mut().expect("shot entry").remove("file");
                        entry["dropped"] = json!(format!("{error:#}"));
                    }
                }
                line(&mut files, Stream::Shots, &entry.to_string());
            }
            Ok(Message::Finish) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if flushed.elapsed() >= Duration::from_millis(500) {
            for file in files.iter_mut().flatten() {
                let _ = file.flush();
            }
            flushed = Instant::now();
        }
    }
    for file in files.iter_mut().flatten() {
        let _ = file.flush();
    }
    shots
}

/// A profile being recorded in a window ([`super::window`]).
pub struct Recorder {
    dir: PathBuf,
    send: Sender<Message>,
    writer: Option<JoinHandle<u32>>,
    started: Instant,
    manifest: Value,
    pc: Option<pc::Sampler>,
    /// The place being written and how much of its log is
    segment: u32,
    sent: usize,
    frames: u64,
    checkpoints: u64,
    last_checkpoint: Option<(u32, usize)>,
    next_checkpoint: f64,
    hitch_shots: u32,
    last_shot: Instant,
    /// A screenshot due but not taken yet, why and since when ([`deferred_shot`]; `R_INTERFACE_PROFILE_SHOT_DEFER=0`: taken in
    /// the frame it falls due, waiting for the GUI's images there, as before)
    due_shot: Option<(&'static str, Instant)>,
    last_hitch: Option<Instant>,
    shot_seconds: f64,
    recent: VecDeque<f64>,
    /// The profiler's own time at the last frame's start, charged to that frame's record
    profiler_ms: f64,
    finished: bool,
}

/// Engine settings a replay needs as the run had them: every `R_INTERFACE_*`, `R_ENGINE_*` and `R_OBJECT_*` variable but the profile's own
/// and any that names a secret.
fn engine_env() -> Map<String, Value> {
    let mut env: Vec<(String, String)> = std::env::vars().filter(|(name, _)| engine_var(name)).collect();
    env.sort();
    env.into_iter().map(|(name, value)| (name, Value::String(value))).collect()
}

/// Whether a profile keeps an environment variable as an engine setting ([`engine_env`]), and a replay sets it.
fn engine_var(name: &str) -> bool {
    ["R_INTERFACE_", "R_ENGINE_", "R_OBJECT_"].iter().any(|prefix| name.starts_with(prefix))
        && !name.starts_with("R_INTERFACE_PROFILE")
        && !["KEY", "TOKEN", "SECRET", "PASSWORD", "COOKIE"].iter().any(|word| name.contains(word))
}

/// What identifies the place's files (the project, the snapshot, the boot pack): size and modification time of each
/// file named after those options, a folder's git commit, so a replay can tell it plays other files.
pub fn inputs_identity(engine: &[String]) -> Value {
    let mut files = Map::new();
    for pair in engine.windows(2) {
        if !["--rojo", "--project", "--snapshot", "--boot-pack", "--repo"].contains(&pair[0].as_str()) {
            continue;
        }
        let path = Path::new(&pair[1]);
        let identity = if path.is_dir() {
            std::fs::read_to_string(path.join(".git").join("HEAD")).ok().map(|head| json!({"git": head.trim()})).unwrap_or(json!({"dir": true}))
        } else if let Ok(meta) = std::fs::metadata(path) {
            let modified = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|since| since.as_secs());
            json!({"bytes": meta.len(), "modified": modified})
        } else {
            json!({"missing": true})
        };
        files.insert(pair[1].clone(), identity);
    }
    Value::Object(files)
}

/// The run's `r-interface play` command line (what follows `play`).
fn play_args() -> Vec<String> {
    let args: Vec<String> = std::env::args().collect();
    match args.iter().position(|arg| arg == "play") {
        Some(at) => args[at + 1..].to_vec(),
        None => args.into_iter().skip(1).collect(),
    }
}

fn round2(value: f64) -> f64 {
    if value.is_finite() { (value * 100.0).round() / 100.0 } else { 0.0 }
}

/// A frame's record as `frames.jsonl` keeps it: ms rounded to 0.01, its largest step parts, `w` the wall clock since the
/// profile's start (s), `prof` the profiler's own ms in it.
pub fn frame_line(seg: u32, record: &flag::FrameRecord, wall: f64, profiler_ms: f64) -> Value {
    let times = &record.times;
    let detail = &record.detail;
    json!({
        "seg": seg,
        "frame": record.frame,
        "time": (record.time * 1e4).round() / 1e4,
        "w": (wall * 1e3).round() / 1e3,
        "ms": round2(record.interval),
        "r-engine": round2(times.r_engine),
        "input": round2(times.input),
        "step": round2(times.step),
        "gui": round2(times.gui),
        "bridge": round2(times.bridge),
        "r-object": round2(times.r_object),
        "live": round2(times.live),
        "draw": round2(times.draw),
        "r-interface": round2(times.r_interface),
        "guiDrawn": round2(times.gui_drawn),
        "present": round2(times.present),
        "prof": round2(profiler_ms),
        "parts": detail.step_parts.iter().take(5).map(|(name, ms)| json!([name, round2(*ms)])).collect::<Vec<_>>(),
        "jobs": detail.deferred_jobs,
        "instances": detail.instances,
        "heap": detail.luau_heap,
        "processBytes": detail.process_bytes,
    })
}

const README: &str = "A profile of an `r-interface play` run: every frame of the span with its times, what the PC was doing, the
output, checkpoints of the state each second and screenshots, and the input log from the run's first frame, which
replays it exactly.

  r-interface profile report <this folder>                 a short summary: frame times by stage, the worst frames, errors
  r-interface profile replay <this folder>                 replay it headless from the run's first frame; checks every
                                                   checkpoint and screenshot, names the first frame that differs
  r-interface profile replay <this folder> --frames 1200,3400 --out <dir>    also writes those frames as PNGs
  r-interface profile replay <this folder> --time --out <dir>                times each replayed frame (an A/B's arm)
  r-interface profile replay <this folder> --exe <other r-interface.exe> --time --out <dir>   the same with another build
  r-interface profile compare <a> <b>                      two runs' frame times by stage (a profile or a replay's --out)

Files: play-profile.json (start, end, command line, build), segments.jsonl (each place), inputs.jsonl (the input log),
frames.jsonl (every frame's split), checkpoints.jsonl, shots.jsonl + shots/, pc.jsonl, output.jsonl, unemulated.json,
recording/ (the last place's, for r-object video). No end in play-profile.json: the run was cut short; it replays to its last
written frame.
";

impl Recorder {
    /// Starts a profile of `play` in a new folder of `root` (`why`: `key` or `launch`): the input log from the run's first
    /// frame, each place's, and the output so far written at once; the rest as the frames go.
    pub fn start(play: &mut Play, root: &Path, pc_status: Option<PathBuf>, why: &str) -> Result<Recorder> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        std::fs::create_dir_all(root).with_context(|| format!("making {}", root.display()))?;
        let root = std::path::absolute(root)?;
        let stamp = flag::utc_stamp(now.as_secs());
        let mut dir = root.join(&stamp);
        let mut suffix = 2;
        while dir.exists() {
            dir = root.join(format!("{stamp}-{suffix}"));
            suffix += 1;
        }
        std::fs::create_dir_all(dir.join("shots")).with_context(|| format!("making {}", dir.display()))?;
        std::fs::write(dir.join("README.txt"), README)?;
        let options = play.options();
        let manifest = json!({
            "version": VERSION,
            "started": stamp,
            "startedUnix": now.as_secs_f64(),
            "why": why,
            "start": {"seg": play.segment, "frame": play.frame(), "time": play.time()},
            "args": play_args(),
            "options": flag::options_json(options),
            "cwd": std::env::current_dir().ok().map(|dir| dir.to_string_lossy().into_owned()),
            "build": flag::build_info(),
            "env": engine_env(),
            "files": inputs_identity(&options.engine),
            "window": {
                "pipelined": std::env::var("R_INTERFACE_PLAY_PIPELINE").as_deref() != Ok("0"),
                "viewport": play.viewport(),
                "pixels": play.pixels(),
                "scale": play.scale(),
            },
            "ended": null,
        });
        std::fs::write(dir.join(MANIFEST), serde_json::to_string_pretty(&manifest)?)?;
        let (send, messages) = channel();
        let writer_dir = dir.clone();
        let writer = std::thread::Builder::new().name("r-interface-profile-writer".into()).spawn(move || write_loop(writer_dir, messages))?;
        let started = Instant::now();
        let pc = if switch("R_INTERFACE_PROFILE_PC") {
            let sender = std::sync::Mutex::new(send.clone());
            pc::Sampler::start(
                move |sample| {
                    if let Ok(sender) = sender.lock() {
                        let _ = sender.send(Message::Line(Stream::Pc, sample.to_string()));
                    }
                },
                pc_status,
                started,
                Some(play.gpu().clone()),
            )
        } else {
            None
        };
        let mut recorder = Recorder {
            dir: dir.clone(),
            send,
            writer: Some(writer),
            started,
            manifest,
            pc,
            segment: 0,
            sent: 0,
            frames: 0,
            checkpoints: 0,
            last_checkpoint: None,
            next_checkpoint: 0.0,
            hitch_shots: 0,
            last_shot: Instant::now(),
            due_shot: None,
            last_hitch: None,
            shot_seconds: shot_seconds(),
            recent: VecDeque::new(),
            profiler_ms: 0.0,
            finished: false,
        };
        // the places the run left, then this one: their logs from their first frames
        for closed in play.earlier() {
            recorder.line(Stream::Segments, &closed.segment)?;
            for frame in &closed.log {
                recorder.line(Stream::Inputs, &Input { seg: closed.segment.seg, frame: frame.clone() })?;
            }
        }
        recorder.segment = play.segment;
        recorder.line(Stream::Segments, &play.segment_info())?;
        recorder.catch_up(play);
        {
            let state = play.host.engine.state.borrow();
            for entry in state.output.entries.iter().take(play.reported) {
                let mut line = entry.json();
                line["seg"] = json!(play.segment);
                let _ = recorder.send.send(Message::Line(Stream::Output, line.to_string()));
            }
        }
        recorder.checkpoint(play);
        let _ = std::fs::write(root.join("latest.txt"), format!("{}\n", dir.display()));
        eprintln!("r-interface play: recording a profile into {}", dir.display());
        Ok(recorder)
    }

    /// The profile's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// How long it has recorded.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn line(&self, stream: Stream, value: &impl serde::Serialize) -> Result<()> {
        let text = serde_json::to_string(value)?;
        let _ = self.send.send(Message::Line(stream, text));
        Ok(())
    }

    /// The frames of the log not written yet: the rest of a place the run left since, then the place it is in.
    fn catch_up(&mut self, play: &Play) {
        while self.segment < play.segment {
            if let Some(closed) = play.earlier().get(self.segment as usize) {
                for frame in closed.log.iter().skip(self.sent) {
                    let _ = self.line(Stream::Inputs, &Input { seg: self.segment, frame: frame.clone() });
                }
            }
            self.segment += 1;
            self.sent = 0;
            let info = play.earlier().get(self.segment as usize).map(|closed| closed.segment.clone()).unwrap_or_else(|| play.segment_info());
            let _ = self.line(Stream::Segments, &info);
            self.next_checkpoint = 0.0;
        }
        for frame in play.log().iter().skip(self.sent) {
            let _ = self.line(Stream::Inputs, &Input { seg: self.segment, frame: frame.clone() });
        }
        self.sent = play.log().len();
    }

    /// A checkpoint of the frame last stepped, unless it has one.
    fn checkpoint(&mut self, play: &Play) {
        let key = (play.segment, play.frame());
        if self.last_checkpoint == Some(key) {
            return;
        }
        self.last_checkpoint = Some(key);
        self.checkpoints += 1;
        self.next_checkpoint = play.time().floor() + 1.0;
        let scene = (self.checkpoints <= SCENES_KEPT).then(|| self.dir.join("scenes").join(format!("s{}-f{}.json", play.segment, play.frame())));
        let _ = self.send.send(Message::Checkpoint(play.checkpoint(), play.scene().clone(), scene));
    }

    /// The frame as shown, into `shots/`, named in `shots.jsonl` with why it was taken and what it cost.
    fn shot(&mut self, play: &mut Play, why: &str) {
        if !switch("R_INTERFACE_PROFILE_SHOTS") {
            return;
        }
        let started = Instant::now();
        let times = play.times;
        let taken = if switch("R_INTERFACE_PROFILE_ASYNC_SHOTS") {
            play.begin_screenshot()
        } else {
            play.screenshot().map(|pixels| Box::new(move || Ok(pixels)) as ReadShot)
        };
        play.times = times;
        match taken {
            Ok(read) => {
                let name = format!("s{}-f{}.png", play.segment, play.frame());
                let line = json!({"seg": play.segment, "frame": play.frame(), "time": play.time(), "file": format!("shots/{name}"), "why": why, "ms": round2(started.elapsed().as_secs_f64() * 1000.0), "w": round2(self.started.elapsed().as_secs_f64())});
                let _ = self.send.send(Message::Shot(self.dir.join("shots").join(&name), read, line));
                self.last_shot = Instant::now();
            }
            Err(error) => eprintln!("r-interface play: the profile's screenshot: {error:#}"),
        }
    }

    /// The frame `record` just closed (the window's last, its state the play's now): its record, the log since, a
    /// checkpoint each second of the engine's clock, a screenshot every [`shot_seconds`] and after a hitch.
    pub fn frame(&mut self, play: &mut Play, record: &flag::FrameRecord) {
        let started = Instant::now();
        self.catch_up(play);
        let line = frame_line(self.segment, record, self.started.elapsed().as_secs_f64(), self.profiler_ms);
        let _ = self.send.send(Message::Line(Stream::Frames, line.to_string()));
        self.frames += 1;
        let net = record.interval - self.profiler_ms;
        let median = {
            let mut recent: Vec<f64> = self.recent.iter().copied().collect();
            recent.sort_by(f64::total_cmp);
            recent.get(recent.len() / 2).copied().unwrap_or(net)
        };
        self.recent.push_back(net);
        if self.recent.len() > 120 {
            self.recent.pop_front();
        }
        if play.time() >= self.next_checkpoint {
            self.checkpoint(play);
        }
        let hitch = net >= HITCH_MS.max(HITCH_FACTOR * median) && self.hitch_shots < HITCH_SHOTS && self.last_hitch.is_none_or(|at| at.elapsed() >= HITCH_COOLDOWN);
        let due = if hitch {
            self.hitch_shots += 1;
            self.last_hitch = Some(Instant::now());
            Some("hitch")
        } else if self.last_shot.elapsed().as_secs_f64() >= self.shot_seconds && self.due_shot.is_none() {
            Some("every")
        } else {
            None
        };
        if let Some(why) = due {
            self.checkpoint(play);
            if switch("R_INTERFACE_PROFILE_SHOT_DEFER") {
                self.due_shot.get_or_insert((why, Instant::now()));
            } else {
                self.shot(play, why);
            }
        }
        if let Some((why, since)) = self.due_shot {
            match deferred_shot(play.gui_images_settled(), since.elapsed()) {
                ShotStep::Take => {
                    self.due_shot = None;
                    self.shot(play, why);
                }
                ShotStep::Wait => {}
                ShotStep::Drop => {
                    self.due_shot = None;
                    self.last_shot = Instant::now();
                    let line = json!({"seg": play.segment, "frame": play.frame(), "time": play.time(), "why": why, "dropped": "the GUI's images were still loading", "w": round2(self.started.elapsed().as_secs_f64())});
                    let _ = self.send.send(Message::Line(Stream::Shots, line.to_string()));
                }
            }
        }
        self.profiler_ms = started.elapsed().as_secs_f64() * 1000.0;
    }

    /// Output lines the window took from the place (`seg`).
    pub fn output(&mut self, seg: u32, line: &Value) {
        let mut line = line.clone();
        line["seg"] = json!(seg);
        let _ = self.send.send(Message::Line(Stream::Output, line.to_string()));
    }

    /// Ends the profile (`ended`: `key`, `closed`): the rest of the log, a last checkpoint and screenshot, the unemulated
    /// members, the recording, and `play-profile.json`'s end. Returns its folder.
    pub fn finish(mut self, play: &mut Play, ended: &str) -> Result<PathBuf> {
        self.catch_up(play);
        self.checkpoint(play);
        self.shot(play, "end");
        let mut unemulated: Vec<Value> = Vec::new();
        for closed in play.earlier().iter().skip(self.manifest["start"]["seg"].as_u64().unwrap_or(0) as usize) {
            unemulated.extend(closed.unemulated.iter().map(|entry| with_seg(entry, closed.segment.seg)));
        }
        unemulated.extend(play.unemulated().iter().map(|entry| with_seg(entry, play.segment)));
        std::fs::write(self.dir.join("unemulated.json"), serde_json::to_string_pretty(&unemulated)?)?;
        if std::env::var("R_INTERFACE_PROFILE_RECORDING").as_deref() == Ok("1") {
            let mut extra = Map::new();
            extra.insert("seg".into(), json!(play.segment));
            if let Err(error) = play.recorder.write(&play.host.engine, &self.dir.join("recording"), extra) {
                eprintln!("r-interface play: the profile's recording: {error}");
            }
        }
        if let Some(pc) = self.pc.take() {
            pc.stop();
        }
        self.finished = true;
        let _ = self.send.send(Message::Finish);
        let shots = self.writer.take().and_then(|writer| writer.join().ok()).context("profile writer stopped")?;
        self.manifest["ended"] = json!(ended);
        self.manifest["end"] = json!({"seg": play.segment, "frame": play.frame(), "time": play.time(), "seconds": self.started.elapsed().as_secs_f64()});
        self.manifest["frames"] = json!(self.frames);
        self.manifest["checkpoints"] = json!(self.checkpoints);
        self.manifest["shots"] = json!(shots);
        self.manifest["bytes"] = json!(folder_bytes(&self.dir));
        std::fs::write(self.dir.join(MANIFEST), serde_json::to_string_pretty(&self.manifest)?)?;
        eprintln!("r-interface play: the profile is saved in {}", self.dir.display());
        Ok(self.dir.clone())
    }
}

fn with_seg(entry: &Value, seg: u32) -> Value {
    let mut entry = entry.clone();
    entry["seg"] = json!(seg);
    entry
}

/// The bytes of a folder's files, its subfolders' too.
pub fn folder_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => folder_bytes(&entry.path()),
            _ => entry.metadata().map(|meta| meta.len()).unwrap_or(0),
        })
        .sum()
}

impl Drop for Recorder {
    /// A profile dropped without [`Recorder::finish`] (the window's thread panicked) keeps what it wrote: its end stays
    /// unwritten, as a killed run's.
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if let Some(pc) = self.pc.take() {
            pc.stop();
        }
        let _ = self.send.send(Message::Finish);
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// Reads a JSONL file: every whole line that parses (a killed run's last line may be cut).
pub fn read_lines<T: serde::de::DeserializeOwned>(file: &Path) -> Vec<T> {
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    text.lines().filter(|line| !line.trim().is_empty()).filter_map(|line| serde_json::from_str(line).ok()).collect()
}

#[cfg(test)]
mod tests {

    /// A due screenshot is taken in the first frame whose GUI images are in, never by holding a frame for them: it
    /// waits while they load and is dropped after SHOT_WAIT (the login rewards' close held a recording's frame 30.1 s)
    #[test]
    fn a_due_screenshot_waits_for_the_guis_images_without_holding_a_frame() {
        use std::time::Duration;
        assert_eq!(deferred_shot(true, Duration::ZERO), ShotStep::Take);
        assert_eq!(deferred_shot(false, Duration::ZERO), ShotStep::Wait);
        assert_eq!(deferred_shot(false, SHOT_WAIT - Duration::from_millis(1)), ShotStep::Wait);
        assert_eq!(deferred_shot(true, SHOT_WAIT * 2), ShotStep::Take);
        assert_eq!(deferred_shot(false, SHOT_WAIT), ShotStep::Drop);
    }
    use super::*;

    #[test]
    fn the_writer_appends_each_stream_and_flushes_on_finish() {
        let dir = std::env::temp_dir().join(format!("r-interface-profile-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (send, messages) = channel();
        let writer_dir = dir.clone();
        let writer = std::thread::spawn(move || write_loop(writer_dir, messages));
        send.send(Message::Line(Stream::Inputs, r#"{"seg":0,"dt":0.016}"#.into())).unwrap();
        send.send(Message::Line(Stream::Inputs, r#"{"seg":0,"dt":0.017}"#.into())).unwrap();
        send.send(Message::Checkpoint(json!({"frame": 3}), SceneStore::default(), None)).unwrap();
        let drawing = std::thread::current().id();
        let read = Box::new(move || {
            assert_ne!(drawing, std::thread::current().id());
            Ok((1, 1, vec![120, 45, 80, 255]))
        });
        send.send(Message::Shot(dir.join("frame.png"), read, json!({"file": "frame.png"}))).unwrap();
        let failed = Box::new(|| Err(anyhow::anyhow!("cancelled readback")));
        send.send(Message::Shot(dir.join("failed.png"), failed, json!({"file": "failed.png"}))).unwrap();
        send.send(Message::Finish).unwrap();
        assert_eq!(writer.join().unwrap(), 1);
        assert!(dir.join("frame.png").is_file());
        let shots: Vec<Value> = read_lines(&dir.join("shots.jsonl"));
        assert_eq!(shots[0]["file"], "frame.png");
        assert!(shots[1].get("file").is_none());
        assert_eq!(shots[1]["dropped"], "cancelled readback");
        let inputs: Vec<Input> = read_lines(&dir.join("inputs.jsonl"));
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[1].frame.dt, 0.017);
        let checkpoints: Vec<Value> = read_lines(&dir.join("checkpoints.jsonl"));
        assert_eq!(checkpoints[0]["gui"], json!(scene_hash(&SceneStore::default())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cut_line_is_left_out() {
        let file = std::env::temp_dir().join(format!("r-interface-profile-cut-{}.jsonl", std::process::id()));
        std::fs::write(&file, "{\"seg\":0,\"dt\":0.016}\n{\"seg\":0,\"dt\":0.0").unwrap();
        let inputs: Vec<Input> = read_lines(&file);
        assert_eq!(inputs.len(), 1);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn an_input_line_is_a_logged_frame_with_its_place() {
        let input = Input { seg: 2, frame: LoggedFrame { dt: 0.25, display: true, server: Some(0.0), events: vec![json!({"type": "key"})], evals: Vec::new(), drawn: true, clocks: [vec![4_607_182_418_800_017_408], vec![]] } };
        let text = serde_json::to_string(&input).unwrap();
        assert_eq!(text, r#"{"seg":2,"dt":0.25,"display":true,"server":0.0,"events":[{"type":"key"}],"drawn":true,"clocks":[[4607182418800017408],[]]}"#);
        assert_eq!(serde_json::from_str::<Input>(&text).unwrap(), input);
    }

    #[test]
    fn the_scene_hash_follows_the_scene() {
        let mut scene = SceneStore::default();
        let empty = scene_hash(&scene);
        assert_eq!(empty, scene_hash(&SceneStore::default()));
        let mut reply = json!({"type": "frame", "delta": {"nodes": [{"id": 1, "kind": "frame"}]}});
        scene.apply_owned(&mut reply).unwrap();
        assert_eq!(scene.node_count(), 1);
        assert_ne!(scene_hash(&scene), empty, "{:?}", scene.node_count());
    }

    #[test]
    fn a_frame_line_rounds_its_times() {
        let record = flag::FrameRecord { frame: 7, time: 1.234_567_89, interval: 16.666_666, ..Default::default() };
        let line = frame_line(1, &record, 2.000_4, 0.5);
        assert_eq!(line["ms"], json!(16.67));
        assert_eq!(line["time"], json!(1.2346));
        assert_eq!(line["seg"], json!(1));
        assert_eq!(line["prof"], json!(0.5));
    }

    #[test]
    fn the_engine_env_leaves_out_the_profiles_own_and_secrets() {
        // SAFETY: the test's own variables, read back on this thread
        unsafe {
            std::env::set_var("R_INTERFACE_PROFILE_TEST_SWITCH", "0");
            std::env::set_var("R_INTERFACE_TEST_TOKEN", "x");
            std::env::set_var("R_ENGINE_TEST_SETTING", "1");
        }
        let env = engine_env();
        assert!(!env.contains_key("R_INTERFACE_PROFILE_TEST_SWITCH"));
        assert!(!env.contains_key("R_INTERFACE_TEST_TOKEN"));
        assert_eq!(env["R_ENGINE_TEST_SETTING"], "1");
    }
}
