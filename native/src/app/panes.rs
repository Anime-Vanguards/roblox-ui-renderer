//! The storybook's panes and the strip that toggles them. The window opens with the story list and the preview; the
//! story's controls show beside it when it has any. Everything else is a click on the strip (or its shortcut) away:
//!
//! | Pane | Where | Shortcut | Default |
//! |---|---|---|---|
//! | Stories | left | `Ctrl+1` | open |
//! | Controls | right | `Ctrl+2` | open (shown while the story has controls) |
//! | Inspector | right, and the preview's pointer | `Ctrl+3` | closed |
//! | Output | bottom | `Ctrl+4`, `F9` | closed |
//! | Profiler | right | `Ctrl+5` | closed |
//! | MicroProfiler | bottom | `Ctrl+F6` | closed |
//!
//! Which panes are open, their sizes and Fit last across restarts (`<state dir>/storybook/layout.json`). A test capture
//! starts from the defaults and saves nothing. A pane slides open and shut over [`theme::MOVE`] with its contents drawn
//! as it moves, and acts at once: it is open (or shut) from the frame its toggle was clicked.

use std::{
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

use egui::{Id, Key, KeyboardShortcut, Margin, Modifiers, Rect, Ui, UiBuilder, Vec2};
use serde::{Deserialize, Serialize};

use super::{icons::Icon, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pane {
    Stories,
    Controls,
    Inspector,
    Output,
    Profiler,
    MicroProfiler,
}

impl Pane {
    /// The strip's order
    pub const ALL: [Pane; 6] = [Pane::Stories, Pane::Controls, Pane::Inspector, Pane::Output, Pane::Profiler, Pane::MicroProfiler];

    pub fn name(self) -> &'static str {
        match self {
            Pane::Stories => "Stories",
            Pane::Controls => "Controls",
            Pane::Inspector => "Inspector",
            Pane::Output => "Output",
            Pane::Profiler => "Profiler",
            Pane::MicroProfiler => "MicroProfiler",
        }
    }

    /// The line under its name in the strip's tooltip
    pub fn about(self) -> &'static str {
        match self {
            Pane::Stories => "The project's stories, by folder",
            Pane::Controls => "The story's controls",
            Pane::Inspector => "Point at an element for its name, place and size; click one to pin it and measure the others against it",
            Pane::Output => "What the story's scripts print, warn and error",
            Pane::Profiler => "Frame times of the preview and the story's engine. Closed, it records nothing",
            Pane::MicroProfiler => "Roblox's MicroProfiler: every scope of every frame",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Pane::Stories => Icon::Stories,
            Pane::Controls => Icon::Controls,
            Pane::Inspector => Icon::Inspect,
            Pane::Output => Icon::Output,
            Pane::Profiler => Icon::Profiler,
            Pane::MicroProfiler => Icon::MicroProfiler,
        }
    }

    /// The keys that toggle it from anywhere (the story never sees them): Ctrl and its place in the strip, and Roblox's own
    /// keys where a client has one (F9 the developer console, Ctrl+F6 the MicroProfiler)
    pub fn shortcuts(self) -> &'static [KeyboardShortcut] {
        const fn ctrl(key: Key) -> KeyboardShortcut {
            KeyboardShortcut::new(Modifiers::COMMAND, key)
        }
        // (named constants: a call, even to a const fn, is not promoted to a 'static borrow)
        const STORIES: [KeyboardShortcut; 1] = [ctrl(Key::Num1)];
        const CONTROLS: [KeyboardShortcut; 1] = [ctrl(Key::Num2)];
        const INSPECTOR: [KeyboardShortcut; 1] = [ctrl(Key::Num3)];
        const OUTPUT: [KeyboardShortcut; 2] = [ctrl(Key::Num4), KeyboardShortcut::new(Modifiers::NONE, Key::F9)];
        const PROFILER: [KeyboardShortcut; 1] = [ctrl(Key::Num5)];
        const MICRO_PROFILER: [KeyboardShortcut; 1] = [ctrl(Key::F6)];
        match self {
            Pane::Stories => &STORIES,
            Pane::Controls => &CONTROLS,
            Pane::Inspector => &INSPECTOR,
            Pane::Output => &OUTPUT,
            Pane::Profiler => &PROFILER,
            Pane::MicroProfiler => &MICRO_PROFILER,
        }
    }

    /// Its shortcuts as the tooltip shows them (`Ctrl+4 · F9`)
    pub fn shortcut_text(self, ctx: &egui::Context) -> String {
        self.shortcuts().iter().map(|shortcut| ctx.format_shortcut(shortcut)).collect::<Vec<_>>().join(" · ")
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What the window keeps between runs: the panes open, their sizes, and Fit
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Layout {
    pub stories: bool,
    pub controls: bool,
    pub inspector: bool,
    pub output: bool,
    pub profiler: bool,
    pub micro_profiler: bool,
    pub fit: bool,
    /// The story list's and the right panel's widths, the output panel's and the MicroProfiler's heights (points)
    pub stories_width: f32,
    pub side_width: f32,
    pub output_height: f32,
    pub micro_height: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            stories: true,
            controls: true,
            inspector: false,
            output: false,
            profiler: false,
            micro_profiler: false,
            fit: true,
            stories_width: 260.0,
            side_width: 340.0,
            output_height: 240.0,
            micro_height: 460.0,
        }
    }
}

impl Layout {
    pub fn is_open(&self, pane: Pane) -> bool {
        self.flags()[pane.index()]
    }

    pub fn set(&mut self, pane: Pane, open: bool) {
        *match pane {
            Pane::Stories => &mut self.stories,
            Pane::Controls => &mut self.controls,
            Pane::Inspector => &mut self.inspector,
            Pane::Output => &mut self.output,
            Pane::Profiler => &mut self.profiler,
            Pane::MicroProfiler => &mut self.micro_profiler,
        } = open;
    }

    fn flags(&self) -> [bool; 6] {
        [self.stories, self.controls, self.inspector, self.output, self.profiler, self.micro_profiler]
    }

    /// Where the layout is kept: `storybook/layout.json` in the state dir
    pub fn path(repo: &Path) -> PathBuf {
        crate::state_dir(repo).join("storybook").join("layout.json")
    }

    /// The layout saved at `path`, else the defaults (a missing or unreadable file, or sizes out of reason)
    pub fn load(path: &Path) -> Layout {
        let mut layout: Layout = std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let defaults = Layout::default();
        for (size, default) in [
            (&mut layout.stories_width, defaults.stories_width),
            (&mut layout.side_width, defaults.side_width),
            (&mut layout.output_height, defaults.output_height),
            (&mut layout.micro_height, defaults.micro_height),
        ] {
            if !size.is_finite() || !(60.0..=4000.0).contains(size) {
                *size = default;
            }
        }
        layout
    }

    /// Writes the layout to `path` (a whole new file put in place, so a crash mid-write never leaves half of one)
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let partial = path.with_extension("json.partial");
        std::fs::write(&partial, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&partial, path)
    }

    /// The sizes, rounded to whole points (a resize in progress is not worth a write per point)
    fn sizes(&self) -> [i32; 4] {
        [self.stories_width, self.side_width, self.output_height, self.micro_height].map(|size| size.round() as i32)
    }

    /// Whether `other` differs in what is worth saving
    pub fn differs(&self, other: &Layout) -> bool {
        self.flags() != other.flags() || self.fit != other.fit || self.sizes() != other.sizes()
    }
}

/// The edge of the window a pane slides in from
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edge {
    Left,
    Right,
    Bottom,
}

/// Where a pane sits: its edge, its id, the sizes it can be dragged to, and its contents' margin
pub(super) struct Place<'a> {
    pub edge: Edge,
    pub id: &'a str,
    pub range: RangeInclusive<f32>,
    pub margin: Margin,
}

/// A pane at `place`, sliding open or shut as `open` changes; resizable once it is fully open. `size` is its width (or
/// height) and keeps what the user dragged it to. Its contents are drawn while it moves, at their full size and carried
/// in with its edge, under the same ids as when it is open (a scrolled list keeps its place). False while it is shut.
pub(super) fn pane(ctx: &egui::Context, place: Place, open: bool, size: &mut f32, add: impl FnOnce(&mut Ui)) -> bool {
    let Place { edge, id, range, margin } = place;
    let t = ctx.animate_bool_with_time_and_easing(Id::new(id).with("open"), open, theme::MOVE, egui::emath::easing::cubic_out);
    if t <= 0.0 {
        return false;
    }
    let (low, high) = (*range.start(), range.end().max(*range.start()));
    let full = size.clamp(low, high);
    let content_id = Id::new(id).with("content");
    let frame = egui::Frame::new().fill(theme::PANEL);
    // The contents at their full size in `rect` (the pane's own rect when it is open), less the margin
    let contents = |ui: &mut Ui, rect: Rect| {
        let inner = Rect::from_min_max(rect.min + Vec2::new(margin.leftf(), margin.topf()), rect.max - Vec2::new(margin.rightf(), margin.bottomf()));
        ui.scope_builder(UiBuilder::new().id(content_id).max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), add);
        // (the pane's rect is its whole allocation: what the contents left of it is not given back, or a resizable pane
        // would shrink by its margin each frame)
        ui.expand_to_include_rect(ui.max_rect());
    };
    let sliding = t < 1.0;
    match edge {
        Edge::Left | Edge::Right => {
            let panel = |name: Id| if edge == Edge::Left { egui::SidePanel::left(name) } else { egui::SidePanel::right(name) };
            if sliding {
                panel(Id::new(id).with("sliding")).resizable(false).exact_width((full * t).max(1.0)).frame(frame).show(ctx, |ui| {
                    let rect = ui.max_rect();
                    // (carried in by the edge that moves: the left pane's right edge, the right pane's left edge)
                    let left = if edge == Edge::Left { rect.right() - full } else { rect.left() };
                    contents(ui, Rect::from_min_size(egui::pos2(left, rect.top()), Vec2::new(full, rect.height())));
                });
            } else {
                let shown = panel(Id::new(id)).resizable(true).default_width(full).width_range(range).frame(frame).show(ctx, |ui| contents(ui, ui.max_rect()));
                *size = shown.response.rect.width();
            }
        }
        Edge::Bottom => {
            if sliding {
                egui::TopBottomPanel::bottom(Id::new(id).with("sliding")).resizable(false).exact_height((full * t).max(1.0)).frame(frame).show(ctx, |ui| {
                    let rect = ui.max_rect();
                    contents(ui, Rect::from_min_size(rect.min, Vec2::new(rect.width(), full)));
                });
            } else {
                let shown = egui::TopBottomPanel::bottom(Id::new(id)).resizable(true).default_height(full).height_range(range).frame(frame).show(ctx, |ui| contents(ui, ui.max_rect()));
                *size = shown.response.rect.height();
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window opens with the story list and the controls; the inspector, output, profiler and MicroProfiler are closed
    /// and Fit is on
    #[test]
    fn the_window_opens_with_the_story_list_and_controls_only() {
        let layout = Layout::default();
        let open: Vec<Pane> = Pane::ALL.into_iter().filter(|pane| layout.is_open(*pane)).collect();
        assert_eq!(open, [Pane::Stories, Pane::Controls]);
        assert!(layout.fit);
    }

    /// Every pane has a shortcut of its own, none shared, and a toggle sets just its own pane
    #[test]
    fn each_pane_toggles_on_its_own_shortcut() {
        let mut seen = std::collections::HashSet::new();
        for pane in Pane::ALL {
            assert!(!pane.shortcuts().is_empty(), "{pane:?}");
            for shortcut in pane.shortcuts() {
                assert!(seen.insert((shortcut.modifiers.command, shortcut.modifiers.shift, shortcut.logical_key)), "{pane:?} shares a shortcut");
            }
            let mut layout = Layout::default();
            let before = layout.clone();
            layout.set(pane, !before.is_open(pane));
            for other in Pane::ALL {
                assert_eq!(layout.is_open(other), if other == pane { !before.is_open(pane) } else { before.is_open(other) }, "{pane:?} moved {other:?}");
            }
        }
    }

    /// What is saved is read back: the panes open, Fit and the sizes; a missing, broken or unreasonable file gives the
    /// defaults
    #[test]
    fn the_layout_lasts_across_restarts() {
        let dir = std::env::temp_dir().join(format!("r-interface-layout-{}", std::process::id()));
        let path = dir.join("storybook/layout.json");
        assert_eq!(Layout::load(&path), Layout::default(), "no file yet");
        let mut layout = Layout::default();
        layout.set(Pane::Stories, false);
        layout.set(Pane::Output, true);
        layout.set(Pane::Profiler, true);
        layout.fit = false;
        layout.side_width = 412.0;
        layout.output_height = 180.0;
        layout.save(&path).unwrap();
        assert!(!path.with_extension("json.partial").exists());
        let loaded = Layout::load(&path);
        assert_eq!(loaded, layout);
        assert!(!loaded.differs(&layout));
        assert!(loaded.differs(&Layout::default()));
        // (a few hundredths of a point is no change worth saving)
        assert!(!layout.differs(&Layout { side_width: 412.2, ..layout.clone() }));
        // Older or partial files keep the defaults for what they lack; broken ones and absurd sizes are ignored
        std::fs::write(&path, r#"{"output": true}"#).unwrap();
        assert_eq!(Layout::load(&path), Layout { output: true, ..Layout::default() });
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Layout::load(&path), Layout::default());
        std::fs::write(&path, r#"{"sideWidth": -5, "storiesWidth": 1e9}"#).unwrap();
        let sane = Layout::load(&path);
        assert_eq!((sane.side_width, sane.stories_width), (340.0, 260.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
