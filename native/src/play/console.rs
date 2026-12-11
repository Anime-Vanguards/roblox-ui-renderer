//! `r-interface play`'s Developer Console (F9), as a Roblox client's Log shows the output: the client's lines or the server's,
//! each kind in its colour, an error's or a warning's stack under it, filtered by kind and by text. The game doesn't get
//! F9, and while the console is open the mouse is the window's: the cursor shows and the game doesn't lock it.

use egui::{Align2, Color32, FontId, Rect, Sense, vec2};
use serde_json::Value;

/// The lines the console keeps; past them it drops the oldest
const MAX_LINES: usize = 20_000;
/// A row's height, and the room its moment takes before its text
const ROW: f32 = 17.0;
const TIME: f32 = 72.0;
const FONT: f32 = 13.0;

const PRINT: Color32 = Color32::from_rgb(0xef, 0xef, 0xef);
const INFO: Color32 = Color32::from_rgb(0x6c, 0xb4, 0xff);
const WARN: Color32 = Color32::from_rgb(0xff, 0xa8, 0x3c);
const ERROR: Color32 = Color32::from_rgb(0xff, 0x5f, 0x5f);
const DIM: Color32 = Color32::from_rgb(0x9c, 0x9c, 0x9c);
const TRACE: Color32 = Color32::from_rgb(0x8c, 0xb4, 0xe6);

/// A line's kind, as `r-engine run` writes it (`print`, `info`, `warn`, `error`; `missing` for a member the engine does not
/// emulate, shown with the warnings)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Print,
    Info,
    Warn,
    Error,
    Missing,
}

impl Kind {
    fn of(name: &str) -> Kind {
        match name {
            "info" => Kind::Info,
            "warn" => Kind::Warn,
            "error" => Kind::Error,
            "missing" => Kind::Missing,
            _ => Kind::Print,
        }
    }

    /// The filter that shows it: Output, Info, Warnings, Errors
    fn filter(self) -> usize {
        match self {
            Kind::Print => 0,
            Kind::Info => 1,
            Kind::Warn | Kind::Missing => 2,
            Kind::Error => 3,
        }
    }

    fn colour(self) -> Color32 {
        match self {
            Kind::Print => PRINT,
            Kind::Info => INFO,
            Kind::Warn => WARN,
            Kind::Error => ERROR,
            Kind::Missing => DIM,
        }
    }
}

/// An output line: its kind, whether the server wrote it, the engine's clock then, its text and its stack
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub server: bool,
    pub time: f64,
    pub message: String,
    pub trace: Option<String>,
}

impl Line {
    /// A line as `Play::output` gives it (`kind`, `message`, `time`, `trace`, `side`)
    pub fn from_json(line: &Value) -> Line {
        Line {
            kind: Kind::of(line["kind"].as_str().unwrap_or("print")),
            server: line["side"].as_str() == Some("server"),
            time: line["time"].as_f64().unwrap_or(0.0),
            message: line["message"].as_str().unwrap_or("").to_string(),
            trace: line["trace"].as_str().filter(|trace| !trace.trim().is_empty()).map(str::to_string),
        }
    }
}

/// A row the list draws: one line of text of a line, with the line's moment on its first row
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub time: Option<f64>,
    pub text: String,
    pub colour: Color32,
}

pub struct Console {
    pub open: bool,
    lines: std::collections::VecDeque<Line>,
    /// The server's lines shown, else the client's
    server: bool,
    /// Output, Info, Warnings, Errors shown
    shown: [bool; 4],
    search: String,
    /// The rows of the lines shown, made again when a line comes or the filter changes
    rows: Vec<Row>,
    stale: bool,
    /// The characters a row holds at the console's width (a longer line wraps)
    columns: usize,
    /// Where the console was drawn last: the pointer over it is the console's, not the game's
    rect: Option<Rect>,
}

impl Default for Console {
    fn default() -> Self {
        Console { open: false, lines: Default::default(), server: false, shown: [true; 4], search: String::new(), rows: Vec::new(), stale: true, columns: 120, rect: None }
    }
}

impl Console {
    pub fn push(&mut self, line: &Value) {
        if self.lines.len() == MAX_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(Line::from_json(line));
        self.stale = true;
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        if !self.open {
            self.rect = None;
        }
    }

    /// Whether `pos` is over the console as it was drawn last
    pub fn contains(&self, pos: egui::Pos2) -> bool {
        self.open && self.rect.is_some_and(|rect| rect.contains(pos))
    }

    /// A session's `{"cmd":"console"}`: `open` opens or closes it, `side` shows the `client`'s or the `server`'s lines,
    /// `search` filters them; replied with the rows shown (for programs and tests)
    pub fn command(&mut self, command: &Value) -> anyhow::Result<Value> {
        if let Some(open) = command.get("open").and_then(Value::as_bool) {
            self.open = open;
        }
        match command.get("side").and_then(Value::as_str) {
            Some("server") => self.server = true,
            Some("client") => self.server = false,
            Some(other) => anyhow::bail!("console: side is client or server, not {other:?}"),
            None => {}
        }
        if let Some(search) = command.get("search").and_then(Value::as_str) {
            self.search = search.to_string();
        }
        self.stale = true;
        self.refresh();
        let rows: Vec<&str> = self.rows.iter().map(|row| row.text.as_str()).collect();
        Ok(serde_json::json!({"type": "console", "open": self.open, "side": if self.server { "server" } else { "client" }, "rows": rows}))
    }

    /// The rows of the lines the filters show, made again when stale
    fn refresh(&mut self) {
        if !self.stale {
            return;
        }
        self.stale = false;
        self.rows = rows(self.lines.iter(), self.server, self.shown, &self.search, self.columns);
    }

    /// Errors and warnings of a side, for its tab
    fn counts(&self, server: bool) -> (usize, usize) {
        let side = self.lines.iter().filter(|line| line.server == server);
        side.fold((0, 0), |(errors, warnings), line| match line.kind {
            Kind::Error => (errors + 1, warnings),
            Kind::Warn => (errors, warnings + 1),
            _ => (errors, warnings),
        })
    }

    /// Draws the console over `frame` (the rect the game is shown in) while it is open
    pub fn show(&mut self, ctx: &egui::Context, frame: Rect) {
        if !self.open {
            return;
        }
        let size = egui::vec2((frame.width() * 0.7).max(420.0), (frame.height() * 0.6).max(240.0));
        let mut open = true;
        let response = egui::Window::new("Developer Console")
            .id(egui::Id::new("r-interface-play-console"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_rect(Rect::from_center_size(frame.center(), size))
            .show(ctx, |ui| self.contents(ui));
        self.rect = response.map(|response| response.response.rect);
        if !open {
            self.toggle();
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for server in [false, true] {
                let (errors, warnings) = self.counts(server);
                let mut label = String::from(if server { "Server" } else { "Client" });
                if errors > 0 {
                    label += &format!("  {errors} error{}", if errors == 1 { "" } else { "s" });
                }
                if warnings > 0 {
                    label += &format!("  {warnings} warning{}", if warnings == 1 { "" } else { "s" });
                }
                if ui.selectable_label(self.server == server, label).clicked() && self.server != server {
                    self.server = server;
                    self.stale = true;
                }
            }
        });
        ui.horizontal(|ui| {
            for (index, name) in ["Output", "Info", "Warnings", "Errors"].into_iter().enumerate() {
                self.stale |= ui.checkbox(&mut self.shown[index], name).changed();
            }
            ui.separator();
            let search = egui::TextEdit::singleline(&mut self.search).hint_text("Filter").desired_width(220.0);
            self.stale |= ui.add(search).changed();
            if ui.button("Clear").clicked() {
                self.lines.clear();
                self.stale = true;
            }
        });
        ui.separator();
        let font = FontId::monospace(FONT);
        let glyph = ui.painter().layout_no_wrap("0".into(), font.clone(), DIM).size().x.max(1.0);
        let columns = (((ui.available_width() - TIME - 16.0) / glyph).floor() as usize).max(20);
        if columns != self.columns {
            self.columns = columns;
            self.stale = true;
        }
        self.refresh();
        // (rows touch: show_rows steps by the row height and the outer spacing)
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show_rows(ui, ROW, self.rows.len(), |ui, range| {
            for row in &self.rows[range] {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                let painter = ui.painter();
                if let Some(time) = row.time {
                    painter.text(rect.left_center(), Align2::LEFT_CENTER, format!("{time:>8.2}"), font.clone(), DIM);
                }
                painter.text(rect.left_center() + vec2(TIME, 0.0), Align2::LEFT_CENTER, &row.text, font.clone(), row.colour);
            }
        });
    }
}

/// The rows of `lines` a console shows: the side's lines of the kinds shown whose text or stack holds `search` (any case),
/// each line's text a row a line of it (wrapped at `columns` characters), an error's or a warning's stack under it
pub fn rows<'a>(lines: impl Iterator<Item = &'a Line>, server: bool, shown: [bool; 4], search: &str, columns: usize) -> Vec<Row> {
    let search = search.trim().to_lowercase();
    let mut rows = Vec::new();
    for line in lines {
        if line.server != server || !shown[line.kind.filter()] {
            continue;
        }
        if !search.is_empty() && !line.message.to_lowercase().contains(&search) && !line.trace.as_ref().is_some_and(|trace| trace.to_lowercase().contains(&search)) {
            continue;
        }
        // (an empty message is a row too, as an empty print shows one)
        let texts: Vec<&str> = if line.message.is_empty() { vec![""] } else { line.message.lines().collect() };
        for (index, text) in texts.into_iter().flat_map(|text| wrap(text, columns)).enumerate() {
            rows.push(Row { time: (index == 0).then_some(line.time), text, colour: line.kind.colour() });
        }
        if matches!(line.kind, Kind::Error | Kind::Warn)
            && let Some(trace) = &line.trace
        {
            let stack = trace.lines().filter(|text| !text.trim().is_empty()).flat_map(|text| wrap(&format!("  {}", text.trim_end()), columns));
            rows.extend(stack.map(|text| Row { time: None, text, colour: TRACE }));
        }
    }
    rows
}

/// A line of text in pieces of `columns` characters at most (one empty piece for an empty line)
fn wrap(text: &str, columns: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(columns.max(1)).map(|piece| piece.iter().collect()).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn lines() -> Vec<Line> {
        [
            json!({"kind": "print", "message": "hello", "time": 0.5, "side": "client"}),
            json!({"kind": "error", "message": "boom\nsecond line", "time": 1.25, "side": "client", "trace": "Script 'A', Line 3\nScript 'B', Line 9\n"}),
            json!({"kind": "warn", "message": "careful", "time": 2.0, "side": "server", "trace": "Script 'S', Line 1"}),
            json!({"kind": "missing", "message": "TeleportService.TeleportAsync is not emulated", "time": 3.0, "side": "server"}),
            json!({"kind": "info", "message": "a line with no side", "time": 4.0}),
        ]
        .iter()
        .map(Line::from_json)
        .collect()
    }

    fn texts(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.text.as_str()).collect()
    }

    /// The client's lines (a line with no side is the client's), each line of a message a row, an error's stack under it
    #[test]
    fn the_client_tab_shows_the_clients_lines_with_their_stacks() {
        let lines = lines();
        let rows = rows(lines.iter(), false, [true; 4], "", 200);
        assert_eq!(texts(&rows), ["hello", "boom", "second line", "  Script 'A', Line 3", "  Script 'B', Line 9", "a line with no side"]);
        assert_eq!(rows.iter().map(|row| row.time).collect::<Vec<_>>(), [Some(0.5), Some(1.25), None, None, None, Some(4.0)]);
        assert_eq!(rows[1].colour, ERROR);
        assert_eq!(rows[3].colour, TRACE);
    }

    /// The server's lines: a member the engine doesn't emulate shows with the warnings
    #[test]
    fn the_server_tab_shows_not_emulated_lines_with_the_warnings() {
        let lines = lines();
        assert_eq!(texts(&rows(lines.iter(), true, [true; 4], "", 200)), ["careful", "  Script 'S', Line 1", "TeleportService.TeleportAsync is not emulated"]);
        assert_eq!(texts(&rows(lines.iter(), true, [true, true, false, true], "", 200)), Vec::<&str>::new());
    }

    /// The filter keeps the lines whose text or stack holds it, in any case, and the kinds unticked stay out
    #[test]
    fn the_filter_matches_text_and_stacks_in_any_case() {
        let lines = lines();
        assert_eq!(texts(&rows(lines.iter(), false, [true; 4], "SCRIPT 'b'", 200)), ["boom", "second line", "  Script 'A', Line 3", "  Script 'B', Line 9"]);
        assert_eq!(texts(&rows(lines.iter(), false, [true, true, true, false], "", 200)), ["hello", "a line with no side"]);
    }

    /// A line longer than the console is wide wraps, its moment on its first row only; an empty message is one row
    #[test]
    fn a_long_line_wraps_at_the_consoles_width() {
        let lines = [json!({"kind": "print", "message": "abcdefghij", "time": 1.0, "side": "client"}), json!({"kind": "print", "message": "", "time": 2.0, "side": "client"})].iter().map(Line::from_json).collect::<Vec<_>>();
        let rows = rows(lines.iter(), false, [true; 4], "", 4);
        assert_eq!(texts(&rows), ["abcd", "efgh", "ij", ""]);
        assert_eq!(rows.iter().map(|row| row.time).collect::<Vec<_>>(), [Some(1.0), None, None, Some(2.0)]);
    }

    /// The console keeps the newest lines past its limit, and a session's command answers the rows it shows
    #[test]
    fn the_console_keeps_the_newest_lines_and_answers_its_rows() {
        let mut console = Console::default();
        for index in 0..MAX_LINES + 5 {
            console.push(&json!({"kind": "print", "message": format!("line {index}"), "time": 0.0, "side": "client"}));
        }
        let reply = console.command(&json!({"open": true, "search": "line 5"})).unwrap();
        assert_eq!(reply["open"], true);
        assert_eq!(console.lines.front().unwrap().message, "line 5");
        assert!(reply["rows"].as_array().unwrap().iter().all(|row| row.as_str().unwrap().contains("line 5")));
        assert!(console.command(&json!({"side": "both"})).is_err());
    }
}
