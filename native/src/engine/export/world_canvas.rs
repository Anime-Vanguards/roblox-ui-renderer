//! A world GUI's content past its canvas (docs/render.md "World GUIs").
//!
//! A caller that draws a BillboardGui or a SurfaceGui with ClipsDescendants off marks the Frame standing for its canvas
//! with the attribute `RInterfaceWorldCanvas` (in a ScreenGui with `RInterfaceWorldGui`, at most two levels down: the
//! canvas, or the canvas in the clipping cell of an atlas). Its content is then drawn as a Roblox client draws it, and its
//! layer says how far past the canvas it draws (`reach`), wherever the cell cuts it.
//!
//! Measured in a rendered 0.747 client (both kinds, AlwaysOnTop on and off; notes/layout.md "Past a world GUI's canvas"):
//! - An object is drawn whole, however far it runs past the canvas (12,000 px, from a canvas off the screen too).
//! - An object whose own unturned rect does not lie over the canvas is not drawn: one touching its edge is not, one a
//!   pixel in is. Its strokes, its text and its turn do not count. Its children are judged by their own rects.
//! - A CanvasGroup left out so is no group: its content is drawn straight, not clipped to it. A Frame left out still clips.

use super::*;

/// The attribute of the Frame that stands for a world GUI's canvas.
const ATTRIBUTE: &[u8] = b"RInterfaceWorldCanvas";
/// An object over the canvas by less than this only touches it (an atlas places canvases by float32 fractions)
const TOUCHING: f64 = 0.01;
/// How far glyphs are taken to reach past their lines, in line heights: accents, swashes, italics
const OVERHANG: f64 = 0.25;

/// A rect as (left, top, right, bottom).
type Sides = [f64; 4];

pub(super) struct Canvas {
    id: InstanceId,
    rect: Sides,
    inside: bool,
    /// What the clipping objects between the canvas and here leave (none: everything)
    clip: Option<Sides>,
    /// What has been drawn
    drawn: Option<Sides>,
}

/// What [`Canvas::enter`] replaced.
pub(super) struct Outer {
    inside: bool,
    clip: Option<Sides>,
}

fn sides([x, y, w, h]: [f64; 4]) -> Sides {
    [x, y, x + w.max(0.0), y + h.max(0.0)]
}

fn cut(a: Sides, b: Sides) -> Sides {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

impl Canvas {
    /// The canvas marked under `root`, if one is.
    pub(super) fn of(ctx: &Ctx, root: InstanceId) -> Option<Self> {
        let marked = |id: InstanceId| matches!(ctx.state.dom.at(id).attribute(ATTRIBUTE), Some(Value::Bool(true)));
        let id = ctx.children(root).iter().find_map(|&child| {
            if marked(child) { Some(child) } else { ctx.children(child).iter().copied().find(|&inner| marked(inner)) }
        })?;
        let record = ctx.record(id)?;
        Some(Self { id, rect: sides([record.x, record.y, record.w, record.h]), inside: false, clip: None, drawn: None })
    }

    /// Whether a client leaves out an object of the canvas.
    pub(super) fn leaves_out(&self, record: &Record) -> bool {
        if !self.inside {
            return false;
        }
        let (x, y) = absolute_position(record);
        let over = cut(sides([x, y, record.w, record.h]), self.rect);
        over[2] - over[0] < TOUCHING || over[3] - over[1] < TOUCHING
    }

    /// Goes into `id`'s children, which `clip` (x, y, width, height) clips.
    pub(super) fn enter(&mut self, id: InstanceId, clip: Option<[f64; 4]>) -> Outer {
        let outer = Outer { inside: self.inside, clip: self.clip };
        if id == self.id {
            self.inside = true;
        } else if let Some(clip) = clip.filter(|_| self.inside) {
            self.clip = Some(self.clip.map_or(sides(clip), |held| cut(held, sides(clip))));
        }
        outer
    }

    pub(super) fn leave(&mut self, outer: Outer) {
        (self.inside, self.clip) = (outer.inside, outer.clip);
    }

    fn cover(&mut self, area: Sides) {
        let area = self.clip.map_or(area, |clip| cut(area, clip));
        if !(area[2] > area[0] && area[3] > area[1]) {
            return;
        }
        self.drawn = Some(match self.drawn {
            Some(drawn) => [drawn[0].min(area[0]), drawn[1].min(area[1]), drawn[2].max(area[2]), drawn[3].max(area[3])],
            None => area,
        });
    }

    /// An object drawn in the canvas: its box when it paints one, its strokes and shadows, its lines of text.
    pub(super) fn add(&mut self, ctx: &Ctx, id: InstanceId, record: &Record, matrix: &Option<Transform>, pixel_scale: f64) {
        if !self.inside {
            return;
        }
        let border = ctx.number(id, K::BorderSizePixel as NameId).unwrap_or(0.0).max(0.0) * record.scale;
        let around = decoration_reach(ctx, id, record).max(border);
        // (a clear box paints nothing: a layout's holder is often far wider than what it holds)
        let clear = ctx.number(id, K::BackgroundTransparency as NameId).unwrap_or(0.0) >= 1.0;
        let plain = ctx.is_text_object(id) || ctx.class_name(id) == "Frame";
        let boxed = !clear || !plain || decoration_reach(ctx, id, record) > 0.0;
        let text = text_area(ctx, id, record, pixel_scale);
        for area in [boxed.then(|| sides([record.x, record.y, record.w, record.h])), text].into_iter().flatten() {
            let area = [area[0] - around, area[1] - around, area[2] + around, area[3] + around];
            self.cover(match matrix {
                Some(m) => turned(m, area),
                None => area,
            });
        }
    }

    /// A Path2D drawn in the canvas.
    pub(super) fn add_path(&mut self, ctx: &Ctx, path: InstanceId, parent: &Record) {
        if !self.inside {
            return;
        }
        let frame = path2d_layout::frame_of(parent);
        let points = path2d::control_points(ctx.state, ctx.reflection, path);
        let closed = matches!(ctx.get_opt(path, ctx.n.closed), Some(Value::Bool(true)));
        let curve = path2d::Curve::new(&points, closed, &frame);
        let thickness = ctx.number(path, K::Thickness as NameId).unwrap_or(1.0);
        self.cover(sides(path_rect(parent, &curve, thickness)));
    }

    /// How far the canvas's content draws past it: left, top, right, bottom (GUI pixels, 0 where it stays inside).
    pub(super) fn reach(&self) -> [f64; 4] {
        let Some(drawn) = self.drawn else { return [0.0; 4] };
        let past = [self.rect[0] - drawn[0], self.rect[1] - drawn[1], drawn[2] - self.rect[2], drawn[3] - self.rect[3]];
        past.map(|side| if side > TOUCHING { float32(side) } else { 0.0 })
    }
}

/// The box around a turned area (`m` as a node's `matrix`: a, b, c, d, e, f).
fn turned(m: &Transform, [x0, y0, x1, y1]: Sides) -> Sides {
    let (mut least, mut most) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let at = [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
        least = [least[0].min(at[0]), least[1].min(at[1])];
        most = [most[0].max(at[0]), most[1].max(at[1])];
    }
    [least[0], least[1], most[0], most[1]]
}

/// Where an object's lines of text lie, with their glyphs' overhang; none without a glyph.
fn text_area(ctx: &Ctx, id: InstanceId, record: &Record, pixel_scale: f64) -> Option<Sides> {
    let info = super::super::text::drawn(record.text.as_ref()?)?;
    let layout = &info.layout;
    if layout.lines.iter().all(|line| line.glyphs.is_empty()) {
        return None;
    }
    let content = record.content;
    let tallest = layout.lines.iter().map(|line| line.height).fold(layout.line_height, f64::max) / pixel_scale;
    // (a billboard's TextScaled text is sized to its box by a rule of its own)
    let (width, height) = if info.world_scale.is_some() {
        (content.w, content.h)
    } else {
        (layout.lines.iter().map(|line| line.width).fold(0.0, f64::max) / pixel_scale, layout.height / pixel_scale)
    };
    let along = |align: Option<&str>, start: &str, end: &str, at: f64, room: f64, length: f64| match align {
        Some(name) if name == start => at,
        Some(name) if name == end => at + room - length,
        _ => at + (room - length) / 2.0,
    };
    let x = along(ctx.enum_name(ctx.get(id, K::TextXAlignment as NameId)), "Left", "Right", content.x, content.w, width);
    let y = along(ctx.enum_name(ctx.get(id, K::TextYAlignment as NameId)), "Top", "Bottom", content.y, content.h, height);
    let over = tallest.min(height) * OVERHANG;
    Some([x - over, y - over, x + width + over, y + height + over])
}
