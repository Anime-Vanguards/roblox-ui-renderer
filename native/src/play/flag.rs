//! Flags: the flag key (F8) saves the moment a player wants someone to look at as a bundle in a folder of its own, and
//! `r-interface play --replay <bundle>` plays it again headless to that moment, deterministic, so whoever reads the bundle sees
//! what the player saw (docs/play.md "Flags and replays").
//!
//! A bundle (`<flags>/<date>-<time>-f<frame>/`):
//!
//! | File | |
//! |---|---|
//! | `bundle.json` | the moment (frame, time), the window of the last [`WINDOW_SECONDS`] it covers, the note, the run's options and working folder, the build |
//! | `screenshot.png` | the frame at the moment, the GUI over the world |
//! | `inputs.jsonl` | every frame from the run's first: the time it covered, the input that went in and the server's step (what the replay steps) |
//! | `timings.json` | the window's frames: their time and its split ([`super::FrameTimes`], [`super::FrameDetail`]) |
//! | `output.json` | the output lines of the window (print, warn, error) |
//! | `recording/` | the run's recording (`r-object video recording/scene.rbxm --playback recording/playback.json --camera-track recording/camera.json --start <from>`) |
//! | `note.txt` | what the player typed (may be empty) |

use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::{FrameDetail, FrameTimes, LoggedFrame, Options, Play};

/// How much of the run before the moment a bundle's timings and output cover (its recording and input log hold the run
/// from its first frame: a replay needs them all).
pub const WINDOW_SECONDS: f64 = 15.0;

/// The bundle format's version (`bundle.json` `version`).
const VERSION: u32 = 1;

/// One frame of the run's recent history: when it was, how long the whole frame took and where the time went.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameRecord {
    /// Its number (the frames stepped before it)
    pub frame: usize,
    /// Its moment on the engine's clock (seconds)
    pub time: f64,
    /// The whole frame, ms: in a window from this frame's start to the next's, headless the step
    pub interval: f64,
    pub times: FrameTimes,
    pub detail: FrameDetail,
}

/// The frames of the last [`WINDOW_SECONDS`] and a few more of the engine's clock.
#[derive(Default)]
pub struct History {
    frames: VecDeque<FrameRecord>,
}

impl History {
    /// Keeps `record`, dropping frames older than the window (and never more than 20,000).
    pub fn push(&mut self, record: FrameRecord) {
        let time = record.time;
        self.frames.push_back(record);
        while self.frames.front().is_some_and(|first| first.time < time - WINDOW_SECONDS - 5.0) || self.frames.len() > 20_000 {
            self.frames.pop_front();
        }
    }

    pub fn frames(&self) -> &VecDeque<FrameRecord> {
        &self.frames
    }

    /// The frames within `seconds` of the newest.
    pub fn last(&self, seconds: f64) -> Vec<FrameRecord> {
        let Some(newest) = self.frames.back() else { return Vec::new() };
        self.frames.iter().filter(|record| record.time >= newest.time - seconds).cloned().collect()
    }
}

/// The build that played the run: r-interface's version, the engine's and r-object's commits (from the Cargo.lock it was built with),
/// the executable, and `R_INTERFACE_BUILD_COMMIT` when the launcher that started it names r-interface's commit.
pub fn build_info() -> Value {
    const LOCK: &str = include_str!("../../Cargo.lock");
    const MANIFEST: &str = include_str!("../../Cargo.toml");
    // The package a dependency of Cargo.toml names (`r-engine = { package = "...", ... }`), else the dependency's own name
    let package_of = |key: &str| -> String {
        let line = MANIFEST.lines().find(|line| line.starts_with(&format!("{key} = {{")));
        line.and_then(|line| line.split("package = \"").nth(1)).and_then(|rest| rest.split('"').next()).unwrap_or(key).to_string()
    };
    let commit_of = |name: &str| -> Option<String> {
        let block = LOCK.split("[[package]]").find(|block| block.lines().any(|line| line.trim() == format!("name = \"{name}\"")))?;
        let source = block.lines().find_map(|line| line.trim().strip_prefix("source = \""))?;
        Some(source.rsplit_once('#')?.1.trim_end_matches('"').to_string())
    };
    let exe = std::env::current_exe().ok();
    let meta = exe.as_ref().and_then(|exe| std::fs::metadata(exe).ok());
    let modified = meta.as_ref().and_then(|meta| meta.modified().ok()).and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|since| since.as_secs());
    json!({
        "r-interface": env!("CARGO_PKG_VERSION"),
        "rInterfaceCommit": std::env::var("R_INTERFACE_BUILD_COMMIT").ok(),
        "engine": commit_of(&package_of("r-engine")),
        "r-object": commit_of(&package_of("r-object")),
        "exe": exe.map(|exe| exe.to_string_lossy().into_owned()),
        "exeBytes": meta.map(|meta| meta.len()),
        "exeModified": modified,
    })
}

/// A bundle's folder for a moment: `<flags>/<UTC date>-<time>-f<frame>`.
pub fn bundle_dir(flags: &Path, frame: usize) -> PathBuf {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or(0);
    flags.join(format!("{}-f{frame}", utc_stamp(now)))
}

/// A moment in Unix seconds as its UTC date and time, `yyyymmdd-hhmmss`.
pub fn utc_stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = civil_from_days(days as i64);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3600, rest / 60 % 60, rest % 60)
}

/// A day number since 1970-01-01 as (year, month, day) (Howard Hinnant's civil_from_days).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// The run's options as a bundle keeps them (what [`options_from`] reads back).
pub(super) fn options_json(options: &Options) -> Value {
    json!({
        "engine": options.engine,
        "quality": options.quality,
        "fps": options.fps,
        "vsync": options.vsync,
        "requests": options.requests,
        "placeSnapshots": options.place_snapshots,
        "arrived": options.arrived,
        "cwd": std::env::current_dir().ok().map(|dir| dir.to_string_lossy().into_owned()),
    })
}

/// The options a replay of a bundle (or a profile's `play-profile.json`) plays with: the run's own, headless.
pub(super) fn options_from(bundle: &Value, out: PathBuf) -> Result<Options> {
    let saved = &bundle["options"];
    let engine: Vec<String> = serde_json::from_value(saved["engine"].clone()).context("bundle.json has no options.engine")?;
    Ok(Options {
        engine,
        quality: saved["quality"].as_u64().map(|level| level as u32),
        headless: true,
        session: true,
        fps: saved["fps"].as_f64().unwrap_or(60.0),
        out,
        vsync: false,
        // (a teleport's: the server's requests module, the places' snapshots and the layer the run arrived with)
        requests: serde_json::from_value(saved["requests"].clone()).unwrap_or_default(),
        place_snapshots: serde_json::from_value(saved["placeSnapshots"].clone()).unwrap_or_default(),
        arrived: serde_json::from_value(saved["arrived"].clone()).unwrap_or_default(),
        ..Default::default()
    })
}

impl Play {
    /// Saves a bundle of this moment into `dir` (made if missing): the frame as the player sees it, the input log, the
    /// recording, the last [`WINDOW_SECONDS`] of timings and output, the options and the build, and `note`. Returns
    /// `bundle.json`'s content.
    pub fn flag(&mut self, dir: &Path, note: &str) -> Result<Value> {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        let time = self.time();
        let from = (time - WINDOW_SECONDS).max(0.0);
        let (width, height, rgba) = self.screenshot().context("the flag's screenshot")?;
        crate::story_render::write_png(&dir.join("screenshot.png"), &rgba, width, height)?;
        let mut inputs = std::io::BufWriter::new(std::fs::File::create(dir.join("inputs.jsonl"))?);
        for frame in self.log() {
            writeln!(inputs, "{}", serde_json::to_string(frame)?)?;
        }
        inputs.flush()?;
        drop(inputs);
        std::fs::write(dir.join("timings.json"), serde_json::to_string_pretty(&self.history.last(WINDOW_SECONDS))?)?;
        let output: Vec<Value> = {
            let state = self.host.engine.state.borrow();
            state.output.entries.iter().map(crate::engine::output::Entry::json).filter(|line| line["time"].as_f64().is_none_or(|at| at >= from)).collect()
        };
        std::fs::write(dir.join("output.json"), serde_json::to_string_pretty(&output)?)?;
        let mut extra = serde_json::Map::new();
        extra.insert("from".into(), json!(from));
        extra.insert("to".into(), json!(time));
        let recording = self.recorder.write(&self.host.engine, &dir.join("recording"), extra).map_err(anyhow::Error::msg);
        std::fs::write(dir.join("note.txt"), note)?;
        let bundle = json!({
            "version": VERSION,
            "moment": {"frame": self.frame(), "time": time},
            "window": {"from": from, "to": time},
            "note": note,
            "screenshot": {"file": "screenshot.png", "width": width, "height": height},
            "frames": self.log().len(),
            // (a session's evals since the last frame: they ran, and the next frame's log entry would have carried them)
            "evalsAfter": self.evals,
            "options": options_json(self.options()),
            "build": build_info(),
            "recording": match &recording {
                Ok(_) => json!({"dir": "recording", "from": from, "to": time}),
                Err(error) => json!({"error": format!("{error:#}")}),
            },
        });
        std::fs::write(dir.join("bundle.json"), serde_json::to_string_pretty(&bundle)?)?;
        Ok(bundle)
    }
}

/// Writes the note a player typed after the flag into its bundle.
pub fn set_note(dir: &Path, note: &str) -> Result<()> {
    let file = dir.join("bundle.json");
    let mut bundle: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    bundle["note"] = json!(note);
    std::fs::write(&file, serde_json::to_string_pretty(&bundle)?)?;
    std::fs::write(dir.join("note.txt"), note)?;
    Ok(())
}

/// What a replay found at the bundle's moment: its frame against the bundle's screenshot.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Replayed {
    pub frame: usize,
    pub time: f64,
    /// The bundle's moment was on this frame and time
    pub saved_time: f64,
    pub same: bool,
    /// Pixels where any channel differs, and the largest difference
    pub differing: usize,
    pub max_delta: u8,
    pub screenshot: String,
    pub diff: Option<String>,
}

/// Compares two RGBA frames: (pixels where any channel differs, the largest channel difference), and an image of the
/// differences (the replay's frame dimmed, each differing pixel red) when any.
pub fn compare(saved: &[u8], replayed: &[u8]) -> (usize, u8, Option<Vec<u8>>) {
    let mut differing = 0;
    let mut max_delta = 0u8;
    let mut image = Vec::with_capacity(replayed.len());
    for (a, b) in saved.as_chunks::<4>().0.iter().zip(replayed.as_chunks::<4>().0) {
        let delta = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        if delta > 0 {
            differing += 1;
            max_delta = max_delta.max(delta);
            image.extend_from_slice(&[255, 0, 0, 255]);
        } else {
            image.extend_from_slice(&[b[0] / 4, b[1] / 4, b[2] / 4, 255]);
        }
    }
    (differing, max_delta, (differing > 0).then_some(image))
}

/// The input log of a bundle (`inputs.jsonl`).
pub fn read_log(bundle: &Path) -> Result<Vec<LoggedFrame>> {
    let text = std::fs::read_to_string(bundle.join("inputs.jsonl")).with_context(|| format!("reading {}", bundle.join("inputs.jsonl").display()))?;
    text.lines().filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str(line).map_err(anyhow::Error::from)).collect()
}

/// Plays `log`'s frames on `play` as they were played: each frame's Luau, its input, its step, and its draw where the run
/// drew it (a window draws every frame it steps, a session where it took a screenshot: the live scene takes up its
/// history from the frame it last drew, and r-object's world GUIs depend on what was drawn before). `progress` hears each
/// frame.
pub fn play_log(play: &mut Play, log: &[LoggedFrame], mut progress: impl FnMut(usize)) -> Result<()> {
    for (index, frame) in log.iter().enumerate() {
        play_frame(play, frame).with_context(|| format!("frame {index}"))?;
        progress(index + 1);
    }
    Ok(())
}

/// One logged frame played as it was ([`play_log`]).
pub fn play_frame(play: &mut Play, frame: &LoggedFrame) -> Result<()> {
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
    play.step(frame.dt, frame.display)?;
    if frame.drawn {
        play.draw()?;
    }
    Ok(())
}

/// `r-interface play --replay <bundle>`: opens the bundle's place as the run did (its options, from its working folder), plays
/// its input log to its moment, and writes the frame there (`replay.png`, and `replay-diff.png` where it differs from
/// the bundle's screenshot) into `--out` (default `<bundle>/replay`). With `--session` the session goes on from there.
pub fn replay(options: &Options) -> Result<()> {
    let bundle_dir = options.replay.clone().context("--replay needs a bundle")?;
    let bundle: Value = serde_json::from_slice(&std::fs::read(bundle_dir.join("bundle.json")).with_context(|| format!("{} is no flag bundle", bundle_dir.display()))?)?;
    let out = if options.out == Path::new("play") { bundle_dir.join("replay") } else { options.out.clone() };
    let out = std::path::absolute(&out)?;
    let bundle_dir = std::path::absolute(&bundle_dir)?;
    std::fs::create_dir_all(&out)?;
    let mut replay_options = options_from(&bundle, out.clone())?;
    replay_options.session = options.session;
    if let Some(cwd) = bundle["options"]["cwd"].as_str() {
        std::env::set_current_dir(cwd).with_context(|| format!("the run's folder {cwd}"))?;
    }
    let log = read_log(&bundle_dir)?;
    let moment = bundle["moment"]["frame"].as_u64().context("bundle.json has no moment")? as usize;
    if moment > log.len() {
        bail!("the bundle's moment is frame {moment} and its input log has {} frames", log.len());
    }
    let mut play = Play::open_parallel(&replay_options)?;
    let started = std::time::Instant::now();
    play_log(&mut play, &log[..moment], |done| {
        if done % 600 == 0 {
            eprintln!("r-interface play: replayed {done} of {moment} frames ({:.0} s)", started.elapsed().as_secs_f64());
        }
    })?;
    let after: Vec<(String, String)> = serde_json::from_value(bundle["evalsAfter"].clone()).unwrap_or_default();
    for (side, source) in &after {
        play.eval(side, source)?;
    }
    let (width, height, rgba) = play.screenshot()?;
    let shot = out.join("replay.png");
    crate::story_render::write_png(&shot, &rgba, width, height)?;
    let saved = image::open(bundle_dir.join("screenshot.png")).context("the bundle's screenshot")?.to_rgba8();
    let (differing, max_delta, diff) = if saved.dimensions() == (width, height) {
        compare(saved.as_raw(), &rgba)
    } else {
        ((width * height) as usize, 255, None)
    };
    let diff_file = match diff {
        Some(image) => {
            let file = out.join("replay-diff.png");
            crate::story_render::write_png(&file, &image, width, height)?;
            Some(file.to_string_lossy().into_owned())
        }
        None => None,
    };
    let replayed = Replayed {
        frame: play.frame(),
        time: play.time(),
        saved_time: bundle["moment"]["time"].as_f64().unwrap_or(f64::NAN),
        same: differing == 0,
        differing,
        max_delta,
        screenshot: shot.to_string_lossy().into_owned(),
        diff: diff_file,
    };
    let mut reply = serde_json::to_value(&replayed)?;
    reply["type"] = json!("replayed");
    std::fs::write(out.join("replay.json"), serde_json::to_string_pretty(&reply)?)?;
    eprintln!(
        "r-interface play: replayed {} frames to {:.3} s: {}",
        replayed.frame,
        replayed.time,
        if replayed.same { "the same frame as the bundle's screenshot".to_string() } else { format!("{} pixels differ from the bundle's screenshot (up to {})", replayed.differing, replayed.max_delta) }
    );
    if options.session {
        super::stdio::serve(&mut play, &replay_options, Some(reply))
    } else {
        super::stdio::reply(&reply);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_is_named_by_its_utc_moment_and_frame() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_427), (2025, 12, 5));
        let dir = bundle_dir(Path::new("flags"), 42);
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with("-f42") && name.len() == "20261205-101500-f42".len(), "{name}");
    }

    #[test]
    fn history_keeps_the_window_and_a_little_more() {
        let mut history = History::default();
        for frame in 0..60 * 40 {
            history.push(FrameRecord { frame, time: frame as f64 / 60.0, ..Default::default() });
        }
        let first = history.frames().front().unwrap().time;
        assert!((39.98 - first - WINDOW_SECONDS - 5.0).abs() < 0.05, "kept from {first}");
        let last = history.last(WINDOW_SECONDS);
        assert!((last.first().unwrap().time - (39.983 - WINDOW_SECONDS)).abs() < 0.02);
    }

    #[test]
    fn frames_compare_pixel_by_pixel() {
        let saved = [10, 20, 30, 255, 0, 0, 0, 255];
        assert_eq!(compare(&saved, &saved).0, 0);
        let (differing, max_delta, image) = compare(&saved, &[10, 20, 33, 255, 0, 0, 0, 255]);
        assert_eq!((differing, max_delta), (1, 3));
        assert_eq!(&image.unwrap()[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn the_build_names_the_engine_and_r_object_commits() {
        let build = build_info();
        assert!(build["engine"].as_str().is_some_and(|commit| commit.len() == 40), "{build}");
        assert!(build["r-object"].as_str().is_some_and(|commit| commit.len() == 40), "{build}");
    }

    #[test]
    fn a_logged_frame_keeps_its_input_and_leaves_out_what_it_lacks() {
        let frame = LoggedFrame { dt: 0.016, display: true, server: None, events: vec![json!({"type": "key", "key": "W", "down": true})], evals: Vec::new(), drawn: false, clocks: Default::default() };
        let text = serde_json::to_string(&frame).unwrap();
        assert!(!text.contains("evals") && !text.contains("drawn") && !text.contains("server"), "{text}");
        assert_eq!(serde_json::from_str::<LoggedFrame>(&text).unwrap(), frame);
        let drawn = LoggedFrame { evals: vec![("server".into(), "return 1".into())], drawn: true, ..frame };
        assert_eq!(serde_json::from_str::<LoggedFrame>(&serde_json::to_string(&drawn).unwrap()).unwrap(), drawn);
        let plain: LoggedFrame = serde_json::from_str(r#"{"dt":0.0167}"#).unwrap();
        assert!(!plain.display && plain.events.is_empty() && !plain.drawn);
    }
}
