//! Generic native launcher for a packaged `r-interface play` desktop app.
//!
//! Reads `launch.json` and `options.txt` beside this executable, records a monotonic
//! launch timestamp in `R_INTERFACE_LAUNCH_QPC` (Windows QPC ticks), spawns `bin/r-interface.exe`
//! directly without PowerShell/CLR overhead, streams stdout/stderr to the configured log
//! file, and shows a native Win32 error dialog only on non-zero exit.
//!
//! When `--headless` or `--session` is forwarded on the command line, stdio is inherited
//! directly so automated harnesses can talk to the child over pipes without UI dialogs.
//!
//! **Updates.** A program that prepares a new version of the app puts it in `staging\` beside
//! this executable: the version's items (`bin\`, the project, `launch.json`, a `VERSION` record,
//! anything else the version owns) and, last, `staging\READY` (`key=value` lines: `id=` names the
//! version, `summary=` says what changed). At the next launch, when nothing else runs from the
//! app's folder, the launcher renames each staged item into place and the items they replace into
//! `previous\` (the version before; the one before that goes to `update\old-<time>\` for the
//! preparing program to delete). The renames are journaled in `update\swap.journal`, so a swap cut
//! short is undone at the next launch. The new version's first start is watched: if it exits with
//! an error, or shows no window within 60 s, the launcher puts `previous\` back, records the
//! version's id and the reason in `update\rejected.txt` (a rejected version is never swapped in
//! again) and, when it failed before its window, starts the restored version. The window's title
//! reads `Updated: <summary>` for its first 10 s. `--previous` starts the version in `previous\`
//! (its items, the rest from the app's folder); an `options.txt` line `--no-auto-update` stops the
//! swaps. Every step is logged to `update\log.txt`.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// An `options.txt` line for the launcher itself (never passed to the engine): no swaps
const NO_AUTO_UPDATE: &str = "--no-auto-update";
/// A command-line flag for the launcher itself: start the version kept in `previous\`
const PREVIOUS: &str = "--previous";
/// How long a new version's first start may take to show its window
const FIRST_WINDOW: Duration = Duration::from_secs(60);
/// How long the window's title carries the update's note
const NOTE_FOR: Duration = Duration::from_secs(10);
/// A swap lock older than this was left by a launcher that died
const LOCK_STALE: Duration = Duration::from_secs(15 * 60);

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(counter: *mut i64) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> isize;
    fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> isize;
    fn QueryFullProcessImageNameW(process: isize, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    fn EnumWindows(callback: unsafe extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn GetWindow(hwnd: isize, command: u32) -> isize;
    fn GetWindowTextW(hwnd: isize, text: *mut u16, max: i32) -> i32;
    fn GetWindowTextLengthW(hwnd: isize) -> i32;
    fn SetWindowTextW(hwnd: isize, text: *const u16) -> i32;
}

/// PROCESSENTRY32W
#[cfg(windows)]
#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    process_id: u32,
    default_heap_id: usize,
    module_id: u32,
    threads: u32,
    parent_process_id: u32,
    priority_base: i32,
    flags: u32,
    exe_file: [u16; 260],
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
    if std::env::var("R_INTERFACE_LAUNCH_NO_DIALOG").as_deref() == Ok("1") {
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

/// Another process running from the app's folder (its image path), this one aside
#[cfg(windows)]
fn app_running(app_dir: &Path) -> Option<String> {
    const TH32CS_SNAPPROCESS: u32 = 0x2;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    let folder = app_dir.to_string_lossy().replace('/', "\\");
    let prefix = format!("{}\\", folder.trim_end_matches('\\')).to_lowercase();
    let own = std::process::id();
    // SAFETY: plain Win32 calls; the entry is sized as the API asks and the handles are closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == -1 {
        return None;
    }
    // SAFETY: PROCESSENTRY32W is plain data; all zeroes is a valid value.
    let mut entry: ProcessEntry = unsafe { std::mem::zeroed() };
    entry.size = size_of::<ProcessEntry>() as u32;
    let mut found = None;
    // SAFETY: snapshot is a live toolhelp handle and entry a sized PROCESSENTRY32W.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        if entry.process_id != own && entry.process_id != 0 {
            // SAFETY: a query-only handle, closed right after use.
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.process_id) };
            if process != 0 {
                let mut name = [0u16; 1024];
                let mut len = name.len() as u32;
                // SAFETY: name holds len UTF-16 units; the call writes at most that many.
                let ok = unsafe { QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len) } != 0;
                // SAFETY: process is the handle opened above.
                unsafe { CloseHandle(process) };
                let image = String::from_utf16_lossy(&name[..len as usize]);
                if ok && image.to_lowercase().starts_with(&prefix) {
                    found = Some(image);
                    break;
                }
            }
        }
        // SAFETY: as for Process32FirstW.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    // SAFETY: snapshot is the handle created above.
    unsafe { CloseHandle(snapshot) };
    found
}

#[cfg(not(windows))]
fn app_running(_app_dir: &Path) -> Option<String> {
    None
}

/// A visible top-level window of the process
#[cfg(windows)]
fn find_window(process_id: u32) -> Option<isize> {
    const GW_OWNER: u32 = 4;
    struct Search {
        process_id: u32,
        found: isize,
    }
    unsafe extern "system" fn visit(hwnd: isize, lparam: isize) -> i32 {
        // SAFETY: lparam is the Search EnumWindows was given below, alive for the whole call.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: hwnd comes from EnumWindows; owner is a valid out-pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        // (the engine's window has a title from the start; an untitled one is a helper the engine's libraries show first)
        // SAFETY: hwnd comes from EnumWindows.
        if owner == search.process_id
            && unsafe { IsWindowVisible(hwnd) } != 0
            && unsafe { GetWindow(hwnd, GW_OWNER) } == 0
            && unsafe { GetWindowTextLengthW(hwnd) } > 0
        {
            search.found = hwnd;
            return 0;
        }
        1
    }
    let mut search = Search { process_id, found: 0 };
    // SAFETY: visit only reads the Search behind lparam, which outlives the call.
    unsafe { EnumWindows(visit, &mut search as *mut Search as isize) };
    (search.found != 0).then_some(search.found)
}

#[cfg(not(windows))]
fn find_window(_process_id: u32) -> Option<isize> {
    None
}

#[cfg(windows)]
fn window_title(hwnd: isize) -> Vec<u16> {
    let mut text = vec![0u16; 512];
    // SAFETY: text holds 512 UTF-16 units and the call writes at most that many, NUL included.
    let len = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
    text.truncate(len.max(0) as usize);
    text
}

#[cfg(not(windows))]
fn window_title(_hwnd: isize) -> Vec<u16> {
    Vec::new()
}

#[cfg(windows)]
fn set_window_title(hwnd: isize, title: &[u16]) {
    let wide: Vec<u16> = title.iter().copied().chain([0]).collect();
    // SAFETY: wide is NUL-terminated and alive for the call.
    unsafe { SetWindowTextW(hwnd, wide.as_ptr()) };
}

#[cfg(not(windows))]
fn set_window_title(_hwnd: isize, _title: &[u16]) {}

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
            title: "r-interface play".to_string(),
            engine: if cfg!(windows) { "bin\\r-interface.exe" } else { "bin/r-interface" }.to_string(),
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
/// on a line of their own). The launcher's own line (`--no-auto-update`) is left out.
fn parse_options_txt(contents: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in option_lines(contents) {
        if line == NO_AUTO_UPDATE {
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

/// The lines of `options.txt` that are on: trimmed, neither blank nor a `#` comment
fn option_lines(contents: &str) -> impl Iterator<Item = &str> {
    let stripped = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    stripped.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Whether `options.txt` turns the swaps off
fn auto_update_off(contents: &str) -> bool {
    option_lines(contents).any(|line| line == NO_AUTO_UPDATE)
}

/// A path relative to the app: in `version_dir` when that holds its first part (a version's own item), else in the app's
/// folder
fn resolve(app_dir: &Path, version_dir: Option<&Path>, rel: &str) -> PathBuf {
    let parts: Vec<&str> = rel.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let base = match (version_dir, parts.first()) {
        (Some(version), Some(first)) if version.join(first).exists() => version,
        _ => app_dir,
    };
    let mut path = base.to_path_buf();
    for part in parts {
        path.push(part);
    }
    path
}

/// Expands `$APP` / `$APP/<rel>` placeholders in `launch.json` `args` into native paths (`<rel>` in the version folder
/// when started with `--previous` and it holds it).
fn expand_arg(app_dir: &Path, version_dir: Option<&Path>, raw: &str) -> String {
    if raw == "$APP" {
        return app_dir.to_string_lossy().into_owned();
    }
    if let Some(rest) = raw.strip_prefix("$APP/").or_else(|| raw.strip_prefix("$APP\\")) {
        return resolve(app_dir, version_dir, rest).to_string_lossy().into_owned();
    }
    raw.to_string()
}

fn build_arguments(app_dir: &Path, version_dir: Option<&Path>, cfg: &LaunchConfig, options_text: Option<&str>, extra_cli: &[String]) -> Vec<String> {
    let mut args: Vec<String> = cfg.args.iter().map(|a| expand_arg(app_dir, version_dir, a)).collect();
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

/// UTC now as `2026-12-09T08:30:05Z` and `20261209-083005`
fn utc_now() -> (String, String) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // (days to a civil date: Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (h, m, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
    (format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z"), format!("{year:04}{month:02}{day:02}-{h:02}{m:02}{s:02}"))
}

/// `key=value` lines (`VERSION`, `staging\READY`, `update\first-start`)
fn read_record(path: &Path) -> Option<BTreeMap<String, String>> {
    let text = fs::read_to_string(path).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Some(text.lines().filter_map(|line| line.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect())
}

fn write_record(path: &Path, record: &BTreeMap<String, String>) -> std::io::Result<()> {
    let text: String = record.iter().map(|(k, v)| format!("{k}={}\n", v.replace(['\r', '\n'], " "))).collect();
    fs::write(path, text)
}

/// A rename that waits out a brief share violation (a scanner holding a file a moment)
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(_) if tries < 20 && from.exists() => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(error) => return Err(std::io::Error::new(error.kind(), format!("{} -> {}: {error}", from.display(), to.display()))),
        }
    }
}

/// `<dir>\<base>-<time>`, with a count after it when that is taken
fn fresh(dir: &Path, base: &str) -> PathBuf {
    let stamp = utc_now().1;
    let mut path = dir.join(format!("{base}-{stamp}"));
    let mut n = 2;
    while fs::symlink_metadata(&path).is_ok() {
        path = dir.join(format!("{base}-{stamp}-{n}"));
        n += 1;
    }
    path
}

/// The app's update folders
struct Layout {
    app: PathBuf,
}

impl Layout {
    fn staging(&self) -> PathBuf {
        self.app.join("staging")
    }
    fn previous(&self) -> PathBuf {
        self.app.join("previous")
    }
    fn records(&self) -> PathBuf {
        self.app.join("update")
    }
    fn held(&self) -> PathBuf {
        self.records().join("previous.new")
    }
    fn journal(&self) -> PathBuf {
        self.records().join("swap.journal")
    }
    fn first_start(&self) -> PathBuf {
        self.records().join("first-start")
    }
    fn rejected(&self) -> PathBuf {
        self.records().join("rejected.txt")
    }

    fn log(&self, line: &str) {
        let _ = fs::create_dir_all(self.records());
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(self.records().join("log.txt")) {
            let _ = writeln!(file, "{} {line}", utc_now().0);
        }
    }

    fn rejected_ids(&self) -> Vec<String> {
        let text = fs::read_to_string(self.rejected()).unwrap_or_default();
        text.lines().filter_map(|line| line.split('\t').nth(1)).map(str::to_string).collect()
    }

    /// The staged items, in name order: everything in `staging\` but `READY`
    fn staged_items(&self) -> Vec<String> {
        let mut items: Vec<String> = fs::read_dir(self.staging())
            .map(|dir| dir.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name != "READY").collect())
            .unwrap_or_default();
        items.sort();
        items
    }
}

/// `update\swap.lock`, held while a swap renames: taken by whoever moves `staging\`
struct SwapLock(PathBuf);

impl SwapLock {
    fn take(layout: &Layout) -> Option<SwapLock> {
        let path = layout.records().join("swap.lock");
        let _ = fs::create_dir_all(layout.records());
        for _ in 0..2 {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let _ = writeln!(file, "{}", std::process::id());
                    return Some(SwapLock(path));
                }
                Err(_) => {
                    let age = fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                    if age.is_none_or(|age| age <= LOCK_STALE) {
                        return None;
                    }
                    let _ = fs::remove_file(&path);
                }
            }
        }
        None
    }
}

impl Drop for SwapLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn journal_note(journal: &mut File, line: &str) -> std::io::Result<()> {
    writeln!(journal, "{line}")?;
    journal.sync_data()
}

/// Undoes the renames a journal names, newest first: each staged item back to `staging\`, each replaced one back in place
fn undo_journal(layout: &Layout, lines: &[String]) {
    for line in lines.iter().rev() {
        if let Some(item) = line.strip_prefix("new ") {
            let (live, staged) = (layout.app.join(item), layout.staging().join(item));
            if live.exists() && !staged.exists() {
                let _ = rename(&live, &staged);
            }
        } else if let Some(item) = line.strip_prefix("old ") {
            let (live, held) = (layout.app.join(item), layout.held().join(item));
            if held.exists() && !live.exists() {
                let _ = rename(&held, &live);
            }
        }
    }
    let _ = fs::remove_dir(layout.held());
}

/// After the items are in place: `previous\` to `update\old-<time>\`, the replaced items to `previous\`, the first start
/// to watch, `staging\` gone
fn finish_swap(layout: &Layout, items: &[String]) -> Result<BTreeMap<String, String>, String> {
    let ready = layout.staging().join("READY");
    let mut record = read_record(&ready).unwrap_or_default();
    let previous = layout.previous();
    if layout.held().exists() {
        if previous.exists() {
            let older = fresh(&layout.records(), "old");
            rename(&previous, &older).map_err(|e| e.to_string())?;
            // (a failed first start puts it back in previous\)
            if let Some(name) = older.file_name() {
                record.insert("older".to_string(), name.to_string_lossy().into_owned());
            }
        }
        rename(&layout.held(), &previous).map_err(|e| e.to_string())?;
    }
    if !items.is_empty() {
        record.insert("items".to_string(), items.join(","));
    }
    write_record(&layout.first_start(), &record).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&ready);
    let _ = fs::remove_dir(layout.staging());
    let _ = fs::remove_file(layout.journal());
    Ok(record)
}

/// A swap a launcher started and did not finish (the PC went off): undone, or finished when all its renames were done
fn recover(layout: &Layout) {
    let Ok(text) = fs::read_to_string(layout.journal()) else {
        return;
    };
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    if lines.iter().any(|line| line == "commit") {
        let items: Vec<String> = lines.iter().filter_map(|line| line.strip_prefix("new ")).map(str::to_string).collect();
        match finish_swap(layout, &items) {
            Ok(_) => layout.log("finished a swap cut short"),
            Err(error) => layout.log(&format!("could not finish a swap cut short: {error}")),
        }
    } else {
        undo_journal(layout, &lines);
        let _ = fs::remove_file(layout.journal());
        layout.log("undid a swap cut short");
    }
}

/// Renames the staged items into place and the ones they replace into `update\previous.new\`, journaled
fn move_items(layout: &Layout, items: &[String]) -> std::io::Result<()> {
    fs::create_dir_all(layout.held())?;
    let mut journal = File::create(layout.journal())?;
    journal_note(&mut journal, "begin")?;
    for item in items {
        let live = layout.app.join(item);
        if fs::symlink_metadata(&live).is_ok() {
            journal_note(&mut journal, &format!("old {item}"))?;
            rename(&live, &layout.held().join(item))?;
        }
        journal_note(&mut journal, &format!("new {item}"))?;
        rename(&layout.staging().join(item), &live)?;
    }
    journal_note(&mut journal, "commit")
}

/// Swaps a ready stage in; the new version's record (its `summary=` the note) when it did
fn swap_in(layout: &Layout) -> Option<BTreeMap<String, String>> {
    let ready = layout.staging().join("READY");
    let record = read_record(&ready)?;
    let id = record.get("id").cloned().unwrap_or_default();
    if layout.rejected_ids().contains(&id) {
        let _lock = SwapLock::take(layout)?;
        let moved = rename(&layout.staging(), &fresh(&layout.records(), "rejected"));
        layout.log(&format!("not swapping in {id}: it failed its first start before ({})", if moved.is_ok() { "stage moved to update" } else { "stage left" }));
        return None;
    }
    if let Some(other) = app_running(&layout.app) {
        layout.log(&format!("not swapping in {id} yet: {other} is running"));
        return None;
    }
    let Some(_lock) = SwapLock::take(layout) else {
        layout.log(&format!("not swapping in {id} yet: another swap holds update\\swap.lock"));
        return None;
    };
    if !ready.exists() {
        return None;
    }
    let items = layout.staged_items();
    if items.is_empty() || layout.held().exists() {
        layout.log(&format!("not swapping in {id}: {}", if items.is_empty() { "the stage is empty" } else { "update\\previous.new is in the way" }));
        return None;
    }
    let started = Instant::now();
    let result = move_items(layout, &items);
    if let Err(error) = result {
        let lines: Vec<String> = fs::read_to_string(layout.journal()).unwrap_or_default().lines().map(str::to_string).collect();
        undo_journal(layout, &lines);
        let _ = fs::remove_file(layout.journal());
        layout.log(&format!("swap of {id} undone: {error}"));
        return None;
    }
    match finish_swap(layout, &items) {
        Ok(record) => {
            layout.log(&format!("swapped in {id} ({} items, {} ms); previous\\ holds the version before", items.len(), started.elapsed().as_millis()));
            Some(record)
        }
        Err(error) => {
            layout.log(&format!("swapped in {id}, but: {error}"));
            None
        }
    }
}

/// Puts `previous\` back after a new version failed its first start, records why (the version is never swapped in
/// again), and keeps the failed version's items with the run's log in `update\rejected-<time>\`; whether the previous
/// version is in place. Nothing moves while anything runs from the app's folder.
fn roll_back(layout: &Layout, reason: &str, log_path: &Path) -> bool {
    let pending = read_record(&layout.first_start()).unwrap_or_default();
    let id = pending.get("id").cloned().unwrap_or_default();
    if let Some(other) = app_running(&layout.app) {
        layout.log(&format!("{id} failed its first start ({reason}), but {other} is running: going back at the next start"));
        return false;
    }
    let reject = || {
        let _ = fs::create_dir_all(layout.records());
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(layout.rejected()) {
            let _ = writeln!(file, "{}\t{id}\t{}", utc_now().0, reason.replace(['\t', '\r', '\n'], " "));
        }
        let _ = fs::remove_file(layout.first_start());
    };
    let previous = layout.previous();
    if !previous.is_dir() {
        reject();
        layout.log(&format!("{id} failed its first start ({reason}); no previous version to go back to"));
        return false;
    }
    let Some(_lock) = SwapLock::take(layout) else {
        layout.log(&format!("{id} failed its first start ({reason}); another swap holds update\\swap.lock: going back at the next start"));
        return false;
    };
    let away = fresh(&layout.records(), "rejected");
    if let Err(error) = fs::create_dir_all(&away) {
        layout.log(&format!("{id} failed its first start ({reason}); could not make {}: {error}", away.display()));
        return false;
    }
    let _ = fs::copy(log_path, away.join("last-run.log"));
    let items: Vec<String> =
        pending.get("items").map(|items| items.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect()).unwrap_or_default();
    let mut moved: Vec<&String> = Vec::new();
    for item in &items {
        let live = layout.app.join(item);
        if fs::symlink_metadata(&live).is_err() {
            continue;
        }
        if let Err(error) = rename(&live, &away.join(item)) {
            for item in moved.iter().rev() {
                let _ = rename(&away.join(item), &layout.app.join(item));
            }
            layout.log(&format!("{id} failed its first start ({reason}); going back stopped, nothing changed: {error}"));
            return false;
        }
        moved.push(item);
    }
    let mut problems = Vec::new();
    let kept: Vec<PathBuf> = fs::read_dir(&previous).map(|dir| dir.filter_map(Result::ok).map(|entry| entry.path()).collect()).unwrap_or_default();
    for path in kept {
        let Some(name) = path.file_name() else { continue };
        let live = layout.app.join(name);
        if fs::symlink_metadata(&live).is_ok() {
            problems.push(format!("{} is in the way", live.display()));
        } else if let Err(error) = rename(&path, &live) {
            problems.push(error.to_string());
        }
    }
    reject();
    let _ = fs::remove_dir(&previous);
    if problems.is_empty() {
        // (the version before that one becomes previous\ again, when the swap kept it)
        let older = pending.get("older").map(|name| layout.records().join(name)).filter(|dir| dir.is_dir());
        let again = older.is_some_and(|dir| !previous.exists() && rename(&dir, &previous).is_ok());
        layout.log(&format!(
            "{id} failed its first start ({reason}); went back to the previous version{}",
            if again { ", and previous\\ holds the one before it again" } else { "" }
        ));
        true
    } else {
        layout.log(&format!("{id} failed its first start ({reason}); going back was incomplete: {}", problems.join("; ")));
        false
    }
}

/// How a run ended
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Exited { code: i32, window: bool },
    /// No window within the limit: the process was stopped
    NoWindow,
}

/// What to watch while the engine runs: a limit for its window to show, a title for the window's first seconds
#[derive(Default)]
struct Watch {
    window_within: Option<Duration>,
    note: Option<String>,
    /// where the note's times are logged (`update\log.txt`)
    log_to: Option<PathBuf>,
}

fn wait_code(child: &mut Child) -> i32 {
    child.wait().ok().and_then(|status| status.code()).unwrap_or(1)
}

fn supervise(mut child: Child, watch: &Watch) -> Outcome {
    if watch.window_within.is_none() && watch.note.is_none() {
        return Outcome::Exited { code: wait_code(&mut child), window: true };
    }
    let started = Instant::now();
    let mut window = None;
    let mut restore: Option<(isize, Vec<u16>, Vec<u16>, Instant)> = None;
    let mut note_shown = Duration::ZERO;
    let mut put_back = 0;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Outcome::Exited { code: status.code().unwrap_or(1), window: window.is_some() };
        }
        if window.is_none() {
            window = find_window(child.id());
            match (window, &watch.note) {
                (Some(hwnd), Some(note)) => {
                    let before = window_title(hwnd);
                    let shown: Vec<u16> = note.encode_utf16().collect();
                    set_window_title(hwnd, &shown);
                    note_shown = started.elapsed();
                    restore = Some((hwnd, before, shown, Instant::now() + NOTE_FOR));
                }
                (None, _) if watch.window_within.is_some_and(|limit| started.elapsed() > limit) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Outcome::NoWindow;
                }
                _ => {}
            }
        }
        let mut noted = false;
        if let Some((hwnd, before, shown, until)) = &mut restore {
            let title = window_title(*hwnd);
            if Instant::now() >= *until {
                if title == *shown {
                    set_window_title(*hwnd, before);
                }
                noted = true;
            } else if title != *shown {
                // (the app set its own title while the note shows: that one comes back afterwards)
                *before = title;
                set_window_title(*hwnd, shown);
                put_back += 1;
            }
        }
        if noted {
            restore = None;
            if let Some(dir) = &watch.log_to {
                let layout = Layout { app: dir.clone() };
                layout.log(&format!(
                    "the window showed the note from {:.1} s to {:.1} s after the start (put back over the app's own title {put_back} times)",
                    note_shown.as_secs_f64(),
                    started.elapsed().as_secs_f64()
                ));
            }
        }
        if window.is_some() && restore.is_none() {
            return Outcome::Exited { code: wait_code(&mut child), window: true };
        }
        std::thread::sleep(Duration::from_millis(if restore.is_some() { 50 } else { 200 }));
    }
}

/// The engine's command for the app (or, with `version_dir`, a kept version's items and the rest from the app)
struct Launch {
    cfg: LaunchConfig,
    command: Command,
    engine_path: PathBuf,
    log_path: PathBuf,
    inherit_stdio: bool,
}

fn prepare(app_dir: &Path, version_dir: Option<&Path>, extra_cli: &[String], qpc: i64, show_dialog: bool) -> Result<Launch, i32> {
    let config_path = match version_dir {
        Some(version) if version.join("launch.json").exists() => version.join("launch.json"),
        _ => app_dir.join("launch.json"),
    };
    let cfg = match fs::read_to_string(&config_path) {
        Ok(text) => match parse_launch_json(&text) {
            Ok(cfg) => cfg,
            Err(err) => {
                if show_dialog {
                    show_error_dialog("r-interface play", &format!("Failed to parse {}: {err}", config_path.display()));
                }
                return Err(2);
            }
        },
        Err(_) => LaunchConfig::default(),
    };

    for dir in &cfg.create_dirs {
        let _ = fs::create_dir_all(app_dir.join(dir));
    }

    let options_path = app_dir.join(&cfg.options_file);
    let options_text = fs::read_to_string(&options_path).ok();
    let args = build_arguments(app_dir, version_dir, &cfg, options_text.as_deref(), extra_cli);
    let engine_path = {
        let candidate = PathBuf::from(&cfg.engine);
        if candidate.is_absolute() { candidate } else { resolve(app_dir, version_dir, &cfg.engine) }
    };
    let log_path = {
        let candidate = PathBuf::from(&cfg.log);
        if candidate.is_absolute() { candidate } else { app_dir.join(candidate) }
    };

    let inherit_stdio = extra_cli.iter().any(|a| a == "--headless" || a == "--session");

    let mut cmd = Command::new(&engine_path);
    cmd.args(&args).current_dir(app_dir).env("R_INTERFACE_LAUNCH_QPC", qpc.to_string());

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
    Ok(Launch { cfg, command: cmd, engine_path, log_path, inherit_stdio })
}

/// Starts the engine and watches it; the outcome, or the exit code when it could not start
fn start(launch: &mut Launch, watch: &Watch, show_dialog: bool) -> Result<Outcome, i32> {
    match launch.command.spawn() {
        Ok(child) => Ok(supervise(child, watch)),
        Err(err) => {
            if !launch.inherit_stdio {
                let msg = format!("Could not start {}:\n\n{err}", launch.engine_path.display());
                let _ = File::create(&launch.log_path).and_then(|mut f| writeln!(f, "{msg}"));
                if show_dialog {
                    show_error_dialog(&launch.cfg.title, &msg);
                }
            } else {
                eprintln!("r-interface-launch: failed to start {}: {err}", launch.engine_path.display());
            }
            Err(1)
        }
    }
}

fn exit_dialog(launch: &Launch, code: i32, show_dialog: bool, extra: &str) {
    if code != 0 && !launch.inherit_stdio && show_dialog {
        let tail = tail_lines(&launch.log_path, 25);
        let msg = format!("The application stopped with exit code {code}.{extra}\n\nLast lines of {}:\n\n{tail}", launch.log_path.display());
        show_error_dialog(&launch.cfg.title, &msg);
    }
}

fn run_in(app_dir: &Path, extra_cli: &[String], qpc: i64, show_dialog: bool) -> i32 {
    let previous = extra_cli.iter().any(|a| a == PREVIOUS);
    let extra_cli: Vec<String> = extra_cli.iter().filter(|a| *a != PREVIOUS).cloned().collect();
    let harness = extra_cli.iter().any(|a| a == "--headless" || a == "--session");
    let layout = Layout { app: app_dir.to_path_buf() };

    if previous {
        let version = layout.previous();
        if !version.is_dir() {
            if show_dialog {
                show_error_dialog("r-interface play", &format!("No previous version is kept in {}.", version.display()));
            }
            return 1;
        }
        let mut launch = match prepare(app_dir, Some(&version), &extra_cli, qpc, show_dialog) {
            Ok(launch) => launch,
            Err(code) => return code,
        };
        return match start(&mut launch, &Watch::default(), show_dialog) {
            Ok(Outcome::Exited { code, .. }) => {
                exit_dialog(&launch, code, show_dialog, "");
                code
            }
            Ok(Outcome::NoWindow) => 1,
            Err(code) => code,
        };
    }

    // (a program driving the app over stdio gets the version in place, unwatched)
    let mut pending = None;
    if !harness {
        recover(&layout);
        let options = app_dir.join(fs::read_to_string(app_dir.join("launch.json")).ok().and_then(|t| parse_launch_json(&t).ok()).unwrap_or_default().options_file);
        if !fs::read_to_string(options).is_ok_and(|text| auto_update_off(&text)) {
            swap_in(&layout);
        }
        // (a second start while the new version runs is not its first start)
        pending = read_record(&layout.first_start()).filter(|_| app_running(&layout.app).is_none());
    }

    let mut launch = match prepare(app_dir, None, &extra_cli, qpc, show_dialog) {
        Ok(launch) => launch,
        Err(code) => return code,
    };
    let Some(pending) = pending else {
        return match start(&mut launch, &Watch::default(), show_dialog) {
            Ok(Outcome::Exited { code, .. }) => {
                exit_dialog(&launch, code, show_dialog, "");
                code
            }
            Ok(Outcome::NoWindow) => 1,
            Err(code) => code,
        };
    };

    // The new version's first start
    let summary = pending.get("summary").cloned().unwrap_or_default();
    let note = if summary.is_empty() { "Updated".to_string() } else { format!("Updated: {summary}") };
    let watch = Watch { window_within: cfg!(windows).then_some(FIRST_WINDOW), note: Some(note), log_to: Some(app_dir.to_path_buf()) };
    let (reason, before_window, code) = match start(&mut launch, &watch, show_dialog) {
        Ok(Outcome::Exited { code: 0, window: true }) => {
            let _ = fs::remove_file(layout.first_start());
            layout.log(&format!("{} started and closed cleanly: kept", pending.get("id").map(String::as_str).unwrap_or("?")));
            return 0;
        }
        Ok(Outcome::Exited { code, window: true }) => (format!("exit code {code}"), false, code),
        Ok(Outcome::Exited { code, window: false }) => (format!("exit code {code} before its window showed"), true, code),
        Ok(Outcome::NoWindow) => (format!("no window within {} s", FIRST_WINDOW.as_secs()), true, 1),
        Err(code) => ("the engine could not start".to_string(), true, code),
    };
    let restored = roll_back(&layout, &reason, &launch.log_path);
    if !restored {
        exit_dialog(&launch, code.max(1), show_dialog, &format!("\nThe update failed ({reason}) and the previous version could not be put back: see update\\log.txt."));
        return code.max(1);
    }
    if !before_window {
        exit_dialog(&launch, code, show_dialog, "\nThis was the update's first start, so the app went back to the previous version: the next start uses it.");
        return code;
    }
    // (it never showed a window: start the version put back now)
    let mut launch = match prepare(app_dir, None, &extra_cli, qpc, show_dialog) {
        Ok(launch) => launch,
        Err(code) => return code,
    };
    let watch = Watch {
        window_within: None,
        note: Some(format!("Update failed ({reason}): back on the previous version")),
        log_to: Some(app_dir.to_path_buf()),
    };
    match start(&mut launch, &watch, show_dialog) {
        Ok(Outcome::Exited { code, .. }) => {
            exit_dialog(&launch, code, show_dialog, "");
            code
        }
        Ok(Outcome::NoWindow) => 1,
        Err(code) => code,
    }
}

fn main() {
    let qpc = launch_qpc();
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(err) => {
            show_error_dialog("r-interface play", &format!("Could not locate launcher executable: {err}"));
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
    fn r_interface_launch_parses_options_txt_identically_to_ps1() {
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
    fn r_interface_launch_expands_launch_json_and_forwards_extra_args() {
        let json = r#"{
            "title": "Sample App",
            "engine": "bin/r-interface.exe",
            "log": "logs/last-run.log",
            "options_file": "options.txt",
            "create_dirs": ["logs", "captures"],
            "args": ["play", "--repo", "$APP/repo", "--project", "$APP/game", "--place", "lobby"]
        }"#;
        let cfg = parse_launch_json(json).expect("valid launch.json");
        assert_eq!(cfg.title, "Sample App");
        let app_dir = Path::new("C:\\Apps\\Sample");
        let args = build_arguments(app_dir, None, &cfg, Some("--quality 8\n--fullscreen\n"), &["--headless".into()]);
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

    fn temp_app(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("r-interface-launch-{name}-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A launch.json whose engine is the shell, running `script` (cmd on Windows, sh elsewhere)
    fn shell_launch_json(script_windows: &str, script_unix: &str) -> String {
        let (engine, args_json) = if cfg!(windows) {
            let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
            (comspec.replace('\\', "\\\\"), format!(r#"["/C", "{script_windows}"]"#))
        } else {
            ("/bin/sh".to_string(), format!(r#"["-c", "{script_unix}"]"#))
        };
        format!(r#"{{"title":"Test","engine":"{engine}","log":"logs/last-run.log","create_dirs":["logs"],"args":{args_json}}}"#)
    }

    /// Non-zero child exit writes logs/last-run.log and returns the child exit code cleanly.
    #[test]
    fn r_interface_launch_logs_nonzero_child_exit() {
        let dir = temp_app("crash");
        fs::write(dir.join("launch.json"), shell_launch_json("echo boom-from-child & exit /B 7", "echo boom-from-child; exit 7")).unwrap();
        let code = run_in(&dir, &[], 12345, false);
        assert_eq!(code, 7);
        let log = fs::read_to_string(dir.join("logs").join("last-run.log")).expect("last-run.log written");
        assert!(log.contains("boom-from-child"), "log missed child output: {log}");
        assert!(log.contains("qpc=12345"), "log missed launch header: {log}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_interface_launch_no_auto_update_is_the_launchers_option() {
        let text = "# --no-auto-update\n--quality 8\n";
        assert!(!auto_update_off(text));
        assert_eq!(parse_options_txt(text), vec!["--quality", "8"]);
        let text = "  --no-auto-update  \r\n--quality 8\n";
        assert!(auto_update_off(text));
        assert_eq!(parse_options_txt(text), vec!["--quality", "8"]);
    }

    /// A version folder's items stand in for the app's; the rest stays the app's
    #[test]
    fn r_interface_launch_previous_resolves_its_own_items() {
        let dir = temp_app("resolve");
        let previous = dir.join("previous");
        fs::create_dir_all(previous.join("game")).unwrap();
        let cfg = parse_launch_json(r#"{"args": ["play", "--project", "$APP/game", "--repo", "$APP/repo", "--ready", "$APP/extras/ready.luau"]}"#).unwrap();
        let args = build_arguments(&dir, Some(&previous), &cfg, None, &[]);
        assert_eq!(args[2], previous.join("game").to_string_lossy());
        assert_eq!(args[4], dir.join("repo").to_string_lossy());
        assert_eq!(args[6], dir.join("extras").join("ready.luau").to_string_lossy());
        assert_eq!(resolve(&dir, Some(&previous), "bin/r-interface.exe"), dir.join("bin").join("r-interface.exe"));
        fs::create_dir_all(previous.join("bin")).unwrap();
        assert_eq!(resolve(&dir, Some(&previous), "bin/r-interface.exe"), previous.join("bin").join("r-interface.exe"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn version(dir: &Path, id: &str, launch_json: &str) {
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin").join("engine.txt"), id).unwrap();
        fs::write(dir.join("launch.json"), launch_json).unwrap();
        fs::write(dir.join("VERSION"), format!("id={id}\n")).unwrap();
    }

    fn stage(app: &Path, id: &str, launch_json: &str) {
        let staging = app.join("staging");
        version(&staging, id, launch_json);
        fs::write(staging.join("READY"), format!("id={id}\nsummary=Faster {id}\n")).unwrap();
    }

    #[test]
    fn r_interface_launch_swaps_a_ready_stage_and_keeps_the_version_before() {
        let app = temp_app("swap");
        let ok = shell_launch_json("exit /B 0", "exit 0");
        version(&app, "v1", &ok);
        fs::create_dir_all(app.join("previous")).unwrap();
        fs::write(app.join("previous").join("VERSION"), "id=v0\n").unwrap();
        stage(&app, "v2", &ok);
        let layout = Layout { app: app.clone() };
        let record = swap_in(&layout).expect("swapped");
        assert_eq!(record.get("summary").map(String::as_str), Some("Faster v2"));
        assert_eq!(fs::read_to_string(app.join("VERSION")).unwrap(), "id=v2\n");
        assert_eq!(fs::read_to_string(app.join("bin").join("engine.txt")).unwrap(), "v2");
        assert_eq!(fs::read_to_string(app.join("previous").join("VERSION")).unwrap(), "id=v1\n");
        assert_eq!(fs::read_to_string(app.join("previous").join("bin").join("engine.txt")).unwrap(), "v1");
        assert!(!app.join("staging").exists() && !layout.journal().exists());
        let olds: Vec<_> = fs::read_dir(layout.records()).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with("old-")).collect();
        assert_eq!(olds.len(), 1, "the version before previous\\ waits in update\\old-*");
        let pending = read_record(&layout.first_start()).expect("first start pending");
        assert_eq!(pending.get("items").map(String::as_str), Some("VERSION,bin,launch.json"));
        let _ = fs::remove_dir_all(&app);
    }

    #[test]
    fn r_interface_launch_undoes_a_swap_cut_short() {
        let app = temp_app("recover");
        let ok = shell_launch_json("exit /B 0", "exit 0");
        version(&app, "v1", &ok);
        stage(&app, "v2", &ok);
        let layout = Layout { app: app.clone() };
        // (as if the PC went off after `bin` moved: old bin held, new bin live, VERSION not yet)
        fs::create_dir_all(layout.held()).unwrap();
        fs::rename(app.join("bin"), layout.held().join("bin")).unwrap();
        fs::write(layout.journal(), "begin\nold bin\nnew bin\n").unwrap();
        fs::rename(app.join("staging").join("bin"), app.join("bin")).unwrap();
        recover(&layout);
        assert_eq!(fs::read_to_string(app.join("bin").join("engine.txt")).unwrap(), "v1");
        assert_eq!(fs::read_to_string(app.join("staging").join("bin").join("engine.txt")).unwrap(), "v2");
        assert!(!layout.journal().exists() && !layout.held().exists());
        // and the stage still swaps in
        assert!(swap_in(&layout).is_some());
        assert_eq!(fs::read_to_string(app.join("bin").join("engine.txt")).unwrap(), "v2");
        let _ = fs::remove_dir_all(&app);
    }

    /// A new version that fails its first start goes back to the one before, which starts at once; its id is never
    /// swapped in again
    #[test]
    fn r_interface_launch_rolls_back_a_failed_first_start() {
        let app = temp_app("rollback");
        version(&app, "v1", &shell_launch_json("echo good-v1 & exit /B 0", "echo good-v1; exit 0"));
        // (an earlier update kept v0 in previous\)
        fs::create_dir_all(app.join("previous")).unwrap();
        fs::write(app.join("previous").join("VERSION"), "id=v0\n").unwrap();
        stage(&app, "v2", &shell_launch_json("echo bad-v2 & exit /B 1", "echo bad-v2; exit 1"));
        let code = run_in(&app, &[], 1, false);
        assert_eq!(code, 0, "the version put back ran");
        assert_eq!(fs::read_to_string(app.join("VERSION")).unwrap(), "id=v1\n");
        assert_eq!(fs::read_to_string(app.join("bin").join("engine.txt")).unwrap(), "v1");
        let layout = Layout { app: app.clone() };
        assert_eq!(layout.rejected_ids(), vec!["v2".to_string()]);
        let rejected = fs::read_to_string(layout.rejected()).unwrap();
        assert!(rejected.contains("exit code 1 before its window showed"), "{rejected}");
        assert!(!layout.first_start().exists());
        // the version before v1 is previous\ again, and no old-* is left over
        assert_eq!(fs::read_to_string(app.join("previous").join("VERSION")).unwrap(), "id=v0\n");
        let leftover = fs::read_dir(layout.records()).unwrap().filter_map(Result::ok).any(|entry| entry.file_name().to_string_lossy().starts_with("old-"));
        assert!(!leftover);
        let log = fs::read_to_string(app.join("logs").join("last-run.log")).unwrap();
        assert!(log.contains("good-v1"), "{log}");
        // the same version staged again is set aside, not swapped in
        stage(&app, "v2", &shell_launch_json("exit /B 1", "exit 1"));
        assert!(swap_in(&layout).is_none());
        assert!(!app.join("staging").exists());
        assert_eq!(fs::read_to_string(app.join("VERSION")).unwrap(), "id=v1\n");
        let _ = fs::remove_dir_all(&app);
    }

    #[test]
    fn r_interface_launch_keeps_a_new_version_that_starts_and_honours_the_off_switch() {
        let app = temp_app("keep");
        version(&app, "v1", &shell_launch_json("exit /B 0", "exit 0"));
        fs::write(app.join("options.txt"), "--no-auto-update\n").unwrap();
        stage(&app, "v2", &shell_launch_json("exit /B 0", "exit 0"));
        assert_eq!(run_in(&app, &[], 1, false), 0);
        assert_eq!(fs::read_to_string(app.join("VERSION")).unwrap(), "id=v1\n", "off: no swap");
        assert!(app.join("staging").join("READY").exists());
        fs::write(app.join("options.txt"), "# --no-auto-update\n").unwrap();
        // (a run with no window counts as a failed first start on Windows; elsewhere nothing watches windows)
        let layout = Layout { app: app.clone() };
        assert!(swap_in(&layout).is_some());
        assert_eq!(fs::read_to_string(app.join("VERSION")).unwrap(), "id=v2\n");
        // --previous starts the kept version's items
        fs::write(app.join("previous").join("launch.json"), shell_launch_json("echo from-previous & exit /B 3", "echo from-previous; exit 3")).unwrap();
        assert_eq!(run_in(&app, &[PREVIOUS.to_string()], 1, false), 3);
        let log = fs::read_to_string(app.join("logs").join("last-run.log")).unwrap();
        assert!(log.contains("from-previous"), "{log}");
        let _ = fs::remove_dir_all(&app);
    }
}
