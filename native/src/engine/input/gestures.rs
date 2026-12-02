//! Touch gestures: UserInputService's TouchTap, TouchLongPress, TouchPan, TouchPinch, TouchRotate, TouchSwipe and TouchDrag,
//! as a client recognizes them in its input step and fires them in its PreRender step (U14B: measured in Studio 0.747 sim
//! clients on the frame clock with their gestures on, two sessions equal on every line; data/studio/touch-gestures/, the
//! tests input::tests::touch_gestures_*). TouchTapInWorld never fired there, and fires none here.
//!
//! Each touch event goes to every recognizer as it is handled (touch.rs: a finger's down and lift as they come, its moves at
//! the frame's input step), and what they recognize waits in a queue that fires just before RenderStepped. A frame's moves
//! run the two-finger recognizers (pinch, pan, rotate) only at its last move; the centroid follows every event. Positions
//! are the InputObject's (the inset taken off); numbers are single precision, as the client's.
//!
//! The rules (`dispatch` and the recognizers below hold them):
//! - TouchTap: a finger lifted within 0.2 s of coming down, less than 5 px from where it came down, waits; the waiting
//!   ones fire as one tap when the last finger lifts (or at an event 0.2 s after the newest one came down), positions in
//!   the order they came down; a finger coming down while one waits drops them. Its gameProcessedEvent is the lift's.
//! - TouchLongPress: the first finger down (positions: it alone), still within 5 px of where it came down, begins 0.5 s
//!   after it came down: at the frame's start, or at any event of it; it changes at each event after, ends when that
//!   finger lifts. A later finger lifting may begin it again for the finger that is then first.
//! - TouchPan: the fingers' centroid's travel since the first came down (kept continuous as fingers come and go) begins
//!   past 120 px squared; then each event's centroid step is a velocity sample. It ends when the last finger lifts.
//! - TouchPinch: two or more fingers; their spread (twice the mean offset from the centroid, per axis) begins 10 px from
//!   where the second finger came down; scale is spread over that; each event's spread step over it is a sample.
//! - TouchRotate: the angle of the first finger from the second (atan2), begun 5 degrees from where the second came
//!   down; rotation is that difference, not wrapped; its samples are the wrapped steps, never cleared between gestures.
//! - Velocities: a recognizer's last 9 samples (a sample less than 16 ms after the one before takes its place), their sum
//!   over the time from the first to the last (in float ms).
//! - TouchDrag fires once a pan's velocity passes 45000 px²/s², TouchSwipe once at its end if it passes it then; their
//!   direction is the velocity's larger axis (a tie goes vertical), numberOfTouches 1.
//! - The GUI: each gesture has a point, the mean of its positions (a swipe's and a drag's: where the pan began). The
//!   topmost Active GuiObject there (handlers or not; it does not pass the gesture to the objects below) gets the
//!   gesture's own signal (its TouchTap, TouchLongPress, TouchPan, TouchPinch, TouchRotate or TouchSwipe) just before
//!   UserInputService's, which reads gameProcessedEvent true. A tap finds it in any ScreenGui; the other gestures only in
//!   a ScreenGui where a script has connected a GuiObject's gesture signal (from then on, even once disconnected; a
//!   ScreenGui no script did reads false and gets none).

use std::cell::RefCell;
use std::collections::VecDeque;

use mlua::prelude::*;

use super::Cx;
use crate::engine::{InstanceId, value::Value};

const SAMPLES: usize = 9;
const SAMPLE_MERGE_MS: f64 = 16.0;
const TAP_SECONDS: f64 = 0.2;
const STILL: f32 = 25.0;
const PRESS_SECONDS: f64 = 0.5;
const PAN_START: f32 = 120.0;
const FLICK: f32 = 45000.0;
const PINCH_START: f32 = 10.0;
const ROTATE_START: f64 = 0.087_266_388_888_888_88;
/// Times this close count as equal: the client's frame clock (100 ns ticks) put a lift exactly 12 frames after the
/// touch-down inside the tap's 0.2 s, and a hold of exactly 30 frames at the long press's 0.5 s
const CLOCK_SLACK: f64 = 1e-6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Begin,
    Change,
    End,
}

/// A recognizer's state (the client's numbers: Begin 0, Change 1, End 2, Cancel 3, idle 4)
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum State {
    Begin,
    Change,
    End,
    Cancel,
    #[default]
    Idle,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Begin => "Begin",
            State::Change => "Change",
            State::End => "End",
            State::Cancel => "Cancel",
            State::Idle => "None",
        }
    }

    /// After an event: a begun gesture goes on changing, an ended one rests
    fn next(self) -> State {
        match self {
            State::Begin => State::Change,
            State::End => State::Idle,
            state => state,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Record {
    id: u32,
    start: (f32, f32),
    at: (f32, f32),
    time: f64,
}

impl Record {
    fn still(&self) -> bool {
        let (dx, dy) = (self.start.0 - self.at.0, self.start.1 - self.at.1);
        dx * dx + dy * dy < STILL
    }
}

/// A recognizer's velocity samples: (dx, dy, time)
#[derive(Default)]
struct Samples(VecDeque<(f32, f32, f64)>);

impl Samples {
    fn add(&mut self, dx: f32, dy: f32, time: f64) {
        if self.0.back().is_some_and(|&(_, _, last)| SAMPLE_MERGE_MS > (time - last) * 1000.0) {
            self.0.pop_back();
        }
        if self.0.len() == SAMPLES {
            self.0.pop_front();
        }
        self.0.push_back((dx, dy, time));
    }

    fn velocity(&self) -> (f32, f32) {
        let (Some(first), Some(last)) = (self.0.front(), self.0.back()) else { return (0.0, 0.0) };
        if self.0.len() < 2 {
            return (0.0, 0.0);
        }
        let dt = ((last.2 - first.2) * 1000.0) as f32 / 1000.0;
        if dt == 0.0 {
            return (0.0, 0.0);
        }
        let (mut x, mut y) = (0.0f32, 0.0f32);
        for &(dx, dy, _) in &self.0 {
            x += dx;
            y += dy;
        }
        (x / dt, y / dt)
    }
}

#[derive(Clone, Debug)]
enum Kind {
    Tap,
    Press,
    Pan { translation: (f32, f32), velocity: (f32, f32) },
    Pinch { scale: f32, velocity: f32 },
    Rotate { rotation: f32, velocity: f32 },
    Swipe((f32, f32)),
    Drag((f32, f32)),
}

#[derive(Clone, Debug)]
struct Event {
    kind: Kind,
    positions: Vec<(f32, f32)>,
    state: State,
}

#[derive(Default)]
struct Inner {
    /// The fingers down, in the order they came down
    touches: Vec<Record>,
    /// Lifted fingers waiting to be a tap
    taps: Vec<Record>,
    tap: State,
    press: State,
    pan: State,
    pinch: State,
    rotate: State,
    dragged: bool,
    swiped: bool,
    /// The pan's origin and the centroid at the last event
    origin: (f32, f32),
    last: (f32, f32),
    pinch_base: f32,
    pinch_last: f32,
    rotate_base: f32,
    rotate_last: f32,
    pan_samples: Samples,
    pinch_samples: Samples,
    rotate_samples: Samples,
    queue: Vec<Event>,
    /// The last frame whose start the long press checked
    checked: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Gestures {
    inner: RefCell<Inner>,
    /// The ScreenGuis (roots) a script connected a GuiObject's gesture signal in
    listening: RefCell<rustc_hash::FxHashSet<InstanceId>>,
}

impl Gestures {
    /// The start of frame `frame`'s touch handling (once a frame, before its first touch event): a still first finger held
    /// 0.5 s begins the long press
    pub fn frame_start(&self, frame: u64, time: f64) {
        let mut s = self.inner.borrow_mut();
        if s.checked == Some(frame) {
            return;
        }
        s.checked = Some(frame);
        let Some(&first) = s.touches.first() else { return };
        if s.press == State::Idle && first.still() && time - first.time >= PRESS_SECONDS - CLOCK_SLACK {
            s.press = State::Begin;
        }
        if s.press == State::Begin {
            s.queue.push(Event { kind: Kind::Press, positions: vec![first.at], state: State::Begin });
            s.press = State::Change;
        }
    }

    /// Finger `id`'s event at `at` (InputObject coordinates) and time `time`; `last` when it is the frame's last move
    /// (a move that is not runs no two-finger recognizer)
    pub fn dispatch(&self, id: u32, phase: Phase, at: (f32, f32), time: f64, last: bool) {
        let mut guard = self.inner.borrow_mut();
        let s = &mut *guard;
        if phase == Phase::Begin {
            s.touches.push(Record { id, start: at, at, time });
        }
        let Some(index) = s.touches.iter().position(|t| t.id == id) else { return };
        s.touches[index].at = at;
        let ending = phase == Phase::End;
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        for t in s.touches.iter().filter(|t| !(ending && t.id == id)) {
            sx += t.at.0;
            sy += t.at.1;
        }
        let count = s.touches.len() - usize::from(ending);
        let centroid = if count > 0 { (sx / count as f32, sy / count as f32) } else { at };
        let positions: Vec<(f32, f32)> = s.touches.iter().map(|t| t.at).collect();
        if phase == Phase::Begin && s.touches.len() == 1 {
            s.tap = State::Idle;
            s.press = State::Idle;
            s.pinch = State::Idle;
            s.pan = State::Idle;
            s.rotate = State::Idle;
            s.dragged = false;
            s.swiped = false;
            s.origin = centroid;
            s.last = centroid;
        } else if phase == Phase::Begin || ending {
            s.origin = ((centroid.0 - s.last.0) + s.origin.0, (centroid.1 - s.last.1) + s.origin.1);
        }
        let translation = (centroid.0 - s.origin.0, centroid.1 - s.origin.1);
        let record = s.touches[index];
        s.tap(record, phase, time);
        s.long_press(id, phase, time);
        if phase != Phase::Change || last {
            s.pinch(id, phase, centroid, &positions, time);
            s.pan(phase, centroid, translation, &positions, time);
            s.rotate(id, phase, &positions, time);
        }
        if ending {
            s.touches.remove(index);
        }
        s.last = centroid;
    }

    /// PreRender: the queued gestures fire, in the order they came: each to the GuiObject it lands on, then to
    /// UserInputService
    pub fn fire(&self, cx: &Cx) -> LuaResult<()> {
        let events = std::mem::take(&mut self.inner.borrow_mut().queue);
        let n = &cx.i.n;
        for event in events {
            let state = cx.item("UserInputState", event.state.name());
            let list = positions(cx, &event.positions)?;
            let (signal, args) = match event.kind {
                Kind::Tap => (n.TouchTap, vec![list]),
                Kind::Press => (n.TouchLongPress, vec![list, state]),
                Kind::Pan { translation, velocity } => (n.TouchPan, vec![list, vector2(translation), vector2(velocity), state]),
                Kind::Pinch { scale, velocity } => {
                    (n.TouchPinch, vec![list, Value::Number(scale as f64), Value::Number(velocity as f64), state])
                }
                Kind::Rotate { rotation, velocity } => {
                    (n.TouchRotate, vec![list, Value::Number(rotation as f64), Value::Number(velocity as f64), state])
                }
                Kind::Swipe(velocity) => (n.TouchSwipe, vec![direction(cx, velocity), Value::Number(1.0)]),
                Kind::Drag(velocity) => (n.TouchDrag, vec![direction(cx, velocity), Value::Number(1.0)]),
            };
            let target = self.target(cx, &event);
            if let Some(target) = target.filter(|_| !matches!(event.kind, Kind::Drag(_))) {
                cx.fire(target, signal, args.clone());
                crate::engine::scheduler::flush_deferred(cx.lua, cx.engine)?;
            }
            let mut args = args;
            args.push(Value::Bool(target.is_some()));
            cx.fire_uis(signal, args);
            crate::engine::scheduler::flush_deferred(cx.lua, cx.engine)?;
        }
        Ok(())
    }

    /// The topmost Active GuiObject at the gesture's point (the mean of its positions): any for a tap, else one in a
    /// ScreenGui where a script connected a GuiObject's gesture signal
    fn target(&self, cx: &Cx, event: &Event) -> Option<InstanceId> {
        let count = event.positions.len();
        if count == 0 {
            return None;
        }
        let (mut x, mut y) = (0.0f32, 0.0f32);
        for &(px, py) in &event.positions {
            x += px;
            y += py;
        }
        let (x, y) = ((x / count as f32) as f64, (y / count as f32) as f64);
        let tap = matches!(event.kind, Kind::Tap);
        cx.hit_list(x, y + cx.inset()).into_iter().filter(|&id| cx.is_true(id, cx.i.n.Active)).find(|&id| tap || self.listens(cx, cx.root_of(id)))
    }

    /// Whether a script connected a GuiObject's gesture signal in ScreenGui `root` (sticky: the client goes on after a
    /// disconnect; this looks at the handlers there are when a gesture comes)
    fn listens(&self, cx: &Cx, root: InstanceId) -> bool {
        if self.listening.borrow().contains(&root) {
            return true;
        }
        let n = &cx.i.n;
        let names = [n.TouchTap, n.TouchLongPress, n.TouchPan, n.TouchPinch, n.TouchRotate, n.TouchSwipe];
        let found = {
            let state = cx.engine.state.borrow();
            let mut stack = vec![root];
            let mut found = false;
            while let Some(id) = stack.pop() {
                let Some(instance) = state.dom.get(id) else { continue };
                if instance.has_cold()
                    && instance.cold().signals.as_ref().is_some_and(|signals| {
                        names.iter().any(|&name| signals.event(name).is_some_and(|signal| state.signals.has_handlers(signal)))
                    })
                {
                    found = true;
                    break;
                }
                stack.extend(instance.children.iter().copied());
            }
            found
        };
        if found {
            self.listening.borrow_mut().insert(root);
        }
        found
    }
}

impl Inner {
    /// Queues a gesture; a pan's change after a queued pan only moves that one's last position (the client's queue)
    fn push(&mut self, event: Event) {
        if matches!(event.kind, Kind::Pan { .. })
            && event.state == State::Change
            && let Some(queued) = self.queue.last_mut().filter(|e| matches!(e.kind, Kind::Pan { .. }))
            && let (Some(slot), Some(&at)) = (queued.positions.last_mut(), event.positions.last())
        {
            *slot = at;
            return;
        }
        self.queue.push(event);
    }

    fn tap(&mut self, record: Record, phase: Phase, time: f64) {
        let ending = phase == Phase::End;
        if ending && record.still() && TAP_SECONDS + CLOCK_SLACK > time - record.time {
            self.taps.push(record);
            self.tap = State::Begin;
        }
        if self.tap != State::Idle {
            if phase == Phase::Begin {
                self.tap = State::Cancel;
            }
            if self.taps.last().is_some_and(|t| time - t.time >= TAP_SECONDS + CLOCK_SLACK) {
                self.tap = State::End;
            }
            if self.touches.len() == 1 && ending {
                self.tap = State::End;
            }
        }
        if self.tap == State::End {
            let positions = self.taps.iter().map(|t| t.at).collect();
            self.push(Event { kind: Kind::Tap, positions, state: State::End });
        }
        if matches!(self.tap, State::End | State::Cancel) {
            self.taps.clear();
            self.tap = State::Idle;
        }
    }

    fn long_press(&mut self, id: u32, phase: Phase, time: f64) {
        let first = self.touches[0];
        if self.press != State::Idle && first.id == id && phase == Phase::End {
            self.press = State::End;
        }
        if phase != Phase::Begin && self.press == State::Idle && first.still() && time - first.time >= PRESS_SECONDS - CLOCK_SLACK {
            self.press = State::Begin;
        }
        if self.press == State::Idle {
            return;
        }
        let state = self.press;
        self.push(Event { kind: Kind::Press, positions: vec![first.at], state });
        self.press = state.next();
    }

    fn pan(&mut self, phase: Phase, centroid: (f32, f32), translation: (f32, f32), positions: &[(f32, f32)], time: f64) {
        if self.pan == State::Idle {
            if translation.0 * translation.0 + translation.1 * translation.1 > PAN_START {
                self.pan = State::Begin;
            } else {
                return;
            }
        }
        if self.touches.len() == 1 && phase == Phase::End {
            self.pan = State::End;
        }
        self.pan_samples.add(centroid.0 - self.last.0, centroid.1 - self.last.1, time);
        let velocity = self.pan_samples.velocity();
        let state = self.pan;
        self.push(Event { kind: Kind::Pan { translation, velocity }, positions: positions.to_vec(), state });
        let flick = velocity.0 * velocity.0 + velocity.1 * velocity.1 > FLICK;
        if !self.dragged && flick {
            self.dragged = true;
            self.push(Event { kind: Kind::Drag(velocity), positions: vec![self.origin], state });
        }
        if state == State::End && !self.swiped && flick {
            self.swiped = true;
            self.push(Event { kind: Kind::Swipe(velocity), positions: vec![self.origin], state });
        }
        if state == State::End {
            self.pan_samples.0.clear();
        }
        self.pan = state.next();
    }

    /// The fingers taken by a two-finger recognizer: all but a lifting one while more than two are down
    fn kept(&self, id: u32, phase: Phase) -> impl Iterator<Item = &Record> {
        let exclude = self.touches.len() > 2 && phase == Phase::End;
        self.touches.iter().filter(move |t| !(exclude && t.id == id))
    }

    fn pinch(&mut self, id: u32, phase: Phase, centroid: (f32, f32), positions: &[(f32, f32)], time: f64) {
        let n = self.touches.len();
        if n < 2 {
            return;
        }
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        let mut count = 0usize;
        for t in self.kept(id, phase) {
            sx += (t.at.0 - centroid.0).abs();
            sy += (t.at.1 - centroid.1).abs();
            count += 1;
        }
        let (mx, my) = (sx / count as f32 * 2.0, sy / count as f32 * 2.0);
        let spread = (mx * mx + my * my).sqrt();
        if phase == Phase::Begin && n == 2 {
            self.pinch_base = spread;
            self.pinch_last = spread;
        }
        if phase == Phase::Begin || phase == Phase::End {
            self.pinch_base += spread - self.pinch_last;
        }
        if phase == Phase::Change && self.pinch == State::Idle && (spread - self.pinch_base).abs() > PINCH_START {
            self.pinch = State::Begin;
        }
        if self.pinch != State::Idle {
            if n == 2 && phase == Phase::End {
                self.pinch = State::End;
            }
            let base = self.pinch_base;
            let scale = spread / base;
            let step = if base == 0.0 { 0.0 } else { (spread - self.pinch_last) / base };
            self.pinch_samples.add(step, 0.0, time);
            let velocity = self.pinch_samples.velocity().0;
            let state = self.pinch;
            self.push(Event { kind: Kind::Pinch { scale, velocity }, positions: positions.to_vec(), state });
            if state == State::End {
                self.pinch_samples.0.clear();
            }
            self.pinch = state.next();
        }
        self.pinch_last = spread;
    }

    fn rotate(&mut self, id: u32, phase: Phase, positions: &[(f32, f32)], time: f64) {
        let n = self.touches.len();
        if n < 2 {
            return;
        }
        let (a, b) = {
            let mut kept = self.kept(id, phase);
            match (kept.next().map(|t| t.at), kept.next().map(|t| t.at)) {
                (Some(a), Some(b)) => (a, b),
                _ => return,
            }
        };
        let angle = (a.1 - b.1).atan2(a.0 - b.0);
        if phase == Phase::Begin && n == 2 {
            self.rotate_base = angle;
            self.rotate_last = angle;
        }
        if phase == Phase::Begin || phase == Phase::End {
            self.rotate_base += angle - self.rotate_last;
        }
        if phase == Phase::Change && self.rotate == State::Idle && ((angle - self.rotate_base).abs() as f64) > ROTATE_START {
            self.rotate = State::Begin;
        }
        if self.rotate != State::Idle {
            if n == 2 && phase == Phase::End {
                self.rotate = State::End;
            }
            let rotation = angle - self.rotate_base;
            let mut from = self.rotate_last;
            let turn = (angle - from) as f64;
            if turn > std::f64::consts::PI {
                from += std::f32::consts::TAU;
            } else if -std::f64::consts::PI > turn {
                from -= std::f32::consts::TAU;
            }
            self.rotate_samples.add(angle - from, 0.0, time);
            let velocity = self.rotate_samples.velocity().0;
            let state = self.rotate;
            self.push(Event { kind: Kind::Rotate { rotation, velocity }, positions: positions.to_vec(), state });
            self.rotate = state.next();
        }
        self.rotate_last = angle;
    }
}

fn vector2(v: (f32, f32)) -> Value {
    Value::Vector2(rbx_dom_weak::types::Vector2::new(v.0, v.1))
}

/// A list of Vector2, as the signals pass them
fn positions(cx: &Cx, list: &[(f32, f32)]) -> LuaResult<Value> {
    let table = cx.lua.create_table()?;
    for &p in list {
        table.raw_push(cx.to_lua(&vector2(p))?)?;
    }
    Ok(Value::Lua(Box::new(LuaValue::Table(table))))
}

/// The client's swipe and drag direction: the velocity's larger axis, a tie going vertical
fn direction(cx: &Cx, (x, y): (f32, f32)) -> Value {
    let name = if x.abs() > y.abs() {
        if x > 0.0 { "Right" } else { "Left" }
    } else if y > 0.0 {
        "Down"
    } else {
        "Up"
    };
    cx.item("SwipeDirection", name)
}
