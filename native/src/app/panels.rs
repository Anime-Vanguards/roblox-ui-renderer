//! The storybook's panels: the top bar (the device on the left, the pane strip on the right), the story list (left), the
//! controls, inspector and profiler (right), the output panel and MicroProfiler (bottom), the status bar and the preview
//! itself. Their look is theme.rs's, their icons icons.rs's; which are open is panes.rs's.

use std::path::{Path, PathBuf};

use egui::{Layout, Margin, RichText, Vec2};
use serde_json::{Value, json};

use super::{NativeApp, icons::Icon, panes::{self, Edge, Pane, Place}, theme};
use crate::catalog::{CatalogRow, LOOSE_GROUP};

impl NativeApp {
    /// Everything drawn around the preview: the top bar, the status bar and every pane. A mode that shows the story alone
    /// skips this one call and nothing else of the storybook is drawn.
    pub(super) fn chrome(&mut self, ctx: &egui::Context) {
        self.top_bar(ctx);
        self.status_bar(ctx);
        self.catalog_panel(ctx);
        self.side_panel(ctx);
        self.output_panel(ctx);
        self.micro_panel(ctx);
        if self.icon_sheet {
            icon_sheet(ctx);
        }
    }

    /// The keys that work from anywhere, taken before the story sees them: each pane's (panes.rs), Ctrl+R to reload, and
    /// Ctrl+P to pause the profiler while it (or the MicroProfiler) is open
    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        for pane in Pane::ALL {
            if pane.shortcuts().iter().any(|shortcut| ctx.input_mut(|input| input.consume_shortcut(shortcut))) {
                self.toggle_pane(pane);
            }
        }
        if self.options.story.is_some() && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::R)) {
            self.reopen();
        }
        if (self.layout.profiler || self.layout.micro_profiler) && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::P)) {
            self.profile_paused = !self.profile_paused;
            if let Some(profiler) = &mut self.profiler {
                profiler.set_paused(self.profile_paused);
            }
        }
    }

    /// The top bar across the window: how the story runs on the left; reload, the pane strip and More on the right
    pub(super) fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar")
            .frame(theme::panel_frame(theme::PANEL, Margin::symmetric(10, 8)))
            .show(ctx, |ui| {
                // The view's settings on the left, the actions on the right; one wrapped row when the two don't fit
                // (their widths from the last frame)
                let full = ui.available_rect_before_wrap();
                let [left, right] = self.bar_widths;
                let widths = if full.width() >= left + right + 24.0 {
                    let row = |rect: egui::Rect| egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(egui::Align::Center));
                    let left = ui.scope_builder(row(full), |ui| self.view_settings(ui)).response.rect.width();
                    let at = egui::Rect::from_min_max(egui::pos2(full.right() - right, full.top()), full.right_bottom());
                    let right = ui.scope_builder(row(at), |ui| self.actions(ui)).response.rect.width();
                    [left, right]
                } else {
                    ui.horizontal_wrapped(|ui| {
                        let left = ui.scope(|ui| self.view_settings(ui)).response.rect.width();
                        let right = ui.scope(|ui| self.actions(ui)).response.rect.width();
                        [left, right]
                    })
                    .inner
                };
                // A part that grew or shrank (a toggle shown, the Paused button) is placed by its new width before the
                // frame is shown, so the right part stays against the window's edge
                if widths.iter().zip(self.bar_widths).any(|(new, old)| (new - old).abs() > 0.5) {
                    ctx.request_discard("the top bar's parts changed width");
                }
                self.bar_widths = widths;
            });
    }

    /// The top bar's left part: Edit or Play, and the device
    fn view_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let mut play = self.options.device.play;
            let modes = [(false, Some(Icon::Edit), "Edit"), (true, Some(Icon::Play), "Play")];
            if theme::segmented_icons(ui, &mut play, &modes, 164.0) {
                self.options.device.play = play;
                self.reopen();
            }
            self.device_control(ui);
        });
    }

    /// The top bar's right part: Resume while paused, Reload, the pane strip and More
    fn actions(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if self.paused {
                let resume = theme::tip(theme::accent_label_button(ui, Icon::Play, "Paused"), "Resume", None, "The story is paused: click to run it again");
                if resume.clicked() {
                    self.set_paused(false);
                }
                ui.add_space(6.0);
            }
            let reload = ui.add_enabled_ui(self.options.story.is_some(), |ui| theme::icon_button(ui, Icon::Reload, "Reload", false)).inner;
            if theme::tip(reload, "Reload", Some(&ctx.format_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::R))), "Open the story again, its controls as they are").clicked() {
                self.reopen();
            }
            ui.add_space(12.0);
            // The MicroProfiler's toggle shows while the profiler or it is open (Ctrl+F6 works always), on the profiler's left:
            // the strip is held to the window's right edge, so the toggle just clicked stays under the pointer
            let strip = [Pane::Stories, Pane::Controls, Pane::Inspector, Pane::Output, Pane::MicroProfiler, Pane::Profiler];
            for pane in strip {
                if pane == Pane::MicroProfiler && !(self.layout.profiler || self.layout.micro_profiler) {
                    continue;
                }
                let applies = pane != Pane::Controls || self.story_controls;
                let open = self.layout.is_open(pane);
                let button = ui.add_enabled_ui(applies, |ui| theme::icon_button(ui, pane.icon(), pane.name(), open)).inner;
                let about = if applies { pane.about() } else { "This story has no controls" };
                if theme::tip(button, pane.name(), Some(&pane.shortcut_text(&ctx)), about).clicked() {
                    self.toggle_pane(pane);
                }
            }
            ui.add_space(12.0);
            self.more_menu(ui);
        });
    }

    /// More: the rarer options. Fit and pausing the story under Preview (where a preview option of its own, such as Play's
    /// backdrop, belongs), then saving the preview as a PNG and the profiler's trace.
    fn more_menu(&mut self, ui: &mut egui::Ui) {
        let id = egui::Id::new("more-menu");
        let open = egui::Popup::is_id_open(ui.ctx(), id);
        let button = theme::tip(theme::icon_button(ui, Icon::More, "More", open), "More", None, "Fit, pause, and saving the preview or the profiler's trace");
        let has_texture = self.texture.is_some();
        let has_trace = self.profiler.as_ref().is_some_and(|profiler| !profiler.is_empty());
        let mut action = None;
        egui::Popup::from_toggle_button_response(&button)
            .id(id)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(theme::popover_gap(ui.ctx(), id))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(264.0)
            .show(|ui| {
                ui.set_min_width(264.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                theme::menu_heading(ui, "Preview");
                if theme::menu_row(ui, Some(Icon::Fit), "Fit to the window", None, self.layout.fit).clicked() {
                    action = Some("fit");
                }
                let (icon, label) = if self.paused { (Icon::Play, "Resume the story") } else { (Icon::Pause, "Pause the story") };
                if ui.add_enabled_ui(self.options.story.is_some(), |ui| theme::menu_row(ui, Some(icon), label, None, false)).inner.clicked() {
                    action = Some("pause");
                }
                ui.add_space(4.0);
                theme::menu_heading(ui, "Save");
                let png = ui.add_enabled_ui(has_texture, |ui| theme::menu_row(ui, Some(Icon::Image), "Preview as PNG", Some("render.png"), false)).inner;
                if png.on_hover_text(format!("The preview's pixels, as r-interface render draws them, to {}", self.options.out.join("render.png").display())).clicked() {
                    action = Some("png");
                }
                let trace = ui.add_enabled_ui(has_trace, |ui| theme::menu_row(ui, Some(Icon::Download), "Profiler trace", None, false)).inner;
                let trace = trace.on_disabled_hover_text("Open the profiler to record one (Ctrl+5)").on_hover_text(format!("The profiler's frames to a new trace file in {}", self.options.out.display()));
                if trace.clicked() {
                    action = Some("trace");
                }
                if action.is_some() {
                    ui.close();
                }
            });
        match action {
            Some("fit") => self.layout.fit = !self.layout.fit,
            Some("pause") => self.set_paused(!self.paused),
            Some("png") => self.export_png(),
            Some("trace") => self.export_trace(),
            _ => {}
        }
    }

    /// Pauses or resumes the story (a paused story draws no frames; time resumes from where it stopped)
    pub(super) fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.last_request = std::time::Instant::now();
    }

    /// The story list, sliding in from the left: search, places, the stories by folder, and a field to open any story
    /// file (the folder icon)
    pub(super) fn catalog_panel(&mut self, ctx: &egui::Context) {
        let mut selected = None;
        let mut width = self.layout.stories_width;
        let range = 180.0..=(ctx.content_rect().width() * 0.3).max(180.0);
        let place = Place { edge: Edge::Left, id: "stories", range, margin: Margin::symmetric(12, 12) };
        panes::pane(ctx, place, self.layout.stories, &mut width, |ui| {
            selected = self.catalog_contents(ui);
        });
        self.layout.stories_width = width;
        if let Some(path) = selected {
            self.open_story(path);
        }
    }

    /// The story list's contents; the story picked, if one was
    fn catalog_contents(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        let mut selected = None;
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW);
            ui.label(theme::bold("Stories").size(theme::HEADING));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let open = theme::tip(theme::icon_button(ui, Icon::Folder, "Open a story file", self.open_file), "Open a story file", None, "By its path, from anywhere");
                if open.clicked() {
                    self.open_file = !self.open_file;
                    self.open_file_focus = self.open_file;
                }
                if theme::tip(theme::icon_button(ui, Icon::Reload, "Look for stories again", false), "Look for stories again", None, "").clicked() {
                    self.catalog = super::load_catalog(&self.options);
                    self.catalog_view.reload();
                }
            });
        });
        ui.add_space(4.0);
        // (the field to open a story file by its path, while the folder icon is on; Enter opens, Escape puts it away)
        let shown = theme::ease(ui, ui.id().with("open-file"), self.open_file, theme::MOVE);
        if shown > 0.0 {
            ui.scope(|ui| {
                ui.multiply_opacity(shown);
                ui.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.open_path)
                            .hint_text("Path to a .story.luau file")
                            // (the text's width: the field adds its margin, 16, and the button its 60 and a gap)
                            .desired_width((ui.available_width() - 60.0 - 8.0 - 16.0).max(40.0))
                            .margin(Margin::symmetric(8, 6)),
                    );
                    if std::mem::take(&mut self.open_file_focus) {
                        field.request_focus();
                    }
                    let open = ui.add_sized([60.0, theme::ROW], egui::Button::new("Open"));
                    let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if field.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                        self.open_file = false;
                    }
                    if (open.clicked() || entered) && !self.open_path.trim().is_empty() {
                        let typed = PathBuf::from(self.open_path.trim());
                        selected = Some(crate::paths::open_path(&self.options.repo, &self.options.project, &typed));
                        self.open_file = false;
                    }
                });
                ui.add_space(6.0);
            });
        }
        let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY).margin(Margin { left: 30, right: 8, top: 6, bottom: 6 }));
        // (a magnifier in the field's left margin)
        let at = egui::Rect::from_min_size(egui::pos2(search.rect.left() + 9.0, search.rect.center().y - 7.0), Vec2::splat(14.0));
        let lit = if search.has_focus() { theme::TEXT } else { theme::TEXT_WEAK };
        super::icons::paint(ui.painter(), at, Icon::Search, lit, theme::RAISED);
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
        } else if self.catalog.grouping {
            ui.label(theme::weak("Sorting the stories into storybooks"));
        }
        for problem in self.catalog.groups.iter().flat_map(|groups| &groups.problems) {
            ui.add(egui::Label::new(theme::weak(problem)).wrap());
        }
        for note in &self.options.notes {
            let note = note.strip_prefix("r-interface: ").unwrap_or(note);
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
        // (the story just opened is shown: its storybook's group opens)
        if self.reveal_story > 0
            && let Some(entry) = self.catalog.entries.iter().position(|entry| Some(&entry.file) == self.options.story.as_ref())
        {
            self.catalog_view.reveal(self.catalog.groups.as_ref(), entry);
        }
        let refiltered = self.catalog_view.update(&self.catalog.entries, self.catalog.groups.as_ref(), self.catalog.revision, &self.search, &self.place);
        if self.category_labels.as_ref().is_none_or(|(revision, _)| *revision != self.catalog.revision) {
            let labels = category_labels(self.catalog.entries.iter().map(|entry| entry.category.as_str()));
            self.category_labels = Some((self.catalog.revision, labels));
        }
        let count = self.catalog_view.story_count;
        if count == 0 && !self.catalog.loading && self.catalog.error.is_none() && self.catalog.entries.is_empty() {
            ui.add(
                egui::Label::new(format!(
                    "No *.story.luau or *.story.lua files in {}. Start r-interface in your project's folder, or name it: r-interface <project folder>",
                    self.options.project.display()
                ))
                .wrap(),
            );
        } else if !self.catalog.loading {
            ui.label(theme::weak(if count == 1 { "1 story".to_string() } else { format!("{count} stories") }).size(theme::SMALL));
        }
        ui.add_space(4.0);
        let row_height = theme::ROW;
        // The open story's row (found again only when the rows or the story change)
        let current = self.options.story.as_ref();
        if refiltered || self.open_row.as_ref().is_none_or(|(story, _)| story.as_ref() != current) {
            let row = self.catalog_view.rows.iter().position(|row| match row {
                CatalogRow::Story(index) => Some(&self.catalog.entries[*index].file) == current,
                _ => false,
            });
            self.open_row = Some((current.cloned(), row));
        }
        let open_row = self.open_row.as_ref().and_then(|(_, row)| *row);
        // (rows touch: show_rows steps by the row height and this spacing, and the rows are drawn without any)
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical().id_salt("catalog-scroll").auto_shrink([false, false]);
        // The story just opened is brought into view when it lies outside the rows the list showed (over a few frames:
        // an offset is held to the content's height as the last frame measured it)
        if self.reveal_story > 0 {
            if let Some(row) = open_row {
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
        let list_id = ui.id().with("open-story");
        // (by storybook, a group's folders and stories sit under its heading)
        let inset = if self.catalog_view.groups.is_empty() { 0.0 } else { 14.0 };
        let mut toggled = None;
        let list = area.show_rows(ui, row_height, self.catalog_view.rows.len(), |ui, visible| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // The open story's fill slides to the row of the story just opened (it jumps when the list was filtered
            // again, or the rows are far apart)
            if let Some(row) = open_row {
                let last_id = list_id.with("last");
                let previous = ui.ctx().data(|data| data.get_temp::<f32>(last_id));
                let far = previous.is_none_or(|previous| (previous - row as f32).abs() > 12.0);
                let at = theme::glide(ui.ctx(), list_id, row as f32, refiltered || far);
                ui.ctx().data_mut(|data| data.insert_temp(last_id, row as f32));
                let top = ui.max_rect().top() + (at - visible.start as f32) * row_height;
                let rect = egui::Rect::from_min_size(egui::pos2(ui.max_rect().left(), top), Vec2::new(ui.available_width(), row_height));
                ui.painter().rect_filled(rect, theme::RADIUS, theme::ACCENT_FILL);
            }
            for row in &self.catalog_view.rows[visible] {
                match *row {
                    CatalogRow::Group(at) => {
                        let group = &self.catalog_view.groups[at];
                        let storybook = group.storybook.and_then(|storybook| self.catalog.groups.as_ref()?.storybooks.get(storybook));
                        ui.push_id(("storybook", &group.key), |ui| {
                            if group_row(ui, group, storybook, row_height).clicked() {
                                toggled = Some(at);
                            }
                        });
                    }
                    CatalogRow::Category(index) => {
                        let category = &self.catalog.entries[index].category;
                        let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_height), egui::Sense::hover());
                        let label = self.category_labels.as_ref().and_then(|(_, labels)| labels.get(category)).unwrap_or(category);
                        let galley = egui::WidgetText::from(theme::weak(label).size(theme::SMALL))
                            .into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.width() - 8.0 - inset, egui::TextStyle::Small);
                        // (set low in its row, nearer the stories it heads)
                        ui.painter().galley(egui::pos2(rect.left() + 8.0 + inset, rect.bottom() - galley.size().y - 4.0), galley, theme::TEXT_WEAK);
                        response.on_hover_text(category);
                    }
                    CatalogRow::Story(index) => {
                        let entry = &self.catalog.entries[index];
                        let current = self.options.story.as_ref() == Some(&entry.file);
                        let text = if current { theme::bold(&entry.name) } else { RichText::new(&entry.name) };
                        ui.push_id(&entry.file, |ui| {
                            if theme::list_row(ui, current, text, 16.0 + inset, row_height).on_hover_text(&entry.key).clicked() {
                                selected = Some(entry.file.clone());
                            }
                        });
                    }
                }
            }
        });
        self.list_view = (list.state.offset.y, list.inner_rect.height());
        theme::fade_overflow(ui, &list);
        if let Some(group) = toggled {
            self.catalog_view.toggle(group);
            ui.ctx().request_repaint();
        }
        selected
    }

    /// The right panel, sliding in from the right while it has something to show: the inspector (while on), the story's
    /// controls (while open and the story has some), the profiler (while open) and asset diagnostics
    pub(super) fn side_panel(&mut self, ctx: &egui::Context) {
        let controls = self.layout.controls && self.story_controls;
        let sections = [self.inspector.on, controls, self.layout.profiler];
        let open = sections.contains(&true);
        if open {
            self.side_sections = sections;
        }
        // Each section fades in as it opens and out as it closes; while the whole panel slides shut it shows what it showed
        // last, fading out
        let fade = [("inspector", sections[0]), ("controls", sections[1]), ("profiler", sections[2])]
            .map(|(key, on)| ctx.animate_bool_with_time_and_easing(egui::Id::new("side-section").with(key), on, theme::MOVE, egui::emath::easing::cubic_out));
        let shown: [bool; 3] = std::array::from_fn(|i| self.side_sections[i] || (open && fade[i] > 0.0));
        let mut width = self.layout.side_width;
        let range = 260.0..=(ctx.content_rect().width() * 0.35).max(260.0);
        let mut events = Vec::new();
        let place = Place { edge: Edge::Right, id: "side", range, margin: Margin::symmetric(14, 12) };
        panes::pane(ctx, place, open, &mut width, |ui| {
            let panel = egui::ScrollArea::vertical()
                .id_salt("controls-scroll")
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    let mut first = true;
                    let mut gap = |ui: &mut egui::Ui| {
                        if !std::mem::take(&mut first) {
                            ui.add_space(24.0);
                        }
                    };
                    if shown[0] {
                        gap(ui);
                        section_fade(ui, fade[0], |ui| super::inspector::section(ui, &mut self.inspector));
                    }
                    if shown[1] {
                        gap(ui);
                        section_fade(ui, fade[1], |ui| {
                            theme::section(ui, "Controls");
                            if self.controls.is_empty() {
                                ui.label(theme::weak(if self.loading { "Loading the story" } else { "This story has no controls." }));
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
                        });
                    }
                    if shown[2] {
                        gap(ui);
                        section_fade(ui, fade[2], |ui| {
                            theme::section(ui, "Profiler");
                            let _scope = crate::microprofile::scope("Profiler UI");
                            // (while the pane slides shut the profiler is already gone: its place stays empty)
                            if let Some(profiler) = &mut self.profiler {
                                profiler.show(ui);
                                // (its own Pause button pauses profiling as Ctrl+P does)
                                self.profile_paused = profiler.is_paused();
                            }
                        });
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
        });
        self.layout.side_width = width;
        self.add_events(events);
    }

    /// The output panel across the bottom, under the preview (output.rs); nothing at all while it is closed
    pub(super) fn output_panel(&mut self, ctx: &egui::Context) {
        let mut height = self.layout.output_height;
        let range = 120.0..=(ctx.content_rect().height() * 0.6).max(120.0);
        let place = Place { edge: Edge::Bottom, id: "output", range, margin: Margin::symmetric(12, 10) };
        panes::pane(ctx, place, self.output.open, &mut height, |ui| {
            let _scope = crate::microprofile::scope("Output UI");
            self.output.show(ui);
        });
        self.layout.output_height = height;
    }

    /// Roblox's MicroProfiler across the bottom (Ctrl+F6); it records only while open
    fn micro_panel(&mut self, ctx: &egui::Context) {
        let mut height = self.layout.micro_height;
        let range = 200.0..=(ctx.content_rect().height() * 0.7).max(200.0);
        let paused = self.profile_paused;
        let place = Place { edge: Edge::Bottom, id: "microprofiler", range, margin: Margin::same(0) };
        panes::pane(ctx, place, self.layout.micro_profiler, &mut height, |ui| {
            let _scope = crate::microprofile::scope("MicroProfiler UI");
            self.micro.show(ui, paused);
        });
        self.layout.micro_height = height;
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
                    if self.preparer.backdrop_pending {
                        ui.label(theme::weak("Drawing the sky"));
                    }
                    if let Some(error) = &self.preparer.backdrop_error {
                        ui.add(egui::Label::new(RichText::new("The sky could not be drawn").color(theme::ERROR)).truncate()).on_hover_text(error);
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

    /// The preview: the story's pixels as `r-interface render` draws them, the viewport's resize handles, and the input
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
                    let response = if self.layout.fit {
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
                        // (the caret, looked for among the scene's nodes once per scene revision, not every frame)
                        let revision = self.scene.revision;
                        if self.caret.as_ref().is_none_or(|(at, _)| *at != revision) {
                            self.caret = Some((revision, self.scene.ordered_nodes().find_map(|node| node.get("caret")).cloned()));
                        }
                        if let Some(caret) = self.caret.as_ref().and_then(|(_, caret)| caret.as_ref()) {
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

/// A section of the right panel that fades in as it appears (and out as the panel closes)
fn section_fade(ui: &mut egui::Ui, opacity: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        if opacity < 1.0 {
            ui.multiply_opacity(opacity);
        }
        add(ui);
    });
}

/// Every icon (icons.rs) by name, at 16 and 32 points, as the strip shows it off, lit and on: a test capture's `icons` step,
/// for a picture of the set
fn icon_sheet(ctx: &egui::Context) {
    egui::Area::new(egui::Id::new("icon-sheet")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
        theme::panel_frame(theme::PANEL, Margin::same(20)).corner_radius(10).show(ui, |ui| {
            ui.label(theme::bold("Icons").size(theme::HEADING));
            ui.add_space(8.0);
            egui::Grid::new("icon-sheet-grid").spacing(Vec2::new(18.0, 6.0)).show(ui, |ui| {
                for (index, icon) in Icon::ALL.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for (fill, color) in [(None, theme::TEXT_WEAK), (Some(theme::RAISED), theme::TEXT), (Some(theme::ACCENT_FILL), theme::ACCENT_TEXT)] {
                            let (rect, _) = ui.allocate_exact_size(Vec2::splat(theme::ROW), egui::Sense::hover());
                            if let Some(fill) = fill {
                                ui.painter().rect_filled(rect, theme::RADIUS, fill);
                            }
                            let bg = fill.unwrap_or(theme::PANEL);
                            super::icons::paint(ui.painter(), egui::Rect::from_center_size(rect.center(), Vec2::splat(theme::ICON)), *icon, color, bg);
                        }
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), egui::Sense::hover());
                        super::icons::paint(ui.painter(), egui::Rect::from_center_size(rect.center(), Vec2::splat(32.0)), *icon, theme::TEXT, theme::PANEL);
                        ui.label(theme::weak(format!("{icon:?}")));
                    });
                    if index % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        });
    });
}

/// A storybook's heading in the story list (or the heading of the stories without one): a chevron that turns as it opens
/// and closes, its name, and how many stories it shows; the storybook's file on hover, and why it holds none when it
/// failed to load
fn group_row(ui: &mut egui::Ui, group: &crate::catalog::GroupRow, storybook: Option<&crate::catalog::Storybook>, height: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), egui::Sense::click());
    let hover = theme::ease(ui, response.id.with("hover"), response.hovered(), theme::QUICK);
    if hover > 0.0 {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::RAISED.gamma_multiply(hover));
    }
    let open = theme::ease(ui, response.id.with("open"), group.open, theme::QUICK);
    // (the chevron points down when open, right when closed)
    let turn = -(1.0 - open) * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = turn.sin_cos();
    let center = egui::pos2(rect.left() + 12.0, rect.center().y);
    let points: Vec<egui::Pos2> = [(-3.5_f32, -1.75_f32), (0.0, 1.75), (3.5, -1.75)].iter().map(|&(x, y)| center + Vec2::new(x * cos - y * sin, x * sin + y * cos)).collect();
    ui.painter().add(egui::Shape::line(points, egui::Stroke::new(1.5, theme::TEXT_WEAK)));
    let failed = storybook.and_then(|storybook| storybook.problem.as_deref()).filter(|_| group.stories == 0);
    let count = match failed {
        Some(_) => RichText::new("failed").color(theme::ERROR).size(theme::SMALL),
        None => theme::weak(group.stories.to_string()).size(theme::SMALL),
    };
    let count = egui::WidgetText::from(count).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Small);
    let count_left = rect.right() - 8.0 - count.size().x;
    let name = storybook.map_or(LOOSE_GROUP, |storybook| storybook.name.as_str());
    let name = if storybook.is_some() { theme::bold(name) } else { RichText::new(name).color(theme::TEXT_WEAK) };
    let name = egui::WidgetText::from(name).into_galley(ui, Some(egui::TextWrapMode::Truncate), (count_left - rect.left() - 32.0).max(0.0), egui::TextStyle::Body);
    ui.painter().galley(egui::pos2(rect.left() + 24.0, rect.center().y - name.size().y / 2.0), name, theme::TEXT);
    ui.painter().galley(egui::pos2(count_left, rect.center().y - count.size().y / 2.0), count, theme::TEXT_WEAK);
    let hint = match (storybook, failed) {
        (Some(storybook), Some(problem)) => format!("{}\n{problem}", storybook.key),
        (Some(storybook), None) => storybook.key.clone(),
        (None, _) => "The stories that no storybook's storyRoots hold".to_string(),
    };
    response.on_hover_text(hint).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What the list heads each story folder with (the whole path is on hover): its last two folders, more where two
/// folders would read the same, and then the first that tells them apart, an ellipsis and the last two
fn category_labels<'a>(categories: impl IntoIterator<Item = &'a str>) -> std::collections::HashMap<String, String> {
    let all: std::collections::BTreeSet<&str> = categories.into_iter().collect();
    let parts = |category: &'a str| category.split('/').filter(|part| !part.is_empty()).collect::<Vec<&'a str>>();
    let split: Vec<(&str, Vec<&str>)> = all.iter().map(|category| (*category, parts(category))).collect();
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
