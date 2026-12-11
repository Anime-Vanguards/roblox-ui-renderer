//! The desktop storybook's window as a program that starts it sees it, run off the screen through the app's test captures
//! (src/app/capture.rs: `R_INTERFACE_TEST_WINDOW`, `R_INTERFACE_TEST_UI`): the host channel's lines (`--host`), app mode's window with
//! nothing but the story (`--app`), and, beside them, the stdio session's replies, which stay as they were for a client
//! that doesn't ask for output.
//!
//! The window tests need a desktop session and a GPU; on Linux without a display they say so and pass. CI doesn't run this
//! target.

use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

const PREFIX: &str = "@@R-INTERFACE ";
/// How long a test waits for a line it expects (a cold engine start under a busy machine included)
const PATIENCE: Duration = Duration::from_secs(120);

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn fixtures() -> PathBuf {
    repo().join("native/tests/fixtures")
}

fn story() -> PathBuf {
    fixtures().join("ReplicatedStorage/Host.story.luau")
}

fn desktop() -> bool {
    if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("no display: the storybook's window can't open here, skipped");
        return false;
    }
    true
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("r-interface-window-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A child whose `@@R-INTERFACE ` lines are read as JSON on a thread of their own; killed when dropped
struct Running {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<Value>,
    /// Every line read so far, in order
    seen: Vec<Value>,
    stderr: PathBuf,
}

impl Running {
    fn spawn(mut command: Command, dir: &Path) -> Running {
        let stderr = dir.join("stderr.txt");
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&stderr).unwrap())
            .spawn()
            .expect("r-interface starts");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(json) = line.strip_prefix(PREFIX) {
                    let value: Value = serde_json::from_str(json).unwrap_or_else(|error| panic!("{error}: {json}"));
                    if send.send(value).is_err() {
                        break;
                    }
                }
            }
        });
        Running { child, stdin, lines, seen: Vec::new(), stderr }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// The next line that `wanted` matches (the lines before it are kept in `seen`)
    fn next(&mut self, what: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    self.seen.push(line.clone());
                    if wanted(&line) {
                        return line;
                    }
                }
                Err(_) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    panic!(
                        "no {what} within {PATIENCE:?}; lines: {:#?}\nstderr:\n{}",
                        self.seen,
                        std::fs::read_to_string(&self.stderr).unwrap_or_default()
                    );
                }
            }
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The storybook on `--story story`, its window off the screen, with `args` and the UI script `script`
fn storybook(dir: &Path, story: &Path, args: &[&str], script: &Value, window: &str) -> Running {
    let script_file = dir.join("script.json");
    std::fs::write(&script_file, serde_json::to_vec(script).unwrap()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_r-interface"));
    command
        .current_dir(repo())
        .arg("--repo")
        .arg(repo())
        // (a project of its own: the checkout's default is the game beside it, which a scratch checkout doesn't have)
        .arg("--project")
        .arg(fixtures())
        .arg("--roots")
        .arg(fixtures())
        .arg("--story")
        .arg(story)
        .arg("--out")
        .arg(dir.join("out"))
        .args(["--offline", "--no-snapshots"])
        .args(args)
        .env("R_INTERFACE_TEST_UI", &script_file)
        .env("R_INTERFACE_TEST_WINDOW", window)
        .env("R_INTERFACE_NO_ACTIVATE", "1");
    Running::spawn(command, dir)
}

fn printed(text: &'static str) -> impl Fn(&Value) -> bool {
    move |line| line["type"] == "output" && line["kind"] == "print" && line["message"] == text
}

/// `--host`: the story's lines go out from its mount on, files dragged over and dropped on the window go out with their
/// paths, and the parent's `control` sets a control without opening the story again (no second mount line) while its
/// `reload` opens it again with the control's value; a line that is no command, or a control the story doesn't have, is
/// answered with an error line
#[test]
fn the_host_channel_carries_the_story_s_lines_files_and_commands() {
    if !desktop() {
        return;
    }
    let dir = scratch("host");
    let a = dir.join("drag me.png").to_string_lossy().into_owned();
    let b = dir.join("other.txt").to_string_lossy().into_owned();
    let script = json!([
        { "t": 0.5, "hover": [a, b] },
        { "t": 1.0, "hover": [] },
        { "t": 1.5, "hover": [a] },
        { "t": 2.0, "drop": [a] },
        // (the window stays open until the test ends it)
        { "t": 3600, "move": [0, 0] }
    ]);
    let mut storybook = storybook(&dir, &story(), &["--host", "--viewport", "400x240", "--scale", "1"], &script, "900x640@1");
    let mount = storybook.next("the mount's print", printed("mounted with Start"));
    assert!(mount["time"].is_number(), "{mount}");
    // The files, in the order the window saw them
    let files: Vec<Value> = (0..5)
        .map(|_| storybook.next("a file line", |line| line["type"] == "hover" || line["type"] == "drop"))
        .collect();
    assert_eq!(
        files,
        [
            json!({ "type": "hover", "paths": [a, b] }),
            json!({ "type": "hover", "paths": [] }),
            json!({ "type": "hover", "paths": [a] }),
            json!({ "type": "hover", "paths": [] }),
            json!({ "type": "drop", "paths": [a] }),
        ]
    );
    assert!(!Path::new(&a).exists(), "a dropped path is passed on, never opened or made");
    // A control, set without a remount
    storybook.send(r#"{"cmd":"control","path":["Label"],"value":"Changed"}"#);
    let changed = storybook.next("the control's print", printed("label Changed"));
    assert!(changed["time"].as_f64() >= mount["time"].as_f64());
    let mounts = storybook.seen.iter().filter(|line| line["message"].as_str().is_some_and(|text| text.starts_with("mounted with"))).count();
    assert_eq!(mounts, 1, "a control opens nothing again: {:#?}", storybook.seen);
    // Reload: the story opens again, its control as the parent set it
    storybook.send(r#"{"cmd":"reload"}"#);
    storybook.next("the reloaded mount's print", printed("mounted with Changed"));
    // A line that is no command, and a control the story doesn't have: error lines, and the story's next opening is as good
    storybook.send("hello");
    let error = storybook.next("an error line", |line| line["type"] == "error");
    assert!(error["message"].as_str().unwrap().starts_with("not JSON"), "{error}");
    storybook.send(r#"{"cmd":"control","path":["Missing"],"value":1}"#);
    let error = storybook.next("an error line", |line| line["type"] == "error");
    assert_eq!(error["message"], "the story has no control Missing");
    storybook.send(r#"{"cmd":"reload"}"#);
    storybook.next("the mount after the bad control", printed("mounted with Changed"));
    drop(storybook);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--host` on a story whose mount fails: a failed line with the problem card's message, and again for a reload that
/// fails again
#[test]
fn the_host_channel_says_when_the_story_fails() {
    if !desktop() {
        return;
    }
    let dir = scratch("host-fails");
    let fails = fixtures().join("ReplicatedStorage/Fails.story.luau");
    let script = json!([{ "t": 3600, "move": [0, 0] }]);
    let mut storybook = storybook(&dir, &fails, &["--host", "--viewport", "400x240", "--scale", "1"], &script, "900x640@1");
    let failed = storybook.next("a failed line", |line| line["type"] == "failed");
    assert!(failed["message"].as_str().unwrap().contains("this story fails on purpose"), "{failed}");
    storybook.send(r#"{"cmd":"reload"}"#);
    let again = storybook.next("the reload's failed line", |line| line["type"] == "failed");
    assert!(again["message"].as_str().unwrap().contains("this story fails on purpose"), "{again}");
}

/// The stdio session's clients see what they saw before the host channel: a frame or control reply carries no output
/// unless the frame command asks (`"output": true`), and one that asks gets the lines written since
#[test]
fn the_engine_session_sends_output_only_to_a_frame_that_asks() {
    let dir = scratch("session");
    let mut command = Command::new(env!("CARGO_BIN_EXE_r-interface"));
    command
        .current_dir(repo())
        .arg("engine")
        .arg("--repo")
        .arg(repo())
        .arg("--roots")
        .arg(fixtures())
        .arg("--story")
        .arg(story())
        .args(["--viewport", "400x240", "--scale", "1", "--time", "0", "--no-snapshots", "--session", "1"]);
    let mut session = Running::spawn(command, &dir);
    let ready = session.next("ready", |line| line["type"] == "ready");
    let mount = ready["diagnostics"]["output"].as_array().cloned().unwrap_or_default();
    assert!(mount.iter().any(|line| line["message"] == "mounted with Start"), "{ready}");
    let reply = |session: &mut Running, command: Value| {
        session.send(&command.to_string());
        session.next("a reply", |_| true)
    };
    let frame = reply(&mut session, json!({ "cmd": "frame", "dt": 1.0 / 60.0, "events": [] }));
    assert!(frame.get("output").is_none(), "{frame}");
    let control = reply(&mut session, json!({ "cmd": "control", "path": ["Label"], "value": "Changed" }));
    assert!(control.get("output").is_none(), "{control}");
    let event = reply(&mut session, json!({ "cmd": "frame", "dt": 1.0 / 60.0, "events": [{ "type": "control", "path": ["Label"], "value": "Again" }] }));
    assert!(event.get("output").is_none(), "{event}");
    let asked = reply(&mut session, json!({ "cmd": "frame", "dt": 1.0 / 60.0, "events": [], "output": true }));
    let messages: Vec<&str> = asked["output"]["lines"].as_array().unwrap().iter().filter_map(|line| line["message"].as_str()).collect();
    assert_eq!(messages, ["label Changed", "label Again"], "{asked}");
    assert_eq!(asked["output"]["skipped"], 0);
    session.send(r#"{"cmd":"quit"}"#);
    let _ = session.child.wait();
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two pictures of the same pixels: the same size, and no channel of any pixel more than 2 apart (the window draws the
/// story's texture at its own pixels)
fn same_pixels(window: &Path, preview: &Path) {
    let window_image = image::open(window).unwrap_or_else(|error| panic!("{}: {error}", window.display())).into_rgba8();
    let preview_image = image::open(preview).unwrap_or_else(|error| panic!("{}: {error}", preview.display())).into_rgba8();
    assert_eq!(window_image.dimensions(), preview_image.dimensions(), "{} beside {}", window.display(), preview.display());
    let apart = window_image
        .pixels()
        .zip(preview_image.pixels())
        .filter(|(a, b)| a.0.iter().zip(b.0.iter()).take(3).any(|(x, y)| x.abs_diff(*y) > 2))
        .count();
    assert_eq!(apart, 0, "{} pixels of {} differ from the story's {}", apart, window.display(), preview.display());
}

/// Waits for a file the window writes (a script's shot or png)
fn written(path: &Path, storybook: &mut Running) {
    let deadline = Instant::now() + PATIENCE;
    while !path.exists() || std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) == 0 {
        if Instant::now() > deadline || storybook.child.try_wait().ok().flatten().is_some() {
            panic!("{} was never written; stderr:\n{}", path.display(), std::fs::read_to_string(&storybook.stderr).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // (the file is written whole before the next frame; give the writer a moment)
    std::thread::sleep(Duration::from_millis(200));
}

/// `--app`: the window is the story's pixels and nothing else (its frame equals the preview's Export PNG, pixel for
/// pixel, so no top bar, list, panel or status bar is drawn), the story's viewport is the window's size at `--scale`, and
/// a resize opens the story again at the new size with the control the parent set
#[test]
fn app_mode_draws_the_story_alone_and_follows_the_window() {
    if !desktop() {
        return;
    }
    let dir = scratch("app");
    let shot = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let script = json!([
        { "t": 0.1, "shot": shot("window-1.png") },
        { "t": 0.1, "png": shot("story-1.png") },
        { "t": 0.2, "window": [360, 240] },
        { "t": 0.3, "settle": true },
        { "t": 0.4, "shot": shot("window-2.png") },
        { "t": 0.4, "png": shot("story-2.png") },
        { "t": 3600, "move": [0, 0] }
    ]);
    let mut storybook = storybook(&dir, &story(), &["--app", "--host", "--scale", "2"], &script, "480x300@2");
    storybook.next("the mount's print", printed("mounted with Start"));
    storybook.send(r#"{"cmd":"control","path":["Label"],"value":"Changed"}"#);
    storybook.next("the control's print", printed("label Changed"));
    // The window's first size: 480 x 300 points at 2 pixels a point, the story's viewport 480 x 300 at --scale 2
    written(&dir.join("story-1.png"), &mut storybook);
    written(&dir.join("window-1.png"), &mut storybook);
    assert_eq!(image::image_dimensions(dir.join("story-1.png")).unwrap(), (960, 600));
    same_pixels(&dir.join("window-1.png"), &dir.join("story-1.png"));
    // Resized: the story opens again at the new size, its control kept, and fills the window again
    storybook.next("the resized mount's print", printed("mounted with Changed"));
    written(&dir.join("story-2.png"), &mut storybook);
    written(&dir.join("window-2.png"), &mut storybook);
    assert_eq!(image::image_dimensions(dir.join("story-2.png")).unwrap(), (720, 480));
    same_pixels(&dir.join("window-2.png"), &dir.join("story-2.png"));
    let mounts = storybook.seen.iter().filter(|line| line["message"].as_str().is_some_and(|text| text.starts_with("mounted with"))).count();
    assert_eq!(mounts, 2, "a mount at the start and one after the resize: {:#?}", storybook.seen);
    drop(storybook);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--app` with a story that fails: the window shows the problem card on the canvas (and the host channel says it failed)
#[test]
fn app_mode_shows_a_failing_story_s_problem_card() {
    if !desktop() {
        return;
    }
    let dir = scratch("app-fails");
    let shot = dir.join("window.png");
    let script = json!([{ "t": 0.1, "shot": shot.to_string_lossy() }, { "t": 3600, "move": [0, 0] }]);
    let fails = fixtures().join("ReplicatedStorage/Fails.story.luau");
    let mut storybook = storybook(&dir, &fails, &["--app", "--host", "--scale", "1"], &script, "400x300@1");
    let failed = storybook.next("the failed line", |line| line["type"] == "failed");
    assert!(failed["message"].as_str().unwrap().contains("this story fails on purpose"), "{failed}");
    written(&shot, &mut storybook);
    let image = image::open(&shot).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (400, 300));
    // The card sits 16 points in from the window's corner on the canvas: the canvas at (8, 8), the card's fill at (24, 24)
    let canvas = image.get_pixel(8, 8).0;
    let card = image.get_pixel(24, 24).0;
    assert_ne!(canvas, card, "a card on the canvas");
    assert!(image.pixels().any(|pixel| pixel.0 != canvas && pixel.0 != card), "the card has text");
    drop(storybook);
    let _ = std::fs::remove_dir_all(&dir);
}
