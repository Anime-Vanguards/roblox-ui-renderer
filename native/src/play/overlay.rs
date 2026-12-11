//! `r-interface play`'s stats overlay, opened with Roblox's own keys (docs/play.md "Stats"):
//!
//! | Keys | Pane |
//! |---|---|
//! | Ctrl+Shift+F1 | Summary: FPS, the frame time graph with its spikes (hover a bar: its breakdown), memory, instances, deferred jobs |
//! | Ctrl+Shift+F2 | Render: each part of the frame now, at p50 and at p95, and its share |
//! | Ctrl+Shift+F3 | Network: the loopback's server and client, and the world's stream to r-object |
//! | Ctrl+Shift+F4 | Physics: whether it runs, the step and its buckets |
//! | Ctrl+F6 | The MicroProfiler: every scope of every frame on one time axis (Ctrl+P pauses it) |
//!
//! The numbers are the frames' own: nothing is smoothed, a spike shows as the frame it was. Closed, the overlay costs
//! nothing: it reads no counts and draws nothing, and the MicroProfiler records only while it is open.

use std::collections::VecDeque;

use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};

use super::{FrameTimes, Gauges, flag::FrameRecord};

/// The frame's parts as the graph stacks them, bottom to top, with their colours (the categorical palette's first six
/// dark-mode slots, in order: checked for colour-blind separation on a dark surface).
pub const PARTS: [(&str, Color32); 6] = [
    ("r-engine", Color32::from_rgb(0x33, 0x8c, 0xed)),
    ("bridge", Color32::from_rgb(0xe7, 0x66, 0x24)),
    ("live scene", Color32::from_rgb(0x00, 0xa8, 0x88)),
    ("r-object draw", Color32::from_rgb(0xd2, 0x8e, 0x05)),
    ("r-interface GUI", Color32::from_rgb(0xe2, 0x4d, 0x8b)),
    ("present", Color32::from_rgb(0x0a, 0xac, 0x23)),
];

/// The parts of a frame's times in [`PARTS`]' order: of the world's draw, the part the frame waited for (`r-object`), the
/// draw's end first (beside the engine's step in a window's pipelined frame the rest of it took no time of the frame's).
pub fn parts(times: &FrameTimes) -> [f64; 6] {
    let draw = times.draw.min(times.r_object);
    [times.r_engine, times.bridge, times.r_object - draw, draw, times.r_interface, times.present]
}

const SURFACE: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 225);
const TEXT: Color32 = Color32::from_rgb(0xef, 0xef, 0xef);
const TEXT_DIM: Color32 = Color32::from_rgb(0x9c, 0x9c, 0x9c);
const GRID: Color32 = Color32::from_rgb(0x4a, 0x4a, 0x4a);
/// The status palette's critical: a spike's marker, always with its value beside it
const SPIKE: Color32 = Color32::from_rgb(0xdc, 0x3c, 0x3d);
const PAD: f32 = 10.0;
const LINE: f32 = 16.0;
/// Frames the graph shows, a bar of [`BAR`] points and a gap each
const GRAPH_FRAMES: usize = 180;
const BAR: f32 = 2.0;
const GAP: f32 = 1.0;
const GRAPH_HEIGHT: f32 = 120.0;

/// The panes Ctrl+Shift+F1..F4 open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Summary,
    Render,
    Network,
    Physics,
}

impl Pane {
    pub const ALL: [Pane; 4] = [Pane::Summary, Pane::Render, Pane::Network, Pane::Physics];

    /// The pane's name in a session's `overlay` command.
    pub fn name(self) -> &'static str {
        match self {
            Pane::Summary => "summary",
            Pane::Render => "render",
            Pane::Network => "network",
            Pane::Physics => "physics",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Pane::Summary => "Summary  (Ctrl+Shift+F1)",
            Pane::Render => "Render  (Ctrl+Shift+F2)",
            Pane::Network => "Network  (Ctrl+Shift+F3)",
            Pane::Physics => "Physics  (Ctrl+Shift+F4)",
        }
    }
}

/// What the overlay shows, read from the run only while it is open ([`Overlay::wants_counts`]).
#[derive(Clone, Debug, Default)]
pub struct Counts {
    pub gauges: Gauges,
    /// The frames not drawn so far (the window showed the one before), and the most frequent reason with its count
    /// ([`super::left_out`])
    pub not_drawn: Option<(u64, u64, String)>,
    /// Whether the engine steps no more (its scripts ran away)
    pub halted: Option<String>,
    pub physics: bool,
}

/// Where the graph is hovered from, when not the pointer: a session's `overlay` command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hover {
    /// A point in the window (egui points)
    Point(Pos2),
    /// The largest spike the graph shows
    Spike,
}

/// The overlay's state: which panes are open, the MicroProfiler's view.
#[derive(Default)]
pub struct Overlay {
    open: [bool; 4],
    pub micro: bool,
    pub micro_paused: bool,
    micro_view: crate::microprofiler_ui::MicroProfilerView,
    hover: Option<Hover>,
}

/// p50, p95 and the largest of `values` (none: zeros).
pub fn spread(values: impl Iterator<Item = f64>) -> (f64, f64, f64) {
    let mut values: Vec<f64> = values.filter(|value| value.is_finite()).collect();
    if values.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    values.sort_by(f64::total_cmp);
    let at = |share: f64| values[((values.len() - 1) as f64 * share).round() as usize];
    (at(0.5), at(0.95), values[values.len() - 1])
}

/// Frames per second over the newest frames that make up at least a second (all of them when fewer): frames counted,
/// not an average of rates.
pub fn fps(frames: &VecDeque<FrameRecord>) -> f64 {
    let mut total = 0.0;
    let mut count = 0usize;
    for record in frames.iter().rev() {
        total += record.interval;
        count += 1;
        if total >= 1000.0 {
            break;
        }
    }
    if total <= 0.0 { 0.0 } else { count as f64 * 1000.0 / total }
}

/// Which of `intervals` are spikes: twice the median or more, and at least 8 ms over it.
pub fn spikes(intervals: &[f64]) -> Vec<bool> {
    let (median, _, _) = spread(intervals.iter().copied());
    intervals.iter().map(|&interval| interval >= median * 2.0 && interval >= median + 8.0).collect()
}

impl Overlay {
    /// Any pane, or the MicroProfiler, is open.
    pub fn is_open(&self) -> bool {
        self.open.iter().any(|open| *open) || self.micro
    }

    /// The MicroProfiler is open.
    pub fn micro_open(&self) -> bool {
        self.micro
    }

    /// Whether the run's counts are read this frame: only while a pane is open.
    pub fn wants_counts(&self) -> bool {
        self.open.iter().any(|open| *open)
    }

    pub fn pane_open(&self, pane: Pane) -> bool {
        self.open[Pane::ALL.iter().position(|p| *p == pane).unwrap_or(0)]
    }

    /// A key the overlay takes (and the game doesn't get): Ctrl+Shift+F1..F4, Ctrl+F6, and Ctrl+P while the MicroProfiler
    /// is open. True when taken.
    pub fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> bool {
        let ctrl = modifiers.ctrl || modifiers.command;
        let pane = match key {
            egui::Key::F1 => Some(0),
            egui::Key::F2 => Some(1),
            egui::Key::F3 => Some(2),
            egui::Key::F4 => Some(3),
            _ => None,
        };
        if let Some(pane) = pane
            && ctrl
            && modifiers.shift
        {
            self.open[pane] = !self.open[pane];
            return true;
        }
        if key == egui::Key::F6 && ctrl {
            self.micro = !self.micro;
            return true;
        }
        if key == egui::Key::P && ctrl && self.micro {
            self.micro_paused = !self.micro_paused;
            return true;
        }
        false
    }

    /// A session's `{"cmd":"overlay"}`, for programs and recordings: `panes` opens exactly the panes named (`summary`,
    /// `render`, `network`, `physics`), `micro` opens or closes the MicroProfiler, `hover` hovers the graph at a point
    /// (`[x, y]` in the window's points), at its largest spike (`"spike"`) or with the pointer again (`null`).
    pub fn command(&mut self, command: &serde_json::Value) -> anyhow::Result<serde_json::Value> {
        if let Some(panes) = command.get("panes") {
            let names: Vec<&str> = panes.as_array().map(|names| names.iter().filter_map(serde_json::Value::as_str).collect()).unwrap_or_default();
            if let Some(unknown) = names.iter().find(|name| !Pane::ALL.iter().any(|pane| pane.name() == **name)) {
                anyhow::bail!("overlay: no pane {unknown:?} (summary, render, network, physics)");
            }
            for (index, pane) in Pane::ALL.iter().enumerate() {
                self.open[index] = names.contains(&pane.name());
            }
        }
        if let Some(micro) = command.get("micro").and_then(serde_json::Value::as_bool) {
            self.micro = micro;
        }
        if let Some(hover) = command.get("hover") {
            self.hover = match hover {
                serde_json::Value::Null => None,
                serde_json::Value::String(word) if word == "spike" => Some(Hover::Spike),
                serde_json::Value::Array(xy) if xy.len() == 2 && xy.iter().all(serde_json::Value::is_number) => {
                    Some(Hover::Point(pos2(xy[0].as_f64().unwrap_or(0.0) as f32, xy[1].as_f64().unwrap_or(0.0) as f32)))
                }
                other => anyhow::bail!("overlay: hover is [x, y], \"spike\" or null, not {other}"),
            };
        }
        let panes: Vec<&str> = Pane::ALL.iter().enumerate().filter(|(index, _)| self.open[*index]).map(|(_, pane)| pane.name()).collect();
        Ok(serde_json::json!({"type": "overlay", "panes": panes, "micro": self.micro}))
    }

    /// Draws the open panes over `frame` (the rect the game is shown in), at its top left, one under another; the
    /// MicroProfiler goes in its own panel ([`Overlay::show_micro`]).
    pub fn show(&mut self, ctx: &egui::Context, frame: Rect, history: &VecDeque<FrameRecord>, counts: &Counts) {
        if !self.wants_counts() {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("r-interface-play-stats")));
        let pointer = match self.hover {
            Some(Hover::Point(point)) => Some(point),
            _ => ctx.input(|input| input.pointer.hover_pos()),
        };
        let spike = self.hover == Some(Hover::Spike);
        let mut top = frame.top() + 8.0;
        let left = frame.left() + 8.0;
        let mut tooltip = None;
        for (index, pane) in Pane::ALL.iter().enumerate() {
            if !self.open[index] {
                continue;
            }
            let lines = match pane {
                Pane::Summary => summary_lines(history, counts),
                Pane::Render => render_lines(history),
                Pane::Network => network_lines(history, counts),
                Pane::Physics => physics_lines(history, counts),
            };
            let graph = *pane == Pane::Summary;
            let width = if graph { GRAPH_FRAMES as f32 * (BAR + GAP) + 60.0 } else { 380.0 }.max(380.0);
            let height = LINE * (lines.len() as f32 + 1.0) + if graph { GRAPH_HEIGHT + LINE * 2.0 + 8.0 } else { 0.0 } + PAD * 2.0;
            let rect = Rect::from_min_size(pos2(left, top), vec2(width + PAD * 2.0, height));
            painter.rect_filled(rect, 6.0, SURFACE);
            let mut y = rect.top() + PAD;
            painter.text(pos2(rect.left() + PAD, y), Align2::LEFT_TOP, pane.title(), FontId::proportional(13.0), TEXT_DIM);
            y += LINE + 2.0;
            for line in &lines {
                draw_line(&painter, pos2(rect.left() + PAD, y), line);
                y += LINE;
            }
            if graph {
                let area = Rect::from_min_size(pos2(rect.left() + PAD, y + 4.0), vec2(width, GRAPH_HEIGHT));
                tooltip = draw_graph(&painter, area, history, pointer, spike).or(tooltip);
                legend(&painter, pos2(rect.left() + PAD, area.bottom() + 6.0));
            }
            top = rect.bottom() + 6.0;
        }
        if let Some((record, at)) = tooltip {
            draw_tooltip(&painter, at, frame, &record);
        }
    }

    /// The MicroProfiler (Ctrl+F6) across the bottom of the window; it records while open and not paused.
    pub fn show_micro(&mut self, ctx: &egui::Context) {
        crate::microprofile::set_enabled(self.micro && !self.micro_paused);
        if !self.micro {
            return;
        }
        let paused = self.micro_paused;
        egui::TopBottomPanel::bottom("r-interface-play-microprofiler").resizable(true).default_height(260.0).show(ctx, |ui| {
            let _scope = crate::microprofile::scope("MicroProfiler UI");
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("MicroProfiler (Ctrl+F6)").color(TEXT));
                ui.label(egui::RichText::new(if paused { "paused: Ctrl+P resumes" } else { "Ctrl+P pauses" }).color(TEXT_DIM));
            });
            self.micro_view.show(ui, paused);
        });
    }
}

/// A line of a pane: a label, its value, and a colour swatch when it is one of [`PARTS`].
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub swatch: Option<Color32>,
    pub label: String,
    pub value: String,
    /// Indented under the line before (a part's own parts)
    pub sub: bool,
}

fn line(label: impl Into<String>, value: impl Into<String>) -> Line {
    Line { swatch: None, label: label.into(), value: value.into(), sub: false }
}

fn draw_line(painter: &egui::Painter, at: Pos2, line: &Line) {
    let mut x = at.x + if line.sub { 18.0 } else { 0.0 };
    if let Some(colour) = line.swatch {
        painter.rect_filled(Rect::from_min_size(pos2(x, at.y + 3.0), vec2(10.0, 10.0)), 2.0, colour);
        x += 16.0;
    }
    let colour = if line.sub { TEXT_DIM } else { TEXT };
    painter.text(pos2(x, at.y), Align2::LEFT_TOP, &line.label, FontId::proportional(13.0), colour);
    painter.text(pos2(at.x + 160.0, at.y), Align2::LEFT_TOP, &line.value, FontId::monospace(13.0), colour);
}

fn mb(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / 1_048_576.0)
}

/// The Summary pane's lines.
pub fn summary_lines(history: &VecDeque<FrameRecord>, counts: &Counts) -> Vec<Line> {
    let mut lines = Vec::new();
    let Some(last) = history.back() else {
        lines.push(line("no frame yet", ""));
        return lines;
    };
    let newest = last.time;
    let recent: Vec<&FrameRecord> = history.iter().filter(|record| record.time >= newest - 10.0).collect();
    let (p50, p95, max) = spread(recent.iter().map(|record| record.interval));
    lines.push(line("FPS", format!("{:.1}", fps(history))));
    lines.push(line("frame", format!("{:.1} ms now  {p50:.1} p50  {p95:.1} p95  {max:.1} max (10 s)", last.interval)));
    lines.push(line("game time", format!("{:.2} s  frame {}", last.time, last.frame)));
    let gauges = &counts.gauges;
    let process = last.detail.process_bytes.map(mb).unwrap_or_else(|| "-".into());
    let server_heap = gauges.server_heap.map(mb).unwrap_or_else(|| "-".into());
    lines.push(line("memory", format!("{process} process  {} client Luau  {server_heap} server Luau", mb(last.detail.luau_heap))));
    let server = gauges.server_instances.map(|count| count.to_string()).unwrap_or_else(|| "-".into());
    lines.push(line("instances", format!("{} client  {server} server", gauges.client_instances)));
    let (_, _, deferred_max) = spread(recent.iter().map(|record| record.detail.deferred_jobs as f64));
    lines.push(line("deferred jobs", format!("{} this frame  {deferred_max:.0} max (10 s)", last.detail.deferred_jobs)));
    if let Some((frames, count, reason)) = &counts.not_drawn {
        lines.push(line("frames not drawn", format!("{frames}  ({count} {})", reason.chars().take(60).collect::<String>())));
    }
    if let Some(reason) = &counts.halted {
        lines.push(line("engine stopped", reason.chars().take(60).collect::<String>()));
    }
    lines
}

/// The Render pane's lines: each part now, at p50 and p95 over the last 10 s, and its share of the frame at p50; r-engine's
/// and r-object's own parts under them.
pub fn render_lines(history: &VecDeque<FrameRecord>) -> Vec<Line> {
    let mut lines = Vec::new();
    let Some(last) = history.back() else {
        lines.push(line("no frame yet", ""));
        return lines;
    };
    let recent: Vec<&FrameRecord> = history.iter().filter(|record| record.time >= last.time - 10.0).collect();
    let (frame_p50, _, _) = spread(recent.iter().map(|record| record.interval));
    lines.push(line("ms", "   now     p50     p95   share"));
    let row = |label: &str, swatch: Option<Color32>, sub: bool, value: fn(&FrameTimes) -> f64| {
        let (p50, p95, _) = spread(recent.iter().map(|record| value(&record.times)));
        let share = if frame_p50 > 0.0 { p50 / frame_p50 * 100.0 } else { 0.0 };
        Line { swatch, label: label.to_string(), value: format!("{:>6.1}  {p50:>6.1}  {p95:>6.1}  {share:>4.0} %", value(&last.times)), sub }
    };
    let (p50, p95, _) = spread(recent.iter().map(|record| record.interval));
    lines.push(Line { swatch: None, label: "frame".into(), value: format!("{:>6.1}  {p50:>6.1}  {p95:>6.1}   100 %", last.interval), sub: false });
    lines.push(row("r-engine", Some(PARTS[0].1), false, |times| times.r_engine));
    lines.push(row("input", None, true, |times| times.input));
    lines.push(row("step (server, client)", None, true, |times| times.step));
    lines.push(row("GUI layout, export", None, true, |times| times.gui));
    lines.push(row("bridge", Some(PARTS[1].1), false, |times| times.bridge));
    lines.push(row("live scene", Some(PARTS[2].1), false, |times| times.live));
    lines.push(row("r-object draw", Some(PARTS[3].1), false, |times| times.draw));
    lines.push(row("r-interface GUI", Some(PARTS[4].1), false, |times| times.r_interface));
    lines.push(row("present", Some(PARTS[5].1), false, |times| times.present));
    lines
}

/// The Network pane's lines: a loopback has no network; the bridge carries the world from the engine to r-object.
pub fn network_lines(history: &VecDeque<FrameRecord>, counts: &Counts) -> Vec<Line> {
    let mut lines = vec![line("connection", "loopback: the server and the client in this process")];
    if let Some(last) = history.back() {
        let recent: Vec<&FrameRecord> = history.iter().filter(|record| record.time >= last.time - 10.0).collect();
        let (p50, p95, max) = spread(recent.iter().map(|record| record.times.bridge));
        lines.push(Line { swatch: Some(PARTS[1].1), label: "world stream".into(), value: format!("{:.1} ms now  {p50:.1} p50  {p95:.1} p95  {max:.1} max", last.times.bridge), sub: false });
    }
    let server = counts.gauges.server_instances.map(|count| format!("{count} instances")).unwrap_or_else(|| "none".into());
    lines.push(line("server", server));
    lines.push(line("client", format!("{} instances", counts.gauges.client_instances)));
    lines
}

/// The Physics pane's lines: whether physics runs, and the step's largest buckets now (the engine's physics runs in the
/// step's Heartbeat phase, so it counts there).
pub fn physics_lines(history: &VecDeque<FrameRecord>, counts: &Counts) -> Vec<Line> {
    let mut lines = vec![line("physics", if counts.physics { "on" } else { "off (--physics off)" })];
    if let Some(last) = history.back() {
        lines.push(line("step", format!("{:.1} ms (server and client)", last.times.step)));
        for (name, ms) in last.detail.step_parts.iter().take(6) {
            lines.push(Line { swatch: None, label: name.clone(), value: format!("{ms:.2} ms"), sub: true });
        }
    }
    lines
}

/// The frame time graph: the newest [`GRAPH_FRAMES`] frames as stacked bars of [`PARTS`], lines at 16.7 and 33.3 ms,
/// each spike marked with its time. The bar under `pointer` (with `spike`: the largest spike's), if any, is returned
/// for its tooltip with where the tooltip goes.
fn draw_graph(painter: &egui::Painter, area: Rect, history: &VecDeque<FrameRecord>, pointer: Option<Pos2>, spike: bool) -> Option<(FrameRecord, Pos2)> {
    let frames: Vec<&FrameRecord> = history.iter().rev().take(GRAPH_FRAMES).collect::<Vec<_>>().into_iter().rev().collect();
    let intervals: Vec<f64> = frames.iter().map(|record| record.interval).collect();
    let marked = spikes(&intervals);
    let largest = frames.iter().enumerate().filter(|(index, _)| marked[*index]).max_by(|a, b| a.1.interval.total_cmp(&b.1.interval)).map(|(index, _)| index);
    let pointer = if spike { largest.map(|index| pos2(area.left() + index as f32 * (BAR + GAP) + BAR / 2.0, area.center().y)) } else { pointer };
    let (_, p95, _) = spread(intervals.iter().copied());
    // (the scale holds p95 with room, never under 33.3 ms; a taller spike runs off the top with its value written)
    let top = (p95 * 1.3).max(1000.0 / 30.0);
    let y_of = |ms: f64| area.bottom() - (ms / top).min(1.0) as f32 * area.height();
    for ms in [1000.0 / 60.0, 1000.0 / 30.0, 100.0, 250.0, 500.0, 1000.0] {
        if ms <= top {
            let y = y_of(ms);
            painter.line_segment([pos2(area.left(), y), pos2(area.right(), y)], Stroke::new(1.0_f32, GRID));
            let label = if ms < 34.0 { format!("{:.0} FPS", 1000.0 / ms) } else { format!("{ms:.0} ms") };
            painter.text(pos2(area.right() + 4.0, y), Align2::LEFT_CENTER, label, FontId::monospace(10.0), TEXT_DIM);
        }
    }
    painter.line_segment([pos2(area.left(), area.bottom()), pos2(area.right(), area.bottom())], Stroke::new(1.0_f32, TEXT_DIM));
    let mut hovered = None;
    for (index, record) in frames.iter().enumerate() {
        let x = area.left() + index as f32 * (BAR + GAP);
        let column = Rect::from_min_max(pos2(x, area.top()), pos2(x + BAR + GAP, area.bottom()));
        let hover = pointer.is_some_and(|pointer| column.x_range().contains(pointer.x) && pointer.y >= area.top() - 20.0 && pointer.y <= area.bottom());
        let mut base = 0.0;
        for (value, (_, colour)) in parts(&record.times).iter().zip(PARTS) {
            if *value <= 0.0 {
                continue;
            }
            let (y0, y1) = (y_of(base), y_of(base + value));
            if y0 - y1 >= 0.5 {
                painter.rect_filled(Rect::from_min_max(pos2(x, y1), pos2(x + BAR, y0)), 0.0, colour);
            }
            base += value;
        }
        if marked[index] {
            let y = y_of(record.interval).max(area.top());
            painter.text(pos2(x + BAR / 2.0, y - 1.0), Align2::CENTER_BOTTOM, "▲", FontId::proportional(9.0), SPIKE);
        }
        if hover {
            painter.rect_stroke(Rect::from_min_max(pos2(x - 1.0, area.top()), pos2(x + BAR + 1.0, area.bottom())), 0.0, Stroke::new(1.0_f32, TEXT), StrokeKind::Outside);
            hovered = pointer.map(|at| ((*record).clone(), at));
        }
    }
    // (the largest spike shown gets its value written beside its marker)
    if let Some((index, record)) = largest.map(|index| (index, frames[index])) {
        let x = area.left() + index as f32 * (BAR + GAP);
        let y = y_of(record.interval).max(area.top() + 10.0);
        let align = if x > area.center().x { Align2::RIGHT_BOTTOM } else { Align2::LEFT_BOTTOM };
        let offset = if x > area.center().x { -6.0 } else { 6.0 };
        painter.text(pos2(x + offset, y - 2.0), align, format!("{:.0} ms", record.interval), FontId::monospace(11.0), TEXT);
    }
    hovered
}

/// The parts' legend under the graph.
fn legend(painter: &egui::Painter, at: Pos2) {
    let mut x = at.x;
    for (name, colour) in PARTS {
        painter.rect_filled(Rect::from_min_size(pos2(x, at.y + 3.0), vec2(10.0, 10.0)), 2.0, colour);
        let rect = painter.text(pos2(x + 14.0, at.y), Align2::LEFT_TOP, name, FontId::proportional(12.0), TEXT_DIM);
        x = rect.right() + 14.0;
    }
    painter.text(pos2(x, at.y), Align2::LEFT_TOP, "▲ spike", FontId::proportional(12.0), TEXT_DIM);
}

/// The lines of a frame's breakdown (the graph's tooltip).
pub fn breakdown(record: &FrameRecord) -> Vec<String> {
    let times = &record.times;
    let mut lines = vec![
        format!("frame {} at {:.2} s: {:.1} ms", record.frame, record.time, record.interval),
        format!("r-engine        {:>7.1} ms", times.r_engine),
        format!("  input         {:>7.1}", times.input),
        format!("  step          {:>7.1}", times.step),
    ];
    for (name, ms) in record.detail.step_parts.iter().take(5) {
        lines.push(format!("    {name:<12}{ms:>7.1}"));
    }
    lines.extend([
        format!("  GUI           {:>7.1}", times.gui),
        format!("bridge          {:>7.1} ms", times.bridge),
        format!("live scene      {:>7.1} ms", times.live),
        format!("r-object draw   {:>7.1} ms", times.draw),
        format!("r-interface GUI {:>7.1} ms", times.r_interface),
        format!("present         {:>7.1} ms", times.present),
        format!("deferred jobs {}", record.detail.deferred_jobs),
    ]);
    lines
}

fn draw_tooltip(painter: &egui::Painter, pointer: Pos2, bounds: Rect, record: &FrameRecord) {
    let text = breakdown(record).join("\n");
    let galley = painter.layout_no_wrap(text, FontId::monospace(12.0), TEXT);
    let size = galley.size() + vec2(PAD * 2.0, PAD * 2.0);
    let mut min = pointer + vec2(16.0, 16.0);
    if min.x + size.x > bounds.right() {
        min.x = pointer.x - 16.0 - size.x;
    }
    if min.y + size.y > bounds.bottom() {
        min.y = (bounds.bottom() - size.y).max(bounds.top());
    }
    let rect = Rect::from_min_size(min, size);
    painter.rect_filled(rect, 6.0, Color32::from_rgba_premultiplied(12, 12, 12, 240));
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0_f32, GRID), StrokeKind::Inside);
    painter.galley(rect.min + vec2(PAD, PAD), galley, TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(frame: usize, interval: f64) -> FrameRecord {
        let times = FrameTimes { r_engine: interval * 0.2, bridge: interval * 0.1, r_object: interval * 0.5, live: interval * 0.3, draw: interval * 0.2, r_interface: interval * 0.1, present: interval * 0.1, ..Default::default() };
        FrameRecord { frame, time: frame as f64 / 60.0, interval, times, ..Default::default() }
    }

    /// Paints the overlay into a frame of its own and returns the shapes it added.
    fn painted(overlay: &mut Overlay, history: &VecDeque<FrameRecord>) -> usize {
        let ctx = egui::Context::default();
        let output = ctx.run(egui::RawInput::default(), |ctx| overlay.show(ctx, Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 900.0)), history, &Counts::default()));
        output.shapes.len()
    }

    #[test]
    fn closed_it_reads_nothing_and_draws_nothing() {
        let mut overlay = Overlay::default();
        let history: VecDeque<FrameRecord> = (0..300).map(|frame| record(frame, 16.7)).collect();
        assert!(!overlay.is_open() && !overlay.wants_counts());
        assert_eq!(painted(&mut overlay, &history), 0);
        overlay.key(egui::Key::F1, egui::Modifiers { ctrl: true, shift: true, ..Default::default() });
        assert!(overlay.wants_counts());
        assert!(painted(&mut overlay, &history) > 100, "the summary and its graph");
        overlay.key(egui::Key::F1, egui::Modifiers { ctrl: true, shift: true, ..Default::default() });
        assert_eq!(painted(&mut overlay, &history), 0);
    }

    #[test]
    fn roblox_keys_open_the_panes_and_the_microprofiler() {
        let mut overlay = Overlay::default();
        let ctrl_shift = egui::Modifiers { ctrl: true, shift: true, ..Default::default() };
        let ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
        for (key, pane) in [(egui::Key::F1, Pane::Summary), (egui::Key::F2, Pane::Render), (egui::Key::F3, Pane::Network), (egui::Key::F4, Pane::Physics)] {
            assert!(overlay.key(key, ctrl_shift));
            assert!(overlay.pane_open(pane));
        }
        assert!(!overlay.key(egui::Key::F1, egui::Modifiers::NONE), "a plain F1 is the game's");
        assert!(!overlay.key(egui::Key::P, ctrl), "Ctrl+P is the game's while the MicroProfiler is closed");
        assert!(overlay.key(egui::Key::F6, ctrl) && overlay.micro);
        assert!(overlay.key(egui::Key::P, ctrl) && overlay.micro_paused);
        assert!(!overlay.key(egui::Key::W, ctrl_shift));
    }

    #[test]
    fn spikes_are_frames_twice_the_median_and_eight_ms_over() {
        let intervals = [16.0, 17.0, 16.5, 40.0, 16.0, 30.0, 16.8];
        assert_eq!(spikes(&intervals), [false, false, false, true, false, false, false]);
        let slow = [200.0, 210.0, 205.0, 520.0];
        assert_eq!(spikes(&slow), [false, false, false, true]);
    }

    #[test]
    fn fps_counts_the_newest_second_of_frames() {
        let history: VecDeque<FrameRecord> = (0..120).map(|frame| record(frame, if frame < 60 { 33.3 } else { 16.7 })).collect();
        assert!((fps(&history) - 60.0).abs() < 0.5, "{}", fps(&history));
        let slow: VecDeque<FrameRecord> = (0..10).map(|frame| record(frame, 200.0)).collect();
        assert!((fps(&slow) - 5.0).abs() < 0.01);
        assert_eq!(fps(&VecDeque::new()), 0.0);
    }

    #[test]
    fn the_render_pane_splits_the_frame_into_its_parts() {
        let history: VecDeque<FrameRecord> = (0..60).map(|frame| record(frame, 200.0)).collect();
        let lines = render_lines(&history);
        let labels: Vec<&str> = lines.iter().map(|line| line.label.as_str()).collect();
        for label in ["frame", "r-engine", "input", "step (server, client)", "GUI layout, export", "bridge", "live scene", "r-object draw", "r-interface GUI", "present"] {
            assert!(labels.contains(&label), "{label} missing from {labels:?}");
        }
        let live = lines.iter().find(|line| line.label == "live scene").unwrap();
        assert!(live.value.contains("60.0") && live.value.contains("30 %"), "{}", live.value);
        let tooltip = breakdown(history.back().unwrap()).join("\n");
        assert!(tooltip.contains("frame 59") && tooltip.contains("live scene") && tooltip.contains("present"), "{tooltip}");
    }

    #[test]
    fn a_session_opens_panes_and_hovers_the_largest_spike() {
        let mut overlay = Overlay::default();
        let state = overlay.command(&serde_json::json!({"cmd": "overlay", "panes": ["summary", "render"], "hover": "spike"})).unwrap();
        assert_eq!(state["panes"], serde_json::json!(["summary", "render"]));
        assert!(overlay.pane_open(Pane::Render) && !overlay.pane_open(Pane::Network) && overlay.hover == Some(Hover::Spike));
        // the graph's largest spike is hovered: its tooltip (a frame's breakdown) is drawn on top of the plain graph
        let mut history: VecDeque<FrameRecord> = (0..120).map(|frame| record(frame, 16.7)).collect();
        history[70] = record(70, 48.0);
        history[90] = record(90, 95.0);
        let hovered = painted(&mut overlay, &history);
        let mut at = None;
        let _ = egui::Context::default().run(egui::RawInput::default(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            at = draw_graph(&painter, Rect::from_min_size(Pos2::ZERO, vec2(540.0, 120.0)), &history, None, true).map(|(record, at)| (record.frame, at.x));
        });
        assert_eq!(at, Some((90, 90.0 * (BAR + GAP) + BAR / 2.0)), "frame 90's bar");
        overlay.command(&serde_json::json!({"hover": null})).unwrap();
        assert!(painted(&mut overlay, &history) < hovered, "no tooltip without a pointer");
        assert!(overlay.command(&serde_json::json!({"panes": ["frames"]})).is_err());
        assert!(overlay.command(&serde_json::json!({"hover": "top"})).is_err());
        overlay.command(&serde_json::json!({"panes": []})).unwrap();
        assert!(!overlay.wants_counts());
    }
}
