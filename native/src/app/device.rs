//! The Device control: how the story runs (Edit or Play, beside it in the top bar: Studio's edit viewport or a playing
//! client, whose top bar and player list are drawn over the story; the input device; in Play, the top bar's inset and the
//! backdrop behind the GUI, grey or the sky a client shows) and at what screen size, each applied at once by opening the
//! story again with the same controls. The preview is then what `r-interface render` draws with the same options (`--mode`,
//! `--device`, `--topbar-inset`, `--background sky`, `--viewport`, `--scale`; in play there is no canvas around the
//! screen, as render has none).

use egui::Vec2;
use serde_json::Value;

use super::{NativeApp, icons::Icon, theme};
use crate::StoryDevice;

/// A screen to check UI at: its size in GUI px, its device scale, and the input device it comes with
pub(super) struct Screen {
    pub name: &'static str,
    pub viewport: [u32; 2],
    pub scale: f64,
    pub input: &'static str,
    pub icon: Icon,
}

/// Common screens: phones (a 6.1" phone, 390 x 844 points at 3x) both ways round, a tablet, a desktop and a console
pub(super) const SCREENS: [Screen; 5] = [
    Screen { name: "Phone, portrait", viewport: [390, 844], scale: 3.0, input: "touch", icon: Icon::Phone },
    Screen { name: "Phone, landscape", viewport: [844, 390], scale: 3.0, input: "touch", icon: Icon::PhoneLandscape },
    Screen { name: "Tablet", viewport: [1180, 820], scale: 2.0, input: "touch", icon: Icon::Tablet },
    Screen { name: "Desktop", viewport: [1920, 1080], scale: 1.0, input: "desktop", icon: Icon::Desktop },
    Screen { name: "Console", viewport: [1920, 1080], scale: 1.0, input: "gamepad", icon: Icon::Console },
];

/// The width of the panel's labels
const LABEL: f32 = 96.0;

/// A labelled setting of the popover, its label in line with the screens' icons and heading
fn setting<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let inset = egui::Margin { left: theme::MENU_INSET as i8, ..egui::Margin::ZERO };
    egui::Frame::NONE.inner_margin(inset).show(ui, |ui| theme::form_row_at(ui, label, LABEL - theme::MENU_INSET, add)).inner
}

const INPUTS: [(&str, &str); 3] = [("desktop", "Desktop"), ("touch", "Touch"), ("gamepad", "Gamepad")];

impl NativeApp {
    /// The screen preset the viewport, scale and input are (None: a size of one's own)
    fn screen(&self) -> Option<&'static Screen> {
        SCREENS.iter().find(|screen| {
            screen.viewport == self.options.viewport && screen.scale == self.options.scale && screen.input == self.options.device.input
        })
    }

    /// What the Device button shows: the screen's icon and name, or a size of one's own and its input when that isn't a
    /// mouse and keyboard
    fn device_label(&self) -> (Icon, String) {
        match self.screen() {
            Some(screen) => (screen.icon, screen.name.to_string()),
            None => {
                let size = format!("{} × {}  ·  {}×", self.options.viewport[0], self.options.viewport[1], self.options.scale);
                match INPUTS.iter().find(|(id, _)| *id == self.options.device.input && *id != "desktop") {
                    Some((_, input)) => (Icon::Custom, format!("{size}  ·  {input}")),
                    None => (Icon::Custom, size),
                }
            }
        }
    }

    /// The Device button and its popover: the input device, Roblox's top bar and the backdrop in Play, the screens, and a
    /// size of one's own
    pub(super) fn device_control(&mut self, ui: &mut egui::Ui) {
        let id = egui::Id::new("device-popover");
        let open = egui::Popup::is_id_open(ui.ctx(), id);
        let (icon, label) = self.device_label();
        let response = theme::tip(theme::icon_label_button(ui, icon, &label, true, open), "Device", None, "The screen the story runs on, its input, and in Play Roblox's top bar and the backdrop behind the GUI");
        egui::Popup::from_toggle_button_response(&response)
            .id(id)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(theme::popover_gap(ui.ctx(), id))
            .width(340.0)
            .show(|ui| {
                ui.set_min_width(340.0);
                let mut device = self.options.device.clone();
                let mut apply = false;
                setting(ui, "Input", |ui| {
                    let width = ui.available_width();
                    apply |= theme::segmented(ui, &mut device.input, &INPUTS, width);
                });
                // (Roblox's top bar and the sky behind the GUI are a playing client's: settings only in Play)
                if device.play {
                    setting(ui, "Top bar inset", |ui| {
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
                    setting(ui, "Backdrop", |ui| {
                        let width = ui.available_width();
                        let row = ui.scope(|ui| theme::segmented(ui, &mut device.sky, &[(false, "Grey"), (true, "Sky")], width));
                        apply |= row.inner;
                        row.response.on_hover_text("Behind the GUI: the storybook's grey, or the sky a client shows (the place's Lighting and Sky, Roblox's default sky without one)");
                    });
                }
                if device != self.options.device {
                    self.options.device = device;
                }
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                theme::menu_heading(ui, "Screen");
                let current = self.screen().map(|screen| screen.name);
                let mut chosen = None;
                for screen in &SCREENS {
                    let size = format!("{} × {}  ·  {}×", screen.viewport[0], screen.viewport[1], screen.scale);
                    if theme::menu_row(ui, Some(screen.icon), screen.name, Some(&size), current == Some(screen.name)).clicked() {
                        chosen = Some(screen);
                    }
                }
                if let Some(screen) = chosen {
                    self.options.viewport = screen.viewport;
                    self.options.scale = screen.scale;
                    self.options.device.input = screen.input;
                    apply = true;
                    // (a screen picked, the popover closes on the story it shows; the input, inset and backdrop keep it open)
                    ui.close();
                }
                // A size of one's own, folded away unless it is the size in use
                let custom_id = ui.id().with("custom-size");
                let mut custom = ui.ctx().data(|data| data.get_temp::<bool>(custom_id)).unwrap_or(current.is_none());
                let size = format!("{} × {}  ·  {}×", self.options.viewport[0], self.options.viewport[1], self.options.scale);
                if theme::menu_row(ui, Some(Icon::Custom), "Custom size", (!custom).then_some(size.as_str()), current.is_none()).clicked() {
                    custom = !custom;
                }
                ui.ctx().data_mut(|data| data.insert_temp(custom_id, custom));
                let unfolded = theme::ease(ui, custom_id.with("shown"), custom, theme::MOVE);
                if unfolded > 0.0 {
                    ui.scope(|ui| {
                        ui.multiply_opacity(unfolded);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.add_space(4.0);
                        setting(ui, "Width", |ui| {
                            ui.add(egui::DragValue::new(&mut self.options.viewport[0]).range(64..=8192).speed(10.0));
                        });
                        setting(ui, "Height", |ui| {
                            ui.add(egui::DragValue::new(&mut self.options.viewport[1]).range(64..=8192).speed(10.0));
                        });
                        setting(ui, "Scale", |ui| {
                            ui.add(egui::DragValue::new(&mut self.options.scale).range(0.25..=4.0).speed(0.05));
                        });
                        let button = egui::Button::new(theme::bold("Apply").color(theme::ACCENT_TEXT)).fill(theme::ACCENT_FILL).min_size(Vec2::new(ui.available_width(), theme::ROW));
                        if ui.add_enabled(self.options.story.is_some(), button).clicked() {
                            apply = true;
                            ui.close();
                        }
                    });
                }
                if apply {
                    self.reopen();
                }
            });
    }

    /// The story again with the device and size as they are now (its controls keep their values)
    pub(super) fn reopen(&mut self) {
        if let Some(story) = self.options.story.clone() {
            self.open_story(story);
        }
    }

    /// A test script's `device` step (capture.rs): `{"mode": "edit" | "play", "input": "desktop" | "touch" | "gamepad",
    /// "inset": px, "backdrop": "grey" | "sky", "screen": "<a preset's name>", "viewport": [w, h], "scale": s}`, each
    /// optional, applied as the control applies them
    pub(super) fn device_step(&mut self, step: &Value) {
        let mut device: StoryDevice = self.options.device.clone();
        if let Some(screen) = step["screen"].as_str() {
            match SCREENS.iter().find(|preset| preset.name == screen) {
                Some(screen) => {
                    self.options.viewport = screen.viewport;
                    self.options.scale = screen.scale;
                    device.input = screen.input;
                }
                None => eprintln!("r-interface: R_INTERFACE_TEST_UI: no screen {screen:?}"),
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
        if let Some(backdrop) = step["backdrop"].as_str() {
            device.sky = backdrop == "sky";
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

    /// The device's engine options are `r-interface render`'s: none for edit mode on a desktop (the storybook as it always ran),
    /// and the top bar's inset only in play and only when it is not a client's 58
    #[test]
    fn a_device_runs_the_story_with_render_s_options() {
        let device = |play, input, inset| StoryDevice { play, input, inset, sky: false }.arguments();
        assert!(device(false, "desktop", 58).is_empty());
        assert_eq!(device(true, "desktop", 58), ["--mode", "play"]);
        assert_eq!(device(true, "touch", 0), ["--mode", "play", "--device", "touch", "--topbar-inset", "0"]);
        assert_eq!(device(false, "gamepad", 30), ["--device", "gamepad"]);
        // The Sky backdrop is the story's `--background sky`, in play only (a preloaded engine serves both backdrops)
        let backdrop = |play, sky| StoryDevice { play, sky, ..Default::default() };
        assert_eq!(backdrop(true, true).story_arguments(), ["--background", "sky"]);
        assert_eq!(backdrop(true, true).arguments(), backdrop(true, false).arguments());
        assert!(backdrop(true, false).story_arguments().is_empty());
        assert!(backdrop(false, true).story_arguments().is_empty());
        // Every preset fits a GPU's smallest texture limit (8192) with the edit canvas around it
        for screen in &SCREENS {
            assert!(screen.viewport.iter().all(|side| ((*side + 96) as f64 * screen.scale) <= 8192.0), "{}", screen.name);
        }
    }
}
