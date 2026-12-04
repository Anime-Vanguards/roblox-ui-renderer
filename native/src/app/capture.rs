//! Test captures of the app's own frames, never the screen. With any of these set the window opens off the screen, out of
//! the taskbar, and never takes the focus:
//!
//! - `RUR_TEST_SCREENSHOT=<png>`: once the story list and the story have settled for a second, the window's frame is saved
//!   there and the window closes.
//! - `RUR_TEST_WINDOW=<W>x<H>[@<density>]`: the window's size in UI points, and its pixels per point (default: the display's).
//!   Alone it only opens the window off the screen at that size (a desktop replay's timings, `--actions`, without a
//!   window on the screen).
//! - `RUR_TEST_UI=<file.json>`: UI input played once everything has settled, in UI points, each step at `t` seconds:
//!   `{"t": 0.5, "move": [x, y]}`, `{"t": 1, "click": [x, y]}` (pressed, then released a frame later), `{"t": 1.5,
//!   "wheel": notches}` (the mouse wheel where the pointer is; negative turns it towards the user),
//!   `{"t": 2, "shot": "<png>"}` (the window's frame), `{"t": 2, "png": "<png>"}` (the preview's pixels, as Export PNG saves
//!   them), `{"t": 3, "settle": true}` (the script waits, frames unrecorded, until the story has loaded and settled again),
//!   `{"t": 1, "hover": ["<path>", ...]}` (files dragged over the window until the next `hover`; `[]` they leave),
//!   `{"t": 2, "drop": ["<path>", ...]}` (files dropped on the window, which ends their drag), and the app's own steps
//!   (`device`, `inspect`: app.rs `script_step`). The window closes half a second after the last.
//!   Time runs on a fixed 60 fps clock: every frame moves the app and the story on by 1/60 s, the story in lockstep with the
//!   frames, however long a frame takes to draw or save.
//! - `RUR_TEST_RECORD=<file>`: every frame of the `RUR_TEST_UI` script, the pointer drawn, as a lossless 60 fps video
//!   (ffmpeg: `RUR_FFMPEG`, else the one on the PATH).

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
    /// RUR_TEST_SCREENSHOT: save and close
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
}

impl Capture {
    pub fn from_env() -> Option<Self> {
        let given = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let screenshot = given("RUR_TEST_SCREENSHOT");
        let record = given("RUR_TEST_RECORD");
        let script = given("RUR_TEST_UI").map(|path| match load_script(&path) {
            Ok(steps) => Script { steps, next: 0, frame: 0, settling: false, release: None, end: None },
            Err(error) => {
                eprintln!("rur-native: RUR_TEST_UI {}: {error}", path.display());
                std::process::exit(2);
            }
        });
        let window = std::env::var("RUR_TEST_WINDOW").ok().and_then(|text| parse_window(&text));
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
        })
    }

    /// Whether test captures run (the window opens off the screen)
    pub fn active() -> bool {
        ["RUR_TEST_SCREENSHOT", "RUR_TEST_UI", "RUR_TEST_RECORD", "RUR_TEST_WINDOW"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    }

    /// The window's first inner size, in the display's points (the density is set once it is open)
    pub fn initial_size() -> Option<Vec2> {
        let (size, density) = std::env::var("RUR_TEST_WINDOW").ok().and_then(|text| parse_window(&text))?;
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
        if let Some(time) = self.time() {
            raw.time = Some(time);
            raw.predicted_dt = FRAME as f32;
        }
    }

    pub fn take_app_steps(&mut self) -> Vec<AppStep> {
        self.app_steps.drain(..).collect()
    }

    /// One frame: sizes the window, waits for the app to settle, plays the script, asks for this frame's screenshots and
    /// saves the ones that came back. `settled`: no stories, story or images loading. True when a frame of the script's
    /// fixed clock was played (the story then moves on a frame too).
    pub fn step(&mut self, ctx: &egui::Context, settled: bool) -> bool {
        if self.screenshot.is_none() && self.script.is_none() && self.sized >= 3 {
            // (RUR_TEST_WINDOW alone: the window is sized and the app runs as ever)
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
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::new("rur-test-pointer")));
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
                    eprintln!("rur-native: RUR_TEST_RECORD: {error}");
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
        Ok(()) => eprintln!("rur-native: saved {}", path.display()),
        Err(error) => eprintln!("rur-native: {}: {error:#}", path.display()),
    }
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

/// Frames to ffmpeg's stdin on a thread of their own, as a lossless 60 fps video
struct Recorder {
    frames: mpsc::SyncSender<Arc<egui::ColorImage>>,
    thread: std::thread::JoinHandle<()>,
}

impl Recorder {
    fn start(path: &std::path::Path, size: [usize; 2]) -> Result<Self, String> {
        let ffmpeg = std::env::var_os("RUR_FFMPEG").map(PathBuf::from).unwrap_or_else(|| "ffmpeg".into());
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // (x264's threads sized to the frame as `rur sequence` sizes them: its default, one and a half per CPU, only holds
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
            eprintln!("rur-native: recorded {count} frames to {}", path.display());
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
