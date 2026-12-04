//! The desktop storybook's window as a program that starts it sees it, run off the screen through the app's test captures
//! (src/app/capture.rs: `RUR_TEST_WINDOW`, `RUR_TEST_UI`): the host channel's lines (`--host`) and, beside it, the stdio
//! session's replies, which stay as they were for a client that doesn't ask for output.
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

const PREFIX: &str = "@@RUR ";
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
    let dir = std::env::temp_dir().join(format!("rur-window-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A child whose `@@RUR ` lines are read as JSON on a thread of their own; killed when dropped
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
            .expect("rur-native starts");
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_rur-native"));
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
        .env("RUR_TEST_UI", &script_file)
        .env("RUR_TEST_WINDOW", window)
        .env("RUR_NO_ACTIVATE", "1");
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_rur-native"));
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
