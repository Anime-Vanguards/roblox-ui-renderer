//! The host channel (`--host`): JSON lines between the storybook and the program that started it, in the live session's
//! format (docs/storybook.md "Host channel"). It listens on nothing: commands come only from the parent's stdin, and the
//! storybook passes dropped files' paths out without opening them.
//!
//! Out, on stdout, a line each, each under [`PREFIX`] (any other stdout line is not the channel's):
//!
//! - `{"type":"output","kind":"print","message":"hi","time":1.25}`: a line the open story wrote, from its mount on, as the
//!   Output panel lists it: the engine's output entry (`kind` print, info, warn, error or missing; `message`; `time`, the
//!   story's clock in seconds; `trace` and `side` when it has them), as a live session's `output.lines` carry it
//! - `{"type":"skipped","lines":n}`: lines the story wrote that were never sent, before the next ones (a frame that wrote
//!   more than the session sends in one reply)
//! - `{"type":"hover","paths":[...]}`: the files dragged over the window, and `[]` when they leave or are dropped
//! - `{"type":"drop","paths":[...]}`: the files dropped on the window
//! - `{"type":"failed","message":"..."}`: the story failed to open or run, with the problem card's message (once each
//!   time it fails: a reload that fails again sends it again)
//! - `{"type":"error","message":"..."}`: a line read on stdin that is not a command
//!
//! In, on stdin, a command a line:
//!
//! - `{"cmd":"reload"}`: opens the story again, its controls keeping their values (the Reload button)
//! - `{"cmd":"control","path":["Group","Name"],"value":...}`: sets a control without opening the story again (a live
//!   session's control command, as the Controls panel sets one). It must be one of the story's controls with a value of
//!   its kind ([`check_control`]), else an error line answers it: the storybook keeps a control's value for the story's
//!   next opening, where a path the story doesn't have would fail it. One sent while the story loads waits for it.

use std::{
    collections::VecDeque,
    io::{BufRead, Write},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, mpsc},
};

use serde_json::{Value, json};

/// What starts each of the channel's lines on stdout (a live session's)
pub(super) const PREFIX: &str = crate::engine::session::PREFIX;

/// A command from the parent
#[derive(Debug, PartialEq)]
pub(super) enum Command {
    /// The story opened again, its controls as they are
    Reload,
    /// A control set (`path`: its names, a group's first)
    Control { path: Value, value: Value },
}

pub(super) struct Host {
    /// The lines read on stdin (a thread reads them and wakes the app for each)
    lines: Arc<Mutex<mpsc::Receiver<String>>>,
    /// The lines for stdout, without the prefix (a thread writes them, so a parent slow to read never holds up the window)
    out: mpsc::Sender<String>,
    /// The files last reported dragged over the window
    hovered: Vec<PathBuf>,
    /// Commands put back to wait (a control while the story loads), returned first next time
    waiting: VecDeque<Command>,
}

impl Host {
    /// The channel on this process's stdin and stdout; `ctx` is woken for each line read. One thread reads stdin and one
    /// writes stdout for the whole process: a window opened again after a lost GPU device takes the channel over.
    pub fn start(ctx: &egui::Context) -> Host {
        struct Shared {
            lines: Arc<Mutex<mpsc::Receiver<String>>>,
            out: mpsc::Sender<String>,
            /// The window to wake for a line read
            wake: Arc<Mutex<Option<egui::Context>>>,
        }
        static SHARED: OnceLock<Shared> = OnceLock::new();
        let shared = SHARED.get_or_init(|| {
            let (out, written) = mpsc::channel::<String>();
            let _ = std::thread::Builder::new().name("Host out".into()).spawn(move || {
                let stdout = std::io::stdout();
                for line in written {
                    let mut stdout = stdout.lock();
                    if writeln!(stdout, "{PREFIX}{line}").and_then(|()| stdout.flush()).is_err() {
                        break;
                    }
                }
            });
            let (read, lines) = mpsc::channel::<String>();
            let wake: Arc<Mutex<Option<egui::Context>>> = Default::default();
            let waker = wake.clone();
            let _ = std::thread::Builder::new().name("Host in".into()).spawn(move || {
                for line in std::io::stdin().lock().lines() {
                    let Ok(line) = line else { break };
                    if read.send(line).is_err() {
                        break;
                    }
                    if let Some(ctx) = waker.lock().ok().and_then(|ctx| ctx.clone()) {
                        ctx.request_repaint();
                    }
                }
            });
            Shared { lines: Arc::new(Mutex::new(lines)), out, wake }
        });
        if let Ok(mut wake) = shared.wake.lock() {
            *wake = Some(ctx.clone());
        }
        Host::new(shared.lines.clone(), shared.out.clone())
    }

    fn new(lines: Arc<Mutex<mpsc::Receiver<String>>>, out: mpsc::Sender<String>) -> Host {
        Host { lines, out, hovered: Vec::new(), waiting: VecDeque::new() }
    }

    /// What a frame command asks for its `output`: every line, always (the session sends each line once, to whichever
    /// asks; the Output panel takes the same replies)
    pub fn ask(&self) -> Value {
        json!(true)
    }

    /// The commands put back to wait, then those read since the last call, in order; a line that is not one is answered
    /// with an error line
    pub fn commands(&mut self) -> Vec<Command> {
        let mut commands: Vec<Command> = self.waiting.drain(..).collect();
        let lines: Vec<String> = self.lines.lock().map(|lines| lines.try_iter().collect()).unwrap_or_default();
        for line in lines {
            match read_command(&line) {
                Ok(Some(command)) => commands.push(command),
                Ok(None) => {}
                Err(message) => self.send("error", json!({ "message": message })),
            }
        }
        commands
    }

    /// The story's lines a reply carries: its mount's (the ready reply's `diagnostics.output`), or those written since the
    /// last reply that carried any (a frame's `output`)
    pub fn receive(&self, reply: &Value) {
        if reply["type"] == "ready" {
            for line in reply.pointer("/diagnostics/output").and_then(Value::as_array).into_iter().flatten() {
                self.send("output", line.clone());
            }
        }
        let Some(output) = reply.get("output") else { return };
        let skipped = output["skipped"].as_u64().unwrap_or(0);
        if skipped > 0 {
            self.send("skipped", json!({ "lines": skipped }));
        }
        for line in output["lines"].as_array().into_iter().flatten() {
            self.send("output", line.clone());
        }
    }

    /// This frame's files: those dragged over the window (a list kept while they stay, as egui keeps it) and those dropped
    pub fn files(&mut self, hovered: &[PathBuf], dropped: &[PathBuf]) {
        if hovered != self.hovered.as_slice() {
            self.hovered = hovered.to_vec();
            self.send("hover", json!({ "paths": paths(hovered) }));
        }
        if !dropped.is_empty() {
            self.send("drop", json!({ "paths": paths(dropped) }));
        }
    }

    /// A command to carry out later (the next call's `commands` returns it first)
    pub fn wait(&mut self, command: Command) {
        self.waiting.push_back(command);
    }

    /// An error line: a command that can't be carried out
    pub fn error(&self, message: String) {
        self.send("error", json!({ "message": message }));
    }

    /// A failed line: the story failed, and the window shows the problem card with `message`
    pub fn failed(&self, message: &str) {
        self.send("failed", json!({ "message": message }));
    }

    /// A line out: `{"type":<kind>, ...fields}`, the type first
    fn send(&self, kind: &str, fields: Value) {
        let _ = self.out.send(typed(kind, &fields));
    }
}

/// A line's JSON with its `type` first, then the object's own fields
fn typed(kind: &str, fields: &Value) -> String {
    let head = format!("{{\"type\":{}", json!(kind));
    match serde_json::to_string(fields) {
        Ok(body) if body.len() > 2 && body.starts_with('{') => format!("{head},{}", &body[1..]),
        _ => format!("{head}}}"),
    }
}

/// Paths as text (a path that isn't Unicode with its odd parts replaced)
fn paths(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|path| path.to_string_lossy().into_owned()).collect()
}

/// Whether the story has a control at `path` (one of its ready reply's `controls`) that the Controls panel sets, and
/// `value` is of its kind: a boolean, number or string; a colour `[r, g, b]`, each 0 to 1; a choice's option, by its
/// 1-based index or as the panel names it
pub(super) fn check_control(controls: &[Value], path: &Value, value: &Value) -> Result<(), String> {
    let name: Vec<&str> = path.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let name = name.join(".");
    let control = controls.iter().find(|control| &control["path"] == path).ok_or_else(|| format!("the story has no control {name}"))?;
    let options = control["options"].as_array().map(Vec::as_slice).unwrap_or_default();
    let (fits, takes) = match control["kind"].as_str().unwrap_or_default() {
        "boolean" => (value.is_boolean(), "true or false"),
        "number" => (value.is_number(), "a number"),
        "string" => (value.is_string(), "a string"),
        "color" => (
            value.as_array().is_some_and(|rgb| rgb.len() == 3 && rgb.iter().all(|part| part.as_f64().is_some_and(|part| (0.0..=1.0).contains(&part)))),
            "[r, g, b], each 0 to 1",
        ),
        "choose" => (
            value.as_u64().is_some_and(|index| index >= 1 && index as usize <= options.len())
                || value.as_str().is_some_and(|text| options.iter().any(|option| super::display_value(option) == text)),
            "one of its options, by its 1-based index or its name",
        ),
        _ => return Err(format!("control {name} can't be set")),
    };
    if fits { Ok(()) } else { Err(format!("control {name} takes {takes}")) }
}

/// A line read on stdin: a command, none for a blank line, or what is wrong with it
fn read_command(line: &str) -> Result<Option<Command>, String> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(line).map_err(|error| format!("not JSON: {error}"))?;
    match value.get("cmd").and_then(Value::as_str) {
        Some("reload") => Ok(Some(Command::Reload)),
        Some("control") => {
            let path = value.get("path").filter(|path| {
                path.as_array().is_some_and(|names| !names.is_empty() && names.iter().all(Value::is_string))
            });
            let Some(path) = path else {
                return Err("control needs a path: a list of control names, a group's first".into());
            };
            let Some(value_given) = value.get("value") else {
                return Err("control needs a value".into());
            };
            Ok(Some(Command::Control { path: path.clone(), value: value_given.clone() }))
        }
        Some(other) => Err(format!("unknown command {other}")),
        None => Err("a command needs a cmd".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> (Host, mpsc::Sender<String>, mpsc::Receiver<String>) {
        let (send, lines) = mpsc::channel();
        let (out, written) = mpsc::channel();
        (Host::new(Arc::new(Mutex::new(lines)), out), send, written)
    }

    fn written(lines: &mpsc::Receiver<String>) -> Vec<Value> {
        lines.try_iter().map(|line| serde_json::from_str(&line).unwrap()).collect()
    }

    /// Reload and control are read as commands; anything else on stdin is answered with an error line and changes nothing
    #[test]
    fn the_parent_s_lines_are_read_as_commands() {
        let (mut host, send, out) = host();
        for line in [
            r#"{"cmd":"reload"}"#,
            "",
            r#"{"cmd":"control","path":["Group","Name"],"value":12}"#,
            r#"{"cmd":"control","path":["Title"],"value":"hi"}"#,
            "not json",
            r#"{"cmd":"quit"}"#,
            r#"{"cmd":"control","path":"Title","value":1}"#,
            r#"{"cmd":"control","path":["Title"]}"#,
            r#"{"path":["Title"]}"#,
        ] {
            send.send(line.into()).unwrap();
        }
        assert_eq!(
            host.commands(),
            [
                Command::Reload,
                Command::Control { path: json!(["Group", "Name"]), value: json!(12) },
                Command::Control { path: json!(["Title"]), value: json!("hi") },
            ]
        );
        let errors = written(&out);
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(errors.iter().all(|line| line["type"] == "error"));
        assert!(errors[0]["message"].as_str().unwrap().starts_with("not JSON"));
        assert_eq!(errors[1]["message"], "unknown command quit");
        assert!(host.commands().is_empty());
    }

    /// The story's lines go out as the session sends them, each with its type first: the mount's from the ready reply, a
    /// frame's from its output, and a gap the session skipped before them
    #[test]
    fn the_story_s_lines_go_out_typed() {
        let (host, _send, out) = host();
        host.receive(&json!({ "type": "ready", "diagnostics": { "output": [{ "kind": "print", "message": "mounted", "time": 0 }] } }));
        host.receive(&json!({ "type": "ready", "diagnostics": { "output": {} } }));
        host.receive(&json!({ "type": "frame" }));
        host.receive(&json!({ "type": "frame", "output": { "lines": [
            { "kind": "warn", "message": "careful", "time": 1.25 },
            { "kind": "error", "message": "Story:4: boom", "time": 1.5, "trace": "ReplicatedStorage.Story:4" }
        ], "skipped": 3 } }));
        let lines: Vec<String> = out.try_iter().collect();
        assert_eq!(
            lines,
            [
                r#"{"type":"output","kind":"print","message":"mounted","time":0}"#,
                r#"{"type":"skipped","lines":3}"#,
                r#"{"type":"output","kind":"warn","message":"careful","time":1.25}"#,
                r#"{"type":"output","kind":"error","message":"Story:4: boom","time":1.5,"trace":"ReplicatedStorage.Story:4"}"#,
            ]
        );
    }

    /// Files dragged over the window are reported when the list changes, an empty list when they leave or are dropped, and
    /// a drop with its paths
    #[test]
    fn hovered_and_dropped_files_go_out_with_their_paths() {
        let (mut host, _send, out) = host();
        let a = PathBuf::from("C:/files/a.png");
        let b = PathBuf::from("C:/files/b c.txt");
        host.files(&[], &[]);
        host.files(&[a.clone()], &[]);
        host.files(&[a.clone(), b.clone()], &[]);
        host.files(&[a.clone(), b.clone()], &[]);
        host.files(&[], &[]);
        host.files(&[b.clone()], &[]);
        host.files(&[], &[b.clone()]);
        host.files(&[], &[]);
        assert_eq!(
            written(&out),
            [
                json!({ "type": "hover", "paths": ["C:/files/a.png"] }),
                json!({ "type": "hover", "paths": ["C:/files/a.png", "C:/files/b c.txt"] }),
                json!({ "type": "hover", "paths": [] }),
                json!({ "type": "hover", "paths": ["C:/files/b c.txt"] }),
                json!({ "type": "hover", "paths": [] }),
                json!({ "type": "drop", "paths": ["C:/files/b c.txt"] }),
            ]
        );
    }

    /// A control the parent sets must be one of the story's, with a value of its kind
    #[test]
    fn a_control_must_be_the_story_s_with_a_value_of_its_kind() {
        let controls = [
            json!({ "path": ["Label"], "kind": "string", "value": "Start" }),
            json!({ "path": ["Style", "Wide"], "kind": "boolean", "value": false }),
            json!({ "path": ["Size"], "kind": "number", "value": 1 }),
            json!({ "path": ["Tint"], "kind": "color", "value": [1, 0, 0] }),
            json!({ "path": ["Mode"], "kind": "choose", "options": ["first", "second"], "value": "first" }),
            json!({ "path": ["Data"], "kind": "table", "value": "{...}" }),
        ];
        let check = |path: Value, value: Value| check_control(&controls, &path, &value);
        for (path, value) in [
            (json!(["Label"]), json!("hi")),
            (json!(["Style", "Wide"]), json!(true)),
            (json!(["Size"]), json!(2.5)),
            (json!(["Tint"]), json!([0, 0.5, 1])),
            (json!(["Mode"]), json!(2)),
            (json!(["Mode"]), json!("second")),
        ] {
            assert_eq!(check(path.clone(), value.clone()), Ok(()), "{path} = {value}");
        }
        assert_eq!(check(json!(["Missing"]), json!(1)), Err("the story has no control Missing".into()));
        assert_eq!(check(json!(["Wide"]), json!(true)), Err("the story has no control Wide".into()), "a group's control by its whole path");
        assert_eq!(check(json!(["Style", "Wide"]), json!("yes")), Err("control Style.Wide takes true or false".into()));
        assert!(check(json!(["Tint"]), json!([0, 2, 0])).is_err());
        assert!(check(json!(["Mode"]), json!(3)).is_err());
        assert!(check(json!(["Mode"]), json!("third")).is_err());
        assert_eq!(check(json!(["Data"]), json!({})), Err("control Data can't be set".into()));
        assert!(check_control(&[], &json!(["Label"]), &json!("x")).is_err(), "a story without controls has none to set");
    }

    /// A command put back to wait comes first next time, before the lines read since
    #[test]
    fn a_waiting_command_comes_first() {
        let (mut host, send, _out) = host();
        send.send(r#"{"cmd":"reload"}"#.into()).unwrap();
        host.wait(Command::Control { path: json!(["Label"]), value: json!("x") });
        assert_eq!(host.commands(), [Command::Control { path: json!(["Label"]), value: json!("x") }, Command::Reload]);
        assert!(host.commands().is_empty());
    }

    #[test]
    fn a_line_s_type_comes_first() {
        assert_eq!(typed("hover", &json!({ "paths": [] })), r#"{"type":"hover","paths":[]}"#);
        assert_eq!(typed("x", &json!({})), r#"{"type":"x"}"#);
    }

    #[test]
    fn a_failed_story_goes_out_with_its_message() {
        let (host, _send, written) = host();
        host.failed("Story.luau:3: boom");
        host.error("unknown command x".into());
        let lines: Vec<String> = written.try_iter().collect();
        assert_eq!(lines, [r#"{"type":"failed","message":"Story.luau:3: boom"}"#, r#"{"type":"error","message":"unknown command x"}"#]);
    }
}
