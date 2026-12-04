//! The storybook's panels: the story list (left), the top bar over the preview, the controls and profiler (right), the
//! status bar and the preview itself. Their look is theme.rs's.

use std::path::{Path, PathBuf};

use egui::{Layout, Margin, RichText, Vec2};
use serde_json::{Value, json};

use super::{NativeApp, theme};
use crate::catalog::{Catalog, CatalogRow, CatalogView};

impl NativeApp {
    /// The top bar over the preview: how the preview shows the story on the left, the actions on the right
    pub(super) fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar")
            .frame(theme::panel_frame(theme::CANVAS, Margin::symmetric(12, 10)))
            .show(ctx, |ui| {
                // The view's settings on the left, the actions on the right; one wrapped row when the two don't fit
                // (their widths from the last frame)
                let full = ui.available_rect_before_wrap();
                let [left, right] = self.bar_widths;
                if full.width() >= left + right + 24.0 {
                    let row = |rect: egui::Rect| egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(egui::Align::Center));
                    let left = ui.scope_builder(row(full), |ui| self.view_settings(ui)).response.rect.width();
                    let at = egui::Rect::from_min_max(egui::pos2(full.right() - right, full.top()), full.right_bottom());
                    let right = ui.scope_builder(row(at), |ui| self.actions(ui)).response.rect.width();
                    self.bar_widths = [left, right];
                } else {
                    ui.horizontal_wrapped(|ui| {
                        let left = ui.scope(|ui| self.view_settings(ui)).response.rect.width();
                        let right = ui.scope(|ui| self.actions(ui)).response.rect.width();
                        self.bar_widths = [left, right];
                    });
                }
            });
    }

    /// The top bar's left part: how the preview shows the story
    fn view_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.device_control(ui);
            if theme::toggle(ui, self.fit, "Fit").on_hover_text("Fit the preview to the window").clicked() {
                self.fit = !self.fit;
            }
            let hint = "Point at an element to see its name, place and size; click one to pin it and measure the others against it";
            if theme::toggle(ui, self.inspector.on, "Inspect").on_hover_text(hint).clicked() {
                let on = !self.inspector.on;
                self.inspector.set_on(on);
            }
        });
    }

    /// The top bar's right part: Reload, Pause, Export and View
    fn actions(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.add_enabled(self.options.story.is_some(), egui::Button::new("Reload")).clicked() {
                self.open_story(self.options.story.clone().unwrap());
            }
            if theme::toggle(ui, self.paused, if self.paused { "Resume" } else { "Pause" }).clicked() {
                self.paused = !self.paused;
                self.last_request = std::time::Instant::now();
            }
            let has_texture = self.texture.is_some();
            let mut export_png = false;
            let mut export_trace = false;
            ui.menu_button("Export", |ui| {
                export_png = ui.add_enabled(has_texture, egui::Button::new("Preview as PNG")).clicked();
                export_trace = ui.button("Profiler trace").clicked();
            });
            if export_png {
                self.export_png();
            }
            if export_trace {
                self.export_trace();
            }
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.output.open, "Output").on_hover_text("F9");
                ui.checkbox(&mut self.show_profiler, "Profiler");
                ui.checkbox(&mut self.show_micro, "MicroProfiler").on_hover_text("Ctrl+F6");
            });
        });
    }

    /// The story list: search, places, the stories by folder, and a field to open any story file
    pub(super) fn catalog_panel(&mut self, ctx: &egui::Context) {
        let mut selected = None;
        egui::SidePanel::left("stories")
            .default_width(260.0)
            .width_range(180.0..=ctx.content_rect().width() * 0.3)
            .resizable(true)
            .frame(theme::panel_frame(theme::PANEL, Margin::symmetric(12, 12)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::bold("Stories").size(theme::HEADING));
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(theme::weak("Refresh")).frame(false)).on_hover_text("Look for stories again").clicked() {
                            self.catalog = Catalog::load(self.options.project.clone(), self.options.roots.clone());
                            self.catalog_view = CatalogView::default();
                        }
                    });
                });
                ui.add_space(4.0);
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
                ui.add_space(2.0);
                // "all", then the places the catalog's stories belong to, in catalog order
                let mut names: Vec<&str> = vec!["all"];
                for entry in &self.catalog.entries {
                    if !names.contains(&entry.place.as_str()) {
                        names.push(&entry.place);
                    }
                }
                let places: Vec<(String, &str)> = names.iter().map(|place| (place.to_string(), *place)).collect();
                if places.len() > 1 {
                    let width = ui.available_width();
                    theme::segmented(ui, &mut self.place, &places, width);
                }
                ui.add_space(4.0);
                if self.catalog.loading {
                    let folders = self.catalog.folders.load(std::sync::atomic::Ordering::Relaxed);
                    ui.label(theme::weak(format!("Looking for stories ({folders} folders)")));
                }
                for note in &self.options.notes {
                    let note = note.strip_prefix("rur: ").unwrap_or(note);
                    if self.hint.as_deref() == Some(note) {
                        continue;
                    }
                    match note.strip_prefix("Rojo project ") {
                        // "Rojo project <file> [(why)]: mounted ...": the file's name, the rest on hover
                        Some(rest) => {
                            let file = rest.split(": mounted ").next().unwrap_or(rest);
                            let name = self.options.rojo.as_deref().unwrap_or(Path::new(file)).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| file.to_string());
                            ui.add(egui::Label::new(theme::weak(format!("Project: {name}"))).truncate()).on_hover_text(note);
                        }
                        None => {
                            ui.add(egui::Label::new(note).wrap());
                        }
                    }
                }
                if let Some(error) = &self.catalog.error {
                    ui.add(egui::Label::new(RichText::new(error).color(theme::ERROR)).wrap());
                }
                self.catalog_view.update(&self.catalog.entries, self.catalog.revision, &self.search, &self.place);
                if self.category_labels.as_ref().is_none_or(|(revision, _)| *revision != self.catalog.revision) {
                    let labels = category_labels(self.catalog.entries.iter().map(|entry| entry.category.as_str()));
                    self.category_labels = Some((self.catalog.revision, labels));
                }
                let count = self.catalog_view.story_count;
                if count == 0 && !self.catalog.loading && self.catalog.error.is_none() && self.catalog.entries.is_empty() {
                    ui.add(
                        egui::Label::new(format!(
                            "No *.story.luau or *.story.lua files in {}. Start rur-native in your project's folder, or name it: rur-native <project folder>",
                            self.options.project.display()
                        ))
                        .wrap(),
                    );
                } else if !self.catalog.loading {
                    ui.label(theme::weak(if count == 1 { "1 story".to_string() } else { format!("{count} stories") }).size(theme::SMALL));
                }
                ui.add_space(4.0);
                // The list fills the panel down to the open-a-file row
                let footer = theme::ROW + 16.0;
                let row_height = theme::ROW;
                // (rows touch: show_rows steps by the row height and this spacing, and the rows are drawn without any)
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("catalog-scroll")
                    .max_height((ui.available_height() - footer).max(row_height))
                    .auto_shrink([false, false]);
                // The story just opened is brought into view when it lies outside the rows the list showed (over a few
                // frames: an offset is held to the content's height as the last frame measured it)
                if self.reveal_story > 0 {
                    let current = self.options.story.as_ref();
                    let row = self.catalog_view.rows.iter().position(|row| match row {
                        CatalogRow::Story(index) => Some(&self.catalog.entries[*index].file) == current,
                        _ => false,
                    });
                    if let Some(row) = row {
                        let top = row as f32 * row_height;
                        let (offset, height) = self.list_view;
                        if height > 0.0 && top >= offset && top + row_height <= offset + height {
                            self.reveal_story = 0;
                        } else {
                            area = area.vertical_scroll_offset((top - height / 3.0).max(0.0));
                            self.reveal_story -= 1;
                        }
                    } else if !self.catalog.loading {
                        // (filtered out, or not in the project's list)
                        self.reveal_story = 0;
                    }
                }
                let list = area.show_rows(ui, row_height, self.catalog_view.rows.len(), |ui, visible| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for row in &self.catalog_view.rows[visible] {
                            match *row {
                                CatalogRow::Category(index) => {
                                    let category = &self.catalog.entries[index].category;
                                    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_height), egui::Sense::hover());
                                    let label = self.category_labels.as_ref().and_then(|(_, labels)| labels.get(category)).unwrap_or(category);
                                    let galley = egui::WidgetText::from(theme::weak(label).size(theme::SMALL))
                                        .into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.width() - 8.0, egui::TextStyle::Small);
                                    // (set low in its row, nearer the stories it heads)
                                    ui.painter().galley(egui::pos2(rect.left() + 8.0, rect.bottom() - galley.size().y - 4.0), galley, theme::TEXT_WEAK);
                                    response.on_hover_text(category);
                                }
                                CatalogRow::Story(index) => {
                                    let entry = &self.catalog.entries[index];
                                    let current = self.options.story.as_ref() == Some(&entry.file);
                                    let text = if current { theme::bold(&entry.name) } else { RichText::new(&entry.name) };
                                    ui.push_id(&entry.file, |ui| {
                                        if theme::list_row(ui, current, text, 16.0, row_height).on_hover_text(&entry.key).clicked() {
                                            selected = Some(entry.file.clone());
                                        }
                                    });
                                }
                            }
                        }
                    });
                self.list_view = (list.state.offset.y, list.inner_rect.height());
                theme::fade_overflow(ui, &list);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.open_path)
                            .hint_text("Open a story file")
                            // (the text's width: the field adds its margin, 16, and the button its 60 and a gap)
                            .desired_width((ui.available_width() - 60.0 - 8.0 - 16.0).max(40.0))
                            .margin(Margin::symmetric(8, 6)),
                    );
                    let open = ui.add_sized([60.0, theme::ROW], egui::Button::new("Open"));
                    let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if (open.clicked() || entered) && !self.open_path.trim().is_empty() {
                        let typed = PathBuf::from(self.open_path.trim());
                        selected = Some(crate::paths::open_path(&self.options.repo, &self.options.project, &typed));
                    }
                });
            });
        if let Some(path) = selected {
            self.open_story(path);
        }
    }

    /// The right panel: the story's controls, the profiler and asset diagnostics
    pub(super) fn side_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("inspector")
            .default_width(340.0)
            .width_range(260.0..=ctx.content_rect().width() * 0.35)
            .resizable(true)
            .frame(theme::panel_frame(theme::PANEL, Margin::symmetric(14, 12)))
            .show(ctx, |ui| {
                let mut events = Vec::new();
                let panel = egui::ScrollArea::vertical()
                    .id_salt("controls-scroll")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .show(ui, |ui| {
                        if self.inspector.on {
                            super::inspector::section(ui, &mut self.inspector);
                            ui.add_space(24.0);
                        }
                        theme::section(ui, "Controls");
                        if self.controls.is_empty() {
                            ui.label(theme::weak("This story has no controls."));
                        }
                        let mut group = String::new();
                        for (index, control) in self.controls.iter_mut().enumerate() {
                            let path: Vec<_> = control["path"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
                            let next_group = path[..path.len().saturating_sub(1)].join(" / ");
                            if group != next_group {
                                group = next_group;
                                ui.add_space(8.0);
                                ui.label(theme::bold(&group));
                            }
                            ui.push_id(index, |ui| {
                                if let Some(value) = control_widget(ui, control, path.last().map(String::as_str).unwrap_or("Control")) {
                                    events.push(json!({"type":"control", "path":path, "value":value}));
                                }
                            });
                        }
                        if self.show_profiler {
                            ui.add_space(24.0);
                            theme::section(ui, "Profiler");
                            let _scope = crate::microprofile::scope("Profiler UI");
                            self.profiler.show(ui);
                        }
                        if !self.assets.diagnostics().is_empty() {
                            ui.add_space(16.0);
                            ui.collapsing(theme::bold("Asset diagnostics"), |ui| {
                                for error in self.assets.diagnostics() {
                                    ui.add(egui::Label::new(RichText::new(error).color(theme::ERROR)).wrap());
                                }
                            });
                        }
                    });
                theme::fade_overflow(ui, &panel);
                self.add_events(events);
            });
    }

    /// The output panel across the bottom, under the preview (output.rs); nothing at all while it is closed
    pub(super) fn output_panel(&mut self, ctx: &egui::Context) {
        if !self.output.open {
            return;
        }
        egui::TopBottomPanel::bottom("output")
            .resizable(true)
            .default_height(240.0)
            .height_range(120.0..=ctx.content_rect().height() * 0.6)
            .frame(super::output::frame())
            .show(ctx, |ui| {
                let _scope = crate::microprofile::scope("Output UI");
                self.output.show(ui);
            });
    }

    /// The status bar: what the app is doing or what failed, then what the story draws without
    pub(super) fn status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status")
            .exact_height(36.0)
            .frame(theme::panel_frame(theme::PANEL, Margin::symmetric(12, 0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    // (the story that is open, by name, wherever the list is scrolled)
                    if let Some(story) = &self.options.story {
                        let file = story.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                        let name = file.trim_end_matches(".luau").trim_end_matches(".lua").trim_end_matches(".story");
                        ui.label(theme::bold(name)).on_hover_text(story.display().to_string());
                    }
                    // (a story's failure is in the card above the preview)
                    let shown = matches!(self.explained, Some((true, _)));
                    if let Some(error) = self.error.as_ref().filter(|_| !shown).or(self.draw_error.as_ref()) {
                        ui.add(egui::Label::new(RichText::new(error.lines().next().unwrap_or(error)).color(theme::ERROR)).truncate())
                            .on_hover_text(error);
                    } else {
                        ui.add(egui::Label::new(theme::weak(&self.status)).truncate()).on_hover_text(&self.status);
                    }
                    let pending = self.assets.pending_count();
                    if pending > 0 {
                        ui.label(theme::weak(format!("{pending} assets loading")));
                    }
                    // (what the story draws without: a StyleLink that styles nothing, images that did not load; each with why)
                    if let Some(first) = self.style_links.first() {
                        let more = self.style_links.len() - 1;
                        let text = if more > 0 { format!("{first} (+{more} more)") } else { first.clone() };
                        ui.add(egui::Label::new(RichText::new(text).color(theme::ERROR)).truncate())
                            .on_hover_text(self.style_links.join("\n"));
                    }
                    let failed = self.assets.failed_image_messages();
                    if !failed.is_empty() {
                        let text = format!("{} image{} failed to load", failed.len(), if failed.len() == 1 { "" } else { "s" });
                        ui.label(RichText::new(text).color(theme::ERROR)).on_hover_text(failed.join("\n"));
                    }
                });
            });
    }

    /// A failed or waiting story: what happened and the hint, above the preview (which shows nothing useful then)
    pub(super) fn problem_card(&self, ui: &mut egui::Ui) {
        let (headline, color, fill) = match &self.explained {
            Some((true, failure)) => (failure.clone(), theme::ERROR, theme::ERROR_FILL),
            Some((false, at)) => (format!("The story's mount is still waiting, at {at}"), theme::TEXT, theme::RAISED),
            None => return,
        };
        egui::Frame::new().fill(fill).corner_radius(8).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(theme::bold(headline).color(color)).wrap());
            if let Some(hint) = &self.hint {
                ui.add_space(6.0);
                ui.add(egui::Label::new(hint).wrap());
            }
        });
        ui.add_space(12.0);
    }

    /// The preview: the story's pixels as `rur-native render` draws them, the viewport's resize handles, and the input
    /// that goes to the story. Returns a new viewport size when a resize was released.
    pub(super) fn preview(&mut self, ctx: &egui::Context) -> Option<[u32; 2]> {
        let mut resized_viewport = None;
        egui::CentralPanel::default()
            .frame(theme::panel_frame(theme::CANVAS, Margin::same(16)))
            .show(ctx, |ui| {
                self.problem_card(ui);
                if let Some((texture, _, size)) = self.texture {
                    let actual_size = Vec2::new(size[0] as f32, size[1] as f32) / ctx.pixels_per_point();
                    let available = ui.available_size();
                    let response = if self.fit {
                        let size = super::fitted_preview_size(actual_size, available.max(Vec2::ZERO));
                        let rect = egui::Rect::from_center_size(ui.available_rect_before_wrap().center(), size);
                        ui.put(rect, egui::Image::new((texture, size)).fit_to_exact_size(size).sense(egui::Sense::click_and_drag()))
                    } else {
                        egui::ScrollArea::both()
                            .id_salt("preview-scroll")
                            .show(ui, |ui| {
                                ui.add(egui::Image::new((texture, actual_size)).fit_to_exact_size(actual_size).sense(egui::Sense::click_and_drag()))
                            })
                            .inner
                    };
                    let viewport = self.scene.viewport();
                    let resize = if self.options.story.is_some() && !self.loading {
                        let margin = self.options.story_margin() as f32;
                        let logical_size = Vec2::new(viewport.width as f32, viewport.height as f32);
                        let target_size = logical_size - Vec2::splat(margin * 2.0);
                        let target_rect = response.rect.shrink2(response.rect.size() / logical_size * margin);
                        let maximum = ((self.render_state.device.limits().max_texture_dimension_2d as f64 / self.options.scale).floor() as u32)
                            .saturating_sub(margin as u32 * 2)
                            .clamp(64, 8192);
                        self.viewport_resize.show(ui, target_rect, [target_size.x as u32, target_size.y as u32], maximum)
                    } else {
                        Default::default()
                    };
                    resized_viewport = resize.viewport;
                    // The inspector takes the pointer: what is under it, a click to pin (the story gets neither)
                    let inspecting = self.inspector.on;
                    if inspecting {
                        let canvas = Vec2::new(viewport.width as f32, viewport.height as f32);
                        self.inspector.at = response.hover_pos().filter(|_| !resize.captured).map(|pointer| {
                            let at = (pointer - response.rect.min) / response.rect.size() * canvas;
                            [at.x as f64, at.y as f64]
                        });
                        if response.clicked() && !resize.captured {
                            self.inspector.click();
                        }
                        // (the wheel steps through the objects under the pointer)
                        if response.hovered() {
                            let notches: f32 = ui.input(|input| {
                                input.events.iter().filter_map(|event| match event {
                                    egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                                        egui::MouseWheelUnit::Line => delta.y,
                                        egui::MouseWheelUnit::Point => delta.y / 50.0,
                                        egui::MouseWheelUnit::Page => delta.y * 3.0,
                                    }),
                                    _ => None,
                                }).sum()
                            });
                            self.inspector.scroll(notches);
                        }
                        self.inspector.paint(&ui.painter_at(response.rect.intersect(ui.clip_rect())), response.rect, canvas);
                    }
                    if !resize.captured && (response.clicked() || response.drag_started() || response.is_pointer_button_down_on()) {
                        response.request_focus();
                    }
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            response.id,
                            egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
                        )
                    });
                    if response.has_focus() {
                        if let Some(caret) = self.scene.ordered_nodes().find_map(|node| node.get("caret")) {
                            let unit = response.rect.size() / Vec2::new(size[0] as f32, size[1] as f32);
                            let position = response.rect.min
                                + Vec2::new(caret["x"].as_f64().unwrap_or_default() as f32, caret["y"].as_f64().unwrap_or_default() as f32) * unit;
                            let cursor_rect =
                                egui::Rect::from_min_size(position, Vec2::new(1.0, caret["h"].as_f64().unwrap_or(16.0) as f32 * unit.y));
                            ctx.output_mut(|output| output.ime = Some(egui::output::IMEOutput { rect: response.rect, cursor_rect }));
                        }
                    }
                    let (events, modifiers) = ctx.input(|input| (input.events.clone(), input.modifiers));
                    let events = self.input.collect(
                        &events,
                        response.rect,
                        if response.contains_pointer() && !resize.captured && !inspecting { ui.clip_rect() } else { egui::Rect::NOTHING },
                        [viewport.width, viewport.height],
                        response.has_focus() && !resize.captured,
                        modifiers,
                    );
                    self.add_events(events);
                } else if self.explained.is_none() {
                    ui.centered_and_justified(|ui| {
                        ui.label(theme::weak(if self.loading {
                            "Loading the story"
                        } else {
                            "Choose a story from the list, or open a story file"
                        }));
                    });
                }
            });
        resized_viewport
    }
}

/// What the list heads each story folder with (the whole path is on hover): its last two folders, more where two
/// folders would read the same, and then the first that tells them apart, an ellipsis and the last two
fn category_labels<'a>(categories: impl IntoIterator<Item = &'a str>) -> std::collections::HashMap<String, String> {
    let all: std::collections::BTreeSet<&str> = categories.into_iter().collect();
    let parts = |category: &'a str| category.split('/').filter(|part| !part.is_empty()).collect::<Vec<&'a str>>();
    let split: Vec<(&str, Vec<&str>)> = all.iter().map(|category| (*category, parts(*category))).collect();
    split
        .iter()
        .map(|(category, own)| {
            let length = own.len();
            // (the fewest last folders no other folder ends with)
            let unique = (2..=length).find(|&n| {
                split.iter().all(|(other, theirs)| other == category || theirs.len() < n || theirs[theirs.len() - n..] != own[length - n..])
            });
            let n = unique.unwrap_or(length).max(length.min(2));
            let label = if n <= 3 {
                own[length - n..].join(" / ")
            } else {
                format!("{} / … / {} / {}", own[length - n], own[length - 2], own[length - 1])
            };
            (category.to_string(), if label.is_empty() { category.to_string() } else { label })
        })
        .collect()
}

/// One control's row (UI Labs and Flipbook controls): its widget, and the value to send when it changed
pub(super) fn control_widget(ui: &mut egui::Ui, control: &mut Value, label: &str) -> Option<Value> {
    let kind = control["kind"].as_str().unwrap_or_default().to_string();
    let mut changed = false;
    let mut outgoing = None;
    match kind.as_str() {
        "boolean" => {
            let mut value = control["value"].as_bool().unwrap_or_default();
            changed = theme::form_row(ui, label, |ui| theme::switch(ui, &mut value).changed());
            if changed {
                control["value"] = json!(value);
            }
        }
        "number" => {
            let mut value = control["value"].as_f64().unwrap_or_default();
            changed = theme::form_row(ui, label, |ui| {
                if let (Some(min), Some(max)) = (control["min"].as_f64(), control["max"].as_f64()) {
                    ui.spacing_mut().slider_width = (ui.available_width() - 64.0).max(40.0);
                    let mut slider = egui::Slider::new(&mut value, min..=max);
                    if let Some(step) = control["step"].as_f64().filter(|step| *step > 0.0) {
                        slider = slider.step_by(step);
                    }
                    ui.add(slider).changed()
                } else {
                    ui.add(egui::DragValue::new(&mut value).speed(0.1)).changed()
                }
            });
            if changed {
                control["value"] = json!(value);
            }
        }
        "string" => {
            let mut value = control["value"].as_str().unwrap_or_default().to_string();
            changed = theme::form_row(ui, label, |ui| {
                ui.add(egui::TextEdit::singleline(&mut value).desired_width(ui.available_width()).margin(Margin::symmetric(8, 6))).changed()
            });
            if changed {
                control["value"] = json!(value);
            }
        }
        "color" => {
            let mut color = std::array::from_fn::<_, 3, _>(|i| control["value"][i].as_f64().unwrap_or_default() as f32);
            changed = theme::form_row(ui, label, |ui| ui.color_edit_button_rgb(&mut color).changed());
            if changed {
                control["value"] = json!(color);
            }
        }
        "choose" => {
            let options = control["options"].as_array().cloned().unwrap_or_default();
            theme::form_row(ui, label, |ui| {
                egui::ComboBox::from_id_salt(label)
                    .width(ui.available_width())
                    .selected_text(super::display_value(&control["value"]))
                    .show_ui(ui, |ui| {
                        for (index, option) in options.iter().enumerate() {
                            if ui.selectable_label(control["value"] == *option, super::display_value(option)).clicked() {
                                control["value"] = option.clone();
                                outgoing = Some(json!(index + 1));
                            }
                        }
                    });
            });
        }
        _ => {
            theme::form_row(ui, label, |ui| ui.label(super::display_value(&control["value"])));
        }
    }
    outgoing.or_else(|| changed.then(|| control["value"].clone()))
}

#[cfg(test)]
mod tests {
    use super::category_labels;

    /// Two folders that end alike are told apart by the first folder that differs, never headed the same
    #[test]
    fn a_story_folder_is_headed_by_its_last_two_folders() {
        let labels = category_labels(["src/ReplicatedStorage/Stories/Buttons", "Stories", "", "lib/ui/Cards", "src/ui/Cards",
            "client/Interface/Menus/Debug", "server/Interface/Menus/Debug"]);
        assert_eq!(labels["src/ReplicatedStorage/Stories/Buttons"], "Stories / Buttons");
        assert_eq!(labels["Stories"], "Stories");
        assert_eq!(labels[""], "");
        assert_eq!(labels["lib/ui/Cards"], "lib / ui / Cards");
        assert_eq!(labels["src/ui/Cards"], "src / ui / Cards");
        assert_eq!(labels["client/Interface/Menus/Debug"], "client / … / Menus / Debug");
        assert_eq!(labels["server/Interface/Menus/Debug"], "server / … / Menus / Debug");
    }
}
