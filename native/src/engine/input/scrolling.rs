//! ScrollingFrame input (port of `runtime/input/scrolling.luau`): mouse-wheel routing and smooth
//! scrolling, measured in Studio (tools/interaction/experiments/wheel-virtual.mjs, wheel2.mjs;
//! notes/interaction.md):
//!   - one notch moves the target CanvasPosition by 100 logical px, whatever the frame size;
//!   - CanvasPosition follows a critically damped 4.5 Hz spring with float32 position/velocity
//!     state and snaps within 1 px; measured frame traces live in tools/interaction/reference;
//!   - the wheel goes to the topmost ScrollingFrame under the cursor that can still move that way
//!     (ScrollingEnabled = false frames are skipped); a frame at the end of its range fires a
//!     MouseWheel event and passes the wheel on.
//! Plus the presentation protocol (predicted scrolling in the client: EnablePresentation,
//! ApplyPresentation, PresentationSnapshot) and scroll bar thumbs.

use std::cell::{Cell, RefCell};

use mlua::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value as Json, json};

use crate::engine::GuiEngine;
use super::{Cx, Input, clamp, vector2};
use crate::engine::{
    Engine, InstanceId, NameId, State,
    dom::flags,
    export::number,
    layout::Layout,
    value::Value,
};

const NOTCH_PIXELS: f64 = 100.0;
const SNAP_DISTANCE: f64 = 1.0;

#[inline]
fn f32r(value: f64) -> f64 {
    value as f32 as f64
}

fn omega() -> f64 {
    f32r(9.0 * std::f64::consts::PI)
}

#[derive(Clone, Copy, Debug)]
pub struct Axis {
    pub position: f64,
    pub velocity: f64,
    pub target: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Motion {
    pub x: Option<Axis>,
    pub y: Option<Axis>,
}

/// A float32 Vector2 (the Luau Vector2 values of the presentation state)
type V2 = (f32, f32);

#[derive(Clone, Copy, Debug)]
struct Presented {
    epoch: f64,
    sequence: f64,
    owned: bool,
    position: V2,
    velocity: V2,
    target: V2,
    max_x: f64,
    max_y: f64,
    /// The ScrollingDirection enum item (None: not an enum item, the name "")
    direction: Option<u32>,
    eligible: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Grab {
    pub target: InstanceId,
    vertical: bool,
    start_mouse: f64,
    start_canvas: f64,
    /// Where the mouse was when it last moved the thumb
    last_mouse: f64,
    ratio: f64,
}

/// Caches `PresentationSnapshot` across unchanged frames and skips settling empty no-op packets
/// (off with `RUR_SCROLL_SNAPSHOT_CACHE=0`).
fn scroll_snapshot_cache() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("RUR_SCROLL_SNAPSHOT_CACHE").as_deref() != Ok("0"))
}

struct CachedSnapshot {
    game: Option<InstanceId>,
    hierarchy_version: u64,
    layout_generation: u64,
    scroll_version: u64,
    /// Listed ScrollingFrames and their `layout.record(id)` version when the snapshot was built
    frames: Vec<(InstanceId, Option<u64>)>,
    /// Serialized `scrolls` rows (independent of `scroll.sequence`, which increments each frame)
    scrolls: Vec<Json>,
}

#[derive(Default)]
pub struct Scroll {
    /// The ScrollingFrames whose thumb a press held at some time, and whether the last one was the vertical bar's
    thumbed: RefCell<FxHashMap<InstanceId, bool>>,
    /// Active smooth scrolls per ScrollingFrame (insertion order)
    motions: RefCell<Vec<(InstanceId, Motion)>>,
    enabled: Cell<bool>,
    sequence: Cell<f64>,
    pending: RefCell<Option<Json>>,
    presentation_writing: Cell<Option<InstanceId>>,
    motion_writing: Cell<Option<InstanceId>>,
    /// The presentation state of every ScrollingFrame a snapshot or packet named, in that order
    /// (entries of freed frames are dropped, [`Scroll::forget`])
    presented: RefCell<Vec<(InstanceId, Presented)>>,
    /// Where a frame's entry is in `presented`
    slots: RefCell<FxHashMap<InstanceId, usize>>,
    /// Presented frames by creation id
    ids: RefCell<FxHashMap<u32, InstanceId>>,
    /// The ScrollingFrames in the DataModel, in slot order, at a hierarchy version (`snapshot`)
    listed: RefCell<Option<(bool, u64, Vec<InstanceId>)>>,
    /// Bumped on any mutation to scroll state or scroll-relevant DOM properties
    snapshot_version: Cell<u64>,
    /// Bumped on hierarchy edits that may add, remove or reparent a ScrollingFrame
    hierarchy_version: Cell<u64>,
    /// Cached `PresentationSnapshot` rows for unchanged frames
    snapshot_cache: RefCell<Option<CachedSnapshot>>,
    #[cfg(test)]
    snapshot_hits: Cell<u64>,
    pub(crate) grabbed: RefCell<Option<Grab>>,
    initialized: Cell<bool>,
}

impl Scroll {
    fn init(&self) {
        if !self.initialized.get() {
            self.initialized.set(true);
            self.sequence.set(-1.0);
        }
    }

    #[inline]
    pub(crate) fn bump_snapshot(&self) {
        self.snapshot_version.set(self.snapshot_version.get().wrapping_add(1));
    }

    #[inline]
    fn bump_hierarchy(&self) {
        self.hierarchy_version.set(self.hierarchy_version.get().wrapping_add(1));
        self.bump_snapshot();
    }

    fn motion(&self, id: InstanceId) -> Option<Motion> {
        self.motions.borrow().iter().find(|(m, _)| *m == id).map(|(_, m)| *m)
    }

    fn set_motion(&self, id: InstanceId, motion: Motion) {
        let mut motions = self.motions.borrow_mut();
        match motions.iter_mut().find(|(m, _)| *m == id) {
            Some(entry) => entry.1 = motion,
            None => motions.push((id, motion)),
        }
        self.bump_snapshot();
    }

    fn remove_motion(&self, id: InstanceId) {
        let mut motions = self.motions.borrow_mut();
        let before = motions.len();
        motions.retain(|(m, _)| *m != id);
        if motions.len() != before {
            self.bump_snapshot();
        }
    }

    fn presented(&self, id: InstanceId) -> Option<Presented> {
        let slot = *self.slots.borrow().get(&id)?;
        Some(self.presented.borrow()[slot].1)
    }

    fn update(&self, id: InstanceId, f: impl FnOnce(&mut Presented)) {
        let Some(slot) = self.slots.borrow().get(&id).copied() else { return };
        f(&mut self.presented.borrow_mut()[slot].1);
        self.bump_snapshot();
    }

    fn insert(&self, id: InstanceId, serial: u32, state: Presented) {
        let mut presented = self.presented.borrow_mut();
        self.slots.borrow_mut().insert(id, presented.len());
        presented.push((id, state));
        self.ids.borrow_mut().insert(serial, id);
        self.bump_snapshot();
    }

    /// Drops the state of a freed instance (the instance GC, lua/raw.rs). A story that rebuilds its
    /// UI (a control toggling between two windows) would otherwise leave an entry per ScrollingFrame
    /// it ever made, each looked at by every later frame's packet and snapshot. Entries of freed
    /// frames have no effect: every reader skips ids the dom no longer has.
    pub(crate) fn forget(&self, id: InstanceId) {
        self.thumbed.borrow_mut().remove(&id);
        let Some(slot) = self.slots.borrow_mut().remove(&id) else { return };
        let mut presented = self.presented.borrow_mut();
        presented.remove(slot);
        let mut slots = self.slots.borrow_mut();
        for (index, (later, _)) in presented.iter().enumerate().skip(slot) {
            slots.insert(*later, index);
        }
        self.ids.borrow_mut().retain(|_, frame| *frame != id);
        self.motions.borrow_mut().retain(|(m, _)| *m != id);
        self.bump_hierarchy();
    }

    #[cfg(test)]
    pub(crate) fn presented_count(&self) -> usize {
        self.presented.borrow().len()
    }

    #[cfg(test)]
    pub(crate) fn snapshot_hits(&self) -> u64 {
        self.snapshot_hits.get()
    }

    /// Scrolling.Animating
    pub fn animating(&self, id: InstanceId) -> bool {
        self.motion(id).is_some()
    }
}

/// Reads for the scrolling rules (state + layout records), usable inside hooks.
struct View<'a> {
    engine: &'a Engine,
    i: &'a Input,
    state: &'a State,
    layout: Option<&'a Layout>,
}

impl View<'_> {
    /// A property as a client draws it: the styled value where a style gives one (styled.rs)
    fn get(&self, id: InstanceId, name: NameId) -> Option<&Value> {
        self.state.dom.get(id)?;
        crate::engine::styled::get(self.state, id, name)
    }

    fn vector(&self, id: InstanceId, name: NameId) -> V2 {
        match self.get(id, name) {
            Some(Value::Vector2(v)) => (v.x, v.y),
            _ => (0.0, 0.0),
        }
    }

    fn canvas_position(&self, id: InstanceId) -> V2 {
        self.vector(id, self.i.n.CanvasPosition)
    }

    /// The ScrollingDirection enum item
    fn direction(&self, id: InstanceId) -> Option<u32> {
        match self.get(id, self.i.n.ScrollingDirection) {
            Some(Value::EnumItem(item)) => Some(*item),
            _ => None,
        }
    }

    /// The direction's name ("X", "Y", "XY"; "" when the property holds no enum item)
    fn direction_name(&self, direction: Option<u32>) -> &str {
        direction_name(self.engine, direction)
    }

    fn scrolling_disabled(&self, id: InstanceId) -> bool {
        matches!(self.get(id, self.i.n.ScrollingEnabled), Some(Value::Bool(false)))
    }

    fn is_scrolling_frame(&self, id: InstanceId) -> bool {
        self.state.dom.get(id).is_some_and(|i| Some(i.class) == self.i.c.ScrollingFrame)
    }

    /// Scrolling.Range: scroll range per axis, as the layout clamps CanvasPosition.
    fn range(&self, id: InstanceId) -> (f64, f64) {
        let Some(record) = self.layout.and_then(|l| l.record(id)) else { return (0.0, 0.0) };
        let Some(bars) = record.scroll_bars else { return (0.0, 0.0) };
        let direction = self.direction_name(self.direction(id));
        let canvas = self.vector(id, self.i.n.AbsoluteCanvasSize);
        let window = self.vector(id, self.i.n.AbsoluteWindowSize);
        let (canvas_x, canvas_y) = (canvas.0 as f64, canvas.1 as f64);
        let scrollable_x = if direction == "Y" { canvas_x > record.w + 1e-6 } else { bars.horizontal };
        let scrollable_y = if direction == "X" { canvas_y > record.h + 1e-6 } else { bars.vertical };
        let max_x = if scrollable_x { (canvas_x - window.0 as f64).max(0.0) } else { 0.0 };
        let max_y = if scrollable_y { (canvas_y - window.1 as f64).max(0.0) } else { 0.0 };
        (max_x, max_y)
    }

    fn eligible(&self, id: InstanceId, allow_disabled: bool) -> bool {
        let Some(instance) = self.state.dom.get(id) else { return false };
        let Some(record) = self.layout.and_then(|l| l.record(id)) else { return false };
        !instance.has(flags::DESTROYED)
            && Some(instance.class) == self.i.c.ScrollingFrame
            && instance.parent.is_some()
            && record.visible
            && record.rotation == 0.0
            && record.outer.is_none()
            && (allow_disabled || !self.scrolling_disabled(id))
            && self.i.is_displayed(self.engine, self.state, self.i.find_root(self.state, id))
            && self.i.interactable(self.state, id)
    }
}

fn direction_name(engine: &Engine, direction: Option<u32>) -> &str {
    direction.map_or("", |item| &engine.reflection.enum_item_info(item).name)
}

fn with_view<R>(engine: &Engine, input: &Input, f: impl FnOnce(&View) -> R) -> R {
    let state = engine.state.borrow();
    let guard = engine.layout().try_borrow().ok();
    let layout = guard.as_ref().and_then(|g| g.as_ref());
    f(&View { engine, i: input, state: &state, layout })
}

fn with_view_in<R>(engine: &Engine, input: &Input, state: &State, f: impl FnOnce(&View) -> R) -> R {
    let guard = engine.layout().try_borrow().ok();
    let layout = guard.as_ref().and_then(|g| g.as_ref());
    f(&View { engine, i: input, state, layout })
}

pub(crate) fn range(cx: &Cx, id: InstanceId) -> (f64, f64) {
    with_view(cx.engine, cx.i, |v| v.range(id))
}

fn eligible(cx: &Cx, id: InstanceId) -> bool {
    with_view(cx.engine, cx.i, |v| v.eligible(id, false))
}

// Presentation state (read / reset / refresh work on a View so the hooks can use them)

fn presentation_state(engine: &Engine, input: &Input, state: &State, id: InstanceId) -> Presented {
    let scroll = &input.scroll;
    if let Some(existing) = scroll.presented(id) {
        return existing;
    }
    let created = with_view_in(engine, input, state, |v| {
        let position = v.canvas_position(id);
        let (max_x, max_y) = v.range(id);
        Presented {
            epoch: 0.0,
            sequence: -1.0,
            owned: false,
            position,
            velocity: (0.0, 0.0),
            target: position,
            max_x,
            max_y,
            direction: v.direction(id),
            eligible: v.eligible(id, false),
        }
    });
    scroll.insert(id, state.dom.at(id).serial, created);
    created
}

fn reset_presentation(engine: &Engine, input: &Input, state: &State, id: InstanceId) {
    let scroll = &input.scroll;
    let Some(current) = scroll.presented(id) else { return };
    if current.owned {
        scroll.remove_motion(id);
    }
    let position = with_view_in(engine, input, state, |v| v.canvas_position(id));
    scroll.update(id, |p| {
        p.owned = false;
        p.epoch += 1.0;
        p.position = position;
        p.target = position;
        p.velocity = (0.0, 0.0);
    });
}

fn resume_motion(input: &Input, id: InstanceId, position: V2, target: V2, velocity: V2) {
    input.scroll.set_motion(
        id,
        Motion {
            x: Some(Axis { position: position.0 as f64, velocity: velocity.0 as f64, target: target.0 as f64 }),
            y: Some(Axis { position: position.1 as f64, velocity: velocity.1 as f64, target: target.1 as f64 }),
        },
    );
}

fn refresh_presentation(engine: &Engine, input: &Input, state: &State, id: InstanceId) {
    let scroll = &input.scroll;
    let Some(current) = scroll.presented(id) else { return };
    let (max_x, max_y, direction, supported, position, paused_ok) = with_view_in(engine, input, state, |v| {
        let (max_x, max_y) = v.range(id);
        (max_x, max_y, v.direction(id), v.eligible(id, false), v.canvas_position(id), v.scrolling_disabled(id) && v.eligible(id, true))
    });
    if current.max_x != max_x
        || current.max_y != max_y
        || current.direction != direction
        || current.eligible != supported
        || current.position != position
    {
        // A disabled browser-owned scroller hands its last accepted spring back to the runtime,
        // where Step pauses it. Geometry or script-position changes still cancel.
        let paused = current.owned
            && current.eligible
            && !supported
            && paused_ok
            && current.max_x == max_x
            && current.max_y == max_y
            && current.direction == direction
            && current.position == position;
        reset_presentation(engine, input, state, id);
        if paused {
            resume_motion(input, id, position, current.target, current.velocity);
        }
    }
    scroll.update(id, |p| {
        p.max_x = max_x;
        p.max_y = max_y;
        p.direction = direction;
        p.eligible = supported;
    });
}

/// Scrolling.PropertyChanged (from the input's PropertyChanged hook)
pub(crate) fn property_changed(engine: &Engine, input: &Input, state: &mut State, id: InstanceId, name: NameId) {
    let scroll = &input.scroll;
    let n = &input.n;
    if name == n.ScrollingDirection || name == n.AbsoluteCanvasSize || name == n.AbsoluteWindowSize {
        scroll.bump_snapshot();
        return;
    }
    if name != n.CanvasPosition && name != n.ScrollingEnabled {
        return;
    }
    scroll.bump_snapshot();
    // A touch device shows a ScrollingFrame's own scroll bars when its CanvasPosition changes (a script's write, a drag,
    // a coast, a spring; measured P6e, input/touch.rs)
    if name == n.CanvasPosition && engine.options.profile.device.kind().touch() {
        input.touches.bar_activity(id, state.sched.now);
    }
    // Changed-value script writes cancel the wheel destination. Same-value assignments do not
    // notify this hook and leave it running, as measured in Studio.
    if name == n.CanvasPosition && scroll.motion_writing.get() != Some(id) && scroll.presentation_writing.get() != Some(id) {
        scroll.remove_motion(id);
    }
    if !scroll.enabled.get() || scroll.presented(id).is_none() {
        return;
    }
    if scroll.presentation_writing.get() != Some(id) && name == n.CanvasPosition {
        reset_presentation(engine, input, state, id);
    } else if name == n.ScrollingEnabled {
        crate::engine::layout::ensure_with_state(engine, state, id);
        refresh_presentation(engine, input, state, id);
    }
}

pub(crate) fn enable_presentation(input: &Input, engine: &Engine, enabled: bool) {
    let scroll = &input.scroll;
    scroll.init();
    if scroll.enabled.get() == enabled {
        return;
    }
    scroll.enabled.set(enabled);
    *scroll.pending.borrow_mut() = None;
    *scroll.snapshot_cache.borrow_mut() = None;
    scroll.bump_snapshot();
    scroll.sequence.set(-1.0);
    let ids: Vec<InstanceId> = scroll.presented.borrow().iter().map(|(id, _)| *id).collect();
    let state = engine.state.borrow();
    for id in ids {
        if state.dom.get(id).is_none() {
            continue;
        }
        reset_presentation(engine, input, &state, id);
        scroll.update(id, |p| p.sequence = -1.0);
    }
}

fn finite(value: Option<&Json>) -> Option<f64> {
    value.and_then(Json::as_f64).filter(|v| v.is_finite())
}

fn pair(value: Option<&Json>) -> Option<(f64, f64)> {
    let Some(Json::Array(items)) = value else { return None };
    if items.len() != 2 {
        return None;
    }
    let (a, b) = (finite(items.first())?, finite(items.get(1))?);
    (a.abs() <= 3.402823466e38 && b.abs() <= 3.402823466e38).then_some((a, b))
}

fn sequence(value: Option<&Json>) -> Option<f64> {
    finite(value).filter(|v| *v >= 0.0 && *v <= 9007199254740991.0 && *v == v.floor())
}

fn samples(packet: &Json) -> Vec<&Json> {
    match packet.get("scrolls") {
        Some(Json::Array(items)) => items.iter().collect(),
        Some(Json::Object(map)) => map.values().collect(),
        _ => Vec::new(),
    }
}

fn alive(engine: &Engine, id: InstanceId) -> bool {
    engine.state.borrow().dom.get(id).is_some()
}

fn ensure(engine: &Engine, id: InstanceId) {
    crate::engine::layout::ensure(engine, id);
}

/// Invalidates cached ScrollingFrame listings when a ScrollingFrame or any non-leaf subtree changes parent.
pub(crate) fn hierarchy_changed(state: &State, input: &Input, id: InstanceId) {
    let affects = state.dom.get(id).is_none_or(|instance| {
        Some(instance.class) == input.c.ScrollingFrame || !instance.children.is_empty()
    });
    if affects {
        input.scroll.bump_hierarchy();
    }
}

/// Applies a presentation packet; returns `(accepted, mutated)` where `mutated` is true only when
/// at least one ScrollingFrame's `CanvasPosition` was written or an owned scroller was released.
fn apply_presentation(cx: &Cx, packet: &Json, wheel_only: bool, commit_queued: bool) -> LuaResult<(bool, bool)> {
    let scroll = &cx.i.scroll;
    scroll.init();
    if !scroll.enabled.get() {
        return Ok((false, false));
    }
    let engine = cx.engine;
    let valid = packet.is_object()
        && packet.get("version").and_then(Json::as_f64) == Some(1.0)
        && sequence(packet.get("seq")).is_some()
        && matches!(packet.get("scrolls"), Some(Json::Array(_) | Json::Object(_)))
        && samples(packet).len() <= 256;
    if !valid || matches!(packet.get("scrolls"), Some(Json::Array(items)) if items.len() > 256) {
        let owned: Vec<InstanceId> = scroll.presented.borrow().iter().filter(|(_, p)| p.owned).map(|(id, _)| *id).collect();
        let mut released = false;
        for id in owned {
            if alive(engine, id) {
                reset_presentation(engine, cx.i, &engine.state.borrow(), id);
                released = true;
            }
        }
        return Ok((false, released));
    }
    let seq = sequence(packet.get("seq")).unwrap();
    if seq < scroll.sequence.get() {
        return Ok((false, false));
    }
    let list = samples(packet);
    let empty_samples = list.is_empty();
    let has_owned = scroll.presented.borrow().iter().any(|(_, p)| p.owned);
    if empty_samples && !has_owned {
        scroll.sequence.set(scroll.sequence.get().max(seq));
        return Ok((true, false));
    }
    let mut applied = false;
    let mut released = false;
    let included: FxHashSet<u64> = list
        .iter()
        .filter(|s| s.is_object())
        .filter_map(|s| sequence(s.get("id")))
        .map(|id| id as u64)
        .collect();
    // Each fresh packet is the complete ownership set; omitted scrollers return to runtime motion.
    if seq > scroll.sequence.get() && has_owned {
        // (only owned frames are released below; nothing in this loop makes another frame owned)
        let ids: Vec<InstanceId> = scroll.presented.borrow().iter().filter(|(_, p)| p.owned).map(|(id, _)| *id).collect();
        for id in ids {
            let Some(current) = scroll.presented(id) else { continue };
            let serial = engine.state.borrow().dom.get(id).map(|i| i.serial as u64);
            if !(current.owned && serial.is_none_or(|s| !included.contains(&s))) {
                continue;
            }
            if serial.is_none() {
                continue;
            }
            ensure(engine, id);
            refresh_presentation(engine, cx.i, &engine.state.borrow(), id);
            let Some(current) = scroll.presented(id) else { continue };
            if !current.owned {
                continue;
            }
            let (target, velocity) = (current.target, current.velocity);
            reset_presentation(engine, cx.i, &engine.state.borrow(), id);
            released = true;
            // Voluntary handoff preserves accepted wheel targets while the runtime resumes from its
            // authoritative pose. Invalid packets and programmatic resets do not.
            if eligible(cx, id) {
                let position = scroll.presented(id).map(|p| p.position).unwrap_or_default();
                resume_motion(cx.i, id, position, target, velocity);
            }
        }
    }
    for sample in list {
        let proxy = if sample.is_object() { sequence(sample.get("id")) } else { None }
            .and_then(|id| scroll.ids.borrow().get(&(id as u32)).copied().filter(|_| id <= u32::MAX as f64))
            .filter(|&id| alive(engine, id));
        let Some(id) = proxy else { continue };
        presentation_state(engine, cx.i, &engine.state.borrow(), id);
        ensure(engine, id);
        refresh_presentation(engine, cx.i, &engine.state.borrow(), id);
        let (epoch, position, velocity, target) =
            match (sequence(sample.get("epoch")), pair(sample.get("position")), pair(sample.get("velocity")), pair(sample.get("target"))) {
                (Some(e), Some(p), Some(v), Some(t)) => (e, p, v, t),
                _ => {
                    reset_presentation(engine, cx.i, &engine.state.borrow(), id);
                    continue;
                }
            };
        let current = scroll.presented(id).unwrap();
        if epoch != current.epoch || seq < current.sequence || (seq == current.sequence && !commit_queued) {
            continue;
        }
        if !current.eligible {
            reset_presentation(engine, cx.i, &engine.state.borrow(), id);
            continue;
        }
        let x = clamp(position.0, 0.0, current.max_x);
        let y = clamp(position.1, 0.0, current.max_y);
        let target_x = clamp(target.0, 0.0, current.max_x);
        let target_y = clamp(target.1, 0.0, current.max_y);
        scroll.update(id, |p| {
            p.owned = true;
            p.sequence = seq;
        });
        scroll.remove_motion(id);
        if !wheel_only {
            scroll.presentation_writing.set(Some(id));
            let value = cx.to_lua(&vector2(x, y));
            let result = value.and_then(|value| cx.assign(id, "CanvasPosition", value));
            scroll.presentation_writing.set(None);
            result?;
            let now = with_view(engine, cx.i, |v| v.canvas_position(id));
            scroll.update(id, |p| p.position = now);
        }
        scroll.update(id, |p| {
            p.target = (target_x as f32, target_y as f32);
            p.velocity = (if x == position.0 { velocity.0 as f32 } else { 0.0 }, if y == position.1 { velocity.1 as f32 } else { 0.0 });
        });
        applied = true;
    }
    scroll.sequence.set(scroll.sequence.get().max(seq));
    Ok((applied || empty_samples, applied || released))
}

/// Scrolling.ApplyPresentation(packet, phase)
pub(crate) fn apply_presentation_phase(cx: &Cx, packet: &Json, phase: &str) -> LuaResult<bool> {
    let scroll = &cx.i.scroll;
    scroll.init();
    match phase {
        "frame" => {
            if !scroll.enabled.get() {
                return Ok(false);
            }
            let pending_seq = scroll.pending.borrow().as_ref().filter(|p| p.is_object()).and_then(|p| sequence(p.get("seq")));
            let packet_seq = if packet.is_object() { sequence(packet.get("seq")) } else { None };
            if let (Some(pending), Some(seq)) = (pending_seq, packet_seq) {
                if seq < pending {
                    return Ok(false);
                }
            }
            *scroll.pending.borrow_mut() = if packet.is_null() { None } else { Some(packet.clone()) };
            Ok(true)
        }
        "wheel" => {
            let (accepted, _) = apply_presentation(cx, packet, true, false)?;
            if accepted {
                *scroll.pending.borrow_mut() = if packet.is_null() { None } else { Some(packet.clone()) };
            }
            Ok(accepted)
        }
        _ => Ok(apply_presentation(cx, packet, false, false)?.0),
    }
}

/// Scrolling.FlushPresentation
pub(crate) fn flush_presentation(cx: &Cx) -> LuaResult<bool> {
    let packet = cx.i.scroll.pending.borrow_mut().take();
    match packet {
        None => Ok(false),
        Some(packet) => {
            let (accepted, mutated) = apply_presentation(cx, &packet, false, true)?;
            Ok(if scroll_snapshot_cache() { mutated } else { accepted })
        }
    }
}

/// Whether the root of `id`'s tree is the DataModel (always, in an engine without one)
fn in_data_model(state: &State, id: InstanceId, game: Option<InstanceId>) -> bool {
    if game.is_none() {
        return true;
    }
    let mut current = id;
    while let Some(parent) = state.dom.get(current).and_then(|instance| instance.parent) {
        current = parent;
    }
    Some(current) == game
}

/// Scrolling.PresentationSnapshot
pub(crate) fn snapshot(cx: &Cx) -> Option<Json> {
    snapshot_with_cache(cx, scroll_snapshot_cache())
}

pub(crate) fn snapshot_with_cache(cx: &Cx, use_cache: bool) -> Option<Json> {
    let scroll = &cx.i.scroll;
    scroll.init();
    if !scroll.enabled.get() {
        return None;
    }
    let engine = cx.engine;
    let no_motions = scroll.motions.borrow().is_empty();
    if use_cache && no_motions {
        let state = engine.state.borrow();
        let guard = engine.layout().borrow();
        let layout = guard.as_ref()?;
        let game = state.collection.game;
        if game.is_some() {
            let hierarchy_version = scroll.hierarchy_version.get();
            let scroll_version = scroll.snapshot_version.get();
            if let Some(cached) = scroll.snapshot_cache.borrow().as_ref()
                && cached.game == game
                && cached.hierarchy_version == hierarchy_version
                && cached.layout_generation == layout.generation
                && cached.scroll_version == scroll_version
                && cached.frames.iter().all(|&(id, version)| {
                    state.dom.get(id).is_some_and(|i| !i.has(flags::DESTROYED))
                        && layout.record(id).map(|r| r.version) == version
                })
            {
                #[cfg(test)]
                scroll.snapshot_hits.set(scroll.snapshot_hits.get() + 1);
                let mut result = Map::with_capacity(3);
                result.insert("version".into(), json!(1));
                result.insert("seq".into(), number(scroll.sequence.get()));
                result.insert("scrolls".into(), Json::Array(cached.scrolls.clone()));
                return Some(Json::Object(result));
            }
        }
    }
    // (the ScrollingFrames in slot order, from the dom's class index rather than a walk over
    // every slot)
    // Only frames in the DataModel: a frame in a tree a script removed and still holds (a story that
    // rebuilds its UI and keeps the old one alive through its connections) cannot be scrolled or
    // drawn, and a client has no node for it. Listing them made every reply cost in proportion to
    // every ScrollingFrame the story ever made. Which frames are in the DataModel only changes when
    // a ScrollingFrame or a subtree that may hold one changes parent.
    let (game, hierarchy_version, layout_generation, tracked, frames) = {
        let mut state = engine.state.borrow_mut();
        let guard = engine.layout().borrow();
        let layout = guard.as_ref()?;
        let game = state.collection.game;
        let has_game = game.is_some();
        let version = if has_game && use_cache {
            scroll.hierarchy_version.get()
        } else {
            state.dom.structure_version
        };
        let mut listed = scroll.listed.borrow_mut();
        if !has_game || listed.as_ref().map(|(g, at, _)| (*g, *at)) != Some((has_game, version)) {
            let mut frames = cx.i.c.ScrollingFrame.map(|class| state.dom.instances_of_class(class)).unwrap_or_default();
            frames.retain(|&id| !state.dom.at(id).has(flags::DESTROYED) && in_data_model(&state, id, game));
            *listed = Some((has_game, version, frames));
        }
        let listed_frames = &listed.as_ref()?.2;
        let mut tracked = Vec::with_capacity(listed_frames.len());
        let mut frames = Vec::with_capacity(listed_frames.len());
        for &id in listed_frames {
            if state.dom.get(id).is_some_and(|i| !i.has(flags::DESTROYED)) {
                let record_version = layout.record(id).map(|r| r.version);
                tracked.push((id, record_version));
                if record_version.is_some() {
                    frames.push(id);
                }
            }
        }
        (game, version, layout.generation, tracked, frames)
    };
    let mut scrolls = Vec::with_capacity(frames.len());
    for id in frames {
        let state = engine.state.borrow();
        presentation_state(engine, cx.i, &state, id);
        refresh_presentation(engine, cx.i, &state, id);
        let current = scroll.presented(id).unwrap();
        let (position, mut velocity, mut target) = (current.position, current.velocity, current.target);
        if let Some(motion) = scroll.motion(id).filter(|_| !current.owned) {
            velocity = (
                motion.x.map_or(0.0, |a| a.velocity) as f32,
                motion.y.map_or(0.0, |a| a.velocity) as f32,
            );
            target = (
                motion.x.map_or(position.0 as f64, |a| a.target) as f32,
                motion.y.map_or(position.1 as f64, |a| a.target) as f32,
            );
        }
        let serial = state.dom.at(id).serial;
        let row = json!({
            "id": serial, "epoch": number(current.epoch), "seq": number(current.sequence),
            "position": [number(position.0 as f64), number(position.1 as f64)],
            "velocity": [number(velocity.0 as f64), number(velocity.1 as f64)],
            "target": [number(target.0 as f64), number(target.1 as f64)],
            "range": [number(current.max_x), number(current.max_y)],
            "direction": direction_name(engine, current.direction), "owned": current.owned, "enabled": current.eligible,
        });
        scrolls.push((serial, row));
    }
    scrolls.sort_by_key(|(serial, _)| *serial);
    let rows: Vec<Json> = scrolls.into_iter().map(|(_, row)| row).collect();
    if use_cache && game.is_some() && scroll.motions.borrow().is_empty() {
        *scroll.snapshot_cache.borrow_mut() = Some(CachedSnapshot {
            game,
            hierarchy_version,
            layout_generation,
            scroll_version: scroll.snapshot_version.get(),
            frames: tracked,
            scrolls: rows.clone(),
        });
    } else {
        *scroll.snapshot_cache.borrow_mut() = None;
    }
    let mut result = Map::with_capacity(3);
    result.insert("version".into(), json!(1));
    result.insert("seq".into(), number(scroll.sequence.get()));
    result.insert("scrolls".into(), Json::Array(rows));
    Some(Json::Object(result))
}

/// The axis target a new notch starts from: the running animation's target, else the position.
fn current_target(cx: &Cx, id: InstanceId, vertical: bool) -> f64 {
    let scroll = &cx.i.scroll;
    if scroll.enabled.get() {
        if let Some(p) = scroll.presented(id).filter(|p| p.owned) {
            return if vertical { p.target.1 as f64 } else { p.target.0 as f64 };
        }
    }
    if let Some(motion) = scroll.motion(id) {
        if let Some(axis) = if vertical { motion.y } else { motion.x } {
            return axis.target;
        }
    }
    let (x, y) = cx.vector2(id, cx.i.n.CanvasPosition);
    if vertical { y } else { x }
}

/// Whether `ancestor` is a strict ancestor of `descendant` in the DOM.
fn is_ancestor(engine: &Engine, ancestor: InstanceId, descendant: InstanceId) -> bool {
    let state = engine.state.borrow();
    let mut current = state.dom.get(descendant).and_then(|instance| instance.parent);
    while let Some(id) = current {
        if id == ancestor {
            return true;
        }
        current = state.dom.get(id).and_then(|instance| instance.parent);
    }
    false
}

/// Whether `id` has any ancestor ScrollingFrame (even if ScrollingEnabled = false).
/// Whether `id` has any ancestor ScrollingFrame that can scroll vertically (`ScrollingDirection != X`
/// and `max_y > 0`, even if `ScrollingEnabled = false` or already at its top/bottom; measured in
/// Studio 0.747.0.7471481). When true, an unshifted vertical wheel over a horizontal-only inner
/// frame does not scroll it horizontally and passes up to the outer frame instead.
fn has_vertical_ancestor(cx: &Cx, id: InstanceId) -> bool {
    let ancestors: Vec<InstanceId> = {
        let state = cx.engine.state.borrow();
        let mut out = Vec::new();
        let mut current = state.dom.get(id).and_then(|instance| instance.parent);
        while let Some(anc) = current {
            if state.dom.get(anc).is_some_and(|i| Some(i.class) == cx.i.c.ScrollingFrame) {
                out.push(anc);
            }
            current = state.dom.get(anc).and_then(|instance| instance.parent);
        }
        out
    };
    ancestors.into_iter().any(|anc| cx.enum_name(anc, cx.i.n.ScrollingDirection) != "X" && range(cx, anc).1 > 0.0)
}

/// The axis a vertical mouse wheel scrolls on `id` (`Some(true)` = Y, `Some(false)` = X, `None` =
/// cannot scroll with this wheel), as measured in a playing client (Studio 0.747.0.7471481):
///   - With Shift (LeftShift or RightShift): horizontal only (`ScrollingDirection != Y && max_x > 0`);
///     never falls back to Y, and ignores any vertical ancestor.
///   - Without Shift: vertical when `ScrollingDirection != X && max_y > 0` (never spills to X when Y
///     is at its end); otherwise horizontal when `ScrollingDirection != Y && max_x > 0` and no
///     ancestor ScrollingFrame is vertically scrollable.
fn wheel_axis(cx: &Cx, id: InstanceId, max_x: f64, max_y: f64, shift: bool) -> Option<bool> {
    let dir = cx.enum_name(id, cx.i.n.ScrollingDirection);
    let allows_y = dir != "X" && max_y > 0.0;
    let allows_x = dir != "Y" && max_x > 0.0;
    if shift {
        allows_x.then_some(false)
    } else if allows_y {
        Some(true)
    } else if allows_x && !has_vertical_ancestor(cx, id) {
        Some(false)
    } else {
        None
    }
}

/// Scrolling.Route: offers a vertical wheel of `notches` (+ = away from the user = up, `shift` =
/// LeftShift or RightShift held) to the ScrollingFrames of `list` (topmost first). Returns the
/// frame that took it, the frames tried that could not scroll and passed it on to a ScrollingFrame
/// around them (they fire a MouseWheel event of their own, measured), and the last frame tried.
pub(crate) fn route(cx: &Cx, list: &[InstanceId], notches: f64, shift: bool, taker: Option<&Json>) -> (Option<InstanceId>, Vec<InstanceId>, Option<InstanceId>) {
    let scroll = &cx.i.scroll;
    scroll.init();
    let mut preferred = None;
    if scroll.enabled.get() {
        if let Some(taker) = sequence(taker) {
            for &id in list {
                let serial = cx.engine.state.borrow().dom.get(id).map(|i| i.serial as f64);
                if serial == Some(taker) && scroll.presented(id).is_some_and(|p| p.owned) && eligible(cx, id) {
                    preferred = Some(id);
                    break;
                }
            }
        }
    }
    let mut failed = Vec::new();
    let mut tried: Option<InstanceId> = None;
    for &id in list {
        let is_frame = with_view(cx.engine, cx.i, |v| v.is_scrolling_frame(id));
        if !is_frame || cx.is_false(id, cx.i.n.ScrollingEnabled) {
            continue;
        }
        // Once a ScrollingFrame has been tried and failed (one with nothing to scroll too: measured, a 0.747 client, T1), only its
        // ancestor ScrollingFrames can take the passed-on wheel; unrelated siblings behind it do not (measured, Studio 0.747).
        if let Some(prev) = tried {
            if !is_ancestor(cx.engine, id, prev) {
                continue;
            }
            failed.push(prev);
        }
        let (max_x, max_y) = range(cx, id);
        // The browser already accumulated this notch; its selected recipient remains valid when
        // that new target reaches the boundary.
        if Some(id) == preferred {
            return (Some(id), failed, Some(id));
        }
        if let Some(vertical) = wheel_axis(cx, id, max_x, max_y, shift) {
            let max = if vertical { max_y } else { max_x };
            let target = current_target(cx, id, vertical);
            let wanted = target - notches * NOTCH_PIXELS;
            let clamped = clamp(wanted, 0.0, max);
            if (clamped - target).abs() > 1e-6 && preferred.is_none() {
                let owned = scroll.enabled.get() && scroll.presented(id).is_some_and(|p| p.owned);
                if !owned {
                    let mut motion = scroll.motion(id).unwrap_or_default();
                    let (position_x, position_y) = cx.vector2(id, cx.i.n.CanvasPosition);
                    if vertical {
                        let mut axis = motion.y.unwrap_or(Axis { position: position_y, velocity: 0.0, target: position_y });
                        axis.target = clamped;
                        motion.y = Some(axis);
                    } else {
                        let mut axis = motion.x.unwrap_or(Axis { position: position_x, velocity: 0.0, target: position_x });
                        axis.target = clamped;
                        motion.x = Some(axis);
                    }
                    scroll.set_motion(id, motion);
                }
                return (Some(id), failed, Some(id));
            }
            if preferred.is_some() && (clamped - target).abs() > 1e-6 {
                continue;
            }
        }
        // Cannot scroll on this frame: pass the wheel up only to ancestor ScrollingFrames (not unrelated siblings behind it;
        // measured, Studio 0.747), firing its own MouseWheel event once more when there is one (measured, T1).
        tried = Some(id);
    }
    (None, failed, tried)
}

/// Studio rounds each operation to float32; regrouping this closed form changes the trajectory.
pub fn step_axis(axis: &mut Axis, dt: f64) {
    spring_step(axis, dt, omega());
}

/// One step of the critically damped spring with `omega` (the wheel's 9 pi; a touch overscroll's spring back, 6 pi,
/// touch.rs), snapping within 1 px.
pub(crate) fn spring_step(axis: &mut Axis, dt: f64, omega: f64) {
    let dt = f32r(dt);
    let offset = f32r(axis.position - axis.target);
    let omega_dt = f32r(omega * dt);
    let decay = f32r((-omega_dt).exp());
    let blend = f32r(axis.velocity + f32r(omega * offset));
    let position_term = f32r(f32r(offset * f32r(1.0 + omega_dt)) + f32r(axis.velocity * dt));
    axis.position = f32r(axis.target + f32r(position_term * decay));
    axis.velocity = f32r(f32r(axis.velocity - f32r(omega * f32r(blend * dt))) * decay);
    if (axis.target - axis.position).abs() < SNAP_DISTANCE {
        axis.position = axis.target;
        axis.velocity = 0.0;
    }
}

/// Scrolling.Step: advances every smooth scroll by one frame and writes CanvasPosition (a normal
/// property write: change signals fire every frame, like in Studio).
pub(crate) fn step(cx: &Cx, dt: f64) -> LuaResult<()> {
    let scroll = &cx.i.scroll;
    flush_presentation(cx)?;
    let ids: Vec<InstanceId> = scroll.motions.borrow().iter().map(|(id, _)| *id).collect();
    for id in ids {
        let Some(mut motion) = scroll.motion(id) else { continue };
        if !cx.alive(id) {
            scroll.remove_motion(id);
            continue;
        }
        let current = cx.vector2(id, cx.i.n.CanvasPosition);
        // Layout can silently clamp CanvasPosition when no property listener exists. A forced
        // clamp cancels the destination just like a notified changed-value write.
        if motion.x.is_some_and(|a| a.position != current.0) || motion.y.is_some_and(|a| a.position != current.1) {
            scroll.remove_motion(id);
            continue;
        }
        // Disabling scrolling pauses the spring; enabling it resumes the same state.
        if cx.is_false(id, cx.i.n.ScrollingEnabled) {
            continue;
        }
        let (mut x, mut y) = current;
        let mut done = true;
        if let Some(axis) = motion.x.as_mut() {
            step_axis(axis, dt);
            x = axis.position;
            done = done && axis.position == axis.target;
        }
        if let Some(axis) = motion.y.as_mut() {
            step_axis(axis, dt);
            y = axis.position;
            done = done && axis.position == axis.target;
        }
        scroll.set_motion(id, motion);
        let next = (x as f32, y as f32);
        if next != (current.0 as f32, current.1 as f32) {
            scroll.motion_writing.set(Some(id));
            let value = cx.to_lua(&vector2(x, y));
            let result = value.and_then(|value| cx.assign(id, "CanvasPosition", value));
            scroll.motion_writing.set(None);
            result?;
        }
        if done {
            scroll.remove_motion(id);
        }
    }
    Ok(())
}

/// Scrolling.Stop
pub(crate) fn stop(cx: &Cx, id: InstanceId) {
    let scroll = &cx.i.scroll;
    scroll.remove_motion(id);
    cx.i.touches.forget(id);
    if scroll.enabled.get() && scroll.presented(id).is_some() && alive(cx.engine, id) {
        reset_presentation(cx.engine, cx.i, &cx.engine.state.borrow(), id);
    }
}

// Scroll bar thumbs, measured (tools/interaction/experiments/thumb.mjs; a sim client 0.747 for the least, faded and
// short-window thumbs, parity backlog SC-TINYBAR-INPUT): a press grabs the thumb where it is drawn (`thumb_length`, at
// floor((track - thumb) x CanvasPosition / max) along the track, render/scene_draw.rs), a faded-out bar's too; moving
// scrolls immediately by mouse delta x canvas / track (track = AbsoluteWindowSize along the bar), which is
// max / (track - thumb) only while the thumb is track^2 / canvas long; the drag continues outside the frame and clamps;
// a press on the track outside the thumb does nothing; dragging the content does nothing with a mouse.

enum Thumb {
    None,
    Track,
    Axis(bool, f64),
}

/// A scroll bar thumb's length (GUI px) along a track of `track` px over a canvas of `canvas` px, thickness `t`, as a
/// client draws it (render/scene_draw.rs bar_thumb) and takes presses on it: max(2t + 1, round(track^2 / canvas)), a
/// horizontal one no longer than its track. Measured in a sim client 0.747: a 40 px bar on a 200 px window over 1000 px
/// is grabbed up to 81 px from its start (80.5 grabs, 81.5 does not), and from 59.5 to 140.5 px scrolled half way; a
/// 12 px horizontal bar on a 30 px window up to 25 px, scrolled half way from 2.5 to 27.5 px.
fn thumb_length(track: f64, canvas: f64, t: f64, horizontal: bool) -> f64 {
    let thumb = (2.0 * t + 1.0).max((track * (track / canvas).min(1.0) + 0.5).floor());
    if horizontal { thumb.min(track.abs()) } else { thumb }
}

/// Where along its track a thumb starts: floor((track - thumb) x the scroll's progress), none when the thumb is longer
/// than its track (a vertical one stays at the track's start)
fn thumb_start(track: f64, thumb: f64, position: f64, max: f64) -> f64 {
    let progress = if max > 0.0 { (position / max).clamp(0.0, 1.0) } else { 0.0 };
    ((track - thumb).max(0.0) * progress).floor()
}

fn thumb_at(cx: &Cx, id: InstanceId, x: f64, y: f64) -> Thumb {
    let Some((rx, ry, rw, rh, bars)) = cx.record(id, |r| {
        let (x, y) = crate::engine::layout::absolute_position(r);
        (x, y, r.w, r.h, r.scroll_bars)
    }) else {
        return Thumb::None;
    };
    let Some(bars) = bars else { return Thumb::None };
    let thickness = bars.thickness;
    let n = &cx.i.n;
    let canvas = cx.vector2(id, n.AbsoluteCanvasSize);
    let window = cx.vector2(id, n.AbsoluteWindowSize);
    let position = cx.vector2(id, n.CanvasPosition);
    let (max_x, max_y) = range(cx, id);

    if bars.vertical && canvas.1 > 0.0 {
        let left = if bars.left { rx } else { rx + rw - thickness };
        if x >= left && x < left + thickness && y >= ry && y < ry + window.1 {
            let track = window.1;
            let thumb = thumb_length(track, canvas.1, thickness, false);
            let top = ry + thumb_start(track, thumb, position.1, max_y);
            if y >= top && y < top + thumb {
                return Thumb::Axis(true, canvas.1 / track);
            }
            return Thumb::Track;
        }
    }
    if bars.horizontal && canvas.0 > 0.0 {
        let top = ry + rh - thickness;
        let left0 = if bars.left && bars.vertical { rx + thickness + 1.0 } else { rx };
        if y >= top && y < top + thickness && x >= left0 && x < left0 + window.0 {
            let track = window.0;
            let thumb = thumb_length(track, canvas.0, thickness, true);
            let start = left0 + thumb_start(track, thumb, position.0, max_x);
            if x >= start && x < start + thumb {
                return Thumb::Axis(false, canvas.0 / track);
            }
            return Thumb::Track;
        }
    }
    Thumb::None
}

/// Whether (x, y) is on the thumb of `id`'s scroll bar, at its unturned place, clipped or not (measured, OT3: a thumb in a
/// clipped-away part of the frame is still grabbed)
pub(crate) fn on_thumb(cx: &Cx, id: InstanceId, x: f64, y: f64) -> bool {
    cx.is_scroller(id) && matches!(thumb_at(cx, id, x, y), Thumb::Axis(..))
}

/// Scrolling.Press: a left press grabs the thumb under it of the first frame of `thumbs`. True when it did, or when the
/// press landed on a bar's track of a ScrollingFrame of `list`.
pub(crate) fn press(cx: &Cx, thumbs: &[InstanceId], list: &[InstanceId], x: f64, y: f64) -> bool {
    for &id in thumbs {
        if let (true, Thumb::Axis(vertical, ratio)) = (cx.is_scroller(id), thumb_at(cx, id, x, y)) {
            let position = cx.vector2(id, cx.i.n.CanvasPosition);
            stop(cx, id);
            cx.i.scroll.thumbed.borrow_mut().insert(id, vertical);
            let start_mouse = if vertical { y } else { x };
            *cx.i.scroll.grabbed.borrow_mut() = Some(Grab {
                target: id,
                vertical,
                start_mouse,
                start_canvas: if vertical { position.1 } else { position.0 },
                last_mouse: start_mouse,
                ratio,
            });
            return true;
        }
    }
    list.iter().any(|&id| cx.is_scroller(id) && !matches!(thumb_at(cx, id, x, y), Thumb::None))
}

/// Whether a press ever held `id`'s thumb
pub(crate) fn thumbed(cx: &Cx, id: InstanceId) -> bool {
    cx.i.scroll.thumbed.borrow().contains_key(&id)
}

/// The ScrollingFrame whose thumb a press holds
pub(crate) fn grabbed(cx: &Cx) -> Option<InstanceId> {
    cx.i.scroll.grabbed.borrow().map(|grab| grab.target)
}

/// Where `id`'s canvas reaches from the frame's start along `vertical`'s axis: whether (x, y) is in it
fn along(cx: &Cx, id: InstanceId, vertical: bool, x: f64, y: f64) -> bool {
    let Some((left, top)) = cx.record(id, crate::engine::layout::absolute_position) else { return false };
    let canvas = cx.vector2(id, cx.i.n.AbsoluteCanvasSize);
    if vertical { y >= top && y <= top + canvas.1 } else { x >= left && x <= left + canvas.0 }
}

/// Whether (x, y) is along the bar of the thumb a press holds of `id`
pub(crate) fn along_bar(cx: &Cx, id: InstanceId, x: f64, y: f64) -> bool {
    let vertical = cx.i.scroll.thumbed.borrow().get(&id).copied().unwrap_or(true);
    along(cx, id, vertical, x, y)
}

/// Whether a left press `id` heard keeps a move to (x, y) from what is below the frame, as far as its place and canvas go
/// (measured in a 0.747 client, T1): from the frame's top to its canvas's height below it, while the canvas can scroll
/// further down (by the horizontal axis once the last thumb a press held was the horizontal bar's); ScrollingDirection,
/// Active and the thumb's thickness do not count
pub(crate) fn keeps(cx: &Cx, id: InstanceId, x: f64, y: f64) -> bool {
    if !cx.is_scroller(id) {
        return false;
    }
    let vertical = cx.i.scroll.thumbed.borrow().get(&id).copied().unwrap_or(true);
    let (max, position) = (range(cx, id), cx.vector2(id, cx.i.n.CanvasPosition));
    let left = if vertical { max.1 - position.1 } else { max.0 - position.0 };
    left > 1e-3 && along(cx, id, vertical, x, y)
}

/// The mouse at (x, y) moves the thumb it holds (measured in a 0.747 client, T1): by the mouse's way since it last did, the
/// canvas clamped at each step, and not while the mouse is before the frame's start or past its canvas's length
pub(crate) fn drag_thumb(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let Some(grab) = *cx.i.scroll.grabbed.borrow() else { return Ok(()) };
    if !cx.alive(grab.target) {
        *cx.i.scroll.grabbed.borrow_mut() = None;
        return Ok(());
    }
    if !along(cx, grab.target, grab.vertical, x, y) {
        return Ok(());
    }
    let mouse = if grab.vertical { y } else { x };
    if let Some(grab) = cx.i.scroll.grabbed.borrow_mut().as_mut() {
        grab.last_mouse = mouse;
    }
    let (max_x, max_y) = range(cx, grab.target);
    let position = cx.vector2(grab.target, cx.i.n.CanvasPosition);
    let delta = (mouse - grab.last_mouse) * grab.ratio;
    let next = if grab.vertical {
        vector2(position.0, clamp(position.1 + delta, 0.0, max_y))
    } else {
        vector2(clamp(position.0 + delta, 0.0, max_x), position.1)
    };
    let value = cx.to_lua(&next)?;
    cx.assign(grab.target, "CanvasPosition", value)
}

/// A finger moves the thumb it holds (Scrolling.Drag)
pub(crate) fn drag(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let Some(grab) = *cx.i.scroll.grabbed.borrow() else { return Ok(()) };
    if !cx.alive(grab.target) {
        *cx.i.scroll.grabbed.borrow_mut() = None;
        return Ok(());
    }
    let (max_x, max_y) = range(cx, grab.target);
    let position = cx.vector2(grab.target, cx.i.n.CanvasPosition);
    let next = if grab.vertical {
        vector2(position.0, clamp(grab.start_canvas + (y - grab.start_mouse) * grab.ratio, 0.0, max_y))
    } else {
        vector2(clamp(grab.start_canvas + (x - grab.start_mouse) * grab.ratio, 0.0, max_x), position.1)
    };
    let value = cx.to_lua(&next)?;
    cx.assign(grab.target, "CanvasPosition", value)
}

/// Scrolling.Release
pub(crate) fn release(cx: &Cx) {
    *cx.i.scroll.grabbed.borrow_mut() = None;
}
