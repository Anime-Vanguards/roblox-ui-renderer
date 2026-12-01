//! Dragging GuiObjects with the mouse (port of `runtime/input/drag.luau`): legacy
//! GuiObject.Draggable and UIDragDetector.
//!
//! Measured (tools/interaction/experiments/drag.mjs, drag2.mjs, drag3.mjs):
//!   - Draggable (Active = true, Draggable = true): pressing it fires DragBegin(Position) before
//!     InputBegan; every move sets Position = start Position + (mouse - press point) in offset;
//!     releasing fires DragStopped(x, y) before InputEnded. Works in edit mode. Every Draggable object a
//!     press reaches is dragged; a dragged button is clicked but not activated (0.747 client, T2).
//!   - UIDragDetector does nothing in Studio edit mode, which is where UI Labs stories run. In play
//!     mode, measured in a 0.747 client (mouse input through VirtualInputManager, notes/interaction.md
//!     "Dragging"): the detector's parent takes a left press like a button, whatever it is (DragStart(position)
//!     before the objects' InputBegan, gameProcessed true; a GuiButton parent is no button to the mouse:
//!     no MouseButton1Down, click or activation); every move fires DragContinue(position) and translates by the whole mouse delta from
//!     the press (no threshold): TranslatePlane, TranslateLine along DragAxis, ResponseStyle Offset /
//!     Scale (of the parent's size) / CustomOffset / CustomScale (DragUDim2 only), Min/MaxDragTranslation,
//!     BoundingUI, the parent's UIScale; Rotate turns the parent by the angle the mouse swept about its
//!     centre (DragRotation). DragEnd(position) at the release.

use mlua::prelude::*;
use rbx_dom_weak::types as dom;

use super::{Cx, clamp, vector2, walk::Ranks};
use crate::engine::{InstanceId, value::Value};

#[derive(Clone, Copy, Debug)]
pub struct Active {
    pub target: InstanceId,
    pub detector: Option<InstanceId>,
    start_x: f64,
    start_y: f64,
    start_position: dom::UDim2,
    start_rotation: f64,
    /// Where the target was when the drag began: its parent, and the instance its ancestors end in
    home: (Option<InstanceId>, InstanceId),
    /// Where the mouse last dragged it
    last: (f64, f64),
}

fn udim2_of(value: Option<Value>) -> dom::UDim2 {
    value.and_then(|v| v.as_udim2()).unwrap_or(dom::UDim2::new(dom::UDim::new(0.0, 0), dom::UDim::new(0.0, 0)))
}

/// Whether `id` has an enabled UIDragDetector that takes input (none does in edit mode). Such an object counts as Active for
/// the mouse, whatever its Active is, and is no GuiButton or TextBox to it (measured, T2).
pub(crate) fn has_detector(cx: &Cx, id: InstanceId) -> bool {
    !cx.engine.options.edit_mode() && first_detector(cx, id).is_some()
}

fn first_detector(cx: &Cx, id: InstanceId) -> Option<InstanceId> {
    let class = cx.i.c.UIDragDetector?;
    let detectors: Vec<InstanceId> = {
        let state = cx.engine.state.borrow();
        let children = &state.dom.get(id)?.children;
        children.iter().copied().filter(|&child| state.dom.get(child).is_some_and(|instance| instance.class == class)).collect()
    };
    detectors.into_iter().find(|&detector| !cx.is_false(detector, cx.i.n.Enabled))
}

/// The parent of `id` and the instance its ancestors end in
fn home(cx: &Cx, id: InstanceId) -> (Option<InstanceId>, InstanceId) {
    let state = cx.engine.state.borrow();
    let parent = |id: InstanceId| state.dom.get(id).and_then(|instance| instance.parent);
    let mut top = id;
    while let Some(up) = parent(top) {
        top = up;
    }
    (parent(id), top)
}

fn draggable(cx: &Cx, id: InstanceId) -> bool {
    cx.is_true(id, cx.i.n.Draggable) && cx.is_true(id, cx.i.n.Active)
}

fn begin(cx: &Cx, id: InstanceId, x: f64, y: f64) {
    let start = cx.get(id, cx.i.n.Position);
    let start_position = udim2_of(start.clone());
    cx.i.drag.borrow_mut().push(Active { target: id, detector: None, start_x: x, start_y: y, start_position, start_rotation: 0.0, home: home(cx, id), last: (x, y) });
    cx.fire(id, cx.i.n.DragBegin, vec![start.unwrap_or(Value::Nil)]);
}

/// A left press that `id` gets: a Draggable object begins a drag (each one the press reaches does), but one that has a
/// UIDragDetector, which takes it (measured, T2).
pub(crate) fn press(cx: &Cx, id: InstanceId, x: f64, y: f64) {
    if draggable(cx, id) && !has_detector(cx, id) {
        begin(cx, id, x, y);
    }
}

/// The press's sink has a UIDragDetector: its drag begins. False without one
pub(crate) fn start(cx: &Cx, id: InstanceId, x: f64, y: f64) -> bool {
    let Some(detector) = first_detector(cx, id).filter(|_| !cx.engine.options.edit_mode()) else { return false };
    let start_position = udim2_of(cx.get(id, cx.i.n.Position));
    let start_rotation = cx.number(id, cx.i.n.Rotation).unwrap_or(0.0);
    *cx.i.detecting.borrow_mut() = Some(Active { target: id, detector: Some(detector), start_x: x, start_y: y, start_position, start_rotation, home: home(cx, id), last: (x, y) });
    cx.fire(detector, cx.i.n.DragStart, vec![vector2(x, y)]);
    true
}

/// Whether a finger that comes down on `id` drags it
pub(crate) fn drags(cx: &Cx, id: InstanceId) -> bool {
    has_detector(cx, id) || draggable(cx, id)
}

/// A finger's drag of `id` ([`drags`]) begins
pub(crate) fn touch(cx: &Cx, id: InstanceId, x: f64, y: f64) {
    if !start(cx, id, x, y) {
        begin(cx, id, x, y);
    }
}

/// The Draggable objects that are dragged
pub(crate) fn dragged(cx: &Cx) -> Vec<InstanceId> {
    cx.i.drag.borrow().iter().map(|active| active.target).collect()
}

/// The object a UIDragDetector drags and the rank of its ScreenGui. None while that is off or not displayed: its drag then
/// hears no move, and not the release (measured, T2)
pub(crate) fn detected(cx: &Cx, ranks: &Ranks) -> Option<(InstanceId, usize)> {
    let target = cx.i.detecting.borrow().as_ref()?.target;
    let rank = ranks.of(cx, target)?;
    let root = cx.i.find_root(&cx.engine.state.borrow(), target);
    (!cx.is_false(root, cx.i.n.Enabled)).then_some((target, rank))
}

/// Ends a UIDragDetector's drag at (x, y) that cannot go on (measured, T2): the detector was disabled or left its object, the
/// object was hidden or given another parent, or left the DataModel with an ancestor. (A client fires DragEnd as it happens;
/// here it comes with the next frame or input. An ancestor hidden, or a property of the detector changed, ends nothing.)
pub(crate) fn settle(cx: &Cx, x: f64, y: f64) {
    let Some(active) = *cx.i.detecting.borrow() else { return };
    let n = &cx.i.n;
    let Some(detector) = active.detector.filter(|&detector| cx.alive(detector) && cx.alive(active.target)) else {
        *cx.i.detecting.borrow_mut() = None;
        return;
    };
    let kept = cx.engine.state.borrow().dom.get(detector).is_some_and(|instance| instance.parent == Some(active.target));
    if kept && !cx.is_false(detector, n.Enabled) && !cx.is_false(active.target, n.Visible) && home(cx, active.target) == active.home {
        return;
    }
    *cx.i.detecting.borrow_mut() = None;
    cx.fire(detector, n.DragEnd, vec![vector2(x, y)]);
}

/// Clamps an offset translation so the dragged object stays inside `bounding` (logical px).
fn bound(cx: &Cx, active: &Active, bounding: InstanceId, dx: f64, dy: f64) -> (f64, f64) {
    let record = cx.record(active.target, |r| (r.x, r.y, r.w, r.h));
    let bounds = cx.record(bounding, |r| (r.x, r.y, r.w, r.h));
    let (Some(record), Some(bounds)) = (record, bounds) else { return (dx, dy) };
    // The record reflects the current (already moved) position: undo the applied translation first
    let applied = udim2_of(cx.get(active.target, cx.i.n.Position));
    let base = active.start_position;
    let start_x = record.0 - (applied.x.offset as f64 - base.x.offset as f64);
    let start_y = record.1 - (applied.y.offset as f64 - base.y.offset as f64);
    let (min_x, max_x) = (bounds.0 - start_x, bounds.0 + bounds.2 - (start_x + record.2));
    let (min_y, max_y) = (bounds.1 - start_y, bounds.1 + bounds.3 - (start_y + record.3));
    let mut result = (dx, dy);
    if min_x <= max_x {
        result.0 = clamp(dx, min_x, max_x);
    }
    if min_y <= max_y {
        result.1 = clamp(dy, min_y, max_y);
    }
    result
}

fn set_position(cx: &Cx, id: InstanceId, scale_x: f64, offset_x: f64, scale_y: f64, offset_y: f64) -> LuaResult<()> {
    let value = cx.datatype("UDim2", "new", (scale_x, offset_x, scale_y, offset_y))?;
    cx.assign(id, "Position", value)
}

/// A move of the Draggable object `id`: it meets the pointer where it lies now (`retake_drawn`)
pub(crate) fn move_to(cx: &Cx, id: InstanceId, x: f64, y: f64) -> LuaResult<()> {
    let Some(active) = cx.i.drag.borrow().iter().find(|active| active.target == id).copied().filter(|_| cx.alive(id)) else { return Ok(()) };
    let start = active.start_position;
    let (dx, dy) = (x - active.start_x, y - active.start_y);
    set_position(cx, active.target, start.x.scale as f64, start.x.offset as f64 + dx, start.y.scale as f64, start.y.offset as f64 + dy)?;
    cx.i.retake_drawn(cx.engine);
    Ok(())
}

/// A move of the UIDragDetector's drag ([`settle`] first): its object meets the pointer where it lies now (`retake_drawn`)
pub(crate) fn detect(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let result = detect_move(cx, x, y);
    cx.i.retake_drawn(cx.engine);
    result
}

fn detect_move(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let Some(active) = *cx.i.detecting.borrow() else { return Ok(()) };
    // (a move to where the mouse is drags nothing: measured, T2)
    let Some(detector) = active.detector.filter(|_| active.last != (x, y)) else { return Ok(()) };
    *cx.i.detecting.borrow_mut() = Some(Active { last: (x, y), ..active });
    let n = &cx.i.n;
    let (mut dx, mut dy) = (x - active.start_x, y - active.start_y);
    let start = active.start_position;
    let (sx_scale, sx_offset) = (start.x.scale as f64, start.x.offset as f64);
    let (sy_scale, sy_offset) = (start.y.scale as f64, start.y.offset as f64);

    let style = cx.enum_name(detector, n.DragStyle);
    if style == "TranslateLine" {
        let (ax, ay) = match cx.get(detector, n.DragAxis) {
            Some(Value::Vector2(v)) => (v.x as f64, v.y as f64),
            _ => (1.0, 0.0),
        };
        let length = (ax * ax + ay * ay).sqrt();
        if length > 0.0 {
            let along = (dx * ax + dy * ay) / length;
            dx = ax / length * along;
            dy = ay / length * along;
        }
    } else if style == "Rotate" {
        // Measured: pressed 40 px right of the centre and moved to 40 px below it, Rotation and DragRotation
        // read 90 (clockwise on screen). The angle range (Min/MaxDragAngle, used when Max > Min) follows the
        // translation range's rule, not measured.
        let Some((cx_, cy_)) = cx.record(active.target, |r| {
            let (ax, ay) = crate::engine::layout::absolute_position(r);
            (ax + r.w / 2.0, ay + r.h / 2.0)
        }) else {
            return Ok(());
        };
        let swept = (y - cy_).atan2(x - cx_) - (active.start_y - cy_).atan2(active.start_x - cx_);
        let mut angle = swept.to_degrees();
        while angle > 180.0 {
            angle -= 360.0;
        }
        while angle <= -180.0 {
            angle += 360.0;
        }
        let (min, max) = (cx.number(detector, n.MinDragAngle).unwrap_or(0.0), cx.number(detector, n.MaxDragAngle).unwrap_or(0.0));
        if max > min {
            angle = clamp(angle, min, max);
        }
        cx.set(detector, n.DragRotation, Value::Number(angle));
        let response = cx.enum_name(detector, n.ResponseStyle);
        if response == "Offset" || response == "Scale" {
            cx.assign(active.target, "Rotation", LuaValue::Number(active.start_rotation + angle))?;
        }
        cx.fire(detector, n.DragContinue, vec![vector2(x, y)]);
        return Ok(());
    } else if style != "TranslatePlane" {
        cx.fire(detector, n.DragContinue, vec![vector2(x, y)]);
        return Ok(());
    }

    // Scale for the parent's UIScale: offsets are in the parent's (unscaled) units
    let parent = cx.engine.state.borrow().dom.get(active.target).and_then(|i| i.parent);
    let parent_record = parent.and_then(|p| cx.record(p, |r| (r.scale, r.w, r.h)));
    let factor = match parent_record {
        Some((scale, _, _)) if scale != 0.0 => scale,
        _ => 1.0,
    };
    dx /= factor;
    dy /= factor;

    if let Some(Value::Instance(bounding)) = cx.get(detector, n.BoundingUI) {
        let (bx, by) = bound(cx, &active, bounding, dx * factor, dy * factor);
        dx = bx / factor;
        dy = by / factor;
    }

    let min = cx.get(detector, n.MinDragTranslation).and_then(|v| v.as_udim2());
    let max = cx.get(detector, n.MaxDragTranslation).and_then(|v| v.as_udim2());
    if let (Some(min), Some(max)) = (min, max) {
        if max.x.offset > min.x.offset || max.y.offset > min.y.offset {
            if max.x.offset > min.x.offset {
                dx = clamp(dx, min.x.offset as f64, max.x.offset as f64);
            }
            if max.y.offset > min.y.offset {
                dy = clamp(dy, min.y.offset as f64, max.y.offset as f64);
            }
        }
    }

    let response = cx.enum_name(detector, n.ResponseStyle);
    let mut translation = cx.datatype("UDim2", "fromOffset", (dx, dy))?;
    let mut scale = (0.0, 0.0);
    if response == "Scale" || response == "CustomScale" {
        let width = match parent_record {
            Some((_, w, _)) if w > 0.0 => w / factor,
            _ => 1.0,
        };
        let height = match parent_record {
            Some((_, _, h)) if h > 0.0 => h / factor,
            _ => 1.0,
        };
        translation = cx.datatype("UDim2", "fromScale", (dx / width, dy / height))?;
        if let Value::UDim2(t) = crate::engine::lua::convert::from_lua(&translation) {
            scale = (t.x.scale as f64, t.y.scale as f64);
        }
    }
    let stored = crate::engine::lua::convert::from_lua(&translation);
    cx.set(detector, n.DragUDim2, stored);
    if response == "Offset" {
        set_position(cx, active.target, sx_scale, sx_offset + dx, sy_scale, sy_offset + dy)?;
    } else if response == "Scale" {
        set_position(cx, active.target, sx_scale + scale.0, sx_offset, sy_scale + scale.1, sy_offset)?;
    }
    cx.fire(detector, n.DragContinue, vec![vector2(x, y)]);
    Ok(())
}

/// The Draggable objects' drags end, the bottommost first (measured, T2). Returns what they were
pub(crate) fn release(cx: &Cx, x: f64, y: f64) -> Vec<InstanceId> {
    let drags = std::mem::take(&mut *cx.i.drag.borrow_mut());
    for active in drags.iter().rev().filter(|active| cx.alive(active.target)) {
        cx.fire(active.target, cx.i.n.DragStopped, vec![Value::Number(x), Value::Number(y)]);
    }
    drags.into_iter().map(|active| active.target).collect()
}

/// The UIDragDetector's drag ends: with DragEnd if it hears the release ([`detected`])
pub(crate) fn release_detected(cx: &Cx, heard: bool, x: f64, y: f64) {
    let detected = cx.i.detecting.borrow_mut().take();
    if let Some(detector) = detected.and_then(|active| active.detector).filter(|_| heard) {
        cx.fire(detector, cx.i.n.DragEnd, vec![vector2(x, y)]);
    }
}
