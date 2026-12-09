//! Gamepad and keyboard UI navigation: GuiService.SelectedObject moved by the D-pad, the arrow keys and WASD,
//! ButtonSelect's selection toggle, which objects can be selected and when a selection is dropped.
//!
//! Measured in a 0.747 client (notes/interaction.md "Gamepad selection"): one-candidate sweeps for
//! what a press or push can reach, pairwise searches and maps for which candidate wins, and random scenes of 4-8 buttons
//! (the model below picks the client's button for every press and push two captures agree on). Rects are the unrotated
//! AbsolutePosition / AbsoluteSize.

use super::{Cx, hit};
use crate::engine::{InstanceId, value::Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    /// A key that moves the selection: the D-pad, the arrow keys and WASD (all measured).
    pub fn of_key(name: &str) -> Option<Dir> {
        match name {
            "DPadUp" | "Up" | "W" => Some(Dir::Up),
            "DPadDown" | "Down" | "S" => Some(Dir::Down),
            "DPadLeft" | "Left" | "A" => Some(Dir::Left),
            "DPadRight" | "Right" | "D" => Some(Dir::Right),
            _ => None,
        }
    }

    /// The side a thumbstick push at (x, y) (y up, float32 as the client reads it) is on: the axis it leans along
    /// further, a tie at an exact diagonal going Right for x > 0 and else Left above and Down below (measured: pushes at
    /// 45, 135, 225 and 315 degrees, whose float32 axes are equal, read Right, Left, Down and Right). It picks the
    /// NextSelection* override, the SelectionBehavior* of a group and the direction SelectionLost / Gained carry.
    pub fn of_stick(x: f32, y: f32) -> Dir {
        let (ax, ay) = (x.abs(), y.abs());
        if ax > ay || (ax == ay && x > 0.0) {
            if x > 0.0 { Dir::Right } else { Dir::Left }
        } else if ay > ax {
            if y > 0.0 { Dir::Up } else { Dir::Down }
        } else if y > 0.0 {
            Dir::Left
        } else {
            Dir::Down
        }
    }

    /// The GuiNavigationDirection item SelectionGained / SelectionLost carry
    pub fn item(self) -> &'static str {
        match self {
            Dir::Up => "Up",
            Dir::Down => "Down",
            Dir::Left => "Left",
            Dir::Right => "Right",
        }
    }

    fn vertical(self) -> bool {
        matches!(self, Dir::Up | Dir::Down)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    l: f64,
    t: f64,
    r: f64,
    b: f64,
    cx: f64,
    cy: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { l: x, t: y, r: x + w, b: y + h, cx: x + w / 2.0, cy: y + h / 2.0 }
    }
}

/// Whether a press toward `dir` from `a` can reach `b`. Measured with one candidate swept around a button:
/// - Up / Down: a candidate whose x range holds `a`'s centre line counts until its far edge passes `a`'s far edge
///   (Up: b.bottom <= a.bottom; at equal bottoms only one that starts below a.top); any other until its far edge
///   passes `a`'s centre line (Up: b.bottom <= a.cy).
/// - Left / Right, by the candidate's vertical place: entirely above or below `a`: its centre beyond `a`'s near edge
///   (Left: b.cx < a.left; on that edge only below `a`) and its far edge not past `a`'s centre (b.right <= a.cx);
///   holding `a`'s centre line: b.right <= a.right or b.left < a.left; overlapping it otherwise: b.right <= a.cx.
pub fn accepts(a: &Rect, b: &Rect, dir: Dir) -> bool {
    match dir {
        Dir::Up | Dir::Down => {
            let holds = b.l <= a.cx && a.cx <= b.r;
            if dir == Dir::Up {
                if holds { b.b < a.b || (b.b == a.b && b.t >= a.t) } else { b.b <= a.cy }
            } else if holds {
                b.t > a.t || (b.t == a.t && b.b <= a.b)
            } else {
                b.t >= a.cy
            }
        }
        Dir::Left | Dir::Right => {
            let overlaps = b.b > a.t && b.t < a.b;
            let holds = b.t <= a.cy && a.cy <= b.b;
            if dir == Dir::Left {
                if !overlaps {
                    (b.cx < a.l || (b.cx == a.l && b.t >= a.b)) && b.r <= a.cx
                } else if holds {
                    b.r <= a.r || b.l < a.l
                } else {
                    b.r <= a.cx
                }
            } else if !overlaps {
                (b.cx > a.r || (b.cx == a.r && b.t >= a.b)) && b.l >= a.cx
            } else if holds {
                b.l >= a.l || b.r > a.r
            } else {
                b.l >= a.cx
            }
        }
    }
}

/// How much a D-pad candidate's angle off the press (radians, [`client_angle`]) adds to its distance within 45 degrees,
/// and beyond: distance x (1 + this x angle)
pub const DPAD_ANGLE_WEIGHT: f64 = 16.0;
pub const DPAD_WIDE_ANGLE_WEIGHT: f64 = 64.0;

/// The ranking key of a reachable candidate (smaller wins), measured pairwise and on random scenes:
/// 1. In `a`'s band (its x range for Up / Down, its y range for Left / Right, open edges): the nearest by the
///    gap between the facing edges, then the nearest to `a`'s centre line, then the top / left one.
/// 2. Anything else, seen from E (Up / Down: `a`'s centre; Left / Right: the middle of `a`'s facing edge): the distance
///    from E to the candidate's centre times (1 + w x its angle off the direction), the angle in radians as the client
///    measures it ([`client_angle`]) and w [`DPAD_ANGLE_WEIGHT`] up to 45 degrees, [`DPAD_WIDE_ANGLE_WEIGHT`] beyond
///    (R100-NAV: pairs searched to 0.01 px on a 1600 x 1200 screen, every press of the random scenes).
pub fn rank(a: &Rect, b: &Rect, dir: Dir) -> (u8, f64, f64, f64) {
    let in_band = if dir.vertical() { b.r > a.l && b.l < a.r } else { b.b > a.t && b.t < a.b };
    if in_band {
        let gap = match dir {
            Dir::Up => a.t - b.b,
            Dir::Down => b.t - a.b,
            Dir::Left => a.l - b.r,
            Dir::Right => b.l - a.r,
        };
        let (first, across) = if dir.vertical() { (b.cx, b.cx - a.cx) } else { (b.cy, b.cy - a.cy) };
        return (0, gap, across.abs(), first);
    }
    let (ex, ey) = match dir {
        Dir::Up | Dir::Down => (a.cx, a.cy),
        Dir::Left => (a.l, a.cy),
        Dir::Right => (a.r, a.cy),
    };
    let (vx, vy) = (b.cx - ex, b.cy - ey);
    let (along, across) = match dir {
        Dir::Up => (-vy, vx),
        Dir::Down => (vy, vx),
        Dir::Left => (-vx, vy),
        Dir::Right => (vx, vy),
    };
    let angle = client_angle(along, across.abs()).abs();
    let weight = if angle <= std::f64::consts::FRAC_PI_4 { DPAD_ANGLE_WEIGHT } else { DPAD_WIDE_ANGLE_WEIGHT };
    (1, vx.hypot(vy) * (1.0 + weight * angle), 0.0, 0.0)
}

fn less(x: (u8, f64, f64, f64), y: (u8, f64, f64, f64)) -> bool {
    x.partial_cmp(&y) == Some(std::cmp::Ordering::Less)
}

/// The best reachable candidate from `a` toward `dir` among `candidates` (draw order).
pub fn choose(a: &Rect, dir: Dir, candidates: &[(InstanceId, Rect)]) -> Option<InstanceId> {
    let mut best: Option<((u8, f64, f64, f64), InstanceId)> = None;
    for (id, b) in candidates {
        if !accepts(a, b, dir) {
            continue;
        }
        let key = rank(a, b, dir);
        if best.is_none_or(|(held, _)| less(key, held)) {
            best = Some((key, *id));
        }
    }
    best.map(|(_, id)| id)
}

/// The angle of (x, y) (y up) as a 0.747 client measures it for the thumbstick: not atan2 but the approximation
/// π/4 + 0.1821 r³ − 0.9675 r with r = (x − |y|) / (x + |y|) (3π/4 and r = (x + |y|) / (|y| − x) for x < 0, negated below the
/// x axis). It is exact on the diagonals, 0.0000018 radians off on the axes and off by up to 0.352 degrees between
/// them (measured: the reach
/// of one candidate at 128 places around four selection shapes ends where this angle is 22.5 degrees off the push, to
/// 0.0003 degrees, where the true angle ends anywhere from 21.86 to 23.12 degrees; notes/interaction.md "Gamepad selection").
pub fn client_angle(x: f64, y: f64) -> f64 {
    let ay = y.abs();
    let (base, r) = if x >= 0.0 { (std::f64::consts::FRAC_PI_4, (x - ay) / (x + ay)) } else { (3.0 * std::f64::consts::FRAC_PI_4, (x + ay) / (ay - x)) };
    let angle = base + 0.1821 * r * r * r - 0.9675 * r;
    if y < 0.0 { -angle } else { angle }
}

/// The thumbstick's cone: a candidate's centre at most this far off the push ([`client_angle`]s, radians), seen from
/// where the push's ray leaves the selection
pub const STICK_CONE: f64 = std::f64::consts::FRAC_PI_8;
/// How much a cone candidate's angle off the push (radians) adds to its distance: distance x (1 + this x angle)
pub const STICK_ANGLE_WEIGHT: f64 = 4.0;

/// Whether the push's ray from the selection's centre stays inside the selection's own column (going up or down) or row
/// (left or right) until it reaches the screen's edge
fn strip_to_edge(a: &Rect, ux: f64, uy: f64, (w, h): (f64, f64)) -> bool {
    let row = ux != 0.0 && (if ux > 0.0 { w - a.cx } else { a.cx }) * uy.abs() <= (a.b - a.t) / 2.0 * ux.abs();
    let column = uy != 0.0 && (if uy > 0.0 { h - a.cy } else { a.cy }) * ux.abs() <= (a.r - a.l) / 2.0 * uy.abs();
    row || column
}

/// The best candidate from `a` for a Thumbstick1 push at (x, y) (y up) on a `screen` of that size, as a 0.747 client
/// picks it (notes/interaction.md "Gamepad selection", the thumbstick):
/// 1. When the push's ray from the selection's centre stays inside its column or row until the screen's edge: the
///    D-pad's pick toward the side the push leans to ([`Dir::of_stick`]) among the candidates in the selection's band
///    for that side, if any.
/// 2. Else, from the point E where the ray leaves the selection's rect: each candidate the ray from E hits scores the
///    distance from E to where it enters it; each other one whose centre lies within [`STICK_CONE`] of the push seen from E
///    ([`client_angle`]s) scores its centre's distance from E times (1 + [`STICK_ANGLE_WEIGHT`] x that angle). The lowest
///    score wins.
///
/// Ties go to the first in draw order. Fitted on 125 random scenes at 800 x 600 and the same scenes in the middle of a
/// 1600 x 1200 screen, one-candidate reach sweeps and P6c's sweeps: every push the captures agree on.
pub fn choose_stick(a: &Rect, x: f32, y: f32, candidates: &[(InstanceId, Rect)], screen: (f64, f64)) -> Option<InstanceId> {
    let (sx, sy) = (f64::from(x), f64::from(y));
    let length = sx.hypot(sy);
    if length.is_nan() || length <= 0.0 {
        return None;
    }
    // the push in screen space (y down)
    let (ux, uy) = (sx / length, -sy / length);
    if strip_to_edge(a, ux, uy, screen) {
        let side = Dir::of_stick(x, y);
        let band: Vec<(InstanceId, Rect)> = candidates.iter().filter(|(_, b)| rank(a, b, side).0 == 0).copied().collect();
        if let Some(pick) = choose(a, side, &band) {
            return Some(pick);
        }
    }
    let half = |extent: f64, u: f64| if u.abs() < 1e-12 { f64::INFINITY } else { extent / 2.0 / u.abs() };
    let leave = half(a.r - a.l, ux).min(half(a.b - a.t, uy));
    let (ex, ey) = (a.cx + leave * ux, a.cy + leave * uy);
    let push = client_angle(sx, sy);
    let mut best: Option<(f64, InstanceId)> = None;
    for (id, b) in candidates {
        // (the ray from E: a candidate the selection's own rect covers where the ray crosses it is not hit)
        let score = if let Some(at) = ray_hit(ex, ey, ux, uy, b) {
            at
        } else {
            let (vx, vy) = (b.cx - ex, b.cy - ey);
            let off = (push - client_angle(vx, -vy) + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            let off = off.abs();
            // (NaN, a centre exactly at E, is out)
            if off.is_nan() || off > STICK_CONE {
                continue;
            }
            vx.hypot(vy) * (1.0 + STICK_ANGLE_WEIGHT * off)
        };
        if best.is_none_or(|(held, _)| score < held) {
            best = Some((score, *id));
        }
    }
    best.map(|(_, id)| id)
}

/// Where the ray from (ox, oy) along (ux, uy) first meets rect `b` (slab test, from the ray's start on); None: never
fn ray_hit(ox: f64, oy: f64, ux: f64, uy: f64, b: &Rect) -> Option<f64> {
    let (mut near, mut far) = (0.0f64, f64::INFINITY);
    for (o, u, lo, hi) in [(ox, ux, b.l, b.r), (oy, uy, b.t, b.b)] {
        if u.abs() < 1e-12 {
            if o < lo || o > hi {
                return None;
            }
        } else {
            let (p, q) = ((lo - o) / u, (hi - o) / u);
            near = near.max(p.min(q));
            far = far.min(p.max(q));
        }
    }
    (near <= far).then_some(near)
}

impl Cx<'_> {
    fn rect(&self, id: InstanceId) -> Option<Rect> {
        self.record(id, |r| Rect::new(r.x, r.y, r.w, r.h))
    }

    /// The object's unturned rect as the layout last placed it
    pub fn rect_of(&self, id: InstanceId) -> Option<Rect> {
        self.rect(id)
    }

    fn screen(&self) -> (f64, f64) {
        self.engine.options.profile.device.viewport()
    }

    /// Whether a rect lies wholly off the screen (a selection that does is moved on when its check settles; one only partly off,
    /// its centre past the edge, stays: measured, U04 removal / validity)
    pub fn off_screen(&self, rect: &Rect) -> bool {
        let (w, h) = self.screen();
        rect.r < 0.0 || rect.b < 0.0 || rect.l > w || rect.t > h
    }

    /// Where a selection that can no longer be selected goes (measured, U04 removal / removal2 / validity, two 0.747 sessions
    /// each): the object nearest it by the distance between centres, whatever the direction, the ScreenGui, a SelectionGroup,
    /// NextSelection* or SelectionOrder; the first in draw order on a tie (siblings: the first made). The candidates are the
    /// navigation's ([`Cx::selectable_at`]: a hidden, unselectable, non-interactable, clipped or off-screen object is skipped),
    /// a centre under a button above it too.
    pub fn nearest(&self, from: &Rect, except: InstanceId) -> Option<InstanceId> {
        let order = self.i.draw_order(self.engine);
        let mut best: Option<(f64, InstanceId)> = None;
        for entry in order.iter() {
            // (a BillboardGui's objects are not walked to: unmeasured, as before they took input)
            if entry.culled || entry.id == except || self.i.is_world_root(&self.engine.state.borrow(), entry.root) {
                continue;
            }
            let Some(rect) = self.selectable_at(entry.id) else { continue };
            let distance = (rect.cx - from.cx).hypot(rect.cy - from.cy);
            if best.is_none_or(|(held, _)| distance < held) {
                best = Some((distance, entry.id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Selectable, shown and interactable, with its centre on the screen and inside every clipping ancestor
    /// other than a ScrollingFrame (measured: a button a clipping Frame hides is skipped, one a ScrollingFrame
    /// scrolled away is not). Active does not matter.
    fn selectable_at(&self, id: InstanceId) -> Option<Rect> {
        if !self.alive(id) || !self.is(id, self.i.c.GuiObject) || !self.is_true(id, self.i.n.Selectable) {
            return None;
        }
        if !self.record(id, |r| r.visible).unwrap_or(false) || !self.i.interactable(&self.engine.state.borrow(), id) {
            return None;
        }
        let rect = self.rect(id)?;
        let (w, h) = self.screen();
        if rect.cx < 0.0 || rect.cy < 0.0 || rect.cx > w || rect.cy > h {
            return None;
        }
        let state = self.engine.state.borrow();
        let mut current = state.dom.at(id).parent;
        while let Some(node) = current {
            let class = state.dom.at(node).class;
            if !self.i.class_is(class, self.i.c.GuiObject) {
                break;
            }
            let clips = matches!(crate::engine::styled::get(&state, node, self.i.n.ClipsDescendants), Some(Value::Bool(true)))
                || self.i.class_is(class, self.i.c.CanvasGroup);
            if clips && !self.i.class_is(class, self.i.c.ScrollingFrame) {
                let inside = self.record(node, |r| rect.cx >= r.x && rect.cy >= r.y && rect.cx <= r.x + r.w && rect.cy <= r.y + r.h);
                if inside == Some(false) {
                    return None;
                }
            }
            current = state.dom.at(node).parent;
        }
        Some(rect)
    }

    /// The objects a press can move to, in draw order: shown in an enabled ScreenGui, selectable (above), and not
    /// under a GuiButton or TextBox drawn above them at their centre (measured: a button over the centre hides a
    /// candidate, even a transparent or unselectable one; a Frame, Active or not, does not; one beside the centre
    /// does not).
    pub fn selectables(&self) -> Vec<(InstanceId, Rect)> {
        let order = self.i.draw_order(self.engine);
        let state_interactable = |id| self.i.interactable(&self.engine.state.borrow(), id);
        let mut out = Vec::new();
        for (index, entry) in order.iter().enumerate() {
            if entry.culled || self.i.is_world_root(&self.engine.state.borrow(), entry.root) {
                continue;
            }
            let Some(rect) = self.selectable_at(entry.id) else { continue };
            let covered = order[index + 1..].iter().any(|above| {
                (self.is(above.id, self.i.c.GuiButton) || self.is(above.id, self.i.c.TextBox))
                    && state_interactable(above.id)
                    && hit::contains(above, rect.cx, rect.cy)
            });
            if !covered {
                out.push((entry.id, rect));
            }
        }
        out
    }

    /// Where a press toward `dir` moves the selection from `from` (None: it stays).
    /// - NextSelectionUp / Down / Left / Right win when they name a selectable object, whatever its direction
    ///   (itself too); otherwise the search runs as if unset.
    /// - Inside a SelectionGroup (innermost first) the search looks at the group's descendants first; with nothing
    ///   there it leaves the group (SelectionBehavior Escape) or stays (Stop).
    pub fn navigate(&self, from: InstanceId, dir: Dir) -> Option<InstanceId> {
        self.navigate_with(from, dir, |a, candidates| choose(a, dir, candidates))
    }

    /// Where a Thumbstick1 push at (x, y) moves the selection from `from` (None: it stays): the overrides and groups
    /// as a D-pad press toward the push's side (`Dir::of_stick`; measured), the search along the stick's angle
    /// ([`choose_stick`]).
    pub fn navigate_stick(&self, from: InstanceId, x: f32, y: f32) -> Option<InstanceId> {
        let screen = self.screen();
        self.navigate_with(from, Dir::of_stick(x, y), |a, candidates| choose_stick(a, x, y, candidates, screen))
    }

    fn navigate_with(&self, from: InstanceId, dir: Dir, choose: impl Fn(&Rect, &[(InstanceId, Rect)]) -> Option<InstanceId>) -> Option<InstanceId> {
        let candidates = self.selectables();
        let next = match dir {
            Dir::Up => "NextSelectionUp",
            Dir::Down => "NextSelectionDown",
            Dir::Left => "NextSelectionLeft",
            Dir::Right => "NextSelectionRight",
        };
        if let Some(name) = self.engine.reflection.name_id(next) {
            if let Some(target) = self.get(from, name).and_then(|v| v.as_instance()) {
                if candidates.iter().any(|(id, _)| *id == target) {
                    return Some(target);
                }
            }
        }
        let a = self.rect(from)?;
        let others: Vec<(InstanceId, Rect)> = candidates.into_iter().filter(|(id, _)| *id != from).collect();
        let (group, behavior) = match (self.engine.reflection.name_id("SelectionGroup"), self.engine.reflection.name_id(&format!("SelectionBehavior{}", dir.item()))) {
            (Some(group), Some(behavior)) => (group, behavior),
            _ => return choose(&a, &others),
        };
        let groups: Vec<InstanceId> = {
            let state = self.engine.state.borrow();
            std::iter::successors(state.dom.at(from).parent, |&id| state.dom.at(id).parent)
                .take_while(|&id| self.i.class_is(state.dom.at(id).class, self.i.c.GuiBase2d))
                .filter(|&id| matches!(crate::engine::styled::get(&state, id, group), Some(Value::Bool(true))))
                .collect()
        };
        for container in groups {
            let inside: Vec<(InstanceId, Rect)> = {
                let state = self.engine.state.borrow();
                others.iter().filter(|(id, _)| state.dom.is_descendant_of(*id, container)).copied().collect()
            };
            if let Some(found) = choose(&a, &inside) {
                return Some(found);
            }
            if self.enum_name(container, behavior) == "Stop" {
                return None;
            }
        }
        choose(&a, &others)
    }

    /// ButtonSelect with nothing selected: the lowest SelectionOrder, then the highest layer (DisplayOrder, then the
    /// ZIndex path in draw order), then the topmost, then the leftmost (measured; creation order does not matter).
    pub fn auto_select(&self) -> Option<InstanceId> {
        let order_name = self.i.n.SelectionOrder;
        let mut best: Option<(Vec<f64>, InstanceId)> = None;
        for (id, rect) in self.selectables() {
            let mut key = vec![self.number(id, order_name).unwrap_or(0.0)];
            let (display, path) = self.layer_path(id);
            key.push(-display);
            key.extend(path.iter().map(|z| -z));
            // a shorter ZIndex path is drawn below a longer one that shares it
            key.push(f64::INFINITY);
            key.extend([rect.t, rect.l]);
            let better = best.as_ref().is_none_or(|(held, _)| {
                // keys of different lengths: compare the shared part, then the layer marker
                key.partial_cmp(held) == Some(std::cmp::Ordering::Less)
            });
            if better {
                best = Some((key, id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// The DisplayOrder of the object's ScreenGui and the ZIndex of each GuiObject from the top down
    /// (ZIndexBehavior Global: the object's own ZIndex)
    fn layer_path(&self, id: InstanceId) -> (f64, Vec<f64>) {
        let state = self.engine.state.borrow();
        let mut path = Vec::new();
        let mut display = 0.0;
        let mut global = false;
        let mut current = Some(id);
        while let Some(node) = current {
            let class = state.dom.at(node).class;
            if self.i.class_is(class, self.i.c.GuiObject) {
                path.push(crate::engine::styled::get(&state, node, self.i.n.ZIndex).and_then(Value::as_number).unwrap_or(1.0));
            } else if self.i.class_is(class, self.i.c.LayerCollector) {
                display = state.dom.raw_get(node, self.i.n.DisplayOrder).and_then(Value::as_number).unwrap_or(0.0);
                global = state
                    .dom
                    .raw_get(node, self.i.n.ZIndexBehavior)
                    .and_then(Value::as_enum)
                    .is_some_and(|item| &*self.engine.reflection.enum_item_info(item).name == "Global");
                break;
            }
            current = state.dom.at(node).parent;
        }
        path.reverse();
        if global {
            path = path.last().copied().into_iter().collect();
        }
        (display, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(x, y, w, h)
    }

    fn id(k: u32) -> InstanceId {
        InstanceId { index: k, generation: 0 }
    }

    /// random_scenes_follow_the_client's count of presses the model gets right, of those both captures agree on
    const MATCHED: usize = 7201;
    const TOTAL: usize = 7201;

    /// One-candidate sweeps around a 100 x 60 button at (350, 270) (the client's last accepted and first refused
    /// positions, 2 px apart)
    #[test]
    fn reach_follows_the_client_sweeps() {
        let a = r(350.0, 270.0, 100.0, 60.0);
        // Up, beside: until the bottom passes the centre line, whatever the height
        for h in [10.0, 80.0, 160.0] {
            assert!(accepts(&a, &r(100.0, 300.0 - h, 40.0, h), Dir::Up));
            assert!(!accepts(&a, &r(100.0, 302.0 - h, 40.0, h), Dir::Up));
        }
        // Up, over the centre column: until the bottom passes a's bottom; at equal bottoms only from inside
        assert!(accepts(&a, &r(380.0, 320.0, 40.0, 10.0), Dir::Up));
        assert!(!accepts(&a, &r(380.0, 322.0, 40.0, 10.0), Dir::Up));
        assert!(accepts(&a, &r(380.0, 290.0, 40.0, 40.0), Dir::Up));
        assert!(!accepts(&a, &r(380.0, 250.0, 40.0, 80.0), Dir::Up));
        assert!(accepts(&a, &r(380.0, 248.0, 40.0, 80.0), Dir::Up));
        // Down mirrors Up
        assert!(accepts(&a, &r(100.0, 300.0, 40.0, 10.0), Dir::Down));
        assert!(!accepts(&a, &r(100.0, 298.0, 40.0, 10.0), Dir::Down));
        assert!(accepts(&a, &r(380.0, 270.0, 40.0, 10.0), Dir::Down));
        assert!(!accepts(&a, &r(380.0, 268.0, 40.0, 10.0), Dir::Down));
        // Left, above: centre left of a's left edge and right edge not past a's centre
        for (w, last) in [(10.0, 344.0), (20.0, 338.0), (40.0, 328.0), (80.0, 308.0), (160.0, 240.0), (300.0, 100.0)] {
            assert!(accepts(&a, &r(last, 150.0, w, 20.0), Dir::Left), "{w}");
            assert!(!accepts(&a, &r(last + 2.0, 150.0, w, 20.0), Dir::Left), "{w}");
        }
        // ... below, the centre on the edge counts
        assert!(accepts(&a, &r(330.0, 400.0, 40.0, 20.0), Dir::Left));
        assert!(!accepts(&a, &r(332.0, 400.0, 40.0, 20.0), Dir::Left));
        // Left, holding the centre line: right edge not past a's right edge, or left edge past a's left edge
        assert!(accepts(&a, &r(440.0, 290.0, 10.0, 20.0), Dir::Left));
        assert!(!accepts(&a, &r(442.0, 290.0, 10.0, 20.0), Dir::Left));
        assert!(accepts(&a, &r(348.0, 290.0, 160.0, 20.0), Dir::Left));
        assert!(!accepts(&a, &r(350.0, 290.0, 160.0, 20.0), Dir::Left));
        // Left, overlapping without the centre line: right edge not past a's centre
        assert!(accepts(&a, &r(360.0, 250.0, 40.0, 30.0), Dir::Left));
        assert!(!accepts(&a, &r(362.0, 250.0, 40.0, 30.0), Dir::Left));
        // Right mirrors Left
        assert!(accepts(&a, &r(432.0, 150.0, 40.0, 20.0), Dir::Right));
        assert!(!accepts(&a, &r(430.0, 150.0, 40.0, 20.0), Dir::Right));
        assert!(accepts(&a, &r(350.0, 290.0, 10.0, 20.0), Dir::Right));
        assert!(!accepts(&a, &r(348.0, 290.0, 10.0, 20.0), Dir::Right));
    }

    /// Pairwise: a candidate in the band beats any outside it however near; within the band the nearer facing
    /// edge wins, then the one nearer the centre line, then the left one
    #[test]
    fn the_band_wins_then_the_nearest_edge() {
        let a = r(350.0, 270.0, 100.0, 60.0);
        let ids = |list: &[Rect]| list.iter().enumerate().map(|(k, rect)| (id(k as u32 + 1), *rect)).collect::<Vec<_>>();
        let pick = |list: &[Rect]| choose(&a, Dir::Up, &ids(list)).map(|found| found.index);
        // the band's candidate far up vs a nearer one just outside the band (right edge on a's left edge)
        assert_eq!(pick(&[r(390.0, 40.0, 20.0, 20.0), r(330.0, 240.0, 20.0, 20.0)]), Some(1));
        assert_eq!(pick(&[r(390.0, 40.0, 20.0, 20.0), r(331.0, 240.0, 20.0, 20.0)]), Some(2));
        // a tall one whose bottom is 2 px nearer beats a small one at the centre
        assert_eq!(pick(&[r(390.0, 190.0, 20.0, 20.0), r(420.0, 112.0, 20.0, 100.0)]), Some(2));
        assert_eq!(pick(&[r(390.0, 190.0, 20.0, 20.0), r(420.0, 110.0, 20.0, 100.0)]), Some(1));
        // equal gaps below a wide button: nearer the centre line, then the left one
        let wide = r(300.0, 100.0, 200.0, 40.0);
        let down = |list: &[Rect]| choose(&wide, Dir::Down, &ids(list)).map(|found| found.index);
        assert_eq!(down(&[r(440.0, 200.0, 60.0, 40.0), r(300.0, 200.0, 60.0, 40.0)]), Some(2));
        assert_eq!(down(&[r(300.0, 200.0, 60.0, 40.0), r(380.0, 200.0, 60.0, 40.0)]), Some(2));
    }

    /// The client's picks over 300 random scenes (data/studio/navigation-random-scenes.json; "?" marks a press two
    /// captures disagreed on): every one.
    #[test]
    fn random_scenes_follow_the_client() {
        const DATA: &str = "data/studio/navigation-random-scenes.json";
        const CODES: &str = "123456789abcdefghijklmnopqrstuvwxyz";
        let data: serde_json::Value = serde_json::from_str(include_str!("../../../../data/studio/navigation-random-scenes.json")).expect("dataset");
        let (mut matched, mut total, mut misses) = (0, 0, Vec::new());
        for line in data["scenes"].as_array().expect("scenes") {
            let line = line.as_str().expect("line");
            let (head, results) = line.split_once(" | ").expect("results");
            let (scene, rects) = head.split_once(' ').expect("rects");
            let candidates: Vec<(InstanceId, Rect)> = rects
                .split(';')
                .enumerate()
                .map(|(k, rect)| {
                    let v: Vec<f64> = rect.split(',').map(|n| n.parse().expect("number")).collect();
                    (id(k as u32), r(v[0], v[1], v[2], v[3]))
                })
                .collect();
            for cell in results.split(' ') {
                let (from, picks) = cell.split_once(':').expect("cell");
                let from = CODES.find(from).expect("button");
                for (dir, pick) in [Dir::Up, Dir::Down, Dir::Left, Dir::Right].into_iter().zip(picks.chars()) {
                    if pick == '?' {
                        continue;
                    }
                    let want = if pick == '.' { None } else { Some(CODES.find(pick).expect("pick") as u32) };
                    let others: Vec<(InstanceId, Rect)> = candidates.iter().filter(|(c, _)| c.index != from as u32).copied().collect();
                    let got = choose(&candidates[from].1, dir, &others).map(|found| found.index);
                    total += 1;
                    if got == want {
                        matched += 1;
                    } else {
                        misses.push(format!("{scene} from {} {dir:?}: client {want:?} model {got:?}", from + 1));
                    }
                }
            }
        }
        let differ: Vec<_> = misses.iter().map(|miss| crate::parity_record::Miss::new(miss.split(':').next().unwrap_or(miss), DATA)).collect();
        crate::parity_record::record("navigation-buttons", total, &differ);
        assert!(total > 7000, "{total}");
        assert_eq!((matched, total), (MATCHED, TOTAL), "misses:\n{}", misses.join("\n"));
    }

    /// random_stick_scenes_follow_the_client's count of pushes the model gets right, of those both captures agree on
    const STICK_MATCHED: usize = 8951;
    const STICK_TOTAL: usize = 8951;

    /// The side a push is on (`Dir::of_stick`), measured at the exact diagonals whose float32 axes tie
    #[test]
    fn a_push_takes_the_side_it_leans_to() {
        let at = |degrees: f64| {
            let r = degrees.to_radians();
            Dir::of_stick(r.cos() as f32, r.sin() as f32)
        };
        assert_eq!([at(0.0), at(44.0), at(46.0), at(90.0), at(180.0), at(270.0)], [Dir::Right, Dir::Right, Dir::Up, Dir::Up, Dir::Left, Dir::Down]);
        assert_eq!([at(45.0), at(135.0), at(225.0), at(315.0)], [Dir::Right, Dir::Left, Dir::Down, Dir::Right]);
    }

    /// P6c's stick2 sweeps (a 0.747 client, 800 x 600, two sessions agreeing on every push): one candidate swept around a
    /// 40 x 40 button at (380, 280) (the last angle that reaches it and the first that does not, by distance and size,
    /// and around a diagonal), and pairs of candidates. The probe placed each button with UDim2.fromOffset at its centre
    /// minus half its size, which the client truncates to whole pixels (B at 20 degrees, 100 px: y 250, its bottom on
    /// the selection's top edge, so not in its row).
    #[test]
    fn the_stick_follows_the_client_sweeps() {
        let a = r(380.0, 280.0, 40.0, 40.0);
        let placed = |cx: f64, cy: f64, w: f64, h: f64| r((cx - w / 2.0).trunc(), (cy - h / 2.0).trunc(), w, h);
        let pick = |degrees: f64, list: &[Rect]| {
            let r = degrees.to_radians();
            let candidates: Vec<(InstanceId, Rect)> = list.iter().enumerate().map(|(k, rect)| (id(k as u32 + 1), *rect)).collect();
            choose_stick(&a, r.cos() as f32, r.sin() as f32, &candidates, (800.0, 600.0)).map(|found| found.index)
        };
        // (candidates, first and last angle swept, what each angle picks)
        let check = |list: &[Rect], from: i32, to: i32, want: &dyn Fn(i32) -> Option<u32>| {
            for degrees in from..=to {
                assert_eq!(pick(f64::from(degrees), list), want(degrees), "{list:?} at {degrees}");
            }
        };
        for (distance, last) in [(80.0, 16), (150.0, 19), (300.0, 20)] {
            check(&[placed(400.0 + distance, 300.0, 40.0, 30.0)], 10, 30, &|d| (d <= last).then_some(1));
        }
        for (w, h, last) in [(10.0, 10.0, 20), (80.0, 80.0, 20), (40.0, 200.0, 29)] {
            check(&[placed(600.0, 300.0, w, h)], 10, 40, &|d| (d <= last).then_some(1));
        }
        check(&[placed(541.0, 159.0, 40.0, 30.0)], 20, 70, &|d| (25..=65).contains(&d).then_some(1));
        let (s20, c20) = (20f64.to_radians().sin(), 20f64.to_radians().cos());
        // A 300 px away straight right, B 100 px away at 20 degrees: A (the ray's) up to 3 degrees, then B
        let pair = [placed(700.0, 300.0, 40.0, 30.0), placed(400.0 + 100.0 * c20, 300.0 - 100.0 * s20, 40.0, 30.0)];
        check(&pair, -2, 22, &|d| Some(if d <= 3 { 1 } else { 2 }));
        // A 100 px away straight right, B 300 px away at 20 degrees: A up to 18 degrees, then B (the ray's)
        let pair = [placed(500.0, 300.0, 40.0, 30.0), placed(400.0 + 300.0 * c20, 300.0 - 300.0 * s20, 40.0, 30.0)];
        check(&pair, -2, 22, &|d| Some(if d <= 18 { 1 } else { 2 }));
    }

    /// The angle the client measures ([`client_angle`]): exact on the diagonals, 0.0000018 radians off on the axes (its
    /// coefficients' 0.9675 - 0.1821 is not quite π/4), odd, mirrored about the diagonals, and off by at most 0.352 degrees
    #[test]
    fn the_client_angle_is_exact_on_the_eight_directions() {
        for k in -4i32..=4 {
            let exact = f64::from(k) * std::f64::consts::FRAC_PI_4;
            let got = client_angle(exact.cos(), exact.sin());
            let (got, exact) = if k.abs() == 4 { (got.abs(), std::f64::consts::PI) } else { (got, exact) };
            let off = if k % 2 == 0 { 2e-6 } else { 1e-12 };
            assert!((got - exact).abs() < off, "{k}: {got}");
        }
        for tenth in 1..900 {
            let exact = f64::from(tenth).to_radians() / 10.0;
            let got = client_angle(exact.cos(), exact.sin());
            assert!((got - exact).abs().to_degrees() < 0.36, "{tenth}");
            let mirrored = client_angle(exact.sin(), exact.cos());
            assert!((mirrored - (std::f64::consts::FRAC_PI_2 - got)).abs() < 1e-12, "{tenth}");
            assert!((client_angle(exact.cos(), -exact.sin()) + got).abs() < 1e-12, "{tenth}");
        }
    }

    /// The client's picks in a dataset of random scenes, 12 pushes from each button ("?" marks a push two captures disagreed
    /// on), on a screen of `screen` with every scene moved by `offset`: (matched, total, misses)
    fn stick_scenes(data: &str, screen: (f64, f64), offset: (f64, f64)) -> (usize, usize, Vec<String>) {
        const CODES: &str = "123456789abcdefghijklmnopqrstuvwxyz";
        let data: serde_json::Value = serde_json::from_str(data).expect("dataset");
        let (mut matched, mut total, mut misses) = (0, 0, Vec::new());
        for line in data["scenes"].as_array().expect("scenes") {
            let line = line.as_str().expect("line");
            let (head, results) = line.split_once(" | ").expect("results");
            let (scene, rects) = head.split_once(' ').expect("rects");
            let candidates: Vec<(InstanceId, Rect)> = rects
                .split(';')
                .enumerate()
                .map(|(k, rect)| {
                    let v: Vec<f64> = rect.split(',').map(|n| n.parse().expect("number")).collect();
                    (id(k as u32), r(v[0] + offset.0, v[1] + offset.1, v[2], v[3]))
                })
                .collect();
            for cell in results.split(' ') {
                let (from, pushes) = cell.split_once(':').expect("cell");
                let from = CODES.find(from).expect("button");
                for push in pushes.split(',') {
                    let (degrees, pick) = push.split_once('=').expect("push");
                    if pick == "?" {
                        continue;
                    }
                    let want = if pick == "." { None } else { Some(CODES.find(pick).expect("pick") as u32) };
                    let radians = degrees.parse::<f64>().expect("degrees").to_radians();
                    let others: Vec<(InstanceId, Rect)> = candidates.iter().filter(|(c, _)| c.index != from as u32).copied().collect();
                    let got = choose_stick(&candidates[from].1, radians.cos() as f32, radians.sin() as f32, &others, screen).map(|found| found.index);
                    total += 1;
                    if got == want {
                        matched += 1;
                    } else {
                        misses.push(format!("{scene} from {} at {degrees}: client {want:?} model {got:?}", from + 1));
                    }
                }
            }
        }
        (matched, total, misses)
    }

    /// The client's picks over 125 random scenes of an 800 x 600 screen, 12 pushes from each button
    /// (data/studio/navigation-stick-scenes.json): the parity page's thumbstick group.
    #[test]
    fn random_stick_scenes_follow_the_client() {
        let (matched, total, misses) = stick_scenes(include_str!("../../../../data/studio/navigation-stick-scenes.json"), (800.0, 600.0), (0.0, 0.0));
        let differ: Vec<_> = misses.iter().map(|miss| crate::parity_record::Miss::new(miss.split(':').next().unwrap_or(miss), "data/studio/navigation-stick-scenes.json")).collect();
        crate::parity_record::record("navigation-stick", total, &differ);
        assert_eq!((matched, total), (STICK_MATCHED, STICK_TOTAL), "misses:\n{}", misses.join("\n"));
    }

    /// The same scenes and pushes in the middle of a 1600 x 1200 screen (moved by (400, 300); R100-NAV): away from the
    /// screen's edges, where 77 of the 800 x 600 picks change (data/studio/navigation-stick-scenes-centred.json)
    #[test]
    fn centred_stick_scenes_follow_the_client() {
        let (matched, total, misses) = stick_scenes(include_str!("../../../../data/studio/navigation-stick-scenes-centred.json"), (1600.0, 1200.0), (400.0, 300.0));
        assert!(total > 8800, "{total}");
        assert_eq!(matched, total, "misses:\n{}", misses.join("\n"));
    }

    /// One candidate's reach (data/studio/navigation-stick-reach.json, R100-NAV): a 20 x 20 candidate placed around
    /// selections of six shapes on a 1600 x 1200 screen, the push angle searched to 0.0073 degrees on each side; the last
    /// angle that selects it and the first that does not. The true angle off the push at the boundary runs from 21.8 to
    /// 23.1 degrees; the client's ([`client_angle`]) is 22.5 at every one, to within its own float32 arithmetic: the
    /// model's boundary lies between the two angles, or at most 0.0001 degrees outside them (one shape, 0.00004).
    #[test]
    fn the_stick_reaches_22_5_client_degrees() {
        const NOISE: f64 = 0.0001;
        let data: serde_json::Value = serde_json::from_str(include_str!("../../../../data/studio/navigation-stick-reach.json")).expect("dataset");
        let mut checked = 0;
        for case in data["cases"].as_array().expect("cases") {
            let line = case.as_str().expect("case");
            let mut parts = line.split(' ');
            let mut rect = || {
                let v: Vec<f64> = parts.next().expect("rect").split(',').map(|n| n.parse().expect("number")).collect();
                r(v[0], v[1], v[2], v[3])
            };
            let (a, b) = (rect(), rect());
            let angles: Vec<f64> = parts.map(|p| p.parse().expect("degrees")).collect();
            let (inside, outside) = (angles[0], angles[1]);
            let step = if outside > inside { NOISE } else { -NOISE };
            let pick = |degrees: f64| {
                let radians = degrees.to_radians();
                choose_stick(&a, radians.cos() as f32, radians.sin() as f32, &[(id(1), b)], (1600.0, 1200.0)).map(|found| found.index)
            };
            assert_eq!(pick(inside - step), Some(1), "{line}: inside");
            assert_eq!(pick(outside + step), None, "{line}: outside");
            checked += 1;
        }
        assert!(checked > 250, "{checked}");
    }

    /// Pairs outside the band (data/studio/navigation-dpad-pairs.json, R100-NAV): a candidate X moved outward against a
    /// fixed rival Y, X's distance halved down to where the press stops picking it. At the last place that picks X its
    /// score ([`rank`]) is at most Y's, at the first that picks Y at least Y's, to within 0.0001 of Y's score (the search's
    /// step and the client's float32 angles).
    #[test]
    fn dpad_pairs_tie_where_the_client_switches() {
        let data: serde_json::Value = serde_json::from_str(include_str!("../../../../data/studio/navigation-dpad-pairs.json")).expect("dataset");
        let mut checked = 0;
        for case in data["cases"].as_array().expect("cases") {
            let line = case.as_str().expect("case");
            let mut parts = line.split(' ');
            let dir = match parts.next().expect("direction") {
                "U" => Dir::Up,
                "D" => Dir::Down,
                "L" => Dir::Left,
                _ => Dir::Right,
            };
            let rects: Vec<Rect> = parts
                .map(|p| {
                    let v: Vec<f64> = p.split(',').map(|n| n.parse().expect("number")).collect();
                    r(v[0], v[1], v[2], v[3])
                })
                .collect();
            let (a, y, x_last, x_first) = (rects[0], rects[1], rects[2], rects[3]);
            let score = |b: &Rect| {
                assert!(accepts(&a, b, dir), "{line}: {b:?} out of reach");
                let key = rank(&a, b, dir);
                assert_eq!(key.0, 1, "{line}: {b:?} in the band");
                key.1
            };
            let rival = score(&y);
            assert!(score(&x_last) <= rival * 1.0001, "{line}: X should still win");
            assert!(score(&x_first) >= rival * 0.9999, "{line}: Y should win");
            checked += 1;
        }
        assert!(checked > 100, "{checked}");
    }

    /// Outside the band (P6's maps against a fixed rival): a candidate on the 45-degree line wins over a rival beyond it,
    /// and a lateral offset costs more than distance
    #[test]
    fn the_cone_ranks_by_lateral_offset() {
        let a = r(350.0, 270.0, 100.0, 60.0);
        let rival = (id(1), r(240.0, 190.0, 20.0, 20.0)); // centre (-150, -100): out of the cone
        let x = |cx: f64, cy: f64| (id(2), r(cx - 10.0, cy - 10.0, 20.0, 20.0));
        let pick = |c: (InstanceId, Rect)| choose(&a, Dir::Up, &[rival, c]).map(|found| found.index);
        assert_eq!(pick(x(160.0, 60.0)), Some(2)); // (-240, -240) on the cone's edge
        assert_eq!(pick(x(140.0, 60.0)), Some(1));
        let rival = (id(1), r(290.0, 90.0, 20.0, 20.0)); // (-100, -200), in the cone
        let pick = |c: (InstanceId, Rect)| choose(&a, Dir::Up, &[rival, c]).map(|found| found.index);
        assert_eq!(pick(x(320.0, 15.0)), Some(2)); // 80 across, farther up
        assert_eq!(pick(x(320.0, 210.0)), Some(2)); // 80 across, nearer
        assert_eq!(pick(x(300.0, 15.0)), Some(1));
    }
}
