//! The storybook's look: its fonts, colours, sizes and the few widgets every panel shares. A story's own pixels never
//! pass through here (the preview is the renderer's texture as `rur-native render` draws it).
//!
//! - **Type:** Builder Sans, Roblox's UI font, from the local Studio install (the story's fonts come from there too), in
//!   Regular and Bold only; without Studio the system's UI font (Segoe UI, Arial, DejaVu Sans), then egui's own. Three
//!   sizes: 12 (secondary lines), 14 (everything else), 16 (headings).
//! - **Colour:** three greys for surfaces (the preview's backdrop, the panels, fields and buttons), two for text, one
//!   accent (selection, toggles that are on, the inspector) and one red for what failed. The output panel's lines add
//!   Studio's output colours for info (blue) and warnings (orange). No borders or rules: panels and groups stand apart by
//!   their fill and the space around them.
//! - **Motion:** none (egui's animations are off).

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Response, RichText, Sense, Stroke, TextStyle, Ui, Vec2};

/// The preview's backdrop and the top bar over it
pub const CANVAS: Color32 = Color32::from_rgb(0x11, 0x12, 0x15);
/// Side panels and the status bar
pub const PANEL: Color32 = Color32::from_rgb(0x19, 0x1A, 0x1E);
/// Fields, buttons and rows under the pointer
pub const RAISED: Color32 = Color32::from_rgb(0x26, 0x28, 0x2D);
/// A raised surface under the pointer or held
pub const RAISED_HOVER: Color32 = Color32::from_rgb(0x30, 0x32, 0x38);
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xE9, 0xEC);
pub const TEXT_WEAK: Color32 = Color32::from_rgb(0x96, 0x99, 0xA3);
pub const ACCENT: Color32 = Color32::from_rgb(0x5B, 0x9B, 0xFF);
/// The accent's fill behind selected rows and toggles that are on
pub const ACCENT_FILL: Color32 = Color32::from_rgb(0x1F, 0x35, 0x5A);
/// Text and outlines on the accent's fill
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0xD6, 0xE6, 0xFF);
pub const ERROR: Color32 = Color32::from_rgb(0xF2, 0x63, 0x66);
/// The red's fill behind a failure
pub const ERROR_FILL: Color32 = Color32::from_rgb(0x33, 0x1C, 0x1F);
/// The output panel's info lines and stacks (Studio's blue)
pub const INFO: Color32 = Color32::from_rgb(0x6C, 0xB6, 0xFF);
/// The output panel's warnings (Studio's orange)
pub const WARNING: Color32 = Color32::from_rgb(0xFF, 0x9A, 0x45);

pub const SMALL: f32 = 12.0;
pub const BODY: f32 = 14.0;
pub const HEADING: f32 = 16.0;
/// Rows, buttons and fields
pub const ROW: f32 = 28.0;
pub const RADIUS: u8 = 6;

/// The bold face's family
pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn bold(text: impl Into<String>) -> RichText {
    RichText::new(text).family(bold_family())
}

pub fn weak(text: impl Into<String>) -> RichText {
    RichText::new(text).color(TEXT_WEAK)
}

/// Fonts and style, once per window
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.style_mut(style);
}

/// The UI font's two faces: Builder Sans from the Studio install, else the system's UI font, else egui's
fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let read = |path: std::path::PathBuf| std::fs::read(path).ok();
    let content = crate::engine::text::fonts::discover_content_root().map(std::path::PathBuf::from);
    let mut candidates: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    if let Some(content) = content {
        candidates.push((content.join("fonts/BuilderSans-Regular.otf"), content.join("fonts/BuilderSans-Bold.otf")));
    }
    if cfg!(windows) {
        let windows = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        candidates.push((windows.join("Fonts/segoeui.ttf"), windows.join("Fonts/segoeuib.ttf")));
    } else if cfg!(target_os = "macos") {
        let fonts = std::path::Path::new("/System/Library/Fonts/Supplemental");
        candidates.push((fonts.join("Arial.ttf"), fonts.join("Arial Bold.ttf")));
    } else {
        let fonts = std::path::Path::new("/usr/share/fonts/truetype/dejavu");
        candidates.push((fonts.join("DejaVuSans.ttf"), fonts.join("DejaVuSans-Bold.ttf")));
    }
    let faces = candidates.into_iter().find_map(|(regular, bold)| Some((read(regular)?, read(bold)?)));
    let mut bold = fallbacks.clone();
    if let Some((regular, heavy)) = faces {
        fonts.font_data.insert("ui-regular".into(), Arc::new(egui::FontData::from_owned(regular)));
        fonts.font_data.insert("ui-bold".into(), Arc::new(egui::FontData::from_owned(heavy)));
        let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
        proportional.insert(0, "ui-regular".into());
        bold.insert(0, "ui-bold".into());
    }
    fonts.families.insert(bold_family(), bold);
    fonts
}

fn style(style: &mut egui::Style) {
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(SMALL)),
        (TextStyle::Body, FontId::proportional(BODY)),
        (TextStyle::Button, FontId::proportional(BODY)),
        (TextStyle::Heading, FontId::new(HEADING, bold_family())),
        (TextStyle::Monospace, FontId::monospace(SMALL)),
    ]
    .into();
    style.animation_time = 0.0;
    let spacing = &mut style.spacing;
    spacing.item_spacing = Vec2::new(8.0, 6.0);
    spacing.button_padding = Vec2::new(10.0, 5.0);
    spacing.interact_size = Vec2::new(40.0, ROW);
    spacing.menu_margin = Margin::same(6);
    spacing.window_margin = Margin::same(10);
    spacing.combo_width = 160.0;
    spacing.icon_width = 16.0;
    spacing.icon_width_inner = 10.0;
    spacing.icon_spacing = 8.0;
    spacing.slider_rail_height = 6.0;
    // (a thin scroll handle in the text's grey that stays in sight while there is more to scroll to, without a track)
    spacing.scroll = egui::style::ScrollStyle {
        foreground_color: true,
        dormant_handle_opacity: 0.3,
        active_handle_opacity: 0.5,
        interact_handle_opacity: 0.7,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        ..egui::style::ScrollStyle::thin()
    };
    let visuals = &mut style.visuals;
    *visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    // (popups take the panels' fill, lifted by their shadow, so the fields in them show)
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::NONE;
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(RADIUS);
    visuals.extreme_bg_color = CANVAS;
    visuals.faint_bg_color = PANEL;
    visuals.text_edit_bg_color = Some(RAISED);
    visuals.code_bg_color = RAISED;
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = TEXT;
    visuals.error_fg_color = ERROR;
    visuals.override_text_color = None;
    visuals.indent_has_left_vline = false;
    visuals.collapsing_header_frame = false;
    visuals.slider_trailing_fill = true;
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    visuals.selection.bg_fill = ACCENT_FILL;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_TEXT);
    visuals.text_cursor.stroke = Stroke::new(2.0_f32, ACCENT);
    let radius = CornerRadius::same(RADIUS);
    let widgets = &mut visuals.widgets;
    for (state, fill) in [
        (&mut widgets.noninteractive, PANEL),
        (&mut widgets.inactive, RAISED),
        (&mut widgets.hovered, RAISED_HOVER),
        (&mut widgets.active, RAISED_HOVER),
        (&mut widgets.open, RAISED),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::NONE;
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    widgets.inactive.fg_stroke = Stroke::new(1.5_f32, TEXT);
    widgets.hovered.fg_stroke = Stroke::new(1.5_f32, TEXT);
    widgets.active.fg_stroke = Stroke::new(1.5_f32, TEXT);
    widgets.open.fg_stroke = Stroke::new(1.5_f32, TEXT);
    visuals.window_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(120) };
    visuals.popup_shadow = visuals.window_shadow;
}

/// A panel's frame: its fill and the space inside it
pub fn panel_frame(fill: Color32, margin: Margin) -> egui::Frame {
    egui::Frame::new().fill(fill).inner_margin(margin)
}

/// A heading over a panel's section, with room above it unless it is the first
pub fn section(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).heading());
    ui.add_space(2.0);
}

/// A button that stays down while `on` (a toggle), in the accent while it is
pub fn toggle(ui: &mut Ui, on: bool, text: impl Into<String>) -> Response {
    let text = text.into();
    let button = if on {
        egui::Button::new(RichText::new(text).color(ACCENT_TEXT)).fill(ACCENT_FILL)
    } else {
        egui::Button::new(text)
    };
    ui.add(button)
}

/// A row of buttons of which one is chosen: `options` as (value, label); true when the choice changed
pub fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], width: f32) -> bool {
    let mut changed = false;
    let count = options.len().max(1) as f32;
    let gap = 2.0;
    let (rect, area) = ui.allocate_exact_size(Vec2::new(width, ROW), Sense::hover());
    ui.painter().rect_filled(rect, RADIUS, CANVAS);
    let inner = rect.shrink(gap);
    let segment = (inner.width() - gap * (count - 1.0)) / count;
    for (index, (option, label)) in options.iter().enumerate() {
        let min = inner.min + Vec2::new(index as f32 * (segment + gap), 0.0);
        let cell = egui::Rect::from_min_size(min, Vec2::new(segment, inner.height()));
        // (keyed on this control's own place: rows of a form share their `ui.id()`, and two controls' segments would clash)
        let response = ui.interact(cell, area.id.with(("segment", index)), Sense::click());
        let chosen = *value == *option;
        if chosen || response.hovered() {
            ui.painter().rect_filled(cell, RADIUS - 2, if chosen { RAISED_HOVER } else { RAISED });
        }
        let text = if chosen { bold(*label) } else { RichText::new(*label).color(TEXT_WEAK) };
        let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), cell.width() - 8.0, TextStyle::Body);
        let position = cell.center() - galley.size() / 2.0;
        ui.painter().galley(position, galley, TEXT);
        if response.clicked() && !chosen {
            *value = option.clone();
            changed = true;
        }
    }
    changed
}

/// A list row: its text on one line, cut with an ellipsis, `indent` in from the left; filled under the pointer, in the
/// accent's fill when selected
pub fn list_row(ui: &mut Ui, selected: bool, text: RichText, indent: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    if selected || response.hovered() {
        ui.painter().rect_filled(rect, RADIUS, if selected { ACCENT_FILL } else { RAISED });
    }
    let text = if selected { text.color(ACCENT_TEXT) } else { text };
    let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.width() - indent - 8.0, TextStyle::Body);
    let position = egui::pos2(rect.left() + indent, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(position, galley, TEXT);
    response
}

/// A labelled row of a form: the label in the left part, `add` in the rest of the width
pub fn form_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let label_width = (ui.available_width() * 0.42).clamp(72.0, 160.0);
    form_row_at(ui, label, label_width, add)
}

/// [`form_row`] with the label's width given
pub fn form_row_at<R>(ui: &mut Ui, label: &str, label_width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.set_min_height(ROW);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(label_width, ROW), Sense::hover());
        let galley = egui::WidgetText::from(weak(label)).into_galley(ui, Some(egui::TextWrapMode::Truncate), label_width - 4.0, TextStyle::Body);
        let truncated = galley.elided;
        ui.painter().galley(egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, TEXT_WEAK);
        if truncated {
            response.on_hover_text(label);
        }
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), ROW),
            egui::Layout::left_to_right(egui::Align::Center),
            add,
        )
        .inner
    })
    .inner
}

/// An on/off switch (a boolean control): the accent's track while on
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(34.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let track = if *on { ACCENT } else if response.hovered() { RAISED_HOVER.gamma_multiply(1.4) } else { RAISED_HOVER };
    ui.painter().rect_filled(rect, rect.height() / 2.0, track);
    let x = if *on { rect.right() - rect.height() / 2.0 } else { rect.left() + rect.height() / 2.0 };
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), rect.height() / 2.0 - 3.0, if *on { Color32::WHITE } else { TEXT_WEAK });
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, ""));
    response
}

/// A fade over the bottom of a scrolled area while more of it lies below: its content goes on, it isn't cut off
pub fn fade_overflow<R>(ui: &Ui, output: &egui::scroll_area::ScrollAreaOutput<R>) {
    let rect = output.inner_rect;
    let below = output.content_size.y - output.state.offset.y - rect.height();
    if below <= 1.0 || rect.height() <= 0.0 {
        return;
    }
    let height = 40.0_f32.min(rect.height() / 3.0);
    let top = rect.bottom() - height;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(egui::pos2(rect.left(), top), Color32::TRANSPARENT);
    mesh.colored_vertex(egui::pos2(rect.right(), top), Color32::TRANSPARENT);
    mesh.colored_vertex(rect.left_bottom(), PANEL);
    mesh.colored_vertex(rect.right_bottom(), PANEL);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(mesh);
}
