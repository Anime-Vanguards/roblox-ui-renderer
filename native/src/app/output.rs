//! The output panel (View > Output, or F9 as in a Roblox client; closed by default): the open story's output as the engine
//! reports it, in the order written: prints, LogService's info lines, warnings, errors with their stack (one that stops the
//! story, one raised in a connection or a spawned thread, one the engine logs) and the members the engine doesn't emulate.
//! Each kind has its own colour (Studio's: prints white, info blue, warnings orange, errors red) and the story's clock
//! (seconds since its engine started) beside each line, and the chips at the top show or hide each kind.
//!
//! It starts empty each time the story opens (a reload, a Device change, another story), and Clear empties it. It keeps
//! the newest [`LINES`] lines and says how many older ones it dropped. A click selects a line, Shift+click a range and
//! Ctrl+A every line shown; Ctrl+C, Copy or the right-click menu copies them as text (the selection, or every line shown).
//!
//! Closed, it asks the engine for nothing: the session sends lines only to a frame command that asks
//! (engine/session.rs `with_output`), and the panel isn't drawn. The mount's lines come with the story's ready reply.

use std::collections::VecDeque;

use egui::{Color32, Key, Margin, Modifiers, Rect, RichText, Sense, TextStyle, Ui, Vec2, pos2};
use serde_json::{Value, json};

use super::theme;

/// The lines the panel keeps, the newest (the session sends no more in one reply)
pub(super) const LINES: usize = crate::engine::session::OUTPUT_LINES;
/// A line's message is kept to this many bytes, the rest cut (a story printing a huge string every frame stays bounded)
const MESSAGE_BYTES: usize = 8 * 1024;
/// The rows a message shows at most; a last row says how many lines more it has (a copy holds them all)
const MESSAGE_ROWS: usize = 40;
const ROW: f32 = 20.0;
/// The clock's column
const CLOCK: f32 = 76.0;
/// A stack's rows are set in this far
const STACK_INDENT: f32 = 16.0;

/// What wrote a line (the engine's output kinds)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Print,
    Info,
    Warn,
    Error,
    /// A member the engine doesn't emulate, at its first use
    Missing,
}

impl Kind {
    const ALL: [Kind; 5] = [Kind::Print, Kind::Info, Kind::Warn, Kind::Error, Kind::Missing];

    fn read(kind: &str) -> Kind {
        match kind {
            "info" => Kind::Info,
            "warn" => Kind::Warn,
            "error" => Kind::Error,
            "missing" => Kind::Missing,
            _ => Kind::Print,
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// Its chip's name
    fn label(self) -> &'static str {
        match self {
            Kind::Print => "Output",
            Kind::Info => "Info",
            Kind::Warn => "Warnings",
            Kind::Error => "Errors",
            Kind::Missing => "Not emulated",
        }
    }

    /// Its text's colour: Studio's output colours, on the panel's grey
    fn color(self) -> Color32 {
        match self {
            Kind::Print => theme::TEXT,
            Kind::Info => theme::INFO,
            Kind::Warn => theme::WARNING,
            Kind::Error => theme::ERROR,
            Kind::Missing => theme::TEXT_WEAK,
        }
    }

    /// How a copied line names its kind, as `ree run --verbose` does (a print has none)
    fn tag(self) -> &'static str {
        match self {
            Kind::Print => "",
            Kind::Info => "[info] ",
            Kind::Warn => "[warn] ",
            Kind::Error => "[error] ",
            Kind::Missing => "[missing] ",
        }
    }
}

/// One line of output (an engine output entry)
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub kind: Kind,
    /// The story's clock when it was written: the engine's virtual time, in seconds
    pub time: f64,
    /// A loopback run's side that wrote it ("server", "client"); none in a story's own run
    pub side: Option<String>,
    pub message: String,
    /// Where it was raised, as a client's output shows an error's stack: `Stack Begin`, `Script '<chunk>', Line <n>` a frame
    /// of the script's own code, `Stack End` (a member not emulated: the one place a script first used it)
    pub stack: Vec<String>,
    /// The message's rows shown, and the lines it has beyond them
    message_rows: usize,
    more: usize,
}

impl Line {
    /// An output line as the engine writes it (`ree run`'s: kind, message, time, trace, side)
    pub fn read(value: &Value) -> Line {
        let kind = Kind::read(value["kind"].as_str().unwrap_or_default());
        let mut message = value["message"].as_str().map(str::to_string).unwrap_or_else(|| super::display_value(&value["message"]));
        if message.len() > MESSAGE_BYTES {
            let mut end = MESSAGE_BYTES;
            while !message.is_char_boundary(end) {
                end -= 1;
            }
            let cut = message.len() - end;
            message.truncate(end);
            message.push_str(&format!("… ({cut} more bytes)"));
        }
        let lines = message.split('\n').count();
        let frames = value["trace"].as_str().map(stack_frames);
        let stack = match (kind, frames) {
            (Kind::Error | Kind::Warn, Some(frames)) => std::iter::once("Stack Begin".to_string()).chain(frames).chain(["Stack End".to_string()]).collect(),
            (_, Some(frames)) => frames,
            (_, None) => Vec::new(),
        };
        let message_rows = lines.min(MESSAGE_ROWS);
        Line {
            kind,
            time: value["time"].as_f64().unwrap_or_default(),
            side: value["side"].as_str().map(str::to_string),
            message,
            stack,
            message_rows,
            more: lines - message_rows,
        }
    }

    fn rows(&self) -> usize {
        self.message_rows + usize::from(self.more > 0) + self.stack.len()
    }

    /// A row's text, and whether it is the stack's
    fn row(&self, row: usize) -> (std::borrow::Cow<'_, str>, bool) {
        if row < self.message_rows {
            (self.message.split('\n').nth(row).unwrap_or_default().trim_end_matches('\r').into(), false)
        } else if self.more > 0 && row == self.message_rows {
            (format!("… {} more lines", self.more).into(), false)
        } else {
            let index = row - self.message_rows - usize::from(self.more > 0);
            (self.stack.get(index).map(String::as_str).unwrap_or_default().into(), true)
        }
    }

    /// The line as text: the clock, the kind (`[warn] ` ...), the message, the stack a line a frame set in four spaces, as a
    /// client writes an error's text
    pub fn text(&self) -> String {
        let side = self.side.as_deref().map(|side| format!("[{side}] ")).unwrap_or_default();
        let mut text = format!("{}  {side}{}{}", clock(self.time), self.kind.tag(), self.message);
        for frame in &self.stack {
            text.push_str("\n    ");
            text.push_str(frame);
        }
        text
    }
}

/// The frames of a Luau traceback (`<chunk>:<line>[ function <name>]` a line, the engine's trace) as Roblox's output names
/// them: `Script '<chunk>', Line <n>`, with ` - function <name>` for a named function; the script's own code only (the engine's
/// own Luau, `rur.*`, and C functions have no frame), as the engine names them for LogService
fn stack_frames(trace: &str) -> Vec<String> {
    trace
        .lines()
        .filter_map(|line| {
            let (place, function) = match line.split_once(" function ") {
                Some((place, function)) => (place, Some(function)),
                None => (line, None),
            };
            let (chunk, number) = place.rsplit_once(':')?;
            if chunk.starts_with("rur.") || chunk.starts_with('[') || number.parse::<u32>().is_err() {
                return None;
            }
            Some(match function {
                Some(function) => format!("Script '{chunk}', Line {number} - function {function}"),
                None => format!("Script '{chunk}', Line {number}"),
            })
        })
        .collect()
}

/// The story's clock as the panel shows it: minutes and seconds to the millisecond (`00:12.350`)
fn clock(time: f64) -> String {
    let millis = (time.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}.{:03}", millis / 60_000, millis / 1000 % 60, millis % 1000)
}

#[derive(Default)]
pub(super) struct Output {
    pub open: bool,
    /// The newest lines, oldest first
    lines: VecDeque<Line>,
    /// The number of the first of `lines` (each line's number stays as lines are dropped before it)
    first: u64,
    /// Lines dropped before the first kept: past [`LINES`], or never had (the session skipped them)
    pub dropped: u64,
    counts: [usize; 5],
    /// The kinds hidden (the chips)
    hidden: [bool; 5],
    /// The rows of the lines shown: (line number, row in it)
    rows: VecDeque<(u64, usize)>,
    /// The lines selected: the first clicked and the last (numbers; the shown ones between them)
    selection: Option<(u64, u64)>,
}

impl Output {
    /// What a frame command asks for its `output`: nothing while the panel is closed
    pub fn ask(&self) -> Option<Value> {
        self.open.then(|| json!(true))
    }

    /// The story opens again: no lines, nothing dropped or selected (the panel stays open or closed, its chips as they were)
    pub fn reset(&mut self) {
        self.clear();
    }

    /// Clear: every line so far goes
    pub fn clear(&mut self) {
        self.first += self.lines.len() as u64;
        self.lines.clear();
        self.rows.clear();
        self.counts = [0; 5];
        self.dropped = 0;
        self.selection = None;
    }

    /// The mount's lines (the ready reply's `diagnostics.output`: an array, or `{}` for none)
    pub fn begin(&mut self, mount_output: &Value) {
        for line in mount_output.as_array().into_iter().flatten() {
            self.push(Line::read(line));
        }
    }

    /// A reply's `output`: the lines written since the last one, after `skipped` lines the panel never had (every line it
    /// holds is older than those, so they are dropped too: what it shows is always a run of lines with none missing)
    pub fn receive(&mut self, reply: &Value) {
        let Some(output) = reply.get("output") else { return };
        let skipped = output["skipped"].as_u64().unwrap_or(0);
        if skipped > 0 {
            let held = self.lines.len() as u64;
            let dropped = self.dropped;
            self.clear();
            self.dropped = dropped + held + skipped;
        }
        for line in output["lines"].as_array().into_iter().flatten() {
            self.push(Line::read(line));
        }
    }

    pub fn push(&mut self, line: Line) {
        let number = self.first + self.lines.len() as u64;
        if !self.hidden[line.kind.index()] {
            self.rows.extend((0..line.rows()).map(|row| (number, row)));
        }
        self.counts[line.kind.index()] += 1;
        self.lines.push_back(line);
        while self.lines.len() > LINES {
            self.drop_first();
        }
    }

    fn drop_first(&mut self) {
        let Some(line) = self.lines.pop_front() else { return };
        self.counts[line.kind.index()] -= 1;
        while self.rows.front().is_some_and(|(number, _)| *number == self.first) {
            self.rows.pop_front();
        }
        self.first += 1;
        self.dropped += 1;
    }

    pub fn lines(&self) -> impl Iterator<Item = &Line> {
        self.lines.iter()
    }

    fn line(&self, number: u64) -> Option<&Line> {
        number.checked_sub(self.first).and_then(|index| self.lines.get(index as usize))
    }

    fn shown(&self, kind: Kind) -> bool {
        !self.hidden[kind.index()]
    }

    /// Shows or hides a kind's lines
    pub fn set_shown(&mut self, kind: Kind, shown: bool) {
        if self.shown(kind) == shown {
            return;
        }
        self.hidden[kind.index()] = !shown;
        self.rows.clear();
        for (index, line) in self.lines.iter().enumerate() {
            if !self.hidden[line.kind.index()] {
                let number = self.first + index as u64;
                self.rows.extend((0..line.rows()).map(|row| (number, row)));
            }
        }
    }

    fn selected(&self, number: u64) -> bool {
        self.selection.is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&number))
    }

    /// The lines shown that are selected, or with none selected every line shown, as text a line each
    pub fn copy_text(&self) -> String {
        let mut text = String::new();
        for (index, line) in self.lines.iter().enumerate() {
            let number = self.first + index as u64;
            if self.shown(line.kind) && (self.selection.is_none() || self.selected(number)) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&line.text());
            }
        }
        text
    }

    /// The panel's contents: the chips, the dropped count, Copy and Clear; then the lines
    pub fn show(&mut self, ui: &mut Ui) {
        let mut copy = false;
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW);
            ui.label(theme::bold("Output").size(theme::HEADING));
            ui.add_space(8.0);
            for kind in Kind::ALL {
                if kind == Kind::Missing && self.counts[kind.index()] == 0 {
                    continue;
                }
                let hint = if self.shown(kind) { format!("Hide {}", kind.label().to_lowercase()) } else { format!("Show {}", kind.label().to_lowercase()) };
                if chip(ui, kind, self.counts[kind.index()], self.shown(kind)).on_hover_text(hint).clicked() {
                    self.set_shown(kind, !self.shown(kind));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("Clear")).on_hover_text("Clear the output").clicked() {
                    self.clear();
                }
                let what = if self.selection.is_some() { "the selected lines" } else { "every line shown" };
                copy |= ui.add_enabled(!self.rows.is_empty(), egui::Button::new("Copy")).on_hover_text(format!("Copy {what} as text (Ctrl+C)")).clicked();
                if self.dropped > 0 {
                    let text = format!("{} older line{} dropped", thousands(self.dropped), if self.dropped == 1 { "" } else { "s" });
                    ui.label(theme::weak(text).size(theme::SMALL)).on_hover_text(format!("The panel keeps the newest {} lines", thousands(LINES as u64)));
                }
            });
        });
        ui.add_space(4.0);
        let list_id = ui.id().with("output-lines");
        if self.rows.is_empty() {
            let hidden: usize = Kind::ALL.iter().filter(|kind| !self.shown(**kind)).map(|kind| self.counts[kind.index()]).sum();
            let text = match hidden {
                0 => "Nothing written yet".to_string(),
                1 => "1 line, of a kind hidden".to_string(),
                _ => format!("{} lines, of kinds hidden", thousands(hidden as u64)),
            };
            ui.label(theme::weak(text));
            self.selection = None;
            return;
        }
        let focused = ui.memory(|memory| memory.has_focus(list_id));
        if focused {
            let (all, copied) = ui.input_mut(|input| {
                let copied = input.events.iter().any(|event| matches!(event, egui::Event::Copy));
                (input.consume_key(Modifiers::COMMAND, Key::A), copied)
            });
            if all {
                self.selection = self.rows.front().zip(self.rows.back()).map(|(first, last)| (first.0, last.0));
            }
            copy |= copied;
        }
        let mut clicked: Option<(u64, bool)> = None;
        let mut menu: Option<MenuAction> = None;
        // (rows touch: show_rows steps by the row height and the outer spacing)
        ui.spacing_mut().item_spacing.y = 0.0;
        let area = egui::ScrollArea::vertical().id_salt("output-scroll").auto_shrink([false, false]).stick_to_bottom(true).show_rows(
            ui,
            ROW,
            self.rows.len(),
            |ui, visible| {
                for &(number, row) in self.rows.range(visible) {
                    let Some(line) = self.line(number) else { continue };
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::hover());
                    let response = ui.interact(rect, list_id.with((number, row)), Sense::click());
                    let selected = self.selected(number);
                    if selected || response.hovered() {
                        ui.painter().rect_filled(rect, 0.0, if selected { theme::ACCENT_FILL } else { theme::RAISED });
                    }
                    paint_row(ui, rect, line, row);
                    if response.clicked() {
                        clicked = Some((number, ui.input(|input| input.modifiers.shift)));
                    }
                    response.context_menu(|ui| {
                        if ui.button("Copy").clicked() {
                            menu = Some(MenuAction::Copy(number));
                        }
                        if ui.button("Select all").clicked() {
                            menu = Some(MenuAction::SelectAll);
                        }
                        if ui.button("Clear").clicked() {
                            menu = Some(MenuAction::Clear);
                        }
                    });
                }
            },
        );
        theme::fade_overflow(ui, &area);
        // (the list takes the keyboard once a line is clicked: Ctrl+A, Ctrl+C, Escape; the story's preview gives it up)
        ui.interact(area.inner_rect, list_id, Sense::FOCUSABLE);
        if let Some((number, shift)) = clicked {
            self.selection = match (self.selection, shift) {
                (Some((anchor, _)), true) => Some((anchor, number)),
                _ => Some((number, number)),
            };
            ui.memory_mut(|memory| memory.request_focus(list_id));
        }
        match menu {
            Some(MenuAction::Copy(number)) => {
                if !self.selected(number) {
                    self.selection = Some((number, number));
                }
                copy = true;
            }
            Some(MenuAction::SelectAll) => self.selection = self.rows.front().zip(self.rows.back()).map(|(first, last)| (first.0, last.0)),
            Some(MenuAction::Clear) => self.clear(),
            None => {}
        }
        if copy {
            let text = self.copy_text();
            if !text.is_empty() {
                ui.ctx().copy_text(text);
            }
        }
    }
}

enum MenuAction {
    Copy(u64),
    SelectAll,
    Clear,
}

/// A row: the line's clock on its first row, its side when it has one, and its text in its kind's colour (a stack's in
/// the info blue, set in)
fn paint_row(ui: &Ui, rect: Rect, line: &Line, row: usize) {
    let painter = ui.painter();
    let center = rect.center().y;
    let mut x = rect.left() + 8.0;
    if row == 0 {
        let galley = egui::WidgetText::from(theme::weak(clock(line.time)).size(theme::SMALL)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Small);
        painter.galley(pos2(x + CLOCK - 12.0 - galley.size().x, center - galley.size().y / 2.0), galley, theme::TEXT_WEAK);
    }
    x += CLOCK;
    let (text, stack) = line.row(row);
    if row == 0 {
        if let Some(side) = &line.side {
            let label = if side == "server" { "Server" } else { "Client" };
            let galley = egui::WidgetText::from(theme::weak(label).size(theme::SMALL)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Small);
            painter.galley(pos2(x, center - galley.size().y / 2.0), galley, theme::TEXT_WEAK);
        }
    }
    if line.side.is_some() {
        x += 52.0;
    }
    if stack {
        x += STACK_INDENT;
    }
    let color = if stack { theme::INFO } else { line.kind.color() };
    let galley = egui::WidgetText::from(RichText::new(text).color(color)).into_galley(ui, Some(egui::TextWrapMode::Truncate), (rect.right() - x - 8.0).max(8.0), TextStyle::Body);
    painter.galley(pos2(x, center - galley.size().y / 2.0), galley, color);
}

/// A kind's chip: its colour's dot, its name and count; dimmed while its lines are hidden
fn chip(ui: &mut Ui, kind: Kind, count: usize, shown: bool) -> egui::Response {
    let text = format!("{} {}", kind.label(), thousands(count as u64));
    let galley = egui::WidgetText::from(RichText::new(text).color(if shown { theme::TEXT } else { theme::TEXT_WEAK }))
        .into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Body);
    let size = Vec2::new(10.0 + 8.0 + 8.0 + galley.size().x + 10.0, theme::ROW - 4.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if response.hovered() { theme::RAISED_HOVER } else if shown { theme::RAISED } else { theme::PANEL };
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    let dot = pos2(rect.left() + 10.0 + 4.0, rect.center().y);
    let color = kind.color();
    if shown {
        ui.painter().circle_filled(dot, 4.0, color);
    } else {
        ui.painter().circle_stroke(dot, 3.5, egui::Stroke::new(1.0_f32, color));
    }
    ui.painter().galley(pos2(dot.x + 4.0 + 8.0, rect.center().y - galley.size().y / 2.0), galley, theme::TEXT);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), shown, kind.label()));
    response
}

/// A count with thousands separators (`12,345`)
fn thousands(count: u64) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// The panel's frame (as the side panels', across the bottom under the preview)
pub(super) fn frame() -> egui::Frame {
    theme::panel_frame(theme::PANEL, Margin::symmetric(12, 10))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: &str, message: &str) -> Value {
        json!({ "kind": kind, "message": message, "time": 1.25 })
    }

    fn messages(output: &Output) -> Vec<String> {
        output.lines().map(|line| line.message.clone()).collect()
    }

    /// Past its cap the panel drops its oldest lines and counts them; what it shows stays the newest, none missing between
    #[test]
    fn the_panel_drops_its_oldest_lines_past_its_cap() {
        let mut output = Output::default();
        let extra = 7;
        for index in 0..LINES + extra {
            output.push(Line::read(&line(if index % 2 == 0 { "print" } else { "warn" }, &format!("line {index}"))));
        }
        assert_eq!(output.lines().count(), LINES);
        assert_eq!(output.dropped, extra as u64);
        assert_eq!(output.lines().next().unwrap().message, format!("line {extra}"));
        assert_eq!(output.lines().last().unwrap().message, format!("line {}", LINES + extra - 1));
        assert_eq!(output.counts[Kind::Print.index()] + output.counts[Kind::Warn.index()], LINES);
        assert_eq!(output.rows.len(), LINES, "a row each, the dropped lines' rows gone");
        assert_eq!(output.rows.front().unwrap().0, output.first);
        // A reply that says the session skipped lines: what the panel held is older still, and goes
        output.receive(&json!({ "output": { "lines": [line("print", "after the gap")], "skipped": 3 } }));
        assert_eq!(messages(&output), ["after the gap"]);
        assert_eq!(output.dropped, extra as u64 + LINES as u64 + 3);
    }

    /// The story opening again empties the panel, and the next run's lines are all it shows; Clear does the same by hand
    #[test]
    fn the_panel_clears_when_the_story_opens_again() {
        let mut output = Output { open: true, ..Default::default() };
        output.begin(&json!([line("print", "first run")]));
        output.receive(&json!({ "output": { "lines": [line("error", "boom")], "skipped": 0 } }));
        output.selection = Some((0, 1));
        output.reset();
        assert_eq!(output.lines().count(), 0);
        assert!(output.rows.is_empty() && output.selection.is_none() && output.dropped == 0);
        assert!(output.open, "it stays open");
        output.begin(&json!({}));
        output.begin(&json!([line("print", "second run")]));
        assert_eq!(messages(&output), ["second run"]);
        output.clear();
        assert_eq!(output.lines().count(), 0);
    }

    /// Every kind a story writes reaches the panel in order, from its mount (the ready reply) and from later frames (asked for
    /// while the panel is open), none twice, an error with its stack; the story opened again starts the panel over. The app's
    /// own steps (app.rs `receive`, `request_frame`, `open_story`) drive a real engine worker.
    #[test]
    fn the_panel_receives_each_kind_from_a_story_and_starts_over_when_it_reopens() {
        use crate::runtime::{RuntimeEvent, RuntimeOptions, RuntimeWorker};
        use std::{path::PathBuf, time::Duration};
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        let roots = repo.join("native/tests/fixtures");
        let options = RuntimeOptions {
            story: roots.join("ReplicatedStorage/Output.story.luau"),
            project: repo.clone(),
            repo,
            roots: Some(roots.to_string_lossy().into_owned()),
            rojo: None,
            viewport: [640, 480],
            scale: 1.0,
            time: 0.0,
            margin: 0,
            controls: json!({}),
            snapshot_dir: None,
            device: Default::default(),
            no_snapshots: true,
            offline: true,
        };
        let reply = |worker: &RuntimeWorker| match worker.recv_timeout(Duration::from_secs(30)).expect("worker reply") {
            RuntimeEvent::Reply(value) => value,
            other => panic!("unexpected worker event: {other:?}"),
        };
        let mut panel = Output { open: true, ..Default::default() };
        let open = |panel: &mut Output, worker: &RuntimeWorker| {
            panel.reset();
            let ready = reply(worker);
            assert_eq!(ready["type"], "ready", "{ready}");
            panel.receive(&ready);
            panel.begin(ready.pointer("/diagnostics/output").unwrap_or(&Value::Null));
        };
        let run = |panel: &mut Output, worker: &RuntimeWorker, frames: usize| {
            for _ in 0..frames {
                let mut command = json!({ "cmd": "frame", "dt": 1.0 / 60.0, "cadence": "display", "events": [] });
                if let Some(ask) = panel.ask() {
                    command["output"] = ask;
                }
                worker.try_command(command).unwrap();
                panel.receive(&reply(worker));
            }
        };
        let worker = RuntimeWorker::spawn(options.clone()).unwrap();
        open(&mut panel, &worker);
        run(&mut panel, &worker, 12);
        let kinds: Vec<Kind> = panel.lines().map(|line| line.kind).collect();
        assert_eq!(kinds, [Kind::Print, Kind::Warn, Kind::Info, Kind::Error, Kind::Print, Kind::Error], "{:#?}", panel.lines);
        let messages: Vec<&str> = panel.lines().map(|line| line.message.as_str()).collect();
        assert_eq!(messages[..3], ["mounted 1", "a warning at the mount", "an info line"]);
        assert!(messages[3].ends_with("an error in a spawned thread"), "{}", messages[3]);
        assert_eq!(messages[4], "a print in a later frame");
        assert!(messages[5].ends_with("an error in a connection"), "{}", messages[5]);
        for error in panel.lines().filter(|line| line.kind == Kind::Error) {
            assert_eq!((error.stack.first().map(String::as_str), error.stack.last().map(String::as_str)), (Some("Stack Begin"), Some("Stack End")));
            assert!(error.stack.iter().any(|frame| frame.starts_with("Script '") && frame.contains("Output")), "{:?}", error.stack);
        }
        assert!(panel.lines().all(|line| line.stack.is_empty() || line.kind == Kind::Error));
        assert_eq!(panel.dropped, 0);
        // Opened again (a reload): the second run's lines only, its mount's once
        worker.begin_story(options.clone()).unwrap();
        open(&mut panel, &worker);
        run(&mut panel, &worker, 1);
        let kinds: Vec<Kind> = panel.lines().map(|line| line.kind).collect();
        assert_eq!(kinds, [Kind::Print, Kind::Warn, Kind::Info, Kind::Error]);
        // In Play (a playing client, Roblox's own GUI over the story) the story's lines come the same way
        let play = RuntimeOptions { device: crate::StoryDevice { play: true, ..Default::default() }, ..options };
        worker.begin_story(play).unwrap();
        open(&mut panel, &worker);
        run(&mut panel, &worker, 12);
        let ours: Vec<Kind> = panel
            .lines()
            .filter(|line| ["mounted 1", "a warning", "an info", "an error in", "a print in"].iter().any(|text| line.message.contains(text)))
            .map(|line| line.kind)
            .collect();
        assert_eq!(ours, [Kind::Print, Kind::Warn, Kind::Info, Kind::Error, Kind::Print, Kind::Error], "{:#?}", panel.lines);
        worker.stop();
    }

    /// Closed, the panel asks the engine for nothing (the frame command carries no `output`)
    #[test]
    fn a_closed_panel_asks_for_nothing() {
        let mut output = Output::default();
        assert_eq!(output.ask(), None);
        output.open = true;
        assert_eq!(output.ask(), Some(json!(true)));
    }

    /// Each kind reads as its own, an error's stack as a client shows it, and a copy is the lines as text
    #[test]
    fn lines_read_as_their_kinds_and_copy_as_text() {
        let error = Line::read(&json!({ "kind": "error", "message": "Story:4: boom", "time": 0.5,
            "trace": "rur.Engine:12 function Run\nReplicatedStorage.Story:4 function Mount\nReplicatedStorage.Story:9\n[C]:-1" }));
        assert_eq!(error.kind, Kind::Error);
        assert_eq!(error.stack, ["Stack Begin", "Script 'ReplicatedStorage.Story', Line 4 - function Mount", "Script 'ReplicatedStorage.Story', Line 9", "Stack End"]);
        assert_eq!(error.rows(), 5);
        assert_eq!(error.row(2), ("Script 'ReplicatedStorage.Story', Line 4 - function Mount".into(), true));
        assert_eq!(error.text(), "00:00.500  [error] Story:4: boom\n    Stack Begin\n    Script 'ReplicatedStorage.Story', Line 4 - function Mount\n    Script 'ReplicatedStorage.Story', Line 9\n    Stack End");
        let missing = Line::read(&json!({ "kind": "missing", "message": "Foo.Bar is not emulated", "time": 1, "trace": "Workspace.Script:3" }));
        assert_eq!((missing.kind, missing.stack.as_slice()), (Kind::Missing, ["Script 'Workspace.Script', Line 3".to_string()].as_slice()));
        assert_eq!(Line::read(&line("info", "x")).kind, Kind::Info);
        assert_eq!(Line::read(&line("warn", "x")).kind, Kind::Warn);
        assert_eq!(Line::read(&line("print", "x")).kind, Kind::Print);
        let server = Line::read(&json!({ "kind": "print", "message": "hi", "time": 61.0, "side": "server" }));
        assert_eq!(server.text(), "01:01.000  [server] hi");
        // A message of many lines shows its first rows and how many more it has; a huge one is cut
        let long = Line::read(&line("print", &(0..100).map(|i| i.to_string()).collect::<Vec<_>>().join("\n")));
        assert_eq!(long.rows(), MESSAGE_ROWS + 1);
        assert_eq!(long.row(MESSAGE_ROWS).0, format!("… {} more lines", 100 - MESSAGE_ROWS));
        let huge = Line::read(&line("print", &"é".repeat(MESSAGE_BYTES)));
        assert!(huge.message.len() < MESSAGE_BYTES + 32 && huge.message.ends_with("more bytes)"));

        let mut output = Output::default();
        output.begin(&json!([line("print", "a"), line("warn", "b"), line("error", "c")]));
        assert_eq!(output.copy_text(), "00:01.250  a\n00:01.250  [warn] b\n00:01.250  [error] c");
        output.set_shown(Kind::Warn, false);
        assert_eq!(output.rows.len(), 2);
        output.selection = Some((2, 0));
        assert_eq!(output.copy_text(), "00:01.250  a\n00:01.250  [error] c", "a selection copies the lines shown in it");
        output.set_shown(Kind::Warn, true);
        assert_eq!(output.rows.len(), 3);
    }
}
