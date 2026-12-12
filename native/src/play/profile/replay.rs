//! `r-interface profile replay <profile>`: the run played again, headless, from its first frame through the profile's last, as
//! it was played: the first place opened with its options, from its folder, with the run's engine settings and each
//! place's wall clock (`R_INTERFACE_EPOCH`), then every logged frame's Luau, input, server step and draw, teleports followed as
//! the run followed them. Every checkpoint the profile wrote is compared field by field, and every screenshot pixel by
//! pixel; the first frame that differs is named. `--frames` writes chosen frames as PNGs, `--time` times each frame of
//! the profile's span into `frames.jsonl` (an A/B's arm, for `r-interface profile compare`), `--exe` replays with another build.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::{Input, MANIFEST, Segment, VERSION, frame_line, full_checkpoint, read_lines};
use crate::play::{Options, Play, clock_tape, flag};

const USAGE: &str = "usage: r-interface profile replay <profile> [--out <dir>] [--frames <[place:]frame>,...] [--to <[place:]frame>] [--time] [--exe <r-interface.exe>]
  a frame is a place's (0 the first, a teleport the next) and its number there; a bare number is in the place the profile started in";

/// A replay draws into textures without acquiring the window's next surface
/// image. Bound the work on its shared queue before sampling the next input.
/// Neither the renderer nor the simulation holds a lock here.
struct ReplayQueue {
    limit: usize,
    pending: std::collections::VecDeque<std::sync::mpsc::Receiver<()>>,
}

impl ReplayQueue {
    fn new() -> Self {
        let limit = match std::env::var("R_INTERFACE_REPLAY_QUEUE").as_deref() {
            Ok("0") => 0,
            Ok("3") => 3,
            _ => 2,
        };
        Self { limit, pending: Default::default() }
    }

    fn submitted(&mut self, queue: &wgpu::Queue) {
        if self.limit != 0 {
            self.track(|done| {
                queue.on_submitted_work_done(move || {
                    let _ = done.send(());
                });
            });
        }
    }

    fn track(&mut self, register: impl FnOnce(std::sync::mpsc::Sender<()>)) {
        let (done, ready) = std::sync::mpsc::channel();
        register(done);
        self.pending.push_back(ready);
    }

    fn wait(&mut self, play: &Play, drain: bool) -> Result<()> {
        self.wait_until(drain, std::time::Duration::from_secs(10), || {
            play.gpu().poll(wgpu::PollType::Poll)?;
            Ok(())
        })
    }

    fn wait_until(&mut self, drain: bool, timeout: std::time::Duration, mut poll: impl FnMut() -> Result<()>) -> Result<()> {
        use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
        use std::time::Duration;

        while !self.pending.is_empty() && (drain || self.pending.len() >= self.limit) {
            let frame = self.pending.pop_front().unwrap();
            match frame.try_recv() {
                Ok(()) => continue,
                Err(TryRecvError::Disconnected) => bail!("GPU dropped the replay frame callback"),
                Err(TryRecvError::Empty) => {}
            }
            // The world normally polls independently. A GUI-only or empty
            // frame may have no further submissions to run its callback.
            let started = Instant::now();
            loop {
                poll()?;
                match frame.recv_timeout(Duration::from_millis(1)) {
                    Ok(()) => break,
                    Err(RecvTimeoutError::Disconnected) => bail!("GPU dropped the replay frame callback"),
                    Err(RecvTimeoutError::Timeout) if started.elapsed() >= timeout => bail!("GPU did not finish a replay frame within {timeout:?}"),
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
        Ok(())
    }
}


/// A frame of the run: its place (`seg`) and its number there ([`Play::frame`]).
pub type At = (u32, usize);

#[derive(Debug, Default, PartialEq)]
struct Args {
    profile: PathBuf,
    out: Option<PathBuf>,
    frames: Vec<String>,
    to: Option<String>,
    time: bool,
    exe: Option<PathBuf>,
}

fn parse(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut profile = None;
    let mut index = 0;
    while index < argv.len() {
        let arg = argv[index].as_str();
        let mut value = || {
            index += 1;
            argv.get(index).cloned().ok_or_else(|| format!("{arg} needs a value"))
        };
        match arg {
            "--out" => args.out = Some(PathBuf::from(value()?)),
            "--frames" => args.frames.extend(value()?.split(',').map(|frame| frame.trim().to_string()).filter(|frame| !frame.is_empty())),
            "--to" => args.to = Some(value()?),
            "--exe" => args.exe = Some(PathBuf::from(value()?)),
            "--time" => args.time = true,
            _ if arg.starts_with("--") => return Err(format!("unknown option {arg}")),
            _ if profile.is_none() => profile = Some(PathBuf::from(arg)),
            _ => return Err(format!("one profile at a time ({arg})")),
        }
        index += 1;
    }
    args.profile = profile.ok_or("which profile?")?;
    Ok(args)
}

/// A frame as `--frames` and `--to` name it: `place:frame`, or `frame` in the place `seg`.
pub fn parse_at(text: &str, seg: u32) -> Result<At> {
    let parsed = match text.split_once(':') {
        Some((place, frame)) => place.trim().parse().ok().zip(frame.trim().parse().ok()),
        None => text.trim().parse().ok().map(|frame| (seg, frame)),
    };
    parsed.with_context(|| format!("{text} is not a frame (place:frame, or frame)"))
}

/// `r-interface profile replay`'s exit: 0 when every checkpoint and screenshot matched, 3 when one differed, 1 when the replay
/// failed, 2 for a usage error.
pub fn cli(argv: &[String]) -> i32 {
    let args = match parse(argv) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("r-interface profile replay: {error}\n{USAGE}");
            return 2;
        }
    };
    if let Some(exe) = &args.exe {
        return with_exe(exe, argv);
    }
    match replay(&args) {
        Ok(summary) => {
            if summary["same"] == json!(true) { 0 } else { 3 }
        }
        Err(error) => {
            eprintln!("r-interface profile replay: {error:#}");
            1
        }
    }
}

/// The same replay with another build's `r-interface.exe`: its exit.
fn with_exe(exe: &Path, argv: &[String]) -> i32 {
    let mut rest = Vec::new();
    let mut skip = false;
    for arg in argv {
        if std::mem::take(&mut skip) {
            continue;
        }
        if arg == "--exe" {
            skip = true;
            continue;
        }
        rest.push(arg.clone());
    }
    match std::process::Command::new(exe).arg("profile").arg("replay").args(&rest).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("r-interface profile replay: starting {}: {error}", exe.display());
            1
        }
    }
}

/// A profile as its files hold it.
pub struct Profile {
    pub dir: PathBuf,
    pub manifest: Value,
    pub segments: Vec<Segment>,
    pub inputs: Vec<Input>,
    pub checkpoints: Vec<Value>,
    pub shots: Vec<Value>,
}

impl Profile {
    pub fn read(dir: &Path) -> Result<Profile> {
        let dir = std::path::absolute(dir)?;
        let manifest: Value = serde_json::from_slice(&std::fs::read(dir.join(MANIFEST)).with_context(|| format!("{} is no play profile (no {MANIFEST})", dir.display()))?)?;
        if manifest["version"].as_u64() != Some(u64::from(VERSION)) {
            bail!("{} is a profile of version {}; this build reads version {VERSION}", dir.display(), manifest["version"]);
        }
        Ok(Profile {
            segments: read_lines(&dir.join("segments.jsonl")),
            inputs: read_lines(&dir.join("inputs.jsonl")),
            checkpoints: read_lines(&dir.join("checkpoints.jsonl")),
            shots: read_lines(&dir.join("shots.jsonl")),
            manifest,
            dir,
        })
    }

    /// The place the profile started in.
    pub fn start_seg(&self) -> u32 {
        self.manifest["start"]["seg"].as_u64().unwrap_or(0) as u32
    }

    /// Where the profile's span starts.
    pub fn start(&self) -> At {
        (self.start_seg(), self.manifest["start"]["frame"].as_u64().unwrap_or(0) as usize)
    }
}

fn at_of(value: &Value) -> Option<At> {
    Some((value["seg"].as_u64()? as u32, value["frame"].as_u64()? as usize))
}

/// The fields of a checkpoint that differ from the recorded one (`name recorded -> replayed`).
pub fn differences(recorded: &Value, replayed: &Value) -> Vec<String> {
    let mut fields = Vec::new();
    for (name, value) in recorded.as_object().into_iter().flatten() {
        let other = replayed.get(name).unwrap_or(&Value::Null);
        if value != other {
            fields.push(format!("{name} {value} -> {other}"));
        }
    }
    fields
}

/// The run's engine settings as the profile has them: each `R_INTERFACE_*`, `R_ENGINE_*` and `R_OBJECT_*` variable set to the run's
/// value, and those the run didn't have removed (the profile's own `R_INTERFACE_PROFILE*` stay). Returns what changed.
fn apply_env(saved: &Value) -> Vec<String> {
    let saved = saved.as_object().cloned().unwrap_or_default();
    let mut changed = Vec::new();
    for (name, value) in std::env::vars() {
        if super::engine_var(&name) && !saved.contains_key(&name) {
            // SAFETY: the replay sets its settings before it starts any thread of its own
            unsafe { std::env::remove_var(&name) };
            changed.push(format!("-{name}={value}"));
        }
    }
    for (name, value) in &saved {
        let value = value.as_str().unwrap_or_default();
        if std::env::var(name).ok().as_deref() != Some(value) {
            // SAFETY: as above
            unsafe { std::env::set_var(name, value) };
            changed.push(format!("{name}={value}"));
        }
    }
    changed
}

/// The wall clock the next place to open starts from: the recorded place's.
fn pin_clock(segment: &Segment) {
    let epoch = format!("{}", segment.clock.client_epoch_ms);
    // SAFETY: read when an engine starts, on this thread; the replay's other threads never read it
    unsafe { std::env::set_var("R_INTERFACE_EPOCH", epoch) };
}

/// What differs between the place's recorded clock and the one the replay can give it (the zone is the PC's own).
fn clock_warnings(segment: &Segment) -> Vec<String> {
    let mut warnings = Vec::new();
    let clock = &segment.clock;
    let zone = crate::engine::scheduler::standard_offset_seconds();
    let zone_min = crate::engine::scheduler::standard_offset_min_seconds();
    if clock.zone_seconds != zone || clock.zone_min_seconds != zone_min {
        warnings.push(format!(
            "place {}: the run's time zone was UTC{:+} h and this PC's is UTC{:+} h: os.date, tick and DateTime's local time read differently",
            segment.seg,
            clock.zone_seconds / 3600.0,
            zone / 3600.0
        ));
    }
    if let Some(server) = clock.server_epoch_ms
        && server != clock.client_epoch_ms
    {
        warnings.push(format!("place {}: the server's wall clock started an hour apart from the client's; the replay gives both the client's", segment.seg));
    }
    warnings
}

/// Whether the place opened with the run's wall clock and random seed (a replay pins both; a difference here explains
/// any that follow).
fn clock_differs(play: &Play, segment: &Segment) -> Option<String> {
    let opened = play.clock();
    let run = &segment.clock;
    (opened.client_epoch_ms != run.client_epoch_ms || opened.random_seed != run.random_seed).then(|| {
        let what = format!(
            "place {}: opened with the wall clock at {} ms and the seed {}, the run's at {} ms and {}",
            segment.seg, opened.client_epoch_ms, opened.random_seed, run.client_epoch_ms, run.random_seed
        );
        eprintln!("r-interface profile replay: {what}");
        what
    })
}

struct Check {
    checkpoints: usize,
    shots: usize,
    same_shots: usize,
    first_difference: Option<Value>,
    differing_checkpoints: Vec<Value>,
    differing_shots: Vec<Value>,
    /// Screenshots the replay could not draw (a GPU out of memory: other programs' use), by frame and why
    unshot: Vec<Value>,
    /// Every checkpoint the replay took, as a profile keeps the run's (`checkpoints.jsonl` in the out folder): two replays
    /// compare in full, not only where each differs from the run
    taken: Vec<Value>,
}

/// Replays the profile `args` names; its summary (`replay.json` in the out folder).
fn replay(args: &Args) -> Result<Value> {
    let profile = Profile::read(&args.profile)?;
    let out = std::path::absolute(args.out.clone().unwrap_or_else(|| profile.dir.join("replay")))?;
    std::fs::create_dir_all(&out).with_context(|| format!("making {}", out.display()))?;
    let start_seg = profile.start_seg();
    let wanted: Vec<At> = args.frames.iter().map(|text| parse_at(text, start_seg)).collect::<Result<_>>()?;
    let to = args.to.as_deref().map(|text| parse_at(text, start_seg)).transpose()?;
    if profile.inputs.is_empty() {
        bail!("{} has no input log", profile.dir.display());
    }
    let first = profile.segments.first().context("the profile names no place (segments.jsonl)")?;
    if first.seg != 0 || first.options.is_null() {
        bail!("the profile does not start at the run's first place");
    }
    let changed = apply_env(&profile.manifest["env"]);
    if !changed.is_empty() {
        eprintln!("r-interface profile replay: the run's engine settings: {}", changed.join(" "));
    }
    let mut warnings: Vec<String> = profile.segments.iter().flat_map(clock_warnings).collect();
    for warning in &warnings {
        eprintln!("r-interface profile replay: {warning}");
    }
    let bundle = json!({"options": first.options});
    let mut options = flag::options_from(&bundle, out.clone())?;
    // the clocks the run's scripts read, given back where it read them (R_INTERFACE_PROFILE_CLOCKS=0: the replay's own; a profile
    // made before they were kept has none)
    let feed = std::env::var("R_INTERFACE_PROFILE_CLOCKS").as_deref() != Ok("0") && (profile.segments.iter().any(|segment| !clock_tape::is_empty(&segment.open_clocks)) || profile.inputs.iter().any(|input| !clock_tape::is_empty(&input.frame.clocks)));
    if feed {
        options.clocks = Some(first.open_clocks.clone());
    }
    // (the modules the run's opening prefetched, prefetched again; the app's own list left as it is)
    options.prefetch = Some(first.prefetch.clone().unwrap_or_default());
    // the run's fast boot (its first frames stepped without the GUI's export, the GUI captured once at its end): the
    // replay opens the same way, or the GUI's layout events would come on other frames than the run's
    if first.boot_frames > 0 {
        let args: Vec<String> = serde_json::from_value(profile.manifest["args"].clone()).unwrap_or_default();
        let run = Options::parse(&args).context("the run's command line (play-profile.json args)")?;
        options.boot_frames = run.boot_frames;
        options.boot_max_frames = run.boot_max_frames;
        options.boot_ready = run.boot_ready;
        options.boot_pack = run.boot_pack;
    }
    if let Some(cwd) = first.options["cwd"].as_str() {
        std::env::set_current_dir(cwd).with_context(|| format!("the run's folder {cwd}"))?;
    }
    if super::super::play_stat_cache_enabled() {
        crate::engine::lua::modules::share_compiled_modules();
    }
    // the last frame of each place but the run's last: the frame that teleported, before which the next place's clock
    // is pinned
    let mut last_of_place: HashMap<u32, usize> = HashMap::new();
    let mut counted: HashMap<u32, usize> = HashMap::new();
    for input in &profile.inputs {
        *counted.entry(input.seg).or_default() += 1;
    }
    for (seg, count) in &counted {
        if profile.segments.iter().any(|segment| segment.seg == seg + 1) {
            last_of_place.insert(*seg, *count);
        }
    }
    let checkpoints: HashMap<At, &Value> = profile.checkpoints.iter().filter_map(|checkpoint| Some((at_of(checkpoint)?, checkpoint))).collect();
    let shots: HashMap<At, &Value> = profile.shots.iter().filter_map(|shot| Some((at_of(shot)?, shot))).collect();
    let mut check = Check { checkpoints: 0, shots: 0, same_shots: 0, first_difference: None, differing_checkpoints: Vec::new(), differing_shots: Vec::new(), unshot: Vec::new(), taken: Vec::new() };
    let mut written = Vec::new();
    let mut timed = args.time.then(|| std::fs::File::create(out.join("frames.jsonl"))).transpose()?.map(std::io::BufWriter::new);
    let span_start = profile.start();
    let started = Instant::now();
    pin_clock(first);
    // (the window drew each frame while it stepped the next, unless the run had R_INTERFACE_PLAY_PIPELINE=0)
    let pipelined = profile.manifest["window"]["pipelined"].as_bool().unwrap_or(true);
    let mut play = Play::open_parallel(&options)?;
    let mut queue = ReplayQueue::new();
    let mut replayed = 0usize;
    // the frames the opening stepped itself: the run's fast boot, checked to have stopped where the run's did
    warnings.extend(clock_differs(&play, first));
    if let Some(what) = play.clock_difference() {
        eprintln!("r-interface profile replay: the opening: {what}");
        check.first_difference.get_or_insert(json!({"seg": 0, "frame": play.frame(), "what": what}));
    }
    let booted = if first.boot_frames > 0 { play.frame() } else { 0 };
    if booted != first.boot_frames {
        let what = format!("the run's fast boot stepped {} frames and the replay's {booted}", first.boot_frames);
        eprintln!("r-interface profile replay: {what}");
        check.first_difference.get_or_insert(json!({"seg": 0, "frame": booted, "what": what}));
    }
    if booted > 0 {
        let at = (play.segment, play.frame());
        check_frame(&mut play, at, &checkpoints, &shots, &wanted, &profile.dir, &out, &mut check, &mut written)?;
    }
    for (index, input) in profile.inputs.iter().enumerate() {
        if input.seg == 0 && index < booted {
            continue;
        }
        if input.seg != play.segment {
            let difference = json!({"seg": play.segment, "frame": play.frame(), "input": index, "what": format!("the run was in place {} here and the replay is in place {}", input.seg, play.segment)});
            check.first_difference.get_or_insert(difference);
            break;
        }
        if last_of_place.get(&input.seg) == Some(&(play.frame() + 1))
            && let Some(next) = profile.segments.iter().find(|segment| segment.seg == input.seg + 1)
        {
            pin_clock(next);
            // (the next place's opening reads its clocks as the run's did)
            if feed {
                play.options.clocks = Some(next.open_clocks.clone());
            }
            play.options.prefetch = Some(next.prefetch.clone().unwrap_or_default());
        }
        let frame_started = Instant::now();
        queue.wait(&play, false)?;
        let seg_before = play.segment;
        window_frame(&mut play, &input.frame, pipelined, feed).with_context(|| format!("place {} frame {}", input.seg, play.frame() + 1))?;
        queue.submitted(&play.gpu().queue);
        if let Some(what) = play.clock_difference() {
            let difference = json!({"seg": play.segment, "frame": play.frame(), "time": play.time(), "clocks": what});
            if check.first_difference.is_none() {
                eprintln!("r-interface profile replay: place {} frame {}: {what}", play.segment, play.frame());
            }
            check.first_difference.get_or_insert(difference);
        }
        replayed += 1;
        if play.segment != seg_before
            && let Some(segment) = profile.segments.iter().find(|segment| segment.seg == play.segment)
        {
            // a teleport: the frame that made it closed the place it left and opened this one
            warnings.extend(clock_differs(&play, segment));
            let place = play.segment_info().place;
            if place != segment.place {
                warnings.push(format!("place {}: the teleport went to {place:?}, the run's to {:?}", play.segment, segment.place));
            }
        }
        let at = (play.segment, play.frame());
        if let Some(timed) = timed.as_mut()
            && at >= span_start
        {
            use std::io::Write;
            let record = play.finish_frame(frame_started.elapsed().as_secs_f64() * 1000.0, false).clone();
            writeln!(timed, "{}", frame_line(play.segment, &record, started.elapsed().as_secs_f64(), 0.0))?;
        }
        check_frame(&mut play, at, &checkpoints, &shots, &wanted, &profile.dir, &out, &mut check, &mut written)?;
        if replayed.is_multiple_of(3600) {
            eprintln!("r-interface profile replay: {replayed} of {} frames ({:.0} s)", profile.inputs.len(), started.elapsed().as_secs_f64());
        }
        if to == Some(at) {
            break;
        }
    }
    if let Some(timed) = timed.as_mut() {
        use std::io::Write;
        timed.flush()?;
    }
    queue.wait(&play, true)?;
    let end = (play.segment, play.frame());
    let unreached = profile.checkpoints.iter().filter_map(at_of).filter(|at| *at > end).count();
    let summary = json!({
        "type": "profileReplayed",
        "profile": profile.dir,
        "same": check.first_difference.is_none(),
        "frames": replayed,
        "of": profile.inputs.len(),
        "end": {"seg": end.0, "frame": end.1, "time": play.time()},
        "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        "checkpoints": {"checked": check.checkpoints, "recorded": profile.checkpoints.len(), "differing": check.differing_checkpoints.len(), "afterEnd": unreached},
        "shots": {"checked": check.shots, "recorded": profile.shots.len(), "same": check.same_shots, "differing": check.differing_shots.len(), "notTaken": check.unshot.len()},
        "shotsNotTaken": check.unshot.iter().take(20).collect::<Vec<_>>(),
        "firstDifference": check.first_difference,
        "differingCheckpoints": check.differing_checkpoints.iter().take(20).collect::<Vec<_>>(),
        "differingShots": check.differing_shots.iter().take(20).collect::<Vec<_>>(),
        "frameFiles": written,
        "timed": args.time.then(|| out.join("frames.jsonl")),
        "warnings": warnings,
        "build": flag::build_info(),
    });
    let taken: String = check.taken.iter().map(|checkpoint| format!("{checkpoint}\n")).collect();
    std::fs::write(out.join("checkpoints.jsonl"), taken)?;
    std::fs::write(out.join("replay.json"), serde_json::to_string_pretty(&summary)?)?;
    println!("{}", verdict(&summary));
    Ok(summary)
}

/// A logged frame played as the window played it: the clocks its scripts read given back (`feed`), its Luau and input given in, the server stepped as it stepped, then
/// (pipelined) the frame before drawn while this one steps, as [`Play::step_drawing`] does in the window once a place
/// has a frame, or else stepped and drawn. The window's way matters: it takes the GUI's reply in another way than a
/// plain step, and a draw lays the GUI out.
fn window_frame(play: &mut Play, frame: &crate::play::LoggedFrame, pipelined: bool, feed: bool) -> Result<()> {
    if feed {
        play.give_clocks(&frame.clocks);
    }
    for (side, source) in &frame.evals {
        play.eval(side, source)?;
    }
    for event in &frame.events {
        play.input(event.clone());
    }
    if let Some(reason) = play.halted() {
        bail!("the engine stopped ({reason})");
    }
    play.replay_server(frame.server);
    if pipelined && play.frame() > 0 {
        let (stepped, drawn) = play.step_drawing(frame.dt);
        stepped?;
        if let Some(error) = drawn.err() {
            // (a draw that failed changes nothing the engine holds: the window shows its last frame and goes on)
            eprintln!("r-interface profile replay: frame {}: {error:#} (not drawn)", play.frame());
        }
    } else {
        play.step(frame.dt, frame.display)?;
        if let Err(error) = play.draw() {
            eprintln!("r-interface profile replay: frame {}: {error:#} (not drawn)", play.frame());
        }
    }
    Ok(())
}

/// What the profile has at `at` checked against the replay there: its checkpoint field by field, its screenshot pixel
/// by pixel; and the frame written as a PNG when `--frames` asked for it.
#[allow(clippy::too_many_arguments)]
fn check_frame(
    play: &mut Play,
    at: At,
    checkpoints: &HashMap<At, &Value>,
    shots: &HashMap<At, &Value>,
    wanted: &[At],
    profile_dir: &Path,
    out: &Path,
    check: &mut Check,
    written: &mut Vec<String>,
) -> Result<()> {
    if let Some(recorded) = checkpoints.get(&at) {
        check.checkpoints += 1;
        let now = full_checkpoint(play);
        let fields = differences(recorded, &now);
        check.taken.push(now.clone());
        if !fields.is_empty() {
            let difference = json!({"seg": at.0, "frame": at.1, "time": play.time(), "checkpoint": fields});
            // (the GUI's scene where it first differs, beside the profile's own from its first checkpoints: compared
            // node by node, they name what differs)
            if fields.iter().any(|field| field.starts_with("gui ")) && check.differing_checkpoints.iter().all(|earlier| !earlier["checkpoint"].to_string().contains("gui ")) {
                super::write_scene(&out.join(format!("scene-s{}-f{}.json", at.0, at.1)), play.scene());
            }
            if check.first_difference.is_none() {
                eprintln!("r-interface profile replay: place {} frame {} differs from the run: {}", at.0, at.1, fields.join(", "));
            }
            check.first_difference.get_or_insert(difference.clone());
            check.differing_checkpoints.push(difference);
        }
    }
    if let Some(shot) = shots.get(&at) {
        // (a screenshot the GPU cannot draw now is no difference of the run's: named, and the replay goes on)
        let (width, height, rgba) = match play.screenshot() {
            Ok(taken) => taken,
            Err(error) => {
                eprintln!("r-interface profile replay: place {} frame {}: no screenshot ({error:#})", at.0, at.1);
                check.unshot.push(json!({"seg": at.0, "frame": at.1, "why": format!("{error:#}")}));
                return Ok(());
            }
        };
        check.shots += 1;
        let saved = image::open(profile_dir.join(shot["file"].as_str().unwrap_or_default())).ok().map(|image| image.to_rgba8());
        let (differing, max_delta, diff) = match &saved {
            Some(saved) if saved.dimensions() == (width, height) => flag::compare(saved.as_raw(), &rgba),
            _ => ((width * height) as usize, 255, None),
        };
        if differing == 0 {
            check.same_shots += 1;
        } else {
            let name = format!("s{}-f{}", at.0, at.1);
            crate::story_render::write_png(&out.join(format!("{name}-replay.png")), &rgba, width, height)?;
            if let Some(diff) = diff {
                crate::story_render::write_png(&out.join(format!("{name}-diff.png")), &diff, width, height)?;
            }
            let difference = json!({"seg": at.0, "frame": at.1, "time": play.time(), "shot": shot["file"], "differing": differing, "maxDelta": max_delta, "missing": saved.is_none()});
            if check.first_difference.is_none() {
                eprintln!("r-interface profile replay: place {} frame {}: {differing} pixels differ from the run's screenshot (up to {max_delta})", at.0, at.1);
            }
            check.first_difference.get_or_insert(difference.clone());
            check.differing_shots.push(difference);
        }
    }
    if wanted.contains(&at) {
        let (width, height, rgba) = play.screenshot()?;
        let file = out.join(format!("s{}-f{}.png", at.0, at.1));
        crate::story_render::write_png(&file, &rgba, width, height)?;
        written.push(file.to_string_lossy().into_owned());
    }
    Ok(())
}

/// The replay's result in a line or two.
fn verdict(summary: &Value) -> String {
    let checkpoints = &summary["checkpoints"];
    let shots = &summary["shots"];
    let counts = format!(
        "{} frames in {} s; checkpoints {}/{} matched, screenshots {}/{} pixel-identical{}",
        summary["frames"],
        summary["seconds"],
        checkpoints["checked"].as_u64().unwrap_or(0) - checkpoints["differing"].as_u64().unwrap_or(0),
        checkpoints["checked"],
        shots["same"],
        shots["checked"],
        match shots["notTaken"].as_u64().unwrap_or(0) { 0 => String::new(), n => format!(" ({n} not taken: the GPU could not draw them)") },
    );
    let place = |value: &Value| format!("place {} frame {}", value["seg"], value["frame"]);
    match summary["firstDifference"].as_object() {
        None => format!("same: {counts}"),
        Some(_) => format!("differs first at {}: {counts}", place(&summary["firstDifference"])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_waits_only_at_the_limit_then_drains() {
        for limit in [2, 3] {
            let mut queue = ReplayQueue { limit, pending: Default::default() };
            let mut sends = std::collections::VecDeque::new();
            for _ in 0..limit {
                queue.wait_until(false, std::time::Duration::ZERO, || panic!("waited too early")).unwrap();
                queue.track(|done| sends.push_back(done));
            }
            let mut finish = || {
                sends.pop_front().unwrap().send(()).unwrap();
                Ok(())
            };
            queue.wait_until(false, std::time::Duration::ZERO, &mut finish).unwrap();
            assert_eq!(queue.pending.len(), limit - 1);
            queue.wait_until(true, std::time::Duration::ZERO, finish).unwrap();
            assert!(queue.pending.is_empty());
            assert!(sends.is_empty());
        }
    }

    #[test]
    fn replay_handles_a_lost_device_and_frames_without_submissions() {
        let mut queue = ReplayQueue { limit: 2, pending: Default::default() };
        queue.wait_until(true, std::time::Duration::ZERO, || panic!("no frame submitted")).unwrap();
        queue.track(drop);
        assert!(queue.wait_until(true, std::time::Duration::ZERO, || Ok(())).is_err());
        let mut held = None;
        queue.track(|done| held = Some(done));
        assert!(queue.wait_until(true, std::time::Duration::ZERO, || bail!("lost device")).is_err());
        queue.track(|done| held = Some(done));
        assert!(queue.wait_until(true, std::time::Duration::ZERO, || Ok(())).is_err());
        drop(held);
    }


    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn the_options_parse() {
        let args = parse(&strings(&["p", "--frames", "12, 1:40", "--to", "1:90", "--time", "--out", "o"])).unwrap();
        assert_eq!(args.profile, PathBuf::from("p"));
        assert_eq!(args.frames, vec!["12".to_string(), "1:40".to_string()]);
        assert_eq!(args.to.as_deref(), Some("1:90"));
        assert!(args.time);
        assert!(parse(&strings(&["p", "--nope"])).is_err());
        assert!(parse(&strings(&["--time"])).is_err());
        assert!(parse(&strings(&["p", "q"])).is_err());
    }

    #[test]
    fn a_bare_frame_is_in_the_starting_place() {
        assert_eq!(parse_at("12", 2).unwrap(), (2, 12));
        assert_eq!(parse_at("0:40", 2).unwrap(), (0, 40));
        assert!(parse_at("x", 0).is_err());
    }

    #[test]
    fn a_checkpoint_names_the_fields_that_differ() {
        let recorded = json!({"seg": 0, "frame": 10, "time": 0.5, "instances": 40, "gui": "ab"});
        assert!(differences(&recorded, &recorded.clone()).is_empty());
        let mut replayed = recorded.clone();
        replayed["instances"] = json!(41);
        replayed["gui"] = json!("ac");
        assert_eq!(differences(&recorded, &replayed), vec!["gui \"ab\" -> \"ac\"".to_string(), "instances 40 -> 41".to_string()]);
    }

    #[test]
    fn another_build_gets_the_same_arguments_but_exe() {
        let argv = strings(&["p", "--exe", "other.exe", "--time"]);
        let parsed = parse(&argv).unwrap();
        assert_eq!(parsed.exe, Some(PathBuf::from("other.exe")));
    }
}
