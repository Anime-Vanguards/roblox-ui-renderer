//! App mode (`--app`, with `--story`): the story alone fills the window, for a desktop tool whose whole interface is one
//! story. None of the storybook's own chrome is drawn (the top bar, its pane strip, the panes and the status bar), its
//! shortcuts reach the story, and its saved layout is neither read nor written. A story that fails or waits shows its
//! problem card.
//!
//! The story's viewport follows the window: the window's pixels over `--scale`, in GUI pixels, the story target the whole
//! of it (no canvas around it), drawn at its own pixels from the window's corner. The window opens with the room
//! `--viewport` asks for at `--scale` (maximized with `--maximized`), and the story opens once it has it. A resize opens
//! the story again with its controls as they are, as a viewport change does, once the window has kept its new size for
//! [`SETTLE`].

use std::time::{Duration, Instant};

use egui::{Margin, Vec2};

use super::{NativeApp, theme};

/// How long the window keeps a new size before the story opens again at it (a drag of the window's edge passes many)
pub(super) const SETTLE: Duration = Duration::from_millis(250);
/// How long the story waits for the window to take the size asked for at the start
const SIZING: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct AppMode {
    /// The story has opened (it waits for the window's first size)
    pub opened: bool,
    /// When the window was asked for `--viewport`'s room at the start
    sizing: Option<Instant>,
    /// A window size the story isn't at yet (a viewport), and since when the window has had it
    pending: Option<([u32; 2], Instant)>,
}

impl NativeApp {
    /// The story's viewport the window gives: its pixels over `--scale` (none while the window has no room, minimized)
    fn window_viewport(&self, ctx: &egui::Context) -> Option<[u32; 2]> {
        let pixels = ctx.content_rect().size() * ctx.pixels_per_point();
        let maximum = (self.render_state.device.limits().max_texture_dimension_2d as f64 / self.options.scale).floor();
        let side = |pixels: f32| ((pixels as f64 / self.options.scale).floor().min(maximum) as u32).max(1);
        (pixels.x >= 1.0 && pixels.y >= 1.0).then(|| [side(pixels.x), side(pixels.y)])
    }

    /// App mode's frame: the story's size follows the window's, and the story (or its problem card) is all there is
    pub(super) fn app_view(&mut self, ctx: &egui::Context) {
        self.follow_window(ctx);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::CANVAS)).show(ctx, |ui| {
            if self.explained.is_some() {
                egui::Frame::new().inner_margin(Margin::same(16)).show(ui, |ui| self.problem_card(ui));
                return;
            }
            let Some((texture, _, size)) = self.texture else { return };
            // (the story's own pixels, from the window's corner)
            let shown = Vec2::new(size[0] as f32, size[1] as f32) / ctx.pixels_per_point();
            let rect = egui::Rect::from_min_size(ui.max_rect().min, shown);
            let response = ui.put(rect, egui::Image::new((texture, shown)).fit_to_exact_size(shown).sense(egui::Sense::click_and_drag()));
            self.story_input(ctx, ui, &response, size);
        });
    }

    /// The input that reaches the story through its picture (`response`, `size` its pixels): the pointer's while it is
    /// over the picture, and the keyboard's, the picture keeping the focus (there is nothing else to take it); the text
    /// caret's place for an input method
    fn story_input(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, response: &egui::Response, size: [u32; 2]) {
        let viewport = self.scene.viewport();
        response.request_focus();
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
            )
        });
        if let Some(caret) = self.scene.ordered_nodes().find_map(|node| node.get("caret")) {
            let unit = response.rect.size() / Vec2::new(size[0] as f32, size[1] as f32);
            let position = response.rect.min
                + Vec2::new(caret["x"].as_f64().unwrap_or_default() as f32, caret["y"].as_f64().unwrap_or_default() as f32) * unit;
            let cursor_rect = egui::Rect::from_min_size(position, Vec2::new(1.0, caret["h"].as_f64().unwrap_or(16.0) as f32 * unit.y));
            ctx.output_mut(|output| output.ime = Some(egui::output::IMEOutput { rect: response.rect, cursor_rect }));
        }
        let (events, modifiers) = ctx.input(|input| (input.events.clone(), input.modifiers));
        let clip = if response.contains_pointer() { ui.clip_rect() } else { egui::Rect::NOTHING };
        let events = self.input.collect(&events, response.rect, clip, [viewport.width, viewport.height], true, modifiers);
        self.add_events(events);
    }

    /// Opens the story once the window has its first size, and again (its controls kept) once a new size has settled
    fn follow_window(&mut self, ctx: &egui::Context) {
        let Some(story) = self.options.story.clone() else { return };
        let now = Instant::now();
        if !self.app_mode.opened {
            // The room `--viewport` asks for at `--scale`, in the display's points; a maximized window keeps its size, and
            // a test capture's window (R_INTERFACE_TEST_WINDOW) is the size and density the capture gives it
            let ppp = ctx.pixels_per_point();
            let (wanted, density) = match super::capture::Capture::window() {
                Some((size, density)) => (Some(size), density),
                None if self.options.maximized => (None, None),
                None => (Some(Vec2::new(self.options.viewport[0] as f32, self.options.viewport[1] as f32) * self.options.scale as f32 / ppp), None),
            };
            let asked = *self.app_mode.sizing.get_or_insert_with(|| {
                if let (Some(wanted), None) = (wanted, super::capture::Capture::window()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(wanted));
                }
                now
            });
            let sized = match wanted {
                Some(wanted) => (ctx.content_rect().size() - wanted).abs().max_elem() < 1.0 && density.is_none_or(|density| (ppp - density).abs() < 0.01),
                None => ctx.input(|input| input.viewport().maximized) == Some(true),
            };
            if !sized && asked.elapsed() < SIZING {
                ctx.request_repaint();
                return;
            }
            if let Some(viewport) = self.window_viewport(ctx) {
                self.options.viewport = viewport;
            }
            self.app_mode.opened = true;
            self.open_story(story);
            return;
        }
        let Some(viewport) = self.window_viewport(ctx).filter(|viewport| *viewport != self.options.viewport) else {
            self.app_mode.pending = None;
            return;
        };
        let since = match self.app_mode.pending {
            Some((pending, since)) if pending == viewport => since,
            _ => {
                self.app_mode.pending = Some((viewport, now));
                now
            }
        };
        if since.elapsed() >= SETTLE {
            self.app_mode.pending = None;
            self.options.viewport = viewport;
            self.open_story(story);
        } else {
            ctx.request_repaint_after(SETTLE - since.elapsed());
        }
    }
}
