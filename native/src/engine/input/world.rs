//! The players' BillboardGuis under the pointer. A client gives a BillboardGui's GuiObjects the mouse and touches as it gives
//! a ScreenGui's: MouseEnter / MouseLeave, GuiState, presses, clicks, Activated; the BillboardGui must be Active (a button in
//! one that is not gets nothing), enabled and drawn (an Adornee, or a part, attachment or model as its parent, in front of
//! the camera and within MaxDistance). Every ScreenGui is above every BillboardGui, an AlwaysOnTop one above the others, the
//! nearer above the farther (as they are drawn; the client's own input order among BillboardGuis is not measured).
//!
//! Each frame [`places`] works out where each one is on the screen as r-object draws it (r-object render/guis.rs
//! `GuiKind::Billboard`, scene/guis.rs `billboard_anchor` and `BillboardGui::offset`, measured there against 0.747 clients):
//! the adornee's centre, moved by StudsOffsetWorldSpace and ExtentsOffsetWorldSpace in its axes and by StudsOffset and
//! ExtentsOffset in the camera's, sized by its depth before the camera, the corner on a whole device pixel. Its content is laid
//! out at the size layout gives it (layout/pass.rs `billboard_pixels`: its pixels, or 800 x 600 for one sized in studs) and
//! [`Place::apply`] maps that space onto its rect on the screen, so hit.rs tests a point against it as against a ScreenGui's.
//!
//! Not covered: SurfaceGuis, BillboardGuis outside the players' GUI (in the Workspace), and a world part between the camera
//! and a BillboardGui that is not AlwaysOnTop.

use std::rc::Rc;

use super::Input;
use super::hit::{Entry, Group};
use crate::engine::{
    Engine, InstanceId, NameId, State,
    layout::{Layout, Transform},
    value::Value,
};
use r_engine::world as r_engine_world;

/// Where a BillboardGui is on the screen this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub root: InstanceId,
    /// Its rect on the screen, GUI pixels: left, top, width, height
    pub rect: [f64; 4],
    /// The size its content is laid out at, GUI pixels
    pub laid_out: [f64; 2],
    pub on_top: bool,
    /// Studs before the camera
    pub depth: f64,
    pub clips: bool,
}

impl Place {
    /// The transform from its layout's space to the screen's
    pub fn transform(&self) -> Transform {
        let [left, top, width, height] = self.rect;
        [width / self.laid_out[0], 0.0, 0.0, height / self.laid_out[1], left, top]
    }

    /// `entry`, an object of its content as layout placed it, where it is on the screen
    pub fn apply(&self, entry: &mut Entry) {
        let [sx, _, _, sy, tx, ty] = self.transform();
        let map = |r: [f64; 4]| [tx + r[0] * sx, ty + r[1] * sy, r[2] * sx, r[3] * sy];
        entry.matrix = Some(match entry.matrix {
            None => self.transform(),
            Some(m) => [sx * m[0], sy * m[1], sx * m[2], sy * m[3], sx * m[4] + tx, sy * m[5] + ty],
        });
        entry.flat = map(entry.flat);
        entry.clip = entry.clip.map(map);
        if let Some(groups) = &entry.groups {
            entry.groups = Some(Rc::new(groups.iter().map(|group| Group { rect: group.rect.map(map), culled: group.culled }).collect()));
        }
    }
}

#[derive(Clone, Copy)]
struct V3([f32; 3]);

impl V3 {
    const ZERO: V3 = V3([0.0; 3]);
    fn dot(self, o: V3) -> f32 {
        self.0[0] * o.0[0] + self.0[1] * o.0[1] + self.0[2] * o.0[2]
    }
    fn add(self, o: V3) -> V3 {
        V3([self.0[0] + o.0[0], self.0[1] + o.0[1], self.0[2] + o.0[2]])
    }
    fn sub(self, o: V3) -> V3 {
        V3([self.0[0] - o.0[0], self.0[1] - o.0[1], self.0[2] - o.0[2]])
    }
    fn mul(self, o: V3) -> V3 {
        V3([self.0[0] * o.0[0], self.0[1] * o.0[1], self.0[2] * o.0[2]])
    }
    fn scale(self, k: f32) -> V3 {
        V3([self.0[0] * k, self.0[1] * k, self.0[2] * k])
    }
    fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn min(self, o: V3) -> V3 {
        V3([self.0[0].min(o.0[0]), self.0[1].min(o.0[1]), self.0[2].min(o.0[2])])
    }
    fn max(self, o: V3) -> V3 {
        V3([self.0[0].max(o.0[0]), self.0[1].max(o.0[1]), self.0[2].max(o.0[2])])
    }
}

/// A frame: its three axes (columns) and its position
#[derive(Clone, Copy)]
struct Frame {
    axes: [V3; 3],
    at: V3,
}

/// The engine's transform (glam's Affine3A, which r-interface does not name) as a [`Frame`]
macro_rules! frame_of {
    ($affine:expr) => {{
        let affine = $affine;
        Frame {
            axes: [V3(affine.matrix3.x_axis.to_array()), V3(affine.matrix3.y_axis.to_array()), V3(affine.matrix3.z_axis.to_array())],
            at: V3(affine.translation.to_array()),
        }
    }};
}

impl Frame {
    const IDENTITY: Frame = Frame { axes: [V3([1.0, 0.0, 0.0]), V3([0.0, 1.0, 0.0]), V3([0.0, 0.0, 1.0])], at: V3::ZERO };

    fn vector(&self, v: V3) -> V3 {
        self.axes[0].scale(v.0[0]).add(self.axes[1].scale(v.0[1])).add(self.axes[2].scale(v.0[2]))
    }
    fn point(&self, v: V3) -> V3 {
        self.at.add(self.vector(v))
    }
    /// A world point in this frame's axes (they are orthonormal)
    fn local(&self, p: V3) -> V3 {
        let d = p.sub(self.at);
        V3([d.dot(self.axes[0]), d.dot(self.axes[1]), d.dot(self.axes[2])])
    }
    fn then(&self, inner: &Frame) -> Frame {
        Frame { axes: inner.axes.map(|axis| self.vector(axis)), at: self.point(inner.at) }
    }
}

fn flag(state: &State, id: InstanceId, name: NameId, default: bool) -> bool {
    match state.dom.raw_get(id, name) {
        Some(Value::Bool(on)) => *on,
        _ => default,
    }
}

fn vector(state: &State, id: InstanceId, name: NameId) -> V3 {
    match state.dom.raw_get(id, name) {
        Some(Value::Vector3(v)) => V3([v.x, v.y, v.z]),
        _ => V3::ZERO,
    }
}

fn cframe(state: &State, id: InstanceId, name: NameId) -> Option<Frame> {
    state.dom.raw_get(id, name).and_then(r_engine_world::cframe_of).map(|affine| frame_of!(affine))
}

/// Where each of the players' BillboardGuis among `roots` (the displayed LayerCollectors) is on the screen, bottom first: the
/// ones drawn in the world below the AlwaysOnTop ones, the farther below the nearer. None on a server or without a camera.
pub(crate) fn places(input: &Input, engine: &Engine, state: &State, layout: &Layout, roots: &[InstanceId]) -> Vec<Place> {
    let Some(billboard) = input.c.BillboardGui else { return Vec::new() };
    if engine.options.server() || !roots.iter().any(|&root| state.dom.at(root).class == billboard) {
        return Vec::new();
    }
    let Some(camera) = r_engine_world::camera::current(engine) else { return Vec::new() };
    let n = &input.n;
    let eye = frame_of!(r_engine_world::frame::affine_of(state.dom.raw_get(camera, r_engine_world::cframe_name(engine))));
    let [right, up, back] = eye.axes;
    // (the radians a client holds: `degrees * pi / 180` in float32)
    let degrees = state.dom.number(camera, n.FieldOfView).unwrap_or(70.0) as f32;
    let tan = (degrees * std::f32::consts::PI / 180.0 * 0.5).tan();
    let (width, height) = r_engine_world::camera::viewport_size(engine, camera);
    let near = r_engine_world::camera::near_plane(engine, camera);
    let scale = layout.pixel_scale.max(1e-6);
    // the device pixels the world is drawn in (play/mod.rs `Play::pixels`), r-object's GUI scale there in whole 1/1024 steps
    // (play/mod.rs `world_view`), and its pixels per stud at one stud of depth
    let grid = [(f64::from(width) * scale).round() as f32, (f64::from(height) * scale).round() as f32];
    let gui_scale = (scale as f32 * 1024.0).floor().max(1.0) / 1024.0;
    let focal = grid[1] * 0.5 / tan;
    let mut out = Vec::new();
    for &root in roots {
        if state.dom.at(root).class != billboard || !flag(state, root, n.Enabled, true) || !flag(state, root, n.Active, false) {
            continue;
        }
        let Some(record) = layout.record(root).filter(|record| record.w > 0.0 && record.h > 0.0) else { continue };
        let Some((frame, half)) = anchor(input, engine, state, root) else { continue };
        let half_axes = [0, 1, 2].map(|axis| frame.axes[axis].scale(half.0[axis]));
        let reach = |axis: V3| half_axes.iter().map(|half| axis.dot(*half).abs()).sum::<f32>();
        // StudsOffsetWorldSpace and ExtentsOffsetWorldSpace in the adornee's axes, StudsOffset and ExtentsOffset in the
        // camera's (z towards it), ExtentsOffset in the adornee's reach along each
        let world_offset = frame.vector(vector(state, root, n.StudsOffsetWorldSpace).add(vector(state, root, n.ExtentsOffsetWorldSpace).mul(half)));
        let offset = vector(state, root, n.StudsOffset).add(vector(state, root, n.ExtentsOffset).mul(V3([reach(right), reach(up), reach(back)])));
        let position = frame.at.add(world_offset).add(right.scale(offset.0[0])).add(up.scale(offset.0[1])).add(back.scale(offset.0[2]));
        let relative = position.sub(eye.at);
        // sized by its depth before the camera, not its distance
        let depth = -relative.dot(back);
        if depth <= near {
            continue;
        }
        let max_distance = state.dom.number(root, n.MaxDistance).unwrap_or(0.0) as f32;
        if max_distance > 0.0 && relative.length() > max_distance {
            continue;
        }
        let [x_scale, x_offset, y_scale, y_offset] = match state.dom.raw_get(root, n.Size) {
            Some(Value::UDim2(size)) => [size.x.scale, size.x.offset as f32, size.y.scale, size.y.offset as f32],
            _ => [0.0; 4],
        };
        let pixel_width = (x_scale * focal / depth + x_offset * gui_scale).round();
        let pixel_height = (y_scale * focal / depth + y_offset * gui_scale).round();
        if pixel_width < 1.0 || pixel_height < 1.0 {
            continue;
        }
        let size_offset = match state.dom.raw_get(root, n.SizeOffset) {
            Some(Value::Vector2(v)) => [v.x, v.y],
            _ => [0.0; 2],
        };
        // centred on the projected point, SizeOffset moving it right and up by fractions of its size, the corner on a whole
        // pixel (a half pixel rounds right and up)
        let x = relative.dot(right) / depth * focal + grid[0] * 0.5 + size_offset[0] * pixel_width;
        let y = -relative.dot(up) / depth * focal + grid[1] * 0.5 - size_offset[1] * pixel_height;
        let left = (x - pixel_width * 0.5 + 0.5).floor();
        let top = (y - pixel_height * 0.5 - 0.5).ceil();
        out.push(Place {
            root,
            rect: [left, top, pixel_width, pixel_height].map(|pixels| f64::from(pixels) / scale),
            laid_out: [record.w, record.h],
            on_top: flag(state, root, n.AlwaysOnTop, false),
            depth: f64::from(depth),
            clips: flag(state, root, n.ClipsDescendants, false),
        });
    }
    out.sort_by(|a, b| a.on_top.cmp(&b.on_top).then(b.depth.total_cmp(&a.depth)));
    out
}

/// The frame a BillboardGui sits on and the half size of its box (zero for an attachment): its Adornee, else its parent; a
/// part's frame, an attachment's world frame, a model's box turned as its pivot (r-object scene/guis.rs `billboard_anchor`)
fn anchor(input: &Input, engine: &Engine, state: &State, root: InstanceId) -> Option<(Frame, V3)> {
    let n = &input.n;
    let target = match state.dom.raw_get(root, n.Adornee) {
        Some(Value::Instance(id)) => *id,
        _ => state.dom.at(root).parent?,
    };
    let class = state.dom.get(target)?.class;
    // (one adorned to an instance out of the Workspace is not drawn: a game hides an area so, taking its part out)
    if !state.dom.is_descendant_of(target, engine.world().workspace) {
        return None;
    }
    if input.class_is(class, input.c.BasePart) {
        let size = vector(state, target, n.Size);
        return Some((cframe(state, target, n.CFrame).unwrap_or(Frame::IDENTITY), size.scale(0.5)));
    }
    if input.class_is(class, input.c.Attachment) {
        return Some((frame_of!(r_engine_world::world_cframe(state, engine, target)), V3::ZERO));
    }
    // (the Workspace is a Model by class: not drawn)
    if input.class_is(class, input.c.Model) && Some(class) != input.c.Workspace {
        return Some(model_box(input, state, target));
    }
    None
}

/// A model's box (GetBoundingBox): turned as its pivot (its PrimaryPart's frame times its PivotOffset, else its WorldPivot),
/// around all its parts' corners; its centre's frame and its half size
fn model_box(input: &Input, state: &State, model: InstanceId) -> (Frame, V3) {
    let n = &input.n;
    let primary = match state.dom.raw_get(model, n.PrimaryPart) {
        Some(Value::Instance(id)) if state.dom.get(*id).is_some_and(|part| input.class_is(part.class, input.c.BasePart)) => Some(*id),
        _ => None,
    };
    let pivot = match primary.and_then(|part| cframe(state, part, n.CFrame)) {
        Some(frame) => frame.then(&cframe(state, model, n.PivotOffset).unwrap_or(Frame::IDENTITY)),
        None => cframe(state, model, n.WorldPivot).unwrap_or(Frame::IDENTITY),
    };
    let (mut low, mut high) = (V3([f32::INFINITY; 3]), V3([f32::NEG_INFINITY; 3]));
    let mut stack: Vec<InstanceId> = state.dom.at(model).children.iter().copied().collect();
    while let Some(id) = stack.pop() {
        let Some(instance) = state.dom.get(id) else { continue };
        stack.extend(instance.children.iter().copied());
        if !input.class_is(instance.class, input.c.BasePart) {
            continue;
        }
        let part = cframe(state, id, n.CFrame).unwrap_or(Frame::IDENTITY);
        let half = vector(state, id, n.Size).scale(0.5);
        for corner in 0..8 {
            let sign = |bit: usize| if corner & (1 << bit) == 0 { -1.0 } else { 1.0 };
            let local = pivot.local(part.point(V3([sign(0) * half.0[0], sign(1) * half.0[1], sign(2) * half.0[2]])));
            low = low.min(local);
            high = high.max(local);
        }
    }
    if low.0[0] > high.0[0] {
        return (pivot, V3::ZERO);
    }
    let centre = pivot.point(low.add(high).scale(0.5));
    (Frame { axes: pivot.axes, at: centre }, high.sub(low).scale(0.5))
}
