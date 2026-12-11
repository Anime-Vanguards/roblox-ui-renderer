//! Test captures of the app's own frames, never the screen. With any of these set the window opens off the screen, out of
//! the taskbar, and never takes the focus:
//!
//! - `R_INTERFACE_TEST_SCREENSHOT=<png>`: once the story list and the story have settled for a second, the window's frame is saved
//!   there and the window closes.
//! - `R_INTERFACE_TEST_WINDOW=<W>x<H>[@<density>]`: the window's size in UI points, and its pixels per point (default: the display's).
//!   Alone it only opens the window off the screen at that size (a desktop replay's timings, `--actions`, without a
//!   window on the screen).
//! - `R_INTERFACE_TEST_UI=<file.json>`: UI input played once everything has settled, in UI points, each step at `t` seconds:
//!   `{"t": 0.5, "move": [x, y]}`, `{"t": 1, "click": [x, y]}` (pressed, then released a frame later), `{"t": 1.5,
//!   "wheel": notches}` (the mouse wheel where the pointer is; negative turns it towards the user),
//!   `{"t": 1, "down": [x, y]}` and `{"t": 1.2, "up": [x, y]}` (a press held from one to the other),
//!   `{"t": 1.5, "key": "Ctrl+4"}` (a key pressed and released, with any of Ctrl, Shift and Alt), `{"t": 2, "shot": "<png>"}`
//!   (the window's frame), `{"t": 2, "png": "<png>"}` (the preview's pixels, as Export PNG saves
//!   them), `{"t": 3, "settle": true}` (the script waits, frames unrecorded, until the story has loaded and settled again),
//!   `{"t": 1, "hover": ["<path>", ...]}` (files dragged over the window until the next `hover`; `[]` they leave),
//!   `{"t": 2, "drop": ["<path>", ...]}` (files dropped on the window, which ends their drag), `{"t": 2, "window": [w, h]}`
//!   (the window's inner size in UI points, as a drag of its edge leaves it), and the app's own steps
//!   (`device`, `inspect`, `output`, `pane`, `icons`: app.rs `script_step`). The window closes half a second after the last.
//!   Time runs on a fixed 60 fps clock: every frame moves the app and the story on by 1/60 s, the story in lockstep with the
//!   frames, however long a frame takes to draw or save.
//! - `R_INTERFACE_TEST_RECORD=<file>`: every frame of the `R_INTERFACE_TEST_UI` script, the pointer drawn, as a lossless 60 fps video
//!   (ffmpeg: `R_INTERFACE_FFMPEG`, else the one on the PATH).
//! - `R_INTERFACE_TEST_FRAMES=<file>`: the app's own time per frame, for timing replays: a line per frame with the interval since
//!   the last, the previous update's time and eframe's CPU time for the previous display callback (ms, tab-separated),
//!   written when the window closes. Stderr says when the first frame and the first frame with the story were painted.

use std::{
    collections::VecDeque,
    io::Write,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use egui::{Color32, Pos2, Vec2};
use serde_json::Value;

/// One frame of the fixed clock
pub(super) const FRAME: f64 = 1.0 / 60.0;

/// What a screenshot was asked for
#[derive(Clone, Debug, PartialEq)]
enum Shot {
    /// R_INTERFACE_TEST_SCREENSHOT: save and close
    Final(PathBuf),
    /// A script's `shot`
    Still(PathBuf),
    /// A recorded frame
    Record,
}

/// A step of the UI script that the app carries out (the rest are input, shots and waits, handled here)
pub(super) enum AppStep {
    /// Export the preview's pixels (`png`)
    Png(PathBuf),
    /// The app's own steps, as written (app.rs `script_step`)
    Other(Value),
}

struct Script {
    steps: Vec<(f64, Value)>,
    next: usize,
    /// Fixed-clock frames played since the script began (pauses while settling)
    frame: u64,
    /// Waiting for the story to settle (`settle`)
    settling: bool,
    /// A press to release on the next frame (a click)
    release: Option<Pos2>,
    /// A key to release on the next frame
    release_key: Option<(egui::Key, egui::Modifiers)>,
    end: Option<f64>,
}

pub(super) struct Capture {
    screenshot: Option<PathBuf>,
    window: Option<(Vec2, Option<f32>)>,
    sized: u8,
    script: Option<Script>,
    record: Option<PathBuf>,
    recorder: Option<Recorder>,
    settled: Option<Instant>,
    requested: bool,
    pointer: Option<Pos2>,
    /// Steps due this frame for the app (taken by `take_app_steps`)
    app_steps: VecDeque<AppStep>,
    /// Input to put in the next frame's raw input
    events: Vec<egui::Event>,
    /// The files dragged over the window (`hover`; kept in every frame's raw input until the next) and dropped (`drop`; in
    /// the next frame's), as egui-winit reports a drag from the system
    hovered: Vec<PathBuf>,
    dropped: Vec<PathBuf>,
    closing: bool,
    /// A recorded frame's screenshot not back yet: the clock holds until it is (egui's readback can answer two requests
    /// with one frame, which would record a frame twice and lose the next)
    outstanding: bool,
    /// The real time the fixed clock's zero stands for, from the frame it took over (or took over again after a settle)
    clock_base: Option<f64>,
}

impl Capture {
    pub fn from_env() -> Option<Self> {
        let given = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let screenshot = given("R_INTERFACE_TEST_SCREENSHOT");
        let record = given("R_INTERFACE_TEST_RECORD");
        let script = given("R_INTERFACE_TEST_UI").map(|path| match load_script(&path) {
            Ok(steps) => Script { steps, next: 0, frame: 0, settling: false, release: None, release_key: None, end: None },
            Err(error) => {
                eprintln!("r-interface: R_INTERFACE_TEST_UI {}: {error}", path.display());
                std::process::exit(2);
            }
        });
        let window = std::env::var("R_INTERFACE_TEST_WINDOW").ok().and_then(|text| parse_window(&text));
        if screenshot.is_none() && script.is_none() && record.is_none() && window.is_none() {
            return None;
        }
        Some(Capture {
            screenshot,
            window,
            sized: 0,
            script,
            record,
            recorder: None,
            settled: None,
            requested: false,
            pointer: None,
            app_steps: VecDeque::new(),
            events: Vec::new(),
            hovered: Vec::new(),
            dropped: Vec::new(),
            closing: false,
            outstanding: false,
            clock_base: None,
        })
    }

    /// Whether test captures run (the window opens off the screen)
    pub fn active() -> bool {
        ["R_INTERFACE_TEST_SCREENSHOT", "R_INTERFACE_TEST_UI", "R_INTERFACE_TEST_RECORD", "R_INTERFACE_TEST_WINDOW"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    }

    /// The window a test capture asks for (`R_INTERFACE_TEST_WINDOW`): its inner size in UI points, and its pixels per point
    /// when it names them
    pub fn window() -> Option<(Vec2, Option<f32>)> {
        std::env::var("R_INTERFACE_TEST_WINDOW").ok().and_then(|text| parse_window(&text))
    }

    /// The window's first inner size, in the display's points (the density is set once it is open)
    pub fn initial_size() -> Option<Vec2> {
        let (size, density) = Self::window()?;
        Some(size * density.unwrap_or(1.0))
    }

    /// Whether time runs on the fixed clock: the script has begun and is not waiting to settle
    pub fn fixed(&self) -> bool {
        self.script.as_ref().is_some_and(|script| self.settled_once() && !script.settling)
    }

    fn settled_once(&self) -> bool {
        self.requested || self.script.as_ref().is_some_and(|script| script.next > 0 || script.frame > 0)
    }

    /// Whether the clock holds this frame, waiting for the last recorded frame's screenshot (nothing moves on)
    pub fn holding(&self) -> bool {
        self.outstanding
    }

    /// The fixed clock's time, for egui (its own animations and double clicks)
    pub fn time(&self) -> Option<f64> {
        self.script.as_ref().filter(|_| self.fixed()).map(|script| script.frame as f64 * FRAME)
    }

    /// The raw input of the next frame: the script's pointer and keys, the fixed clock's time
    pub fn hook(&mut self, raw: &mut egui::RawInput) {
        raw.events.append(&mut self.events);
        if self.script.is_some() {
            raw.hovered_files = self.hovered.iter().map(|path| egui::HoveredFile { path: Some(path.clone()), ..Default::default() }).collect();
            raw.dropped_files.extend(self.dropped.drain(..).map(|path| egui::DroppedFile { path: Some(path), ..Default::default() }));
        }
        raw.time = self.clock(raw.time);
        if self.time().is_some() {
            raw.predicted_dt = FRAME as f32;
        }
    }

    /// egui's time for a frame whose real time is `real`: the fixed clock's, counted on from the real time it took over
    /// at. It never runs back: egui steps its animations by the time since their last frame, and a clock that jumped back
    /// to the script's zero (from the real time the window had run before the script began, or before a settle) flipped
    /// every animation to its other end, a flash of open panes at the start of each recording.
    fn clock(&mut self, real: Option<f64>) -> Option<f64> {
        let Some(time) = self.time() else {
            self.clock_base = None;
            return real;
        };
        let base = *self.clock_base.get_or_insert(real.unwrap_or(0.0) - time);
        Some(base + time)
    }

    pub fn take_app_steps(&mut self) -> Vec<AppStep> {
        self.app_steps.drain(..).collect()
    }

    /// One frame: sizes the window, waits for the app to settle, plays the script, asks for this frame's screenshots and
    /// saves the ones that came back. `settled`: no stories, story or images loading. True when a frame of the script's
    /// fixed clock was played (the story then moves on a frame too).
    pub fn step(&mut self, ctx: &egui::Context, settled: bool) -> bool {
        if self.screenshot.is_none() && self.script.is_none() && self.sized >= 3 {
            // (R_INTERFACE_TEST_WINDOW alone: the window is sized and the app runs as ever)
            return false;
        }
        ctx.request_repaint();
        // A pass egui runs again (a discard: its layout changed) is not a frame: the clock, the input and the screenshots
        // go with the pass that is painted, or two screenshots would show one painted frame and a script frame none
        if ctx.will_discard() {
            return false;
        }
        if self.sized < 3 {
            if let Some((size, density)) = self.window {
                if let (Some(density), Some(native)) = (density, ctx.native_pixels_per_point()) {
                    ctx.set_zoom_factor(density / native);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            }
            self.sized += 1;
            return false;
        }
        let images: Vec<(Shot, Arc<egui::ColorImage>)> = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Screenshot { image, user_data, .. } => user_data
                        .data
                        .as_ref()
                        .and_then(|data| data.downcast_ref::<Shot>())
                        .map(|shot| (shot.clone(), image.clone())),
                    _ => None,
                })
                .collect()
        });
        for (shot, image) in images {
            match shot {
                Shot::Final(path) => {
                    save(&path, &image);
                    self.close(ctx);
                    return false;
                }
                Shot::Still(path) => save(&path, &image),
                Shot::Record => {
                    self.outstanding = false;
                    if let Some(recorder) = self.recorder_for(&image) {
                        recorder.push(image);
                    }
                }
            }
        }
        if self.closing || self.outstanding {
            return false;
        }
        if !settled {
            self.settled = None;
        }
        let ready = settled && self.settled.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(1);
        if let Some(path) = self.screenshot.clone().filter(|_| self.script.is_none()) {
            if ready && !self.requested {
                self.requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(Shot::Final(path))));
            }
            return false;
        }
        let begun = self.settled_once();
        let recording = self.record.is_some();
        let Some(script) = self.script.as_mut() else { return false };
        if !begun && !ready {
            return false;
        }
        if script.settling {
            if !ready {
                return false;
            }
            script.settling = false;
        }
        let now = script.frame as f64 * FRAME;
        if let Some(position) = script.release.take() {
            self.events.push(button(position, false));
        }
        if let Some((key, modifiers)) = script.release_key.take() {
            self.events.push(egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
        }
        while script.next < script.steps.len() && script.steps[script.next].0 <= now + 1e-9 {
            let step = script.steps[script.next].1.clone();
            script.next += 1;
            let point = |key: &str| {
                step[key].as_array().map(|xy| Pos2::new(xy[0].as_f64().unwrap_or(0.0) as f32, xy[1].as_f64().unwrap_or(0.0) as f32))
            };
            if let Some(position) = point("move") {
                self.pointer = Some(position);
                self.events.push(egui::Event::PointerMoved(position));
            } else if let Some(position) = point("click") {
                self.pointer = Some(position);
                self.events.push(egui::Event::PointerMoved(position));
                self.events.push(button(position, true));
                script.release = Some(position);
            } else if let Some(position) = point("down") {
                // (a press held until an `up` step)
                self.pointer = Some(position);
                self.events.push(egui::Event::PointerMoved(position));
                self.events.push(button(position, true));
            } else if let Some(position) = point("up") {
                self.pointer = Some(position);
                self.events.push(egui::Event::PointerMoved(position));
                self.events.push(button(position, false));
            } else if let Some(text) = step["key"].as_str() {
                match parse_key(text) {
                    Some((key, modifiers)) => {
                        self.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
                        script.release_key = Some((key, modifiers));
                    }
                    None => eprintln!("r-interface: R_INTERFACE_TEST_UI: no key {text:?}"),
                }
            } else if let Some(notches) = step["wheel"].as_f64() {
                let delta = Vec2::new(0.0, notches as f32);
                self.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, modifiers: Default::default() });
            } else if let Some(path) = step["shot"].as_str() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(Shot::Still(path.into()))));
            } else if let Some(path) = step["png"].as_str() {
                self.app_steps.push_back(AppStep::Png(path.into()));
            } else if let Some(paths) = step["hover"].as_array() {
                self.hovered = paths.iter().filter_map(Value::as_str).map(PathBuf::from).collect();
            } else if let Some(paths) = step["drop"].as_array() {
                self.hovered.clear();
                self.dropped = paths.iter().filter_map(Value::as_str).map(PathBuf::from).collect();
            } else if let Some(size) = point("window") {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size.to_vec2()));
            } else if step["settle"] == true {
                script.settling = true;
                // (the frames while it settles are not recorded, and its clock stands still)
                self.settled = None;
                return false;
            } else {
                self.app_steps.push_back(AppStep::Other(step));
            }
        }
        if script.next >= script.steps.len() {
            let end = *script.end.get_or_insert(now + 0.5);
            if now >= end {
                self.close(ctx);
                return false;
            }
        }
        if recording {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(Shot::Record)));
        }
        script.frame += 1;
        self.outstanding = recording;
        true
    }

    /// The pointer the script moves, drawn over everything while recording (the screen's pointer is not in the frame)
    pub fn paint_pointer(&self, ctx: &egui::Context) {
        let (Some(position), true) = (self.pointer, self.record.is_some()) else { return };
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::new("r-interface-test-pointer")));
        // A standard arrow pointer, 19 points tall
        let shape = [(0.0, 0.0), (0.0, 16.0), (4.0, 12.5), (7.0, 19.0), (9.5, 18.0), (6.5, 11.5), (11.5, 11.5)];
        let points: Vec<Pos2> = shape.iter().map(|&(x, y)| position + Vec2::new(x, y)).collect();
        painter.add(egui::Shape::convex_polygon(points.clone(), Color32::BLACK, egui::Stroke::NONE));
        // (the white body inset by a point inside the black outline)
        let inner = [(1.2, 2.8), (1.2, 13.4), (4.4, 10.3), (7.6, 17.3), (8.4, 17.0), (5.2, 10.3), (8.8, 10.3)];
        let inner: Vec<Pos2> = inner.iter().map(|&(x, y)| position + Vec2::new(x, y)).collect();
        painter.add(egui::Shape::convex_polygon(inner, Color32::WHITE, egui::Stroke::NONE));
    }

    fn recorder_for(&mut self, image: &egui::ColorImage) -> Option<&Recorder> {
        if self.recorder.is_none() {
            let path = self.record.clone()?;
            match Recorder::start(&path, image.size) {
                Ok(recorder) => self.recorder = Some(recorder),
                Err(error) => {
                    eprintln!("r-interface: R_INTERFACE_TEST_RECORD: {error}");
                    self.record = None;
                    return None;
                }
            }
        }
        self.recorder.as_ref()
    }

    fn close(&mut self, ctx: &egui::Context) {
        self.closing = true;
        // (a frame asked for before the close and saved after it starts no second recording over the first)
        self.record = None;
        if let Some(recorder) = self.recorder.take() {
            recorder.finish();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

fn button(position: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos: position, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

fn save(path: &std::path::Path, image: &egui::ColorImage) {
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match crate::story_render::write_png(path, &rgba, image.size[0] as u32, image.size[1] as u32) {
        Ok(()) => eprintln!("r-interface: saved {}", path.display()),
        Err(error) => eprintln!("r-interface: {}: {error:#}", path.display()),
    }
}

/// A key as a script names it: `F9`, `Ctrl+4`, `Ctrl+Shift+P` (egui's key names, after any of Ctrl, Shift and Alt)
fn parse_key(text: &str) -> Option<(egui::Key, egui::Modifiers)> {
    let mut modifiers = egui::Modifiers::NONE;
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = egui::Key::from_name(parts.pop()?)?;
    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" | "command" => modifiers |= egui::Modifiers::COMMAND,
            "shift" => modifiers.shift = true,
            "alt" => modifiers.alt = true,
            _ => return None,
        }
    }
    Some((key, modifiers))
}

/// `<W>x<H>[@<density>]`
fn parse_window(text: &str) -> Option<(Vec2, Option<f32>)> {
    let (size, density) = match text.split_once('@') {
        Some((size, density)) => (size, Some(density.trim().parse::<f32>().ok().filter(|d| *d > 0.0)?)),
        None => (text, None),
    };
    let (width, height) = size.split_once(['x', 'X'])?;
    Some((Vec2::new(width.trim().parse().ok()?, height.trim().parse().ok()?), density))
}

fn load_script(path: &std::path::Path) -> Result<Vec<(f64, Value)>, String> {
    let value: Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut steps: Vec<(f64, Value)> = value
        .as_array()
        .ok_or("expected an array of steps")?
        .iter()
        .map(|step| (step["t"].as_f64().unwrap_or(0.0), step.clone()))
        .collect();
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(steps)
}

/// `R_INTERFACE_TEST_FRAMES`: the app's time per frame, saved when the app closes
pub(super) struct FrameLog {
    path: PathBuf,
    rows: Vec<[f64; 3]>,
    story_shown: bool,
}

impl FrameLog {
    pub fn from_env() -> Option<Self> {
        let path = std::env::var_os("R_INTERFACE_TEST_FRAMES").filter(|value| !value.is_empty())?;
        Some(FrameLog { path: path.into(), rows: Vec::new(), story_shown: false })
    }

    /// At the start of an update: the interval since the last, the previous update's time and eframe's CPU time for the
    /// previous callback, and whether the story's pixels were in the frame painted last
    pub fn frame(&mut self, interval_ms: f64, update_ms: Option<f64>, callback_ms: Option<f64>, story: bool) {
        if self.rows.len() == 1 {
            eprintln!("r-interface: first frame painted");
        }
        if story && !self.story_shown {
            self.story_shown = true;
            eprintln!("r-interface: story shown");
        }
        self.rows.push([interval_ms, update_ms.unwrap_or(f64::NAN), callback_ms.unwrap_or(f64::NAN)]);
    }
}

impl Drop for FrameLog {
    fn drop(&mut self) {
        let text: String = self.rows.iter().map(|[a, b, c]| format!("{a:.4}\t{b:.4}\t{c:.4}\n")).collect();
        if let Err(error) = std::fs::write(&self.path, text) {
            eprintln!("r-interface: R_INTERFACE_TEST_FRAMES {}: {error}", self.path.display());
        }
    }
}

/// Frames to ffmpeg's stdin on a thread of their own, as a lossless 60 fps video
struct Recorder {
    frames: mpsc::SyncSender<Arc<egui::ColorImage>>,
    thread: std::thread::JoinHandle<()>,
}

impl Recorder {
    fn start(path: &std::path::Path, size: [usize; 2]) -> Result<Self, String> {
        let ffmpeg = std::env::var_os("R_INTERFACE_FFMPEG").map(PathBuf::from).unwrap_or_else(|| "ffmpeg".into());
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // (x264's threads sized to the frame as `r-interface sequence` sizes them: its default, one and a half per CPU, only holds
        // more frames)
        let threads = crate::sequence::x264_threads(size[0] as u64 * size[1] as u64).to_string();
        let mut child = std::process::Command::new(ffmpeg)
            .args(["-y", "-loglevel", "error", "-filter_threads", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
            .arg(format!("{}x{}", size[0], size[1]))
            .args(["-framerate", "60", "-i", "-", "-c:v", "libx264rgb", "-preset", "ultrafast", "-qp", "0", "-threads", &threads])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| format!("ffmpeg: {error}"))?;
        let mut stdin = child.stdin.take().ok_or("ffmpeg: no stdin")?;
        let (frames, receiver) = mpsc::sync_channel::<Arc<egui::ColorImage>>(8);
        let path = path.to_path_buf();
        let thread = std::thread::spawn(move || {
            let mut count = 0;
            for image in receiver {
                let bytes: Vec<u8> = image.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
                if stdin.write_all(&bytes).is_err() {
                    break;
                }
                count += 1;
            }
            drop(stdin);
            let _ = child.wait();
            eprintln!("r-interface: recorded {count} frames to {}", path.display());
        });
        Ok(Recorder { frames, thread })
    }

    fn push(&self, image: Arc<egui::ColorImage>) {
        let _ = self.frames.send(image);
    }

    fn finish(self) {
        drop(self.frames);
        let _ = self.thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `key` step names a key as egui does, after any of Ctrl, Shift and Alt
    #[test]
    fn a_key_step_reads_its_modifiers_and_key() {
        assert_eq!(parse_key("Ctrl+1"), Some((egui::Key::Num1, egui::Modifiers::COMMAND)));
        assert_eq!(parse_key("ctrl + F6"), Some((egui::Key::F6, egui::Modifiers::COMMAND)));
        assert_eq!(parse_key("F9"), Some((egui::Key::F9, egui::Modifiers::NONE)));
        let shift_alt = egui::Modifiers { shift: true, alt: true, ..egui::Modifiers::NONE };
        assert_eq!(parse_key("Shift+Alt+P"), Some((egui::Key::P, shift_alt)));
        assert_eq!(parse_key("Hyper+P"), None);
        assert_eq!(parse_key("Ctrl+NoSuchKey"), None);
    }

    /// egui's time runs on from the real time when the script begins and after a settle, a frame at a time while it
    /// plays (never back: a jump back flips egui's animations)
    #[test]
    fn the_fixed_clock_never_runs_back() {
        let script = Script { steps: Vec::new(), next: 0, frame: 0, settling: false, release: None, release_key: None, end: None };
        let mut capture = Capture {
            screenshot: None,
            window: None,
            sized: 3,
            script: Some(script),
            record: None,
            recorder: None,
            settled: None,
            requested: false,
            pointer: None,
            app_steps: VecDeque::new(),
            events: Vec::new(),
            hovered: Vec::new(),
            dropped: Vec::new(),
            closing: false,
            outstanding: false,
            clock_base: None,
        };
        let frame = |capture: &mut Capture, frame: u64, settling: bool, real: f64| {
            let script = capture.script.as_mut().unwrap();
            (script.frame, script.settling) = (frame, settling);
            capture.clock(Some(real)).unwrap()
        };
        let near = |got: f64, want: f64| assert!((got - want).abs() < 1e-9, "{got} against {want}");
        // Not begun: the real time
        near(frame(&mut capture, 0, false, 5.0), 5.0);
        capture.requested = true;
        // Begun at real time 5.5: on from there, a frame at a time, whatever the real time does
        near(frame(&mut capture, 0, false, 5.5), 5.5);
        near(frame(&mut capture, 1, false, 5.51), 5.5 + FRAME);
        near(frame(&mut capture, 30, false, 9.0), 5.5 + 30.0 * FRAME);
        // Settling: the real time, which is past the fixed clock's; resumed: on from the real time again
        near(frame(&mut capture, 30, true, 9.2), 9.2);
        near(frame(&mut capture, 30, false, 9.3), 9.3);
        near(frame(&mut capture, 31, false, 9.31), 9.3 + FRAME);
    }
}
