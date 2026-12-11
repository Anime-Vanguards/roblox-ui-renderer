//! The storybook's look: its fonts, colours, sizes and the few widgets every panel shares. A story's own pixels never
//! pass through here (the preview is the renderer's texture as `r-interface render` draws it).
//!
//! - **Type:** the system's UI font (Segoe UI, Arial, DejaVu Sans), else egui's own, in Regular and Bold only. Never a
//!   font from the Studio install: Roblox licenses Builder Sans for what is made for Roblox, and this window is not (a
//!   story's own text still draws in the Studio fonts). Three sizes: 12 (secondary lines), 14 (everything else), 16
//!   (headings).
//! - **Colour:** three greys for surfaces (the preview's backdrop, the panels, fields and buttons), two for text, one
//!   accent (selection, toggles that are on, the inspector) and one red for what failed. The output panel's lines add
//!   Studio's output colours for info (blue) and warnings (orange). No borders or rules: panels and groups stand apart by
//!   their fill and the space around them.
//! - **Icons:** icons.rs, drawn in the same greys and accent.
//! - **Motion:** short ease-out moves that show what changed and never hold up input: a click acts on the frame it
//!   arrives, and the motion follows. Hover and press [`QUICK`], panes, toggles and selection [`MOVE`], popovers fade and
//!   drop in over [`POP`]; nothing takes longer than [`MOVE`]. Each move asks for frames only while it runs, so an idle
//!   window stays idle.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Color32, CornerRadius, FontFamily, FontId, Id, Margin, Response, RichText, Sense, Stroke, TextStyle, Ui, Vec2};

use super::icons::{self, Icon};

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
/// An icon's size in a button or row
pub const ICON: f32 = 16.0;
/// How far a menu's row and heading set their content in from the menu's edge
pub const MENU_INSET: f32 = 8.0;

/// Hover and press (seconds)
pub const QUICK: f32 = 0.09;
/// Panes opening and closing, toggles, a chosen segment or row moving to its place
pub const MOVE: f32 = 0.16;
/// Popovers, menus and tooltips fading in (egui's own animation time)
pub const POP: f32 = 0.12;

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

/// The UI font's two faces: the system's UI font, else egui's
fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let (regular, heavy) = system_ui_font();
    let faces = std::fs::read(regular).ok().zip(std::fs::read(heavy).ok());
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

/// The system's UI font, Regular and Bold: Segoe UI on Windows, Arial on macOS, DejaVu Sans elsewhere
fn system_ui_font() -> (PathBuf, PathBuf) {
    if cfg!(windows) {
        let windows = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        (windows.join("Fonts/segoeui.ttf"), windows.join("Fonts/segoeuib.ttf"))
    } else if cfg!(target_os = "macos") {
        let fonts = Path::new("/System/Library/Fonts/Supplemental");
        (fonts.join("Arial.ttf"), fonts.join("Arial Bold.ttf"))
    } else {
        let fonts = Path::new("/usr/share/fonts/truetype/dejavu");
        (fonts.join("DejaVuSans.ttf"), fonts.join("DejaVuSans-Bold.ttf"))
    }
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
    // (egui's own motion: popups, menus and tooltips fade in, collapsing sections open, over this)
    style.animation_time = POP;
    // (a tooltip shows after the pointer rests 0.3 s, not egui's 0.5; once one shows, its neighbours' show at once)
    style.interaction.tooltip_delay = 0.3;
    style.interaction.tooltip_grace_time = 0.4;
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

/// The accent's fill under the pointer
pub const ACCENT_FILL_HOVER: Color32 = Color32::from_rgb(0x27, 0x42, 0x6E);

/// How far a state has eased towards on (1) or off (0) over `time`: quick out of the gate, settling at the end
pub fn ease(ui: &Ui, id: Id, on: bool, time: f32) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(id, on, time, egui::emath::easing::cubic_out)
}

/// A number moving to `target` over [`MOVE`], eased out from wherever it was when the target changed (`snap`: there at
/// once). It asks for frames only while it moves.
pub fn glide(ctx: &egui::Context, id: Id, target: f32, snap: bool) -> f32 {
    #[derive(Clone, Copy)]
    struct Glide {
        from: f32,
        to: f32,
        start: f64,
    }
    let at = |glide: &Glide, now: f64| {
        let t = ((now - glide.start) / MOVE as f64).clamp(0.0, 1.0) as f32;
        if t >= 1.0 { glide.to } else { glide.from + (glide.to - glide.from) * egui::emath::easing::cubic_out(t) }
    };
    let now = ctx.input(|input| input.time);
    let settled = Glide { from: target, to: target, start: f64::NEG_INFINITY };
    let value = ctx.data_mut(|data| {
        let glide = data.get_temp_mut_or_insert_with(id, || settled);
        if snap {
            *glide = settled;
        } else if glide.to != target {
            *glide = Glide { from: at(&*glide, now), to: target, start: now };
        }
        at(&*glide, now)
    });
    if value != target {
        ctx.request_repaint();
    }
    value
}

/// `top` laid over `bottom` (premultiplied colours)
pub fn over(top: Color32, bottom: Color32) -> Color32 {
    bottom.blend(top)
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

/// A square button holding an icon: lit under the pointer, pressed in while held, in the accent's fill while `on`. `name`
/// is what a screen reader calls it (its tooltip shows it too: [`tip`]).
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str, on: bool) -> Response {
    let enabled = ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(ROW), if enabled { Sense::click() } else { Sense::hover() });
    let hover = ease(ui, response.id.with("hover"), enabled && response.hovered(), QUICK);
    let press = ease(ui, response.id.with("press"), enabled && response.is_pointer_button_down_on(), QUICK);
    let lit = ease(ui, response.id.with("on"), on, MOVE);
    let off_fill = Color32::TRANSPARENT.lerp_to_gamma(RAISED, hover);
    let on_fill = ACCENT_FILL.lerp_to_gamma(ACCENT_FILL_HOVER, hover);
    let fill = off_fill.lerp_to_gamma(on_fill, lit);
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, RADIUS, fill);
    }
    let color = if enabled { TEXT_WEAK.lerp_to_gamma(TEXT, hover).lerp_to_gamma(ACCENT_TEXT, lit) } else { TEXT_WEAK.gamma_multiply(0.45) };
    // (held, the icon sinks a little)
    let size = ICON * (1.0 - 0.12 * press);
    icons::paint(ui.painter(), egui::Rect::from_center_size(rect.center(), Vec2::splat(size)), icon, color, over(fill, PANEL));
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, on, name));
    response
}

/// A button with an icon and a label, and a chevron when it opens a popover (turned over while `open`): lit under the
/// pointer
pub fn icon_label_button(ui: &mut Ui, icon: Icon, label: &str, chevron: bool, open: bool) -> Response {
    let galley = egui::WidgetText::from(label).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Button);
    let width = 8.0 + ICON + 7.0 + galley.size().x + if chevron { 6.0 + 12.0 + 6.0 } else { 10.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW), Sense::click());
    let hover = ease(ui, response.id.with("hover"), response.hovered() || open, QUICK);
    let press = ease(ui, response.id.with("press"), response.is_pointer_button_down_on(), QUICK);
    let fill = RAISED.lerp_to_gamma(RAISED_HOVER, hover);
    let painter = ui.painter();
    painter.rect_filled(rect, RADIUS, fill);
    let size = ICON * (1.0 - 0.12 * press);
    let icon_center = egui::pos2(rect.left() + 8.0 + ICON / 2.0, rect.center().y);
    icons::paint(painter, egui::Rect::from_center_size(icon_center, Vec2::splat(size)), icon, TEXT, fill);
    let x = rect.left() + 8.0 + ICON + 7.0;
    painter.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, TEXT);
    if chevron {
        // (a V that turns over while its popover is open)
        let turn = ease(ui, response.id.with("chevron"), open, MOVE);
        let center = egui::pos2(rect.right() - 12.0, rect.center().y);
        let (wing, tip) = (egui::lerp(-1.75..=1.75, turn), egui::lerp(1.75..=-1.75, turn));
        let points = vec![center + Vec2::new(-3.5, wing), center + Vec2::new(0.0, tip), center + Vec2::new(3.5, wing)];
        painter.add(egui::Shape::line(points, Stroke::new(1.6_f32, TEXT_WEAK.lerp_to_gamma(TEXT, hover))));
    }
    response
}

/// A button with an icon and a label in the accent's fill: a state to notice that a click ends (a paused story)
pub fn accent_label_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let galley = egui::WidgetText::from(bold(label)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Button);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(8.0 + ICON + 7.0 + galley.size().x + 10.0, ROW), Sense::click());
    // (it fades in as it appears)
    let shown = ease(ui, response.id.with("shown"), true, MOVE);
    let hover = ease(ui, response.id.with("hover"), response.hovered(), QUICK);
    let press = ease(ui, response.id.with("press"), response.is_pointer_button_down_on(), QUICK);
    let fill = ACCENT_FILL.lerp_to_gamma(ACCENT_FILL_HOVER, hover).gamma_multiply(shown);
    ui.painter().rect_filled(rect, RADIUS, fill);
    let color = ACCENT_TEXT.gamma_multiply(shown);
    let size = ICON * (1.0 - 0.12 * press);
    icons::paint(ui.painter(), egui::Rect::from_center_size(egui::pos2(rect.left() + 8.0 + ICON / 2.0, rect.center().y), Vec2::splat(size)), icon, color, over(fill, PANEL));
    ui.painter().galley(egui::pos2(rect.left() + 8.0 + ICON + 7.0, rect.center().y - galley.size().y / 2.0), galley, color);
    response
}

/// A tooltip with a name, its shortcut and a line about it, for an icon that has no label of its own (also shown while it
/// is disabled)
pub fn tip(response: Response, title: &str, shortcut: Option<&str>, detail: &str) -> Response {
    let add = |ui: &mut Ui| {
        ui.set_max_width(300.0);
        ui.horizontal(|ui| {
            ui.label(bold(title));
            if let Some(shortcut) = shortcut {
                ui.label(weak(shortcut));
            }
        });
        if !detail.is_empty() {
            ui.label(weak(detail));
        }
    };
    response.on_hover_ui(add).on_disabled_hover_ui(add)
}

/// The gap a popover opens at under its button: it drops the last few points into place as it fades in
pub fn popover_gap(ctx: &egui::Context, popup_id: Id) -> f32 {
    let open = egui::Popup::is_id_open(ctx, popup_id);
    let t = ctx.animate_bool_with_time_and_easing(popup_id.with("drop"), open, POP, egui::emath::easing::cubic_out);
    2.0 + 4.0 * t
}

/// A menu's row: an icon, the label, and on the right a shortcut or other detail and a check while `checked`; lit under the
/// pointer
pub fn menu_row(ui: &mut Ui, icon: Option<Icon>, label: &str, detail: Option<&str>, checked: bool) -> Response {
    let enabled = ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), if enabled { Sense::click() } else { Sense::hover() });
    let hover = ease(ui, response.id.with("hover"), enabled && response.hovered(), QUICK);
    let fill = Color32::TRANSPARENT.lerp_to_gamma(RAISED, hover);
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, RADIUS, fill);
    }
    let (text, faint) = if enabled { (TEXT, TEXT_WEAK.lerp_to_gamma(TEXT, hover)) } else { (TEXT_WEAK.gamma_multiply(0.6), TEXT_WEAK.gamma_multiply(0.45)) };
    let mut x = rect.left() + MENU_INSET;
    if let Some(icon) = icon {
        icons::paint(ui.painter(), egui::Rect::from_min_size(egui::pos2(x, rect.center().y - ICON / 2.0), Vec2::splat(ICON)), icon, faint, over(fill, PANEL));
        x += ICON + 10.0;
    }
    let mut right = rect.right() - MENU_INSET;
    if checked {
        icons::paint(ui.painter(), egui::Rect::from_min_size(egui::pos2(right - ICON, rect.center().y - ICON / 2.0), Vec2::splat(ICON)), Icon::Check, ACCENT, over(fill, PANEL));
        right -= ICON + 8.0;
    }
    if let Some(detail) = detail {
        let galley = egui::WidgetText::from(weak(detail).size(SMALL)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Small);
        right -= galley.size().x;
        ui.painter().galley(egui::pos2(right, rect.center().y - galley.size().y / 2.0), galley, TEXT_WEAK);
        right -= 12.0;
    }
    let galley = egui::WidgetText::from(RichText::new(label).color(text)).into_galley(ui, Some(egui::TextWrapMode::Truncate), (right - x).max(8.0), TextStyle::Body);
    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, text);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, checked, label));
    response
}

/// A small heading over a group of a menu's rows
pub fn menu_heading(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    let galley = egui::WidgetText::from(weak(text).size(SMALL)).into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.width() - 2.0 * MENU_INSET, TextStyle::Small);
    ui.painter().galley(egui::pos2(rect.left() + MENU_INSET, rect.bottom() - galley.size().y - 3.0), galley, TEXT_WEAK);
}

/// A row of buttons of which one is chosen: `options` as (value, label); true when the choice changed
pub fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], width: f32) -> bool {
    let options: Vec<(T, Option<Icon>, &str)> = options.iter().map(|(option, label)| (option.clone(), None, *label)).collect();
    segmented_icons(ui, value, &options, width)
}

/// [`segmented`] with an icon before each label. The chosen segment's fill slides over to a new choice.
pub fn segmented_icons<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, Option<Icon>, &str)], width: f32) -> bool {
    let mut changed = false;
    let count = options.len().max(1) as f32;
    let gap = 2.0;
    let (rect, area) = ui.allocate_exact_size(Vec2::new(width, ROW), Sense::hover());
    ui.painter().rect_filled(rect, RADIUS, CANVAS);
    let inner = rect.shrink(gap);
    let segment = (inner.width() - gap * (count - 1.0)) / count;
    let cell = |at: f32| egui::Rect::from_min_size(inner.min + Vec2::new(at * (segment + gap), 0.0), Vec2::new(segment, inner.height()));
    let chosen_index = options.iter().position(|(option, _, _)| option == value);
    let mut clicked = None;
    // (input first, so a click moves the chosen fill on the frame it arrives)
    let responses: Vec<Response> = (0..options.len())
        .map(|index| {
            // (keyed on this control's own place: rows of a form share their `ui.id()`, and two controls' segments would clash)
            let response = ui.interact(cell(index as f32), area.id.with(("segment", index)), Sense::click());
            if response.clicked() && Some(index) != chosen_index {
                clicked = Some(index);
            }
            response
        })
        .collect();
    if let Some(index) = clicked {
        *value = options[index].0.clone();
        changed = true;
    }
    let chosen_index = clicked.or(chosen_index);
    if let Some(chosen) = chosen_index {
        let at = glide(ui.ctx(), area.id.with("chosen"), chosen as f32, false);
        ui.painter().rect_filled(cell(at), RADIUS - 2, RAISED_HOVER);
    }
    for (index, ((_, icon, label), response)) in options.iter().zip(&responses).enumerate() {
        let cell = cell(index as f32);
        let chosen = chosen_index == Some(index);
        let hover = ease(ui, response.id.with("hover"), response.hovered() && !chosen, QUICK);
        if hover > 0.0 {
            ui.painter().rect_filled(cell, RADIUS - 2, RAISED.gamma_multiply(hover));
        }
        let color = if chosen { TEXT } else { TEXT_WEAK.lerp_to_gamma(TEXT, hover) };
        let text = if chosen { bold(*label) } else { RichText::new(*label) };
        let icon_width = if icon.is_some() { ICON + 6.0 } else { 0.0 };
        let galley = egui::WidgetText::from(text.color(color)).into_galley(ui, Some(egui::TextWrapMode::Truncate), cell.width() - 8.0 - icon_width, TextStyle::Body);
        let left = cell.center().x - (icon_width + galley.size().x) / 2.0;
        if let Some(icon) = icon {
            let at = egui::Rect::from_min_size(egui::pos2(left, cell.center().y - ICON / 2.0), Vec2::splat(ICON));
            icons::paint(ui.painter(), at, *icon, color, if chosen { RAISED_HOVER } else { over(RAISED.gamma_multiply(hover), CANVAS) });
        }
        ui.painter().galley(egui::pos2(left + icon_width, cell.center().y - galley.size().y / 2.0), galley, color);
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, *label));
    }
    changed
}

/// A list row: its text on one line, cut with an ellipsis, `indent` in from the left; lit under the pointer, and in the
/// accent's text when selected (the list paints the selected row's fill, which slides from row to row)
pub fn list_row(ui: &mut Ui, selected: bool, text: RichText, indent: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let hover = ease(ui, response.id.with("hover"), response.hovered() && !selected, QUICK);
    if hover > 0.0 {
        ui.painter().rect_filled(rect, RADIUS, RAISED.gamma_multiply(hover));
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
    // (the knob slides across and the track fills with the accent as it goes)
    let lit = ease(ui, response.id.with("on"), *on, MOVE);
    let hover = ease(ui, response.id.with("hover"), response.hovered(), QUICK);
    let off = RAISED_HOVER.lerp_to_gamma(RAISED_HOVER.gamma_multiply(1.4), hover);
    ui.painter().rect_filled(rect, rect.height() / 2.0, off.lerp_to_gamma(ACCENT, lit));
    let x = egui::lerp((rect.left() + rect.height() / 2.0)..=(rect.right() - rect.height() / 2.0), lit);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), rect.height() / 2.0 - 3.0, TEXT_WEAK.lerp_to_gamma(Color32::WHITE, lit));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The interface's faces are the system's UI font, never a font from the Studio install (Builder Sans is licensed
    /// for what is made for Roblox, and the storybook's own interface is not)
    #[test]
    fn interface_takes_the_system_font_never_a_studio_font() {
        let fonts = fonts();
        let (regular, heavy) = system_ui_font();
        let content = crate::engine::text::fonts::discover_content_root().map(PathBuf::from);
        for file in [&regular, &heavy] {
            assert!(content.as_ref().is_none_or(|content| !file.starts_with(content)), "{} is in the Studio install", file.display());
        }
        match (std::fs::read(&regular), std::fs::read(&heavy)) {
            (Ok(regular), Ok(heavy)) => {
                for (name, bytes) in [("ui-regular", regular), ("ui-bold", heavy)] {
                    assert!(fonts.font_data.get(name).is_some_and(|data| data.font[..] == bytes[..]), "{name} is not the system's UI font");
                }
                assert_eq!(fonts.families[&FontFamily::Proportional][0], "ui-regular");
                assert_eq!(fonts.families[&bold_family()][0], "ui-bold");
            }
            _ => assert!(!fonts.font_data.contains_key("ui-regular") && !fonts.font_data.contains_key("ui-bold"), "a face without the system's UI font"),
        }
        // (a Studio install's Builder Sans, when there is one, is none of the faces)
        if let Some(builder) = content.and_then(|content| std::fs::read(content.join("fonts/BuilderSans-Regular.otf")).ok()) {
            assert!(fonts.font_data.values().all(|data| data.font[..] != builder[..]), "the interface loads Builder Sans");
        }
    }
}
