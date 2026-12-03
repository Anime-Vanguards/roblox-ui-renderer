//! The Device control: how the story runs (Studio's edit viewport or a playing client, whose top bar and player list are
//! drawn over the story; the input device; the top bar's inset) and at what screen size, each applied at once by opening
//! the story again with the same controls. The preview is then what `rur render` draws with the same options
//! (`--mode`, `--device`, `--topbar-inset`, `--viewport`, `--scale`; in play there is no canvas around the screen, as
//! render has none).

use egui::{RichText, Vec2};
use serde_json::Value;

use super::{NativeApp, theme};
use crate::StoryDevice;

/// A screen to check UI at: its size in GUI px, its device scale, and the input device it comes with
pub(super) struct Screen {
    pub name: &'static str,
    pub viewport: [u32; 2],
    pub scale: f64,
    pub input: &'static str,
}

/// Common screens: phones (a 6.1" phone, 390 x 844 points at 3x) both ways round, a tablet, a desktop and a console
pub(super) const SCREENS: [Screen; 5] = [
    Screen { name: "Phone, portrait", viewport: [390, 844], scale: 3.0, input: "touch" },
    Screen { name: "Phone, landscape", viewport: [844, 390], scale: 3.0, input: "touch" },
    Screen { name: "Tablet", viewport: [1180, 820], scale: 2.0, input: "touch" },
    Screen { name: "Desktop", viewport: [1920, 1080], scale: 1.0, input: "desktop" },
    Screen { name: "Console", viewport: [1920, 1080], scale: 1.0, input: "gamepad" },
];

/// The width of the panel's labels
const LABEL: f32 = 96.0;

const INPUTS: [(&str, &str); 3] = [("desktop", "Desktop"), ("touch", "Touch"), ("gamepad", "Gamepad")];

impl NativeApp {
    /// The screen preset the viewport, scale and input are (None: a size of one's own)
    fn screen(&self) -> Option<&'static Screen> {
        SCREENS.iter().find(|screen| {
            screen.viewport == self.options.viewport && screen.scale == self.options.scale && screen.input == self.options.device.input
        })
    }

    /// The Device control's button and its panel
    pub(super) fn device_control(&mut self, ui: &mut egui::Ui) {
        let size = match self.screen() {
            Some(screen) => screen.name.to_string(),
            None => format!("{} × {}  ·  {}×", self.options.viewport[0], self.options.viewport[1], self.options.scale),
        };
        let device = &self.options.device;
        let input = INPUTS.iter().find(|(id, _)| *id == device.input).map_or(device.input, |(_, name)| name);
        let label = format!("{size}  ·  {}  ·  {input}", if device.play { "Play" } else { "Edit" });
        let response = ui.button(format!("{label}     ")).on_hover_text("Device: edit or play, the input device, the top bar and the screen");
        // (a chevron in its right padding: the button opens a panel)
        let tip = egui::pos2(response.rect.right() - 15.0, response.rect.center().y);
        let chevron = vec![tip + Vec2::new(-4.5, -2.0), tip + Vec2::new(4.5, -2.0), tip + Vec2::new(0.0, 3.0)];
        ui.painter().add(egui::Shape::convex_polygon(chevron, theme::TEXT_WEAK, egui::Stroke::NONE));
        egui::Popup::from_toggle_button_response(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(6.0)
            .width(340.0)
            .show(|ui| {
                ui.set_min_width(340.0);
                let mut device = self.options.device.clone();
                let mut apply = false;
                theme::form_row_at(ui, "Mode", LABEL, |ui| {
                    let width = ui.available_width();
                    apply |= theme::segmented(ui, &mut device.play, &[(false, "Edit"), (true, "Play")], width);
                });
                theme::form_row_at(ui, "Input", LABEL, |ui| {
                    let width = ui.available_width();
                    apply |= theme::segmented(ui, &mut device.input, &INPUTS, width);
                });
                theme::form_row_at(ui, "Top bar inset", LABEL, |ui| {
                    ui.add_enabled_ui(device.play, |ui| {
                        let response = ui
                            .add(egui::DragValue::new(&mut device.inset).range(0..=200).suffix(" px"))
                            .on_hover_text("Roblox's top bar: 58 on a client, 0 for none");
                        // (applied once the drag or the typing ends)
                        self.inset_edited |= response.changed();
                        if self.inset_edited && !response.dragged() && !response.has_focus() {
                            self.inset_edited = false;
                            apply = true;
                        }
                    });
                });
                if device != self.options.device {
                    self.options.device = device;
                }
                ui.add_space(10.0);
                ui.label(theme::bold("Screen"));
                let current = self.screen().map(|screen| screen.name);
                let mut chosen = None;
                for screen in &SCREENS {
                    let selected = current == Some(screen.name);
                    let text = if selected { theme::bold(screen.name) } else { RichText::new(screen.name) };
                    let row = theme::list_row(ui, selected, text, 8.0, theme::ROW);
                    let size = format!("{} × {}  ·  {}×", screen.viewport[0], screen.viewport[1], screen.scale);
                    let galley = egui::WidgetText::from(theme::weak(size)).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Body);
                    let position = egui::pos2(row.rect.right() - galley.size().x - 8.0, row.rect.center().y - galley.size().y / 2.0);
                    ui.painter().galley(position, galley, theme::TEXT_WEAK);
                    if row.clicked() {
                        chosen = Some(screen);
                    }
                }
                if let Some(screen) = chosen {
                    self.options.viewport = screen.viewport;
                    self.options.scale = screen.scale;
                    self.options.device.input = screen.input;
                    apply = true;
                    // (a screen picked, the panel closes on the story it shows; the mode and input keep it open)
                    ui.close();
                }
                ui.add_space(10.0);
                ui.label(theme::bold("Custom size"));
                theme::form_row_at(ui, "Width", LABEL, |ui| {
                    ui.add(egui::DragValue::new(&mut self.options.viewport[0]).range(64..=8192).speed(10.0));
                });
                theme::form_row_at(ui, "Height", LABEL, |ui| {
                    ui.add(egui::DragValue::new(&mut self.options.viewport[1]).range(64..=8192).speed(10.0));
                });
                theme::form_row_at(ui, "Scale", LABEL, |ui| {
                    ui.add(egui::DragValue::new(&mut self.options.scale).range(0.25..=4.0).speed(0.05));
                });
                ui.add_space(4.0);
                let button = egui::Button::new(theme::bold("Apply").color(theme::ACCENT_TEXT)).fill(theme::ACCENT_FILL).min_size(Vec2::new(ui.available_width(), theme::ROW));
                if ui.add_enabled(self.options.story.is_some(), button).clicked() {
                    apply = true;
                    ui.close();
                }
                if apply {
                    self.reopen();
                }
            });
    }

    /// The story again with the device and size as they are now (its controls keep their values)
    fn reopen(&mut self) {
        if let Some(story) = self.options.story.clone() {
            self.open_story(story);
        }
    }

    /// A test script's `device` step (capture.rs): `{"mode": "edit" | "play", "input": "desktop" | "touch" | "gamepad",
    /// "inset": px, "screen": "<a preset's name>", "viewport": [w, h], "scale": s}`, each optional, applied as the control
    /// applies them
    pub(super) fn device_step(&mut self, step: &Value) {
        let mut device: StoryDevice = self.options.device.clone();
        if let Some(screen) = step["screen"].as_str() {
            match SCREENS.iter().find(|preset| preset.name == screen) {
                Some(screen) => {
                    self.options.viewport = screen.viewport;
                    self.options.scale = screen.scale;
                    device.input = screen.input;
                }
                None => eprintln!("rur-native: RUR_TEST_UI: no screen {screen:?}"),
            }
        }
        if let Some(mode) = step["mode"].as_str() {
            device.play = mode == "play";
        }
        if let Some(input) = step["input"].as_str() {
            device.input = INPUTS.iter().find(|(id, _)| *id == input).map_or("desktop", |(id, _)| id);
        }
        if let Some(inset) = step["inset"].as_u64() {
            device.inset = inset as u32;
        }
        if let Some([width, height]) = step["viewport"].as_array().map(|size| [size[0].as_u64(), size[1].as_u64()]) {
            self.options.viewport = [width.unwrap_or(1200) as u32, height.unwrap_or(900) as u32];
        }
        if let Some(scale) = step["scale"].as_f64() {
            self.options.scale = scale;
        }
        self.options.device = device;
        self.reopen();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The device's engine options are `rur render`'s: none for edit mode on a desktop (the storybook as it always ran),
    /// and the top bar's inset only in play and only when it is not a client's 58
    #[test]
    fn a_device_runs_the_story_with_render_s_options() {
        let device = |play, input, inset| StoryDevice { play, input, inset }.arguments();
        assert!(device(false, "desktop", 58).is_empty());
        assert_eq!(device(true, "desktop", 58), ["--mode", "play"]);
        assert_eq!(device(true, "touch", 0), ["--mode", "play", "--device", "touch", "--topbar-inset", "0"]);
        assert_eq!(device(false, "gamepad", 30), ["--device", "gamepad"]);
        // Every preset fits a GPU's smallest texture limit (8192) with the edit canvas around it
        for screen in &SCREENS {
            assert!(screen.viewport.iter().all(|side| ((*side + 96) as f64 * screen.scale) <= 8192.0), "{}", screen.name);
        }
    }
}
