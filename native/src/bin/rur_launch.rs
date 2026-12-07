//! Generic native launcher for a packaged `rur play` desktop app.
//!
//! Reads `launch.json` and `options.txt` beside this executable, records a monotonic
//! launch timestamp in `RUR_LAUNCH_QPC` (Windows QPC ticks), spawns `bin/rur-native.exe`
//! directly without PowerShell/CLR overhead, streams stdout/stderr to the configured log
//! file, and shows a native Win32 error dialog only on non-zero exit.
//!
//! When `--headless` or `--session` is forwarded on the command line, stdio is inherited
//! directly so automated harnesses can talk to the child over pipes without UI dialogs.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(counter: *mut i64) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
}

#[cfg(windows)]
fn launch_qpc() -> i64 {
    let mut counter = 0i64;
    // SAFETY: valid out-pointer to stack local; Win32 QueryPerformanceCounter always succeeds on XP+.
    unsafe {
        QueryPerformanceCounter(&mut counter);
    }
    counter
}

#[cfg(not(windows))]
fn launch_qpc() -> i64 {
    0
}

#[cfg(windows)]
fn show_error_dialog(title: &str, body: &str) {
    if std::env::var("RUR_LAUNCH_NO_DIALOG").as_deref() == Ok("1") {
        return;
    }
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;
    let wide_title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let wide_body: Vec<u16> = body.encode_utf16().chain([0]).collect();
    // SAFETY: both pointers are NUL-terminated UTF-16 slices live for the duration of MessageBoxW.
    unsafe {
        MessageBoxW(0, wide_body.as_ptr(), wide_title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

#[cfg(not(windows))]
fn show_error_dialog(title: &str, body: &str) {
    eprintln!("{title}: {body}");
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LaunchConfig {
    title: String,
    engine: String,
    log: String,
    options_file: String,
    create_dirs: Vec<String>,
    args: Vec<String>,
}

impl Default for LaunchConfig {
    fn default() -> Self {
        Self {
            title: "rur play".to_string(),
            engine: if cfg!(windows) { "bin\\rur-native.exe" } else { "bin/rur-native" }.to_string(),
            log: if cfg!(windows) { "logs\\last-run.log" } else { "logs/last-run.log" }.to_string(),
            options_file: "options.txt".to_string(),
            create_dirs: vec!["logs".to_string(), "captures".to_string()],
            args: vec!["play".to_string()],
        }
    }
}

/// Minimal zero-dependency JSON parser for `launch.json` (flat object of strings and string arrays).
#[derive(Debug, PartialEq, Eq)]
enum JsonVal {
    Str(String),
    Arr(Vec<String>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        let stripped = input.strip_prefix('\u{feff}').unwrap_or(input);
        Self { bytes: stripped.as_bytes(), pos: 0 }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.skip_ws();
        if self.peek() != Some(b'"') {
            return Err(format!("expected '\"' at byte {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    if self.pos >= self.bytes.len() {
                        return Err("unterminated escape".into());
                    }
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.pos + 4 > self.bytes.len() {
                                return Err("short \\u escape".into());
                            }
                            let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4]).map_err(|_| "bad utf8 in \\u")?;
                            let code = u32::from_str_radix(hex, 16).map_err(|_| "bad hex in \\u")?;
                            self.pos += 4;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                        }
                        other => return Err(format!("unsupported escape \\{}", other as char)),
                    }
                }
                _ => {
                    let start = self.pos - 1;
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'"' && self.bytes[self.pos] != b'\\' {
                        self.pos += 1;
                    }
                    let slice = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "invalid utf-8")?;
                    out.push_str(slice);
                }
            }
        }
        Err("unterminated string".into())
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>, String> {
        self.skip_ws();
        if self.peek() != Some(b'[') {
            return Err(format!("expected '[' at byte {}", self.pos));
        }
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(items);
            }
            items.push(self.parse_string()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self) -> Result<BTreeMap<String, JsonVal>, String> {
        self.skip_ws();
        if self.peek() != Some(b'{') {
            return Err(format!("expected '{{' at byte {}", self.pos));
        }
        self.pos += 1;
        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(map);
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at byte {}", self.pos));
            }
            self.pos += 1;
            self.skip_ws();
            let val = match self.peek() {
                Some(b'"') => JsonVal::Str(self.parse_string()?),
                Some(b'[') => JsonVal::Arr(self.parse_string_array()?),
                _ => return Err(format!("expected string or array value for {key:?}")),
            };
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(map);
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }
}

fn parse_launch_json(text: &str) -> Result<LaunchConfig, String> {
    let mut parser = JsonParser::new(text);
    let map = parser.parse_object()?;
    let mut cfg = LaunchConfig::default();
    if let Some(JsonVal::Str(s)) = map.get("title") {
        cfg.title = s.clone();
    }
    if let Some(JsonVal::Str(s)) = map.get("engine") {
        cfg.engine = s.clone();
    }
    if let Some(JsonVal::Str(s)) = map.get("log") {
        cfg.log = s.clone();
    }
    if let Some(JsonVal::Str(s)) = map.get("options_file") {
        cfg.options_file = s.clone();
    }
    if let Some(JsonVal::Arr(a)) = map.get("create_dirs") {
        cfg.create_dirs = a.clone();
    }
    if let Some(JsonVal::Arr(a)) = map.get("args") {
        cfg.args = a.clone();
    }
    Ok(cfg)
}

/// Parses `options.txt` identically to the PowerShell launcher script:
/// trims each line, ignores blank lines and `#` comments, splits `--flag value`
/// on the first space into two arguments (trimming the value), and keeps every
/// other non-empty line intact as a single argument (so values with spaces work
/// on a line of their own).
fn parse_options_txt(contents: &str) -> Vec<String> {
    let stripped = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    let mut out = Vec::new();
    for raw_line in stripped.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("--")
            && let Some((name, value)) = line.split_once(' ')
        {
            out.push(name.to_string());
            out.push(value.trim().to_string());
        } else {
            out.push(line.to_string());
        }
    }
    out
}

/// Expands `$APP` / `$APP/<rel>` placeholders in `launch.json` `args` into native paths.
fn expand_arg(app_dir: &Path, raw: &str) -> String {
    if raw == "$APP" {
        return app_dir.to_string_lossy().into_owned();
    }
    if let Some(rest) = raw.strip_prefix("$APP/").or_else(|| raw.strip_prefix("$APP\\")) {
        let mut p = app_dir.to_path_buf();
        for part in rest.split(['/', '\\']).filter(|s| !s.is_empty()) {
            p.push(part);
        }
        return p.to_string_lossy().into_owned();
    }
    raw.to_string()
}

fn build_arguments(app_dir: &Path, cfg: &LaunchConfig, options_text: Option<&str>, extra_cli: &[String]) -> Vec<String> {
    let mut args: Vec<String> = cfg.args.iter().map(|a| expand_arg(app_dir, a)).collect();
    if let Some(text) = options_text {
        args.extend(parse_options_txt(text));
    }
    args.extend(extra_cli.iter().cloned());
    args
}

fn tail_lines(path: &Path, count: usize) -> String {
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].join("\n")
}

fn run_in(app_dir: &Path, extra_cli: &[String], qpc: i64, show_dialog: bool) -> i32 {
    let config_path = app_dir.join("launch.json");
    let cfg = match fs::read_to_string(&config_path) {
        Ok(text) => match parse_launch_json(&text) {
            Ok(cfg) => cfg,
            Err(err) => {
                if show_dialog {
                    show_error_dialog("rur play", &format!("Failed to parse {}: {err}", config_path.display()));
                }
                return 2;
            }
        },
        Err(_) => LaunchConfig::default(),
    };

    for dir in &cfg.create_dirs {
        let _ = fs::create_dir_all(app_dir.join(dir));
    }

    let options_path = app_dir.join(&cfg.options_file);
    let options_text = fs::read_to_string(&options_path).ok();
    let args = build_arguments(app_dir, &cfg, options_text.as_deref(), extra_cli);
    let engine_path = {
        let candidate = PathBuf::from(&cfg.engine);
        if candidate.is_absolute() { candidate } else { app_dir.join(candidate) }
    };
    let log_path = {
        let candidate = PathBuf::from(&cfg.log);
        if candidate.is_absolute() { candidate } else { app_dir.join(candidate) }
    };

    let inherit_stdio = extra_cli.iter().any(|a| a == "--headless" || a == "--session");

    let mut cmd = Command::new(&engine_path);
    cmd.args(&args).current_dir(app_dir).env("RUR_LAUNCH_QPC", qpc.to_string());

    if inherit_stdio {
        cmd.stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
    } else {
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let log_file = OpenOptions::new().create(true).write(true).truncate(true).open(&log_path);
        match log_file {
            Ok(mut file) => {
                let _ = writeln!(file, "qpc={qpc} {} {}", engine_path.display(), args.join(" "));
                let _ = file.flush();
                let out_handle = file.try_clone();
                let err_handle = file.try_clone();
                cmd.stdin(Stdio::null());
                if let (Ok(out_f), Ok(err_f)) = (out_handle, err_handle) {
                    cmd.stdout(Stdio::from(out_f)).stderr(Stdio::from(err_f));
                } else {
                    cmd.stdout(Stdio::null()).stderr(Stdio::null());
                }
            }
            Err(_) => {
                cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let status = match cmd.status() {
        Ok(status) => status,
        Err(err) => {
            if !inherit_stdio {
                let msg = format!("Could not start {}:\n\n{err}", engine_path.display());
                let _ = File::create(&log_path).and_then(|mut f| writeln!(f, "{msg}"));
                if show_dialog {
                    show_error_dialog(&cfg.title, &msg);
                }
            } else {
                eprintln!("rur-launch: failed to start {}: {err}", engine_path.display());
            }
            return 1;
        }
    };

    let code = status.code().unwrap_or(1);
    if code != 0 && !inherit_stdio && show_dialog {
        let tail = tail_lines(&log_path, 25);
        let msg = format!(
            "The application stopped with exit code {code}.\n\nLast lines of {}:\n\n{tail}",
            log_path.display()
        );
        show_error_dialog(&cfg.title, &msg);
    }
    code
}

fn main() {
    let qpc = launch_qpc();
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(err) => {
            show_error_dialog("rur play", &format!("Could not locate launcher executable: {err}"));
            std::process::exit(1);
        }
    };
    let app_dir = match exe.parent() {
        Some(dir) => dir.to_path_buf(),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let extra_cli: Vec<String> = std::env::args().skip(1).collect();
    let code = run_in(&app_dir, &extra_cli, qpc, true);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies `options.txt` parsing matches the PowerShell launcher script identically:
    /// comments, blank lines, `--flag value` split on first space (trimmed), standalone
    /// flags, values with spaces on their own line, CRLF endings, and UTF-8 BOM.
    #[test]
    fn rur_launch_parses_options_txt_identically_to_ps1() {
        let sample = "\u{feff}# Extra options, one per line\r\n\
            \r\n\
            # --fullscreen\r\n\
              --quality   10  \r\n\
            --viewport 1920x1080\n\
            --fullscreen\n\
            --vsync off\r\n\
            --snapshot\r\n\
            C:\\Path With Spaces\\world.rbxl\r\n\
            --device touch\n";
        let got = parse_options_txt(sample);
        assert_eq!(
            got,
            vec![
                "--quality",
                "10",
                "--viewport",
                "1920x1080",
                "--fullscreen",
                "--vsync",
                "off",
                "--snapshot",
                "C:\\Path With Spaces\\world.rbxl",
                "--device",
                "touch",
            ]
        );
    }

    #[test]
    fn rur_launch_expands_launch_json_and_forwards_extra_args() {
        let json = r#"{
            "title": "Sample App",
            "engine": "bin/rur-native.exe",
            "log": "logs/last-run.log",
            "options_file": "options.txt",
            "create_dirs": ["logs", "captures"],
            "args": ["play", "--repo", "$APP/repo", "--project", "$APP/game", "--place", "lobby"]
        }"#;
        let cfg = parse_launch_json(json).expect("valid launch.json");
        assert_eq!(cfg.title, "Sample App");
        let app_dir = Path::new("C:\\Apps\\Sample");
        let args = build_arguments(app_dir, &cfg, Some("--quality 8\n--fullscreen\n"), &["--headless".into()]);
        assert_eq!(
            args,
            vec![
                "play".to_string(),
                "--repo".to_string(),
                app_dir.join("repo").to_string_lossy().into_owned(),
                "--project".to_string(),
                app_dir.join("game").to_string_lossy().into_owned(),
                "--place".to_string(),
                "lobby".to_string(),
                "--quality".to_string(),
                "8".to_string(),
                "--fullscreen".to_string(),
                "--headless".to_string(),
            ]
        );
    }

    /// Non-zero child exit writes logs/last-run.log and returns the child exit code cleanly.
    #[test]
    fn rur_launch_logs_nonzero_child_exit() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("rur-launch-crash-test-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (engine, args_json) = if cfg!(windows) {
            let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
            (comspec.replace('\\', "\\\\"), r#"["/C", "echo boom-from-child & exit /B 7"]"#)
        } else {
            ("/bin/sh".to_string(), r#"["-c", "echo boom-from-child; exit 7"]"#)
        };
        let cfg = format!(
            r#"{{"title":"Crash Test","engine":"{engine}","log":"logs/last-run.log","create_dirs":["logs"],"args":{args_json}}}"#
        );
        fs::write(dir.join("launch.json"), cfg).unwrap();
        let code = run_in(&dir, &[], 12345, false);
        assert_eq!(code, 7);
        let log = fs::read_to_string(dir.join("logs").join("last-run.log")).expect("last-run.log written");
        assert!(log.contains("boom-from-child"), "log missed child output: {log}");
        assert!(log.contains("qpc=12345"), "log missed launch header: {log}");
        let _ = fs::remove_dir_all(&dir);
    }
}
