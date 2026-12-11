//! The element inspector (Inspect in the top bar, off by default). Over the preview it outlines the GuiObject under the
//! pointer, the topmost one the engine's hit order gives as the last frame drew it (engine/inspect.rs), and the wheel
//! steps down to the ones below it (a transparent frame over a whole window is often the topmost); a click pins one,
//! and with one pinned the edges of the one under the pointer are measured against it, as a browser's dev tools do. The
//! right panel shows each one's name, class, path, AbsolutePosition and AbsoluteSize. While it inspects, the pointer's
//! moves, clicks and wheel don't reach the story (keys still do). Off, it asks the engine nothing and draws nothing.

use egui::{Color32, Pos2, Rect, Stroke, Vec2, pos2};
use serde_json::{Value, json};

use super::theme;

/// An object as the engine described it (engine/inspect.rs `describe`)
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Element {
    /// Its instance's serial (what pins it)
    pub id: u64,
    pub name: String,
    pub class: String,
    pub path: String,
    pub position: Option<[f64; 2]>,
    pub size: Option<[f64; 2]>,
    /// Its corners on the screen as drawn, GUI px
    pub quad: [[f64; 2]; 4],
}

impl Element {
    fn read(value: &Value) -> Option<Element> {
        let pair = |value: &Value| Some([value.get(0)?.as_f64()?, value.get(1)?.as_f64()?]);
        let quad = value["quad"].as_array()?;
        Some(Element {
            id: value["id"].as_u64()?,
            name: value["name"].as_str()?.to_string(),
            class: value["class"].as_str()?.to_string(),
            path: value["path"].as_str()?.to_string(),
            position: pair(&value["position"]),
            size: pair(&value["size"]),
            quad: [pair(&quad[0])?, pair(&quad[1])?, pair(&quad[2])?, pair(&quad[3])?],
        })
    }

    /// Its drawn bounds on the screen, GUI px
    pub fn bounds(&self) -> Rect {
        Rect::from_points(&self.quad.map(|[x, y]| pos2(x as f32, y as f32)))
    }
}

#[derive(Default)]
pub(super) struct Inspector {
    pub on: bool,
    /// The pointer over the preview, in the canvas's GUI px (None: not over it)
    pub at: Option<[f64; 2]>,
    pub hovered: Option<Element>,
    pub pinned: Option<Element>,
    /// The pinned object's instance serial
    pub pin: Option<u64>,
    /// How far below the topmost object under the pointer the hovered one is (the wheel), how many are there, and the
    /// topmost one's instance serial (another one there starts again from the top)
    pub depth: usize,
    pub count: usize,
    top: Option<u64>,
    /// The wheel's turn not yet taken as a step, in notches
    wheel: f32,
    /// What was last asked between frames (an `inspect` command is sent again only when this changes)
    asked: Option<Value>,
}

impl Inspector {
    /// What a frame or inspect command asks of the engine; None while off
    pub fn ask(&self) -> Option<Value> {
        self.on.then(|| json!({ "at": self.at, "depth": self.depth, "pinned": self.pin }))
    }

    /// An `inspect` command for a paused story, when the question changed since the last one
    pub fn command(&mut self) -> Option<Value> {
        let ask = self.ask()?;
        if self.asked.as_ref() == Some(&ask) {
            return None;
        }
        self.asked = Some(ask.clone());
        Some(json!({ "cmd": "inspect", "inspect": ask }))
    }

    /// A reply's answer (its `inspected`)
    pub fn receive(&mut self, reply: &Value) {
        let Some(answer) = reply.get("inspected") else { return };
        if !self.on {
            return;
        }
        self.hovered = Element::read(&answer["hovered"]);
        self.pinned = Element::read(&answer["pinned"]);
        self.count = answer["count"].as_u64().unwrap_or(0) as usize;
        let top = answer["top"].as_u64();
        if top != self.top {
            self.top = top;
            self.depth = 0;
        }
        if self.pin.is_some() && self.pinned.is_none() {
            // (the pinned object is gone, or no longer drawn)
            self.pin = None;
        }
    }

    pub fn set_on(&mut self, on: bool) {
        *self = Inspector { on, ..Default::default() };
    }

    /// A new story: nothing hovered or pinned
    pub fn reset(&mut self) {
        let on = self.on;
        self.set_on(on);
    }

    /// The wheel over the preview (`notches`, positive away from the user): down steps to the object below the hovered one,
    /// up to the one above
    pub fn scroll(&mut self, notches: f32) {
        self.wheel += notches;
        while self.wheel <= -1.0 {
            self.wheel += 1.0;
            self.depth = (self.depth + 1).min(self.count.saturating_sub(1));
        }
        while self.wheel >= 1.0 {
            self.wheel -= 1.0;
            self.depth = self.depth.saturating_sub(1);
        }
    }

    /// A click on the preview: pins the object under the pointer, or lets go of the pinned one when it is that one
    pub fn click(&mut self) {
        match &self.hovered {
            Some(hovered) if self.pin != Some(hovered.id) => {
                self.pin = Some(hovered.id);
                self.pinned = Some(hovered.clone());
            }
            _ => {
                self.pin = None;
                self.pinned = None;
            }
        }
        self.asked = None;
    }

    /// The outlines, labels and rulers over the preview (`rect`: the preview's rect; `canvas`: its size in GUI px)
    pub fn paint(&self, painter: &egui::Painter, rect: Rect, canvas: Vec2) {
        let to_screen = |[x, y]: [f64; 2]| rect.min + Vec2::new(x as f32, y as f32) * rect.size() / canvas;
        let outline = |element: &Element, fill: f32, width: f32| {
            let points: Vec<Pos2> = element.quad.iter().map(|&corner| to_screen(corner)).collect();
            painter.add(egui::Shape::convex_polygon(points.clone(), theme::ACCENT.gamma_multiply(fill), Stroke::NONE));
            painter.add(egui::Shape::closed_line(points, Stroke::new(width, theme::ACCENT)));
        };
        let hovered = self.hovered.as_ref().filter(|hovered| Some(hovered.id) != self.pin);
        if let Some(pinned) = &self.pinned {
            outline(pinned, 0.12, 2.0);
        }
        if let Some(hovered) = hovered {
            outline(hovered, 0.22, 1.0);
        }
        if let (Some(pinned), Some(hovered)) = (&self.pinned, hovered) {
            for ruler in rulers(pinned.bounds(), hovered.bounds()) {
                let (from, to) = (to_screen([ruler.0.x as f64, ruler.0.y as f64]), to_screen([ruler.1.x as f64, ruler.1.y as f64]));
                painter.line_segment([from, to], Stroke::new(1.0_f32, theme::ACCENT));
                let normal = (to - from).normalized().rot90();
                for end in [from, to] {
                    painter.line_segment([end - normal * 4.0, end + normal * 4.0], Stroke::new(1.0_f32, theme::ACCENT));
                }
                // (the distance beside its line, on the side away from the hovered element, so it covers neither)
                let middle = from + (to - from) / 2.0;
                let centre = to_screen([hovered.bounds().center().x as f64, hovered.bounds().center().y as f64]);
                let away = if (middle - centre).dot(normal) >= 0.0 { normal } else { -normal };
                tag(painter, middle + away * 12.0, &number(ruler.2), true);
            }
        }
        // The name and size of what is under the pointer (else the pinned one's), above its top edge, or below its bottom
        // edge when the pinned one is above it (the rulers run between them)
        if let Some(element) = hovered.or(self.pinned.as_ref()) {
            let bounds = element.bounds();
            let below = hovered.is_some() && self.pinned.as_ref().is_some_and(|pinned| pinned.bounds().center().y < bounds.center().y);
            let edge = to_screen([bounds.center().x as f64, if below { bounds.bottom() } else { bounds.top() } as f64]);
            let size = element.size.map_or(String::new(), |[w, h]| format!("  {} × {}", number(w as f32), number(h as f32)));
            tag(painter, edge + Vec2::new(0.0, if below { 14.0 } else { -14.0 }), &format!("{}{size}", element.name), false);
        }
    }
}

/// A label in a small box centred on `at`: the accent's fill for a ruler's distance, the raised grey for a name
fn tag(painter: &egui::Painter, at: Pos2, text: &str, ruler: bool) {
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(theme::SMALL), if ruler { Color32::WHITE } else { theme::TEXT });
    let size = galley.size() + Vec2::new(10.0, 4.0);
    let mut rect = Rect::from_center_size(at, size);
    // (kept inside what the painter shows)
    let clip = painter.clip_rect();
    rect = rect.translate(Vec2::new(
        (clip.left() - rect.left()).max(0.0) + (clip.right() - rect.right()).min(0.0),
        (clip.top() - rect.top()).max(0.0) + (clip.bottom() - rect.bottom()).min(0.0),
    ));
    painter.rect_filled(rect, 4.0, if ruler { theme::ACCENT } else { theme::RAISED });
    painter.galley(rect.min + Vec2::new(5.0, 2.0), galley, Color32::WHITE);
}

/// A distance or size as the inspector writes it: whole numbers plain, else to a tenth
fn number(value: f32) -> String {
    if (value - value.round()).abs() < 0.05 { format!("{}", value.round()) } else { format!("{value:.1}") }
}

/// The distances between the edges of `pinned` and `hovered` (GUI px), each as a ruler from one edge to the other: across
/// the gap between them where they are apart on an axis, else between their left (top) edges and between their right
/// (bottom) edges, as a browser's dev tools measure
pub(super) fn rulers(pinned: Rect, hovered: Rect) -> Vec<(Pos2, Pos2, f32)> {
    let mut rulers = Vec::new();
    for axis in 0..2 {
        let other = 1 - axis;
        let (a_min, a_max, b_min, b_max) = (pinned.min[axis], pinned.max[axis], hovered.min[axis], hovered.max[axis]);
        // Where the ruler runs across the other axis: the middle of the two's overlap there, else along the hovered one's
        // edge that faces the pinned one (clear of what the hovered one shows)
        let overlap = (pinned.min[other].max(hovered.min[other]), pinned.max[other].min(hovered.max[other]));
        let across = if overlap.0 <= overlap.1 {
            (overlap.0 + overlap.1) / 2.0
        } else if hovered.min[other] >= pinned.max[other] {
            hovered.min[other]
        } else {
            hovered.max[other]
        };
        let point = |along: f32| {
            let mut point = Pos2::ZERO;
            point[axis] = along;
            point[other] = across;
            point
        };
        let mut add = |from: f32, to: f32| {
            if (to - from).abs() >= 0.05 {
                rulers.push((point(from.min(to)), point(from.max(to)), (to - from).abs()));
            }
        };
        if b_min >= a_max {
            add(a_max, b_min);
        } else if b_max <= a_min {
            add(b_max, a_min);
        } else {
            add(a_min, b_min);
            add(a_max, b_max);
        }
    }
    rulers
}

/// The right panel's section while inspecting: the pinned object and the one under the pointer
pub(super) fn section(ui: &mut egui::Ui, inspector: &mut Inspector) {
    theme::section(ui, "Inspector");
    let hovered = inspector.hovered.clone().filter(|hovered| Some(hovered.id) != inspector.pin);
    if inspector.pinned.is_none() && hovered.is_none() {
        ui.label(theme::weak("Point at the preview to see an element, and scroll to reach the ones below it. Click one to pin it and measure the others against it."));
        return;
    }
    if let Some(pinned) = inspector.pinned.clone() {
        ui.horizontal(|ui| {
            ui.label(theme::weak("Pinned"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(theme::weak("Unpin")).frame(false)).clicked() {
                    inspector.pin = None;
                    inspector.pinned = None;
                }
            });
        });
        element(ui, &pinned);
    }
    if let Some(hovered) = hovered {
        ui.add_space(8.0);
        let place = if inspector.count > 1 { format!("Under the pointer, {} of {}", inspector.depth + 1, inspector.count) } else { "Under the pointer".into() };
        ui.label(theme::weak(place)).on_hover_text("Scroll to step to the objects below it");
        element(ui, &hovered);
    }
}

fn element(ui: &mut egui::Ui, element: &Element) {
    ui.horizontal(|ui| {
        ui.label(theme::bold(&element.name));
        ui.label(theme::weak(&element.class));
    });
    ui.add(egui::Label::new(theme::weak(&element.path).size(theme::SMALL)).wrap());
    let pair = |value: Option<[f64; 2]>, join: &str| value.map_or("?".into(), |[x, y]| format!("{}{join}{}", number(x as f32), number(y as f32)));
    theme::form_row(ui, "AbsolutePosition", |ui| ui.label(pair(element.position, ", ")));
    theme::form_row(ui, "AbsoluteSize", |ui| ui.label(pair(element.size, " × ")));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), Vec2::new(w, h))
    }

    /// Apart on an axis: one ruler across the gap; overlapping: the left edges' and the right edges' distances; a child
    /// inside its parent: all four
    #[test]
    fn rulers_measure_between_edges_as_dev_tools_do() {
        let distances = |a, b| rulers(a, b).into_iter().map(|ruler| ruler.2).collect::<Vec<_>>();
        // Side by side, 24 apart, the same height: one ruler of 24 at their shared middle
        let side = rulers(rect(0.0, 0.0, 100.0, 50.0), rect(124.0, 0.0, 80.0, 50.0));
        assert_eq!(side.len(), 1, "{side:?}");
        assert_eq!(side[0], (pos2(100.0, 25.0), pos2(124.0, 25.0), 24.0));
        // A child inset 10, 20, 30, 40 (left, top, right, bottom) in a 200 x 100 parent
        assert_eq!(distances(rect(0.0, 0.0, 200.0, 100.0), rect(10.0, 20.0, 160.0, 40.0)), [10.0, 30.0, 20.0, 40.0]);
        // The same rect: nothing to measure
        assert!(rulers(rect(5.0, 5.0, 10.0, 10.0), rect(5.0, 5.0, 10.0, 10.0)).is_empty());
        // Below and to the right, apart on both axes: a gap on each, each along the hovered one's edge facing the pinned one
        let apart = rulers(rect(0.0, 0.0, 10.0, 10.0), rect(30.0, 50.0, 10.0, 10.0));
        assert_eq!(apart, [(pos2(10.0, 50.0), pos2(30.0, 50.0), 20.0), (pos2(30.0, 10.0), pos2(30.0, 50.0), 40.0)]);
        // A button below another, overlapping across: the gap between them at the overlap's middle, the left and right
        // edges' distances along the hovered one's top edge
        let below = rulers(rect(0.0, 0.0, 100.0, 20.0), rect(40.0, 60.0, 80.0, 20.0));
        assert_eq!(below, [(pos2(0.0, 60.0), pos2(40.0, 60.0), 40.0), (pos2(100.0, 60.0), pos2(120.0, 60.0), 20.0), (pos2(70.0, 20.0), pos2(70.0, 60.0), 40.0)]);
    }

    #[test]
    fn an_answer_reads_and_a_click_pins_and_lets_go() {
        let mut inspector = Inspector { on: true, ..Default::default() };
        let element = json!({"id": 7, "name": "Button", "class": "TextButton", "path": "CoreGui.RInterfaceStory.StoryTarget.Button",
            "position": [10, 20], "size": [100, 40], "quad": [[10, 20], [110, 20], [110, 60], [10, 60]]});
        inspector.receive(&json!({"type": "frame", "inspected": {"hovered": element, "pinned": null}}));
        assert_eq!(inspector.hovered.as_ref().map(|e| e.bounds()), Some(rect(10.0, 20.0, 100.0, 40.0)));
        inspector.click();
        assert_eq!(inspector.pin, Some(7));
        assert_eq!(inspector.ask(), Some(json!({"at": null, "depth": 0, "pinned": 7})));
        inspector.click();
        assert_eq!(inspector.pin, None);
        // The wheel steps down the objects under the pointer, a notch at a time, and back up; another topmost object
        // starts from the top
        inspector.receive(&json!({"inspected": {"hovered": element, "count": 3, "top": 9}}));
        inspector.scroll(-0.5);
        assert_eq!(inspector.depth, 0);
        inspector.scroll(-2.5);
        assert_eq!(inspector.depth, 2, "three notches down, at most the last of 3");
        inspector.scroll(1.0);
        assert_eq!(inspector.depth, 1);
        inspector.receive(&json!({"inspected": {"hovered": element, "count": 2, "top": 4}}));
        assert_eq!(inspector.depth, 0);
        // Off: nothing is asked or kept
        inspector.set_on(false);
        assert_eq!(inspector.ask(), None);
        inspector.receive(&json!({"inspected": {"hovered": element}}));
        assert!(inspector.hovered.is_none());
    }
}
