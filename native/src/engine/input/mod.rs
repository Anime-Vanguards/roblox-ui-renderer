//! Input emulation (port of `runtime/input/init.luau`): hit-testing, GuiObject / GuiButton / TextBox
//! / ScrollingFrame input and UserInputService / legacy Mouse state, following rules measured in
//! Roblox Studio (notes/interaction.md, experiments in tools/interaction/) and, where a 0.747 client
//! differs, the client's (input across ScreenGuis: walk.rs).
//!
//!   install(engine)                once, from Engine.Start after the layout (lua::globals::start)
//!   dispatch(lua, engine, &event)  one input event in logical viewport pixels (session.rs, story.rs
//!                                  timelines, UserInputService:CreateVirtualInput):
//!     {type="move", x, y, finger?}  {type="down"|"up", button=1|2|3, x, y, finger?}  {type="leave"}
//!     (finger: 0-9, a touch device's finger, touch.rs; other devices ignore it)
//!     {type="wheel", notches (+1 = one notch away from the user) | dy (px, 100 per notch), x, y}
//!     {type="key", key=<Enum.KeyCode name>, down, shift?, ctrl?, alt?}  {type="text", text}
//!     {type="paste", text}  {type="stick", x, y, stick=1|2}  (a gamepad thumbstick's position, y up)
//!
//! Handlers run deferred like the engine's signals, in firing order; the deferred queue is flushed
//! after every event (measured: a FocusLost handler for a click sees the click's input still in
//! state Begin although the release came in the same frame).
//!
//! State lives in [`Input`] (`engine.input`), in cells borrowed only briefly: nothing is borrowed
//! across a property write (its hooks come back here), a Luau call or a deferred flush.
//! Iteration over the Luau runtime's hash tables keyed by instances (Touched, Motions, Presented,
//! KeysDown) follows insertion order here; the Luau order depends on addresses.

pub mod actions;
mod context_actions;
pub mod drag;
mod gestures;
pub mod hit;
pub mod navigation;
pub mod scrolling;
pub mod textbox;
mod touch;
pub mod touch_buttons;
mod walk;
pub mod world;

#[cfg(test)]
mod tests;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use mlua::prelude::*;
use rbx_dom_weak::types as dom;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value as Json, json};

use crate::engine::GuiEngine;
use self::hit::{Area, Under};
use super::{
    ClassId, Engine, InstanceId, NameId, Reflection, State,
    dom::flags,
    instance as core,
    lua::{Args, Flow, Ret, convert, enum_item_value, instance_value, none, raise, values},
    reflection::EnumItemId,
    profile,
    scheduler::{self, Phase},
    services::{self, GetterFn, Method, MethodFn, SetterFn},
    signal::SignalId,
    styled,
    value::{Str, Value},
};

macro_rules! names {
    ($($field:ident),* $(,)?) => {
        /// Property / event / method names the input reads (interned once).
        #[allow(non_snake_case)]
        pub struct Names { $(pub $field: NameId,)* }
        impl Names {
            fn new(r: &Reflection) -> Names {
                Names { $($field: r.name_id(stringify!($field)).unwrap_or(NameId::MAX),)* }
            }
        }
    };
}

names!(
    Name, UserInputType, UserInputState, KeyCode, Position, Delta, Active, GuiState, Interactable, ZIndex,
    ZIndexBehavior, Rotation, ClipsDescendants, Enabled, DisplayOrder, ScrollingEnabled, ScrollingDirection,
    AbsoluteCanvasSize, AbsoluteWindowSize, CanvasPosition, Text, CursorPosition, SelectionStart, ClearTextOnFocus,
    TextEditable, MultiLine, TextXAlignment, TextYAlignment, PlaceholderColor3, TextColor3, BackgroundColor3,
    AutoButtonColor, PressedImage, HoverImage, SelectedObject, Draggable, DragStyle, DragAxis, BoundingUI,
    MinDragTranslation, MaxDragTranslation, ResponseStyle, DragUDim2, Visible, MouseMoved, InputChanged, MouseLeave,
    InputEnded, MouseEnter, InputBegan, MouseButton1Down, MouseButton2Down, MouseButton1Click, MouseButton1Up,
    Activated, MouseButton2Click, SecondaryActivated, MouseButton2Up, MouseWheelForward, MouseWheelBackward,
    LastInputTypeChanged, SelectionLost, SelectionGained, Focused, FocusLost, TextBoxFocused, TextBoxFocusReleased,
    DragBegin, DragStopped, DragStart, DragContinue, DragEnd, GetMouseLocation, GetMouseDelta, IsMouseButtonPressed,
    GetMouseButtonsPressed, IsKeyDown, GetKeysPressed, GetFocusedTextBox, GetLastInputType, CreateVirtualInput,
    IsModifierKeyDown, GetGuiObjectsAtPosition, ScrollToTop, GetScrollVelocity, GetSampledInertialVelocity,
    ResetScrollVelocity, ClearInertialScrolling, CaptureFocus, ReleaseFocus, IsFocused,
    BindAction, BindActionAtPriority, UnbindAction, UnbindAllActions, SetTitle, SetPosition, SetImage, SetDescription,
    GetBoundActionInfo, GetAllBoundActionInfo, Select, Selectable, SelectionOrder, PreferredInput,
    IsGamepadButtonDown, GetGamepadConnected, GetImageForKeyCode, MouseIcon, MouseIconEnabled,
    MinDragAngle, MaxDragAngle, DragRotation, TouchStarted, TouchMoved, TouchEnded, AutomaticSize,
    SelectionChanged, GuiNavigationEnabled, AutoSelectGuiEnabled, ElasticBehavior, GetButton, TouchControlsEnabled,
    ModalEnabled, TouchTap, TouchLongPress, TouchPan, TouchPinch, TouchRotate, TouchSwipe, TouchDrag,
    PointerAction, MouseBehavior, MouseDeltaSensitivity,
    Adornee, AlwaysOnTop, MaxDistance, StudsOffset, ExtentsOffset, StudsOffsetWorldSpace, ExtentsOffsetWorldSpace, SizeOffset,
    Size, CFrame, FieldOfView, PrimaryPart, PivotOffset, WorldPivot,
);

macro_rules! classes {
    ($($field:ident),* $(,)?) => {
        #[allow(non_snake_case)]
        pub struct Classes { $(pub $field: Option<ClassId>,)* }
        impl Classes {
            fn new(r: &Reflection) -> Classes {
                Classes { $($field: r.class_id(stringify!($field)),)* }
            }
        }
    };
}

classes!(
    GuiObject, GuiButton, TextBox, ScrollingFrame, ImageButton, CanvasGroup, ScreenGui, LayerCollector, Folder,
    UIDragDetector, InputObject, GuiBase2d, UIComponent, UIBase, CoreGui, StarterGui, Players, PlayerGui, PluginGui,
    DockWidgetPluginGui, UserInputService, GuiService, BasePlayerGui, ContextActionService, TextLabel, InputAction,
    TextButton, UIListLayout, UIGridLayout, UIPageLayout, UITableLayout, UIStroke, UIGradient, UIShadow,
    BillboardGui, BasePart, Attachment, Model, Workspace,
);

/// The latest mouse position (GetMouseLocation); the hover state follows it once per frame
/// (processed = where it was last applied, pending = a newer position waits for the frame).
#[derive(Clone, Copy, Default)]
struct Mouse {
    x: f64,
    y: f64,
    inside: bool,
    /// True once any pointer event positioned the cursor inside the viewport, until `leave`.
    positioned: bool,
    processed_x: f64,
    processed_y: f64,
    pending: bool,
    /// Relative motion (a `move` of `dx`, `dy`: a mouse the window locks) waiting for the frame's input phase
    relative: (f64, f64),
    relative_pending: bool,
    /// The frame's motion while UserInputService.MouseBehavior locks the mouse (GetMouseDelta)
    frame_delta: (f32, f32),
    /// Whether MouseBehavior was LockCenter at the last input step (`locked_motion`)
    centred: bool,
}

/// Cursor appearance for `r-interface sequence --cursor`, derived from the device and the UI under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerKind {
    Default,
    Hover,
    Text,
    DragHover,
    DragActive,
    Gamepad,
    GamepadHover,
    Touch,
}

/// Snapshot of the scripted pointer at the end of a sequence frame (logical viewport pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct PointerState {
    pub visible: bool,
    pub x: f64,
    pub y: f64,
    pub kind: PointerKind,
    pub pressed: bool,
    pub custom_icon: Option<String>,
}

/// Per mouse button: the GuiButton that took the press (MouseButton*Down), the first GuiButton /
/// TextBox under the press (sink), whether it is still a click, the objects that got InputBegan.
#[derive(Clone)]
struct Press {
    button: Option<InstanceId>,
    sink: Option<InstanceId>,
    clickable: bool,
    receivers: Vec<InstanceId>,
    /// The ScreenGui each receiver lay in at the press: a client keeps a press's objects per ScreenGui (measured, U05 pergui).
    /// None once that ScreenGui was turned off: it forgot them, and they keep their Press without an InputEnded
    roots: Vec<Option<InstanceId>>,
    /// The ScreenGui the sink lay in at the press
    sink_root: Option<InstanceId>,
    /// What lay under it below its sink, in the sink's ScreenGui: no InputBegan, but the release that ends a UIDragDetector's
    /// drag shows Hover on those of them it ends on (measured, T2)
    below: Vec<InstanceId>,
}

impl Press {
    /// Whether the ScreenGui the press found `o` in still holds it: shown, and not turned off since (one that forgot it or no longer
    /// shows leaves its state as it is: U05 pergui); true for what the press did not reach
    fn holds(&self, o: InstanceId, ranks: &walk::Ranks) -> bool {
        match self.receivers.iter().position(|&r| r == o) {
            Some(index) => self.roots[index].is_some_and(|root| ranks.of_root(root).is_some()),
            None => true,
        }
    }
}

/// Activated's clickCount (measured, clicks2.mjs): consecutive activations of a button less than
/// 0.5 s apart count up 0, 1, 2, ... without a limit, whatever the distance between the clicks. A 0.747 client (P6e,
/// mouse and touch) counts a button's making (Instance.new or Clone, not parenting) as an activation with 0, so its
/// first activation less than 0.5 s after it was made reads 1.
const CLICK_TIMEOUT: f64 = 0.5;

/// How long `Made` keeps its marks (seconds): longer than CLICK_TIMEOUT
const MADE_KEPT: f64 = 1.0;

/// When instances were made, for Activated's count: (instances made so far, the time) at each frame where that number
/// moved, for the last MADE_KEPT seconds (the engine keeps no creation times)
#[derive(Default)]
struct Made {
    marks: std::collections::VecDeque<(u32, f64)>,
    /// Instances up to this serial were made more than MADE_KEPT seconds ago
    old: u32,
}

impl Made {
    fn note(&mut self, created: u32, now: f64) {
        if self.marks.back().is_none_or(|&(count, _)| count != created) {
            self.marks.push_back((created, now));
        }
        while self.marks.front().is_some_and(|&(_, time)| time < now - MADE_KEPT) {
            self.old = self.marks.pop_front().map_or(self.old, |(count, _)| count);
        }
    }

    /// When the instance of `serial` was made (the first frame that counted it; now if none has yet), None when it was
    /// more than MADE_KEPT seconds ago
    fn time(&self, serial: u32, now: f64) -> Option<f64> {
        if serial <= self.old {
            return None;
        }
        Some(self.marks.iter().find(|&&(count, _)| count >= serial).map_or(now, |&(_, time)| time))
    }
}

const BUTTON_TYPES: [&str; 3] = ["MouseButton1", "MouseButton2", "MouseButton3"];

/// Properties that `hit::draw_order` reads directly from the DOM (not solely through `layout::Record`):
/// any other layout-affecting property invalidates the cached draw order through `Layout::geometry_version`.
const HIT_DIRECT: &[&str] = &[
    "DisplayOrder", "Enabled", "ZIndexBehavior", "ZIndex", "Rotation", "AutomaticSize", "CanvasPosition",
    "ClipsDescendants", "Visible", "CornerRadius", "TopLeftRadius", "TopRightRadius", "BottomRightRadius",
    "BottomLeftRadius",
];

/// A draw order the hit tests walk (`hit_order`, `drawn`)
type Order = Rc<Vec<hit::Entry>>;
/// A cached order and the two orders it was made of (`merged`, `drawn_fresh`)
type OrderMade = (Order, Order, Order);
/// Hovered objects and the roots they were reached under (`hovered`)
type Pairs = Vec<(InstanceId, InstanceId)>;

pub struct Input {
    reflection: std::sync::Arc<Reflection>,
    pub n: Names,
    pub c: Classes,
    hit_direct: FxHashSet<NameId>,
    pub(crate) corner: Option<hit::Corner>,
    pub(crate) auto_none: Option<u32>,
    pub(crate) zindex_global: Option<u32>,
    mouse: Cell<Mouse>,
    /// GuiObjects the cursor is over (MouseEnter fired, MouseLeave not yet), topmost first, each with the ScreenGui it was entered
    /// in: a client keeps them per ScreenGui (measured, U05 pergui). An object moved to another ScreenGui is entered there and
    /// left where it was when a move comes to that one; a ScreenGui turned off forgets its own without an event (they keep their
    /// GuiState and are entered again once it is on); one taken out or destroyed keeps them as they were
    hovered: RefCell<Vec<(InstanceId, InstanceId)>>,
    hovered_set: RefCell<FxHashSet<InstanceId>>,
    /// Hovered objects in ScreenGuis the last movement did not reach (an upper one with an Active object under the cursor
    /// kept it): they keep their hover and GuiState until it reaches them again (walk.rs)
    stale: RefCell<FxHashSet<InstanceId>>,
    /// Objects a mouse release ended on that the press had not reached: Idle while hovered until the cursor leaves or
    /// enters them or a press reaches them (measured, P6d)
    released_idle: RefCell<FxHashSet<InstanceId>>,
    /// Hovered objects a change hid (their Visible, or an ancestor's): Idle at once, and still Idle when shown again until
    /// the mouse moves (`visibility_changed`); likewise a hovered object a keyboard-and-mouse client's script deselects
    /// (`set_selected`)
    hidden_idle: RefCell<FxHashSet<InstanceId>>,
    /// Hovered objects the cursor came to below a ScrollingFrame that keeps the movement: Idle until the cursor leaves them,
    /// or a press they got ends on them (measured, T1)
    below_held: RefCell<FxHashSet<InstanceId>>,
    /// --device touch: the fingers that are down and the ScrollingFrames coasting after a drag (touch.rs)
    pub(crate) touches: touch::Touch,
    /// Touch gestures as the client's TouchInputService recognizes them (gestures.rs)
    gestures: gestures::Gestures,
    /// Presses by button number (ascending, like the Luau array)
    presses: RefCell<Vec<(f64, Press)>>,
    /// Objects a released press reached in a ScreenGui that forgot it (turned off meanwhile): no event ended their Press, which
    /// they show until the cursor leaves them or another press reaches them (measured, U05 pergui)
    held_look: RefCell<FxHashSet<InstanceId>>,
    /// Objects a release of one button ended the Press look of while another button's press still holds them (Hover or Idle by the
    /// cursor until a press reaches them again, measured U05 dragx: the second button over a dragged object)
    let_go: RefCell<FxHashSet<InstanceId>>,
    /// Objects a held press reached that no move entered (a button made under the resting mouse after the frame was drawn): they
    /// show Press while it is held, and after its release, on them, Hover until a move enters or leaves them or a press reaches them
    /// (no event, no change; measured, U05 taps)
    press_look: RefCell<FxHashSet<InstanceId>>,
    release_look: RefCell<FxHashSet<InstanceId>>,
    /// The unfocused TextBox with a UIDragDetector the last move came to (`hover`)
    box_mouse: Cell<Option<InstanceId>>,
    /// The MouseButton1 press held is one a key BindActivate bound made ([`bound_click`]): no script reads it as the mouse's
    bound_press: Cell<bool>,
    /// Objects a focused TextBox above them (measured, OT3), a held ScrollingFrame (T1) or a UIDragDetector's drag (T2) took the
    /// movement from: no InputEnded if the cursor leaves them before they got InputChanged again
    skipped: RefCell<FxHashSet<InstanceId>>,
    /// The ScrollingFrames that heard a left press and no release since: one may keep the movement (move_to; measured, T1)
    heard: RefCell<Vec<InstanceId>>,
    /// A frame kept the last movement from what is below it
    kept: Cell<bool>,
    /// Buttons whose MouseButton1Down had no MouseButton1Up yet: the next release on one activates it, whatever press it
    /// ends (measured, OT3)
    armed: RefCell<FxHashSet<InstanceId>>,
    /// Per button: (its serial, the time of its last activation, that activation's count)
    last_activation: RefCell<FxHashMap<InstanceId, (u32, f64, f64)>>,
    made: RefCell<Made>,
    objects: RefCell<FxHashMap<String, InstanceId>>,
    /// The input objects' userdata, held like the Luau runtime's InputObjects table holds their
    /// proxies (identity in scripts' weak-keyed tables survives between events)
    object_values: RefCell<Vec<LuaValue>>,
    keys_down: RefCell<Vec<(EnumItemId, InstanceId)>>,
    key_receivers: RefCell<FxHashMap<EnumItemId, Vec<InstanceId>>>,
    last_input_type: Cell<Option<EnumItemId>>,
    /// Objects whose GuiState may need recomputing after an event (insertion order)
    touched: RefCell<Vec<InstanceId>>,
    /// GuiService.SelectedObject and a selected button held by Return
    selected: Cell<Option<InstanceId>>,
    /// Whether anything was selected this session yet, and whether the mouse sent input yet (a keyboard-and-mouse client's
    /// first selection by a script: `first_selection`)
    selected_once: Cell<bool>,
    mouse_input: Cell<bool>,
    /// The session's first selection, made before any mouse input: it holds, Idle (`first_selection`)
    quiet_selection: Cell<Option<InstanceId>>,
    /// Whether the selection still shows its Hover: from its selection until the mouse leaves it (`selection_shows`)
    selection_hover: Cell<bool>,
    key_pressed: Cell<Option<InstanceId>>,
    /// GuiService.GuiNavigationEnabled and AutoSelectGuiEnabled as a script last wrote them (the engine answers
    /// both true until then, as a client does)
    navigation_enabled: Cell<bool>,
    auto_select_enabled: Cell<bool>,
    /// Objects that have the wheel input, in the order they got it
    wheeled: RefCell<Vec<InstanceId>>,
    /// Those of them that were below the frame that took the last wheel over them: no InputEnded when a wheel comes to their
    /// ScreenGui without them, unless one gave them InputChanged since (measured, T1)
    wheel_skipped: RefCell<FxHashSet<InstanceId>>,
    hit_dirty: Cell<bool>,
    hit_geometry_version: Cell<u64>,
    hit_order: RefCell<Option<Rc<Vec<hit::Entry>>>>,
    /// The ScreenGuis' part of `hit_order` (made anew when the layout or the order changed, not when a BillboardGui moved)
    hit_screen: RefCell<Option<Rc<Vec<hit::Entry>>>>,
    /// The players' BillboardGuis on the screen as the last frame drew them, bottom first (world.rs; a new list when one moved),
    /// and the list `hit_order` was made with
    world: RefCell<Rc<Vec<world::Place>>>,
    hit_world: RefCell<Option<Rc<Vec<world::Place>>>>,
    /// The draw order as the last frame drew it, which pointer input and GetGuiObjectsAtPosition meet (`hit_order`); None until
    /// something asked for hits (`hits_asked`)
    drawn: RefCell<Option<Rc<Vec<hit::Entry>>>>,
    /// Lazy id -> index map for `drawn` when `hit_order` sees an order/membership change
    drawn_index: RefCell<Option<FxHashMap<InstanceId, usize>>>,
    /// The instances made when `drawn` was taken (`dom.created()`): those made since meet no pointer
    drawn_made: Cell<u32>,
    /// Objects a script read AbsolutePosition, AbsoluteSize or AbsoluteRotation of since `drawn` was taken: they meet the hit
    /// tests where they lie now (`laid_out`)
    fresh: RefCell<FxHashSet<InstanceId>>,
    /// `hit_order`'s last answer and the live and drawn orders it was made of
    merged: RefCell<Option<OrderMade>>,
    /// `drawn_order`'s last fresh-patched answer and the drawn and live orders it was made of
    drawn_fresh: RefCell<Option<OrderMade>>,
    hits_asked: Cell<bool>,
    /// The previous Hit.At query (draw order, point): the Luau same-point cache's hit counter
    hit_last: RefCell<Option<(Order, f64, f64)>>,
    pub(crate) scroll: scrolling::Scroll,
    pub(crate) text: textbox::TextState,
    /// The Draggable objects' drags, topmost first, and the UIDragDetector's (both when a press reaches both: measured, T2)
    drag: RefCell<Vec<drag::Active>>,
    detecting: RefCell<Option<drag::Active>>,
    /// Instances the input holds strongly (the Luau tables keep them alive): pinned in the dom
    pinned: RefCell<FxHashSet<InstanceId>>,
    /// Reused scratch set for `sync_pins`
    held_scratch: RefCell<FxHashSet<InstanceId>>,
    /// The legacy Mouse (Player:GetMouse) table and its signals, looked up on first use
    legacy: RefCell<Option<(LuaTable, FxHashMap<&'static str, SignalId>)>>,
    /// ContextActionService binds
    actions: context_actions::Actions,
    /// GuiService.TouchControlsEnabled and UserInputService.ModalEnabled on a touch device (a client reads true and false
    /// until a script writes them), and whether the touch buttons show: the last change of either decides (touch_buttons.rs)
    touch_controls: Cell<bool>,
    modal: Cell<bool>,
    touch_shown: Cell<bool>,
    /// A keyboard key came in: UserInputService.PreferredInput reads KeyboardAndMouse from then on (`keyboard_used`)
    keyboard_used: Cell<bool>,
    /// True if a mouse button went down since the last `clear_frame_click`, so zero-hold `click`
    /// actions still register a pressed state on the frame they occur (`r-interface sequence --cursor`).
    clicked_this_frame: Cell<bool>,
    /// The thumbsticks (Thumbstick1, Thumbstick2): position, and whether a push may move the selection (`stick`)
    sticks: Cell<[(f32, f32, bool); 2]>,
    /// The gamepad's buttons and sticks since the last input step, one slot per input object in the order each first came:
    /// a client takes them at its input step, after the keyboard and the mouse (`queue_pad`, `take_pad`)
    pad: RefCell<Vec<(String, Vec<Json>)>>,
    /// A playing client's wheel PointerActions (notches, processed), waiting for the frame's point after the render-step bindings
    /// (`wheel`, `fire_pointer_actions`)
    pointer_actions: RefCell<Vec<(f64, bool)>>,
    /// The selected object whose next change the client checks the selection at, and its rect then (`watch_changed`): armed
    /// at each frame's step, moved to a new selection while armed, spent by the first change
    watch: Cell<Option<(InstanceId, Option<navigation::Rect>)>>,
    /// The check a spent watch asks for, settled before the selection is next read or input comes (`settle_selection`)
    check: Cell<Option<Check>>,
    /// While `Cx::repaint` runs the hooks of a change that is none
    repainting: Cell<bool>,
}

/// A check of the selection that a change of the selected object set off (`watch_changed`): whether the object could no longer be
/// selected then (`selection_valid`), and its rect then; one that could is checked again for the screen when settled
#[derive(Clone, Copy)]
struct Check {
    object: InstanceId,
    invalid: bool,
    rect: Option<navigation::Rect>,
}

/// The input of an engine (installed by Engine.Start).
pub fn get(engine: &Engine) -> Option<Rc<Input>> {
    engine.input().borrow().clone()
}

/// A script read `id`'s AbsolutePosition, AbsoluteSize or AbsoluteRotation (layout/install.rs): a client lays it out for that, and
/// its hit tests meet it there from then on (measured in a 0.747 client, U05 hitlist2: a frame moved and read is listed at its new
/// place at once, one moved and not read where it was drawn)
pub fn laid_out(engine: &Engine, id: InstanceId) {
    let Ok(guard) = engine.input().try_borrow() else { return };
    let Some(input) = guard.as_ref() else { return };
    if input.hits_asked.get() && input.drawn.borrow().is_some() && input.fresh.borrow_mut().insert(id) {
        *input.merged.borrow_mut() = None;
        *input.drawn_fresh.borrow_mut() = None;
    }
}

fn flow_error(flow: Flow) -> LuaError {
    match flow {
        Flow::Error(error) => LuaError::runtime(error.message),
        Flow::Fail(error) => error,
        Flow::Yield => LuaError::runtime("unexpected yield"),
        Flow::Raised(value) => LuaError::runtime(Flow::raised_text(&value)),
    }
}

pub(crate) fn vector3(x: f64, y: f64, z: f64) -> Value {
    Value::Vector3(dom::Vector3::new(x as f32, y as f32, z as f32))
}

pub(crate) fn vector2(x: f64, y: f64) -> Value {
    Value::Vector2(dom::Vector2::new(x as f32, y as f32))
}

/// tonumber of an event field (numbers, numeric strings)
pub(crate) fn json_number(value: Option<&Json>) -> Option<f64> {
    match value? {
        Json::Number(n) => n.as_f64(),
        Json::String(text) => {
            let text = text.trim();
            if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                return u64::from_str_radix(hex, 16).ok().map(|v| v as f64);
            }
            text.parse::<f64>().ok().filter(|_| !text.is_empty() && !text.eq_ignore_ascii_case("inf") && !text.eq_ignore_ascii_case("nan"))
        }
        _ => None,
    }
}

/// Luau `math.clamp`
pub(crate) fn clamp(value: f64, min: f64, max: f64) -> f64 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

/// The running context of an input operation.
pub(crate) struct Cx<'a> {
    pub lua: &'a Lua,
    pub engine: &'a Rc<Engine>,
    pub i: &'a Input,
}

impl Cx<'_> {
    /// A property as the input reads it: the styled value where a style gives one (styled.rs)
    pub fn get(&self, id: InstanceId, name: NameId) -> Option<Value> {
        let state = self.engine.state.borrow();
        state.dom.get(id)?;
        styled::get(&state, id, name).cloned()
    }

    pub fn number(&self, id: InstanceId, name: NameId) -> Option<f64> {
        self.get(id, name).and_then(|v| v.as_number())
    }

    pub fn vector2(&self, id: InstanceId, name: NameId) -> (f64, f64) {
        match self.get(id, name) {
            Some(Value::Vector2(v)) => (v.x as f64, v.y as f64),
            _ => (0.0, 0.0),
        }
    }

    pub fn is_false(&self, id: InstanceId, name: NameId) -> bool {
        matches!(self.get(id, name), Some(Value::Bool(false)))
    }

    pub fn is_true(&self, id: InstanceId, name: NameId) -> bool {
        matches!(self.get(id, name), Some(Value::Bool(true)))
    }

    pub fn enum_name(&self, id: InstanceId, name: NameId) -> String {
        match self.get(id, name) {
            Some(Value::EnumItem(item)) => self.engine.reflection.enum_item_info(item).name.to_string(),
            _ => String::new(),
        }
    }

    pub fn text(&self, id: InstanceId) -> Vec<u8> {
        match self.get(id, self.i.n.Text) {
            Some(Value::String(s)) => s.as_bytes().to_vec(),
            _ => Vec::new(),
        }
    }

    /// RawSet with change notifications
    pub fn set(&self, id: InstanceId, name: NameId, value: Value) -> bool {
        super::lua::instance::set_property(self.engine, id, name, value)
    }

    pub fn set_silent(&self, id: InstanceId, name: NameId, value: Value) {
        let mut state = self.engine.state.borrow_mut();
        core::raw_set_silent(&mut state, &self.engine.reflection, id, name, value);
    }

    /// FireSignal: an instance event, if it was ever created (deferred handlers)
    pub fn fire(&self, id: InstanceId, event: NameId, args: Vec<Value>) {
        let mut state = self.engine.state.borrow_mut();
        if state.dom.get(id).is_some() {
            core::fire_event(&mut state, id, event, args);
        }
    }

    pub fn alive(&self, id: InstanceId) -> bool {
        self.engine.state.borrow().dom.get(id).is_some_and(|instance| !instance.has(flags::DESTROYED))
    }

    /// The ScreenGui (or other root) `id` lies in now
    pub fn root_of(&self, id: InstanceId) -> InstanceId {
        self.i.find_root(&self.engine.state.borrow(), id)
    }

    pub fn is(&self, id: InstanceId, class: Option<ClassId>) -> bool {
        let state = self.engine.state.borrow();
        state.dom.get(id).is_some_and(|instance| self.i.class_is(instance.class, class))
    }

    pub fn class_name_is(&self, id: InstanceId, class: Option<ClassId>) -> bool {
        let state = self.engine.state.borrow();
        class.is_some() && state.dom.get(id).map(|instance| instance.class) == class
    }

    pub fn now(&self) -> f64 {
        self.engine.state.borrow().sched.now
    }

    pub fn item(&self, enum_name: &str, item: &str) -> Value {
        self.engine.reflection.enum_item(enum_name, item).map_or(Value::Nil, Value::EnumItem)
    }

    pub fn inset(&self) -> f64 {
        self.engine.options.profile.device.topbar_inset()
    }

    /// Game:GetService(name)
    pub fn service(&self, name: &str) -> Option<InstanceId> {
        services::get_service(self.engine, self.engine.world().game, name).ok()
    }

    /// Whether the client holds the mouse: UserInputService.MouseBehavior LockCenter or LockCurrentPosition
    fn mouse_locked(&self) -> bool {
        let Some(service) = services::find_service(self.engine, self.engine.world().game, "UserInputService") else { return false };
        let Some(name) = self.engine.reflection.name_id("MouseBehavior") else { return false };
        let state = self.engine.state.borrow();
        matches!(state.dom.raw_get(service, name), Some(Value::EnumItem(item)) if matches!(&*self.engine.reflection.enum_item_info(*item).name, "LockCenter" | "LockCurrentPosition"))
    }

    /// Marks an instance's export stale without a script-visible property change (caret blink,
    /// selection): the PropertyChanged hooks see "GuiState" (the session's dirty flag; the
    /// layout and the hit cache ignore it).
    pub fn repaint(&self, id: InstanceId) {
        let hooks = self.engine.hooks.borrow();
        let mut state = self.engine.state.borrow_mut();
        if state.dom.get(id).is_none() {
            return;
        }
        self.i.repainting.set(true);
        for hook in &hooks.property_changed {
            hook(&mut state, id, self.i.n.GuiState);
        }
        self.i.repainting.set(false);
    }

    /// `instance[key] = value` (setters, coercion, errors)
    pub fn assign(&self, id: InstanceId, key: &str, value: LuaValue) -> LuaResult<()> {
        let key = LuaValue::String(self.lua.create_string(key)?);
        super::lua::instance::assign(self.lua, self.engine, id, &key, &value).map_err(flow_error)
    }

    pub fn to_lua(&self, value: &Value) -> LuaResult<LuaValue> {
        convert::to_lua(self.lua, self.engine, value)
    }

    /// A Luau datatype constructor (Datatypes.<library>.<function>(...)), for values scripts see
    pub fn datatype(&self, library: &str, function: &str, args: impl IntoLuaMulti) -> LuaResult<LuaValue> {
        let datatypes: LuaTable = self.engine.prelude().exports.get("Datatypes")?;
        let library: LuaTable = datatypes.get(library)?;
        library.get::<LuaFunction>(function)?.call(args)
    }

    /// Layout.Records[Proxy] (a copy of what the caller needs)
    pub fn record<T>(&self, id: InstanceId, f: impl FnOnce(&super::layout::Record) -> T) -> Option<T> {
        let guard = self.engine.layout().try_borrow().ok()?;
        let layout = guard.as_ref()?;
        layout.record(id).map(f)
    }

    pub fn update_layout(&self) {
        // (Roblox's own GUI as it is drawn, so that its buttons take the input where they are: chrome.rs)
        crate::engine::chrome::prepare(self.engine);
        super::layout::update_all(self.engine);
    }
}

impl Input {
    fn new(reflection: &std::sync::Arc<Reflection>) -> Input {
        let n = Names::new(reflection);
        let c = Classes::new(reflection);
        let hit_direct = HIT_DIRECT.iter().filter_map(|name| reflection.name_id(name)).collect();
        let corner = hit::Corner::new(reflection);
        let auto_none = reflection.enum_item("AutomaticSize", "None");
        let zindex_global = reflection.enum_item("ZIndexBehavior", "Global");
        Input {
            reflection: reflection.clone(),
            n,
            c,
            hit_direct,
            corner,
            auto_none,
            zindex_global,
            mouse: Cell::new(Mouse::default()),
            hovered: RefCell::default(),
            hovered_set: RefCell::default(),
            stale: RefCell::default(),
            released_idle: RefCell::default(),
            hidden_idle: RefCell::default(),
            below_held: RefCell::default(),
            touches: touch::Touch::default(),
            gestures: gestures::Gestures::default(),
            presses: RefCell::default(),
            held_look: RefCell::default(),
            let_go: RefCell::default(),
            box_mouse: Cell::new(None),
            press_look: RefCell::default(),
            release_look: RefCell::default(),
            bound_press: Cell::new(false),
            last_activation: RefCell::default(),
            skipped: RefCell::default(),
            heard: RefCell::default(),
            kept: Cell::new(false),
            armed: RefCell::default(),
            made: RefCell::default(),
            objects: RefCell::default(),
            object_values: RefCell::default(),
            keys_down: RefCell::default(),
            key_receivers: RefCell::default(),
            last_input_type: Cell::new(None),
            touched: RefCell::default(),
            selected: Cell::new(None),
            selected_once: Cell::new(false),
            mouse_input: Cell::new(false),
            quiet_selection: Cell::new(None),
            selection_hover: Cell::new(true),
            key_pressed: Cell::new(None),
            navigation_enabled: Cell::new(true),
            auto_select_enabled: Cell::new(true),
            wheeled: RefCell::default(),
            wheel_skipped: RefCell::default(),
            hit_dirty: Cell::new(true),
            hit_geometry_version: Cell::new(0),
            hit_order: RefCell::new(None),
            hit_screen: RefCell::new(None),
            world: RefCell::default(),
            hit_world: RefCell::new(None),
            drawn: RefCell::new(None),
            drawn_index: RefCell::new(None),
            drawn_made: Cell::new(0),
            fresh: RefCell::default(),
            merged: RefCell::new(None),
            drawn_fresh: RefCell::new(None),
            hits_asked: Cell::new(false),
            hit_last: RefCell::new(None),
            scroll: scrolling::Scroll::default(),
            text: textbox::TextState::default(),
            drag: RefCell::default(),
            detecting: RefCell::new(None),
            pinned: RefCell::default(),
            held_scratch: RefCell::default(),
            legacy: RefCell::new(None),
            actions: context_actions::Actions::default(),
            touch_controls: Cell::new(true),
            modal: Cell::new(false),
            touch_shown: Cell::new(true),
            keyboard_used: Cell::new(false),
            clicked_this_frame: Cell::new(false),
            sticks: Cell::new([(0.0, 0.0, true); 2]),
            pad: RefCell::default(),
            pointer_actions: RefCell::default(),
            watch: Cell::new(None),
            check: Cell::new(None),
            repainting: Cell::new(false),
        }
    }

    /// Clears the per-frame click latch before stepping into the next sequence frame.
    pub fn clear_frame_click(&self) {
        self.clicked_this_frame.set(false);
    }

    /// Whether UserInputService.MouseIconEnabled is on. Reflection's default for it is false; Roblox starts with the cursor
    /// visible unless a script explicitly sets MouseIconEnabled = false.
    pub fn mouse_icon_enabled(&self, engine: &Engine) -> bool {
        let Ok(uis) = services::get_service(engine, engine.world().game, "UserInputService") else { return true };
        let state = engine.state.borrow();
        !state.dom.get(uis).is_some_and(|inst| matches!(inst.stored(self.n.MouseIconEnabled), Some(Value::Bool(false))))
    }

    /// Snapshot of the current pointer position and cursor state (`r-interface sequence --cursor`).
    pub fn pointer_state(&self, engine: &Engine) -> PointerState {
        let mouse = self.mouse.get();
        let device = engine.options.profile.device.kind().name();
        let touch = matches!(device, "touch" | "phone");
        let gamepad = device == "gamepad";
        let icon_enabled = self.mouse_icon_enabled(engine);
        let custom_icon = services::get_service(engine, engine.world().game, "UserInputService").ok().and_then(|uis| {
            let state = engine.state.borrow();
            match state.dom.get(uis)?.stored(self.n.MouseIcon) {
                Some(Value::String(s)) if !s.to_str_lossy().is_empty() => Some(s.to_str_lossy().into_owned()),
                _ => None,
            }
        });
        let pressed = !self.presses.borrow().is_empty() || self.touches.any_down() || self.clicked_this_frame.get();
        // (a playing gamepad client's own pointer is in the frame already: chrome.rs draws it)
        let drawn = gamepad && crate::engine::chrome::shown(engine);
        let visible = mouse.positioned && icon_enabled && (!touch || pressed) && !drawn;
        if !visible {
            return PointerState {
                visible: false,
                x: mouse.x,
                y: mouse.y,
                kind: if touch { PointerKind::Touch } else if gamepad { PointerKind::Gamepad } else { PointerKind::Default },
                pressed,
                custom_icon,
            };
        }
        let kind = if touch {
            PointerKind::Touch
        } else {
            let hovered = if mouse.pending { self.hit_at(engine, mouse.x, mouse.y) } else { self.hovered() };
            let drag_active = !self.drag.borrow().is_empty() || self.detecting.borrow().is_some();
            if drag_active && !gamepad {
                PointerKind::DragActive
            } else {
                let state = engine.state.borrow();
                let mut kind = if gamepad { PointerKind::Gamepad } else { PointerKind::Default };
                let edit_mode = engine.options.edit_mode();
                for &id in &hovered {
                    let Some(inst) = state.dom.get(id) else { continue };
                    if !gamepad && !edit_mode {
                        let has_drag = inst.children.iter().any(|&child| {
                            state.dom.get(child).is_some_and(|c| {
                                Some(c.class) == self.c.UIDragDetector
                                    && !matches!(styled::get(&state, child, self.n.Enabled), Some(Value::Bool(false)))
                            })
                        });
                        if has_drag {
                            kind = PointerKind::DragHover;
                            break;
                        }
                    }
                    if self.class_is(inst.class, self.c.TextBox) {
                        kind = if gamepad { PointerKind::GamepadHover } else { PointerKind::Text };
                        break;
                    }
                    if self.class_is(inst.class, self.c.GuiButton) {
                        kind = if gamepad { PointerKind::GamepadHover } else { PointerKind::Hover };
                        break;
                    }
                }
                kind
            }
        };
        PointerState { visible: true, x: mouse.x, y: mouse.y, kind, pressed, custom_icon }
    }

    pub(crate) fn class_is(&self, class: ClassId, ancestor: Option<ClassId>) -> bool {
        let Some(ancestor) = ancestor else { return false };
        self.reflection.class(class).is_a(ancestor)
    }

    fn touch(&self, id: InstanceId) {
        let mut touched = self.touched.borrow_mut();
        if !touched.contains(&id) {
            touched.push(id);
        }
    }

    /// Whether a held mouse button's press reached `id` (it got the press's InputBegan) in a ScreenGui it is hovered in now (or
    /// in one that forgot its press: it keeps its Press), measured U05 pergui: an object pressed and moved to another ScreenGui is
    /// entered there with Hover
    fn pressed_by(&self, id: InstanceId) -> bool {
        let hovered: Vec<InstanceId> = self.hovered.borrow().iter().filter(|&&(o, _)| o == id).map(|&(_, root)| root).collect();
        self.presses.borrow().iter().any(|(_, press)| {
            press.receivers.iter().zip(&press.roots).any(|(&o, root)| {
                o == id && root.is_none_or(|root| hovered.is_empty() || hovered.contains(&root))
            })
        })
    }

    /// The mouse's GuiState of `id` (measured, P6d, a 0.747 client): Press while a held button's press reached it and the
    /// cursor is over it (Frames too, also after the cursor left and came back), Hover while the cursor or the selection is
    /// on it, else Idle; a release that ended on it without its press leaves it Idle (`released_idle`), and so does one
    /// in a ScreenGui the movement no longer reaches (`stale`) once an event reaches it
    fn mouse_state(&self, id: InstanceId) -> &'static str {
        let hovered = self.hovered_set.borrow().contains(&id)
            && ![&self.stale, &self.released_idle, &self.below_held, &self.hidden_idle].iter().any(|set| set.borrow().contains(&id));
        let pressed = self.pressed_by(id) && !self.let_go.borrow().contains(&id);
        if (hovered && (pressed || self.held_look.borrow().contains(&id))) || (pressed && self.press_look.borrow().contains(&id)) {
            "Press"
        } else if hovered || self.selection_shows(id) || self.release_look.borrow().contains(&id) {
            "Hover"
        } else {
            "Idle"
        }
    }

    /// Whether `id` shows Hover for being selected: from its selection until the mouse leaves it, shown or not (measured, U04 order
    /// and edge_from_nil, two 0.747 sessions: a selected button the mouse leaves turns Idle, still selected; a hidden one selected
    /// reads Hover); not the session's first selection made before any mouse input (`quiet_selection`)
    fn selection_shows(&self, id: InstanceId) -> bool {
        self.selected.get() == Some(id) && self.quiet_selection.get() != Some(id) && self.selection_hover.get()
    }

    /// The mouse location (GetMouseLocation)
    pub fn mouse_location(&self) -> (f64, f64) {
        let mouse = self.mouse.get();
        (mouse.x, mouse.y)
    }

    /// GuiService.SelectedObject as the input holds it (the exporter draws its highlight)
    pub fn selected_object(&self) -> Option<InstanceId> {
        self.selected.get()
    }

    /// The objects the cursor is over, topmost first (each once, in whichever ScreenGui's list)
    pub fn hovered(&self) -> Vec<InstanceId> {
        let mut seen = FxHashSet::default();
        self.hovered.borrow().iter().map(|&(id, _)| id).filter(|&id| seen.insert(id)).collect()
    }

    /// Whether the touch buttons show (touch_buttons.rs): the last TouchControlsEnabled / ModalEnabled write, while
    /// PreferredInput reads Touch (measured, U14: the client's core script shows its frame while both hold)
    pub(crate) fn touch_controls_shown(&self) -> bool {
        self.touch_shown.get() && !self.keyboard_used.get()
    }
}

/// UserInputService.PreferredInput's item for the device (--device): what a client of it reads until a keyboard key comes in
fn device_preferred(engine: &Engine) -> &'static str {
    match engine.options.profile.device.kind().name() {
        "touch" | "phone" => "Touch",
        "gamepad" => "Gamepad",
        _ => "KeyboardAndMouse",
    }
}

// Input objects, GuiState

impl Cx<'_> {
    /// Input objects: one per mouse input type / key, reused like the engine's.
    pub fn input_object(&self, key: &str, input_type: &str) -> InstanceId {
        if let Some(&existing) = self.i.objects.borrow().get(key) {
            return existing;
        }
        let n = &self.i.n;
        let created = {
            let mut state = self.engine.state.borrow_mut();
            let class = self.i.c.InputObject.expect("InputObject class");
            let id = core::create(&mut state, &self.engine.reflection, class);
            state.dom.pin(id);
            id
        };
        self.set_silent(created, n.Name, Value::String(Str::from("InputObject")));
        self.set_silent(created, n.UserInputType, self.item("UserInputType", input_type));
        self.set_silent(created, n.UserInputState, self.item("UserInputState", "None"));
        self.set_silent(created, n.KeyCode, self.item("KeyCode", "Unknown"));
        self.set_silent(created, n.Position, vector3(0.0, 0.0, 0.0));
        self.set_silent(created, n.Delta, vector3(0.0, 0.0, 0.0));
        self.i.objects.borrow_mut().insert(key.to_string(), created);
        if let Ok(value) = instance_value(self.lua, self.engine, created) {
            self.i.object_values.borrow_mut().push(value);
        }
        created
    }

    fn set_input(&self, object: InstanceId, state_name: &str, position: Value, delta: Option<Value>) {
        let n = &self.i.n;
        self.set(object, n.UserInputState, self.item("UserInputState", state_name));
        if let Some(delta) = delta {
            self.set(object, n.Delta, delta);
        }
        self.set(object, n.Position, position);
    }

    /// A keyboard key came in. Measured (U14, 0.747 clients, VirtualInputManager input): UserInputService.PreferredInput
    /// turns KeyboardAndMouse at the first key (its changed signal right after LastInputTypeChanged, before the key's other
    /// events; on a touch device the core script's touch buttons hide with it) and stays so: later touches leave it (a
    /// touch-and-keyboard client's touch before any key turned it Touch, none after; a desktop client's never), as do mouse
    /// buttons, the wheel, text input and a pad's buttons. A pad's connection turns it Gamepad (r-interface connects none mid-run).
    fn keyboard_used(&self) -> LuaResult<()> {
        if self.i.keyboard_used.replace(true) {
            return Ok(());
        }
        let device = device_preferred(self.engine);
        let Some(uis) = self.service("UserInputService").filter(|_| device != "KeyboardAndMouse") else { return Ok(()) };
        self.set_silent(uis, self.i.n.PreferredInput, self.item("PreferredInput", device));
        self.set(uis, self.i.n.PreferredInput, self.item("PreferredInput", "KeyboardAndMouse"));
        touch_buttons::show(self.i)
    }

    fn set_last_input_type(&self, type_name: &str) {
        let Some(item) = self.engine.reflection.enum_item("UserInputType", type_name) else { return };
        if self.i.last_input_type.get() == Some(item) {
            return;
        }
        self.i.last_input_type.set(Some(item));
        if let Some(uis) = self.service("UserInputService") {
            self.fire(uis, self.i.n.LastInputTypeChanged, vec![Value::EnumItem(item)]);
        }
    }

    fn fire_uis(&self, event: NameId, args: Vec<Value>) {
        if let Some(uis) = self.service("UserInputService") {
            self.fire(uis, event, args);
        }
    }

    /// Whether a finger that comes down on `id` stops there: it is Active, or has a UIDragDetector (measured, T2)
    fn sinks_touch(&self, id: InstanceId) -> bool {
        self.is_true(id, self.i.n.Active) || drag::has_detector(self, id)
    }

    fn touch_device(&self) -> bool {
        self.engine.options.profile.device.kind().touch()
    }

    /// A ScrollingFrame with ScrollingEnabled under the pointer: the wheel and a finger count as processed
    /// over one (measured), whether or not it can move.
    fn scroller_under(&self, list: &[InstanceId]) -> bool {
        list.iter().any(|&id| self.class_name_is(id, self.i.c.ScrollingFrame) && !self.is_false(id, self.i.n.ScrollingEnabled))
    }

    /// The input state the core's GuiState getter reads (`styles::gui_state`: NonInteractable while the object or a GuiObject
    /// above it is not Interactable, else this stored state): Idle for an object that gets no input
    fn compute_state(&self, id: InstanceId) -> &'static str {
        if !self.i.interactable(&self.engine.state.borrow(), id) {
            return "Idle";
        }
        // Measured: hiding a hovered object sets Idle at once (MouseLeave waits for the next move; `visibility_changed`), a pressed
        // one keeps its Press, and a drag's release shows Hover on hidden ones (U05 dragx); a selection keeps its Hover
        let shown = self.record(id, |r| r.visible).unwrap_or(true);
        if !shown {
            return match self.i.mouse_state(id) {
                state @ ("Press" | "Hover") if !self.touch_device() => state,
                _ if self.i.selection_shows(id) => "Hover",
                _ => "Idle",
            };
        }
        // Measured (select-press.mjs, edges.mjs): a selected object shows Hover, a selected button
        // held by Return shows Press
        if self.i.key_pressed.get() == Some(id) {
            return "Press";
        }
        // Measured (a touch client): the objects a finger came down on show Press, Frames too, until a finger lifts
        // from or leaves them, and again when a finger moves onto one a finger still down came down on (touch.rs)
        if self.touch_device() {
            if self.i.touches.shown.borrow().contains(&id) {
                return "Press";
            }
            return if self.i.selected.get() == Some(id) { "Hover" } else { "Idle" };
        }
        self.i.mouse_state(id)
    }

    /// Stores `id`'s input state: a change fires Changed "GuiState" where the object gets input; below a GuiObject that is not
    /// Interactable GuiState reads NonInteractable whatever is stored, so the Idle stored there changes nothing a script sees
    pub fn update_state(&self, id: InstanceId) {
        if !self.alive(id) || !self.is(id, self.i.c.GuiObject) {
            return;
        }
        let item = self.item("GuiState", self.compute_state(id));
        let current = self.get(id, self.i.n.GuiState).unwrap_or(Value::Nil);
        if !current.same(&item) {
            if self.i.interactable(&self.engine.state.borrow(), id) {
                self.set(id, self.i.n.GuiState, item);
            } else {
                self.set_silent(id, self.i.n.GuiState, item);
            }
        }
    }

    /// Updates `id`'s GuiState now (the others touched wait for their own turn)
    fn flush_one(&self, id: InstanceId) {
        self.i.touched.borrow_mut().retain(|&t| t != id);
        self.update_state(id);
    }

    fn flush_states(&self) {
        let touched = std::mem::take(&mut *self.i.touched.borrow_mut());
        for id in touched {
            self.update_state(id);
        }
    }

    fn legacy_signal(&self, name: &'static str) -> LuaResult<Option<SignalId>> {
        self.legacy_mouse()?;
        Ok(self.i.legacy.borrow().as_ref().and_then(|(_, signals)| signals.get(name).copied()))
    }

    fn legacy_mouse(&self) -> LuaResult<Option<LuaTable>> {
        if let Some((table, _)) = self.i.legacy.borrow().as_ref() {
            return Ok(Some(table.clone()));
        }
        let shared = self.engine.lua.borrow().shared.clone();
        let Some(shared) = shared else { return Ok(None) };
        let LuaValue::Table(mouse) = shared.raw_get::<LuaValue>("__rInterfaceMouse")? else { return Ok(None) };
        let mut signals = FxHashMap::default();
        for name in ["Button1Down", "Button1Up", "Button2Down", "Button2Up", "Move", "WheelForward", "WheelBackward", "KeyDown", "KeyUp"] {
            if let LuaValue::UserData(ud) = mouse.raw_get::<LuaValue>(name)?
                && let Ok(signal) = ud.borrow::<super::lua::types::LSignal>()
            {
                signals.insert(name, signal.0);
            }
        }
        *self.i.legacy.borrow_mut() = Some((mouse.clone(), signals));
        Ok(Some(mouse))
    }

    /// Signal.Fire(Engine.Mouse.<name>, ...)
    fn fire_legacy(&self, name: &'static str, args: Vec<Value>) -> LuaResult<()> {
        if let Some(signal) = self.legacy_signal(name)? {
            core::fire(&mut self.engine.state.borrow_mut(), signal, args);
        }
        Ok(())
    }

    fn update_legacy_mouse(&self) -> LuaResult<()> {
        let Some(legacy) = self.legacy_mouse()? else { return Ok(()) };
        let mouse = self.i.mouse.get();
        let inset = self.inset();
        // (whole px, floored: a touch at fractions reports them floored, measured P6d)
        legacy.raw_set("X", mouse.x.floor())?;
        legacy.raw_set("Y", (mouse.y - inset).floor())?;
        let (width, height) = self.engine.profile().device.viewport();
        legacy.raw_set("ViewSizeX", width)?;
        legacy.raw_set("ViewSizeY", height - inset)?;
        Ok(())
    }

    fn hit_list(&self, x: f64, y: f64) -> Vec<InstanceId> {
        self.update_layout();
        self.i.hit_at(self.engine, x, y)
    }

    /// The objects whose shape holds the point and the TextBoxes and ScrollingFrames `keep` takes besides, topmost first
    fn under(&self, x: f64, y: f64, keep: impl Fn(&Under) -> bool) -> Vec<Under> {
        self.update_layout();
        let mut list = self.i.under(self.engine, x, y);
        list.retain(|u| u.shape || keep(u));
        list
    }
}

// Mouse movement

fn screen_point(cx: &Cx, event: &Json) -> (f64, f64) {
    // Studio reports whole logical pixels (Qt rounds the device-independent position)
    let mouse = cx.i.mouse.get();
    let x = json_number(event.get("x")).unwrap_or(mouse.x);
    let y = json_number(event.get("y")).unwrap_or(mouse.y);
    ((x + 0.5).floor(), (y + 0.5).floor())
}

/// A new mouse position: visible to scripts at once, applied to the hover state once per frame.
fn set_position(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let mut mouse = cx.i.mouse.get();
    mouse.x = x;
    mouse.y = y;
    mouse.positioned = true;
    mouse.pending = true;
    cx.i.mouse.set(mouse);
    cx.update_legacy_mouse()
}

/// Whether the mouse stops at `id`: it is Active (a ScrollingFrame only with ScrollingEnabled: measured, T1) or has a
/// UIDragDetector (measured, T2)
fn sinks_mouse(cx: &Cx, id: InstanceId) -> bool {
    (cx.is_true(id, cx.i.n.Active) && !(cx.class_name_is(id, cx.i.c.ScrollingFrame) && cx.is_false(id, cx.i.n.ScrollingEnabled)))
        || drag::has_detector(cx, id)
}

/// What a mouse movement to a point meets
struct Met {
    /// The objects whose shapes hold it, and every ScrollingFrame, topmost first
    all: Vec<Under>,
    /// The objects whose shapes hold it
    list: Vec<InstanceId>,
    /// The TextBoxes of `list` whose Active does not count (it does only in their unturned rects, measured OT3)
    unsinking: Vec<InstanceId>,
}

/// The ScrollingFrame that keeps a move from what is below it: its ScreenGui's rank, and what is drawn below it there
struct Keeper {
    frame: InstanceId,
    rank: Option<usize>,
    below: FxHashSet<InstanceId>,
}

impl Met {
    fn at(cx: &Cx, x: f64, y: f64) -> Met {
        let all = cx.under(x, y, |u| u.area == Area::Scroller);
        let list = all.iter().filter(|u| u.shape).map(|u| u.id).collect();
        let unsinking = all.iter().filter(|u| u.shape && u.area == Area::TextBox && !u.rect).map(|u| u.id).collect();
        Met { all, list, unsinking }
    }

    /// Whether the movement stops at `id`: it is Active, or the focused TextBox (measured, T2)
    fn sinks(&self, cx: &Cx, id: InstanceId) -> bool {
        (sinks_mouse(cx, id) || cx.i.text.focused.get() == Some(id)) && !self.unsinking.contains(&id)
    }

    /// Which of them the movement reaches, as if no frame kept it
    fn walk(&self, cx: &Cx, ranks: &walk::Ranks) -> walk::Walk {
        walk::walk_past(cx, ranks, &self.list, &[], &|o| self.sinks(cx, o), None, false)
    }

    /// The topmost of the frames that `heard` the held left press and keep the move, if it comes to it
    fn keeper(&self, cx: &Cx, ranks: &walk::Ranks, heard: &[InstanceId], x: f64, y: f64) -> Option<Keeper> {
        let frame = self.all.iter().find(|u| u.asked && heard.contains(&u.id) && scrolling::keeps(cx, u.id, x, y))?.id;
        let rank = ranks.of(cx, frame);
        if !self.walk(cx, ranks).handles(rank) {
            return None;
        }
        let order = cx.i.hit_order(cx.engine);
        let place = order.iter().position(|entry| entry.id == frame)?;
        let below = order[..place].iter().map(|entry| entry.id).filter(|&id| ranks.of(cx, id) == rank).collect();
        Some(Keeper { frame, rank, below })
    }

    /// Which of them the movement reaches: down to the keeper's ScreenGui, what is below the keeper there only entered and left
    fn reach(&self, cx: &Cx, ranks: &walk::Ranks, keeper: &Option<Keeper>) -> walk::Walk {
        let mut reach = self.walk(cx, ranks);
        if let Some(keeper) = keeper {
            reach.groups.retain(|(rank, _)| match (*rank, keeper.rank) {
                (Some(rank), Some(floor)) => rank >= floor,
                _ => true,
            });
            reach.floor = keeper.rank;
            reach.sunk.extend(keeper.below.iter().copied());
        }
        reach
    }

    /// Whether the move comes to `id` (a Draggable object): it is in the point's cell, in a ScreenGui the move is handed to,
    /// not below the keeper
    fn asks(&self, cx: &Cx, ranks: &walk::Ranks, keeper: &Option<Keeper>, id: InstanceId, x: f64, y: f64) -> bool {
        in_cell(cx, id, x, y)
            && self.reach(cx, ranks, keeper).handles(ranks.of(cx, id))
            && keeper.as_ref().is_none_or(|keeper| !keeper.below.contains(&id))
    }
}

fn move_to(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    move_to_with(cx, x, y, None)
}

/// [`move_to`] with the InputObject's Delta given (a locked mouse's motion: [`locked_motion`]), else the move's own
fn move_to_with(cx: &Cx, x: f64, y: f64, delta: Option<(f64, f64)>) -> LuaResult<()> {
    let n = &cx.i.n;
    let movement = cx.input_object("MouseMovement", "MouseMovement");
    let mut mouse = cx.i.mouse.get();
    let first = !mouse.inside;
    let (dx, dy) = match delta {
        Some(delta) => delta,
        // (a move's Delta, and GetMouseDelta's, is the movement only while the client holds the mouse (MouseBehavior LockCenter
        // or LockCurrentPosition) and 0 while it is free: a 0.747 client's free moves read 0 (data/studio/selection-input.json),
        // and Roblox's CameraModule turns the camera by every move's Delta, which a client's free pointer never does)
        None if first || !cx.mouse_locked() => (0.0, 0.0),
        None => (x - mouse.processed_x, y - mouse.processed_y),
    };
    mouse.x = x;
    mouse.y = y;
    mouse.processed_x = x;
    mouse.processed_y = y;
    mouse.pending = false;
    mouse.inside = true;
    mouse.positioned = true;
    cx.i.mouse.set(mouse);
    // (a move takes hidden objects' hover again: visibility_changed)
    cx.i.hidden_idle.borrow_mut().clear();
    cx.update_legacy_mouse()?;
    cx.set_input(movement, if first { "Begin" } else { "Change" }, vector3(x, y - cx.inset(), 0.0), Some(vector3(dx, dy, 0.0)));
    let primary = cx.i.presses.borrow().iter().any(|(key, _)| *key == 1.0);
    drag::settle(cx, x, y);
    let ranks = walk::Ranks::new(cx);
    let Hovered { met, kept, processed } = match drag::detected(cx, &ranks).filter(|_| primary) {
        Some((target, _)) => detector_move(cx, &ranks, target, x, y, movement)?,
        None => hover(cx, &ranks, x, y, movement, primary)?,
    };
    cx.i.kept.set(kept);
    let now: FxHashSet<InstanceId> = met.list.iter().copied().collect();

    // (measured, a 0.747 client, P6d: a press whose cursor leaves the button and comes back still clicks it; Studio
    // cancelled the click)
    // (one in a ScreenGui that an Active object above keeps the move from stays Press: measured, T2)
    // (nor one a ScreenGui forgot or no longer shows: U05 pergui)
    let left: Vec<InstanceId> = cx
        .i
        .presses
        .borrow()
        .iter()
        .filter_map(|(_, press)| press.button.filter(|&b| press.holds(b, &ranks)))
        .filter(|b| !now.contains(b) && !cx.i.stale.borrow().contains(b))
        .collect();
    for id in left {
        cx.i.touch(id);
    }
    cx.flush_states();

    if primary {
        textbox::drag(cx, x, y)?;
    }

    cx.set_last_input_type("MouseMovement");
    // A move the GUI did not take goes to the bindings; the legacy Mouse.Move comes before UserInputService's event, sunk or
    // not (measured, r-engine issue 74's kit and U01)
    let processed = processed || context_actions::deliver(cx, movement)?;
    cx.fire_legacy("Move", Vec::new())?;
    cx.fire_uis(if first { n.InputBegan } else { n.InputChanged }, vec![Value::Instance(movement), Value::Bool(processed)]);
    Ok(())
}

/// What a move met: the objects as they lie after it, whether a ScrollingFrame or a UIDragDetector kept it, gameProcessed
struct Hovered {
    met: Met,
    kept: bool,
    processed: bool,
}

/// The objects in the cell of (x, y) as they lie now (hit.rs Cells), topmost first, and those in none: what a move that moves
/// objects may meet (one that was in none and comes to lie there is met at once: measured, T2)
fn asked_at(cx: &Cx, x: f64, y: f64) -> Vec<InstanceId> {
    let cells = hit::Cells::new(cx.engine);
    let asked = |entry: &&hit::Entry| cells.holds(entry, x, y) || hit::Cells::unplaced(entry);
    cx.i.hit_order(cx.engine).iter().rev().filter(asked).map(|entry| entry.id).collect()
}

/// Whether `id` is in the cell of (x, y)
fn in_cell(cx: &Cx, id: InstanceId, x: f64, y: f64) -> bool {
    let cells = hit::Cells::new(cx.engine);
    cx.i.hit_order(cx.engine).iter().any(|entry| entry.id == id && cells.holds(entry, x, y))
}

/// A move of a UIDragDetector's drag (measured in a 0.747 client, T2). The drag is asked first and keeps the move: the other
/// ScreenGuis get nothing of it and keep what they hover, Draggable objects and held ScrollingFrames do not follow it. In the
/// dragged object's ScreenGui the mouse meets what was in its cell (hit.rs Cells) before the object moved and holds it by its
/// shape after: a jump into a cell the object was not in leaves it, and its children, and the next move enters them again.
/// MouseMoved comes to the dragged object first (wherever it was), then to what the mouse meets; entering and leaving are
/// MouseEnter and MouseLeave alone (no InputBegan, InputChanged or Hover).
fn detector_move(cx: &Cx, ranks: &walk::Ranks, target: InstanceId, x: f64, y: f64, movement: InstanceId) -> LuaResult<Hovered> {
    let moved = |id: InstanceId| cx.fire(id, cx.i.n.MouseMoved, vec![Value::Number(x), Value::Number(y)]);
    let rank = ranks.of(cx, target);
    let lay = Met::at(cx, x, y);
    let asked = asked_at(cx, x, y);
    // (a TextBox follows the held button by itself too)
    if lay.list.contains(&target) && cx.is(target, cx.i.c.TextBox) {
        moved(target);
    }
    drag::detect(cx, x, y)?;
    let met = Met::at(cx, x, y);
    // (hidden, by an ancestor, it still does where its rect holds the mouse: U05 dragx)
    if met.list.contains(&target) || hidden_under(cx, target, x, y) {
        moved(target);
    }
    let here: Vec<InstanceId> = met.list.iter().copied().filter(|id| asked.contains(id) && ranks.of(cx, *id) == rank).collect();
    for &id in here.iter().filter(|&&id| id != target) {
        moved(id);
    }
    let previous = cx.i.hovered.borrow().clone();
    let (before, others): (Pairs, Pairs) =
        previous.into_iter().partition(|&(_, root)| rank.is_some() && ranks.of_root(root) == rank);
    let before: Vec<InstanceId> = before.into_iter().map(|(id, _)| id).collect();
    cx.i.skipped.borrow_mut().extend(here.iter().copied().filter(|id| before.contains(id)));
    for &id in before.iter().filter(|id| !here.contains(id)) {
        mouse_left(cx, id, x, y, movement);
    }
    for &id in here.iter().filter(|id| !before.contains(id)) {
        entered_below(cx, id, x, y);
    }
    let entered = here.into_iter().map(|id| (id, ranks.root(rank).unwrap_or_else(|| cx.root_of(id))));
    *cx.i.hovered.borrow_mut() = others.into_iter().chain(entered).collect();
    Ok(Hovered { met, kept: true, processed: true })
}

/// Whether `id` is hidden and its unturned rect holds (x, y) (a UIDragDetector's drag meets hidden objects so: measured, U05 dragx)
fn hidden_under(cx: &Cx, id: InstanceId, x: f64, y: f64) -> bool {
    cx.record(id, |r| {
        let (left, top) = super::layout::absolute_position(r);
        !r.visible && x >= left && y >= top && x <= left + r.w && y <= top + r.h
    })
    .unwrap_or(false)
}

/// The mouse left `id`
fn mouse_left(cx: &Cx, id: InstanceId, x: f64, y: f64, movement: InstanceId) {
    cx.i.hovered_set.borrow_mut().remove(&id);
    cx.i.release_look.borrow_mut().remove(&id);
    cx.i.held_look.borrow_mut().remove(&id);
    if cx.i.selected.get() == Some(id) {
        cx.i.selection_hover.set(false);
    }
    cx.i.stale.borrow_mut().remove(&id);
    cx.i.released_idle.borrow_mut().remove(&id);
    cx.i.below_held.borrow_mut().remove(&id);
    cx.i.touch(id);
    let skipped = cx.i.skipped.borrow_mut().remove(&id);
    if cx.alive(id) {
        cx.fire(id, cx.i.n.MouseLeave, vec![Value::Number(x), Value::Number(y)]);
        if !skipped {
            cx.fire(id, cx.i.n.InputEnded, vec![Value::Instance(movement)]);
        }
    }
    cx.flush_one(id);
}

/// The mouse came to `id` where a held frame or a UIDragDetector's drag keeps the movement from it: Idle until a press it got ends
/// on it or the cursor leaves it, and a held press clicks it no more (measured, T1)
fn entered_below(cx: &Cx, id: InstanceId, x: f64, y: f64) {
    // (but Press, if one got it as the mouse lay there: measured, T2)
    cx.i.release_look.borrow_mut().remove(&id);
    if cx.i.hovered_set.borrow_mut().insert(id) {
        cx.i.below_held.borrow_mut().insert(id);
    }
    cx.i.skipped.borrow_mut().insert(id);
    for (_, press) in cx.i.presses.borrow_mut().iter_mut().filter(|(_, press)| press.button == Some(id)) {
        press.clickable = false;
    }
    cx.fire(id, cx.i.n.MouseEnter, vec![Value::Number(x), Value::Number(y)]);
}

/// Hover update for the cursor at (x, y) where no UIDragDetector's drag keeps it, ScreenGui by ScreenGui from the top down to
/// the first with an Active object under the cursor (measured in a 0.747 client, P6d; walk.rs): in each, MouseMoved on every
/// object under the cursor, InputChanged on those already hovered, MouseLeave + InputEnded on those left, MouseEnter +
/// InputBegan on those entered (topmost first; an Active object keeps nothing from the objects below it in its ScreenGui).
/// What the cursor hovers in lower ScreenGuis stays hovered, with its GuiState.
fn hover(cx: &Cx, ranks: &walk::Ranks, x: f64, y: f64, movement: InstanceId, primary: bool) -> LuaResult<Hovered> {
    let n = &cx.i.n;
    let draggable = if primary { drag::dragged(cx) } else { Vec::new() };
    let mut met = Met::at(cx, x, y);
    let position = || vec![Value::Number(x), Value::Number(y)];
    // Measured (P6d, OT3, T1): a ScrollingFrame that heard a left press and no release since keeps the movement where it keeps
    // a press (scrolling::keeps): a frame whose thumb a press ever held wherever the mouse is, from everything; another in the
    // cells of its rect (hit.rs Cells) from what is below it, in lower ScreenGuis altogether, while what is above it meets
    // the mouse as ever and it fires no MouseMoved itself. What is below it in its ScreenGui is entered and left (MouseEnter
    // and MouseLeave alone) but gets no Input* event and shows no GuiState, and the canvas does not move.
    let heard: Vec<InstanceId> = cx.i.heard.borrow().clone();
    let mut kept = false;
    // (a frame whose thumb was held once is asked first, and again in its place: it fires MouseMoved twice)
    for u in met.all.iter().filter(|u| scrolling::thumbed(cx, u.id)) {
        let held = heard.contains(&u.id);
        let keeps = held && scrolling::keeps(cx, u.id, x, y);
        if held && scrolling::grabbed(cx) == Some(u.id) {
            scrolling::drag_thumb(cx, x, y)?;
        }
        if keeps {
            kept = true;
            break;
        }
        if u.shape && met.walk(cx, ranks).handles(ranks.of(cx, u.id)) {
            cx.fire(u.id, n.MouseMoved, position());
        }
    }
    let swallowed = kept;
    let mut processed = met.list.iter().any(|&id| met.sinks(cx, id));
    if !swallowed {
        let keeper = met.keeper(cx, ranks, &heard, x, y);
        kept = keeper.is_some();
        // Measured (T1): a Draggable object follows a move that comes to it: in its cells, in a ScreenGui the move is handed
        // to, not below a frame that keeps it
        let follows = |&target: &InstanceId| cx.alive(target) && met.asks(cx, ranks, &keeper, target, x, y);
        let dragged: Vec<(InstanceId, Option<usize>)> = draggable.into_iter().filter(follows).map(|target| (target, ranks.of(cx, target))).collect();
        let asked = if dragged.is_empty() { Vec::new() } else { asked_at(cx, x, y) };
        let mut reach = met.reach(cx, ranks, &keeper);
        // (by the ScreenGui each was entered in, one no longer shown aside: U05 pergui)
        let previous = cx.i.hovered.borrow().clone();
        let hovered: Vec<(InstanceId, Option<usize>)> =
            previous.iter().filter_map(|&(o, root)| ranks.of_root(root).map(|rank| (o, Some(rank)))).collect();
        // Measured (P6d): while a press that began on a TextBox is held and the cursor is on that TextBox, it gets MouseMoved
        // twice and the objects below it in its ScreenGui get neither MouseMoved nor InputChanged
        let selecting = cx.i.presses.borrow().iter().find(|(key, _)| *key == 1.0).and_then(|(_, press)| press.sink).filter(|&sink| cx.is(sink, cx.i.c.TextBox));
        // (and a focused TextBox under the cursor, held or not: measured OT3)
        let focused = textbox::focused_box(cx).filter(|&o| !met.unsinking.contains(&o));
        // Measured (T2): the focused TextBox is asked first, before what is above it, and fires MouseMoved for that; once more
        // while it has the mouse, from its focus or the move that came to it until one that does not
        let first = focused.filter(|&o| met.list.contains(&o) && reach.handles(ranks.of(cx, o)));
        if let Some(text_box) = first {
            for _ in 0..if cx.i.text.holds_mouse.get() { 2 } else { 1 } {
                cx.fire(text_box, n.MouseMoved, position());
            }
        }
        cx.i.text.holds_mouse.set(first.is_some());
        // (an unfocused TextBox with a UIDragDetector fires MouseMoved once more at each move after the one that came to it, as a
        // focused one does: measured, U05 dragx)
        let boxed = met
            .list
            .iter()
            .copied()
            .find(|&o| Some(o) != focused && cx.is(o, cx.i.c.TextBox) && drag::has_detector(cx, o) && reach.handles(ranks.of(cx, o)));
        if let Some(text_box) = boxed.filter(|&o| cx.i.box_mouse.get() == Some(o)) {
            cx.fire(text_box, n.MouseMoved, position());
        }
        cx.i.box_mouse.set(boxed);
        let visited: Vec<(InstanceId, Option<usize>)> = hovered.iter().chain(&dragged).copied().collect();
        for rank in walk::visit_order(&reach, &visited) {
            let mut here = reach.group(rank).to_vec();
            let before: Vec<InstanceId> = hovered.iter().filter(|(_, r)| *r == rank).map(|(o, _)| *o).collect();
            let cut = selecting.or(focused).filter(|text_box| here.contains(text_box));
            // Measured (T2): the objects are asked in turn, topmost first, and a Draggable one moves in its turn, after its own
            // MouseMoved. So the mouse is on what holds it as it lies at its turn, of what was in its cell before (a jump leaves
            // the object's children); the ScreenGuis the move is handed to, and gameProcessed, go by how all lay before it
            let turns: Vec<InstanceId> = dragged.iter().filter(|&&(_, r)| r == rank).map(|&(target, _)| target).collect();
            if !before.is_empty() || !here.is_empty() || !turns.is_empty() {
                let mut past = false;
                let mut hold = |id: InstanceId| {
                    if !past && !reach.is_sunk(id) && keeper.as_ref().is_none_or(|keeper| keeper.frame != id) {
                        cx.fire(id, n.MouseMoved, position());
                    }
                    if cut == Some(id) {
                        if selecting.is_some() && first != Some(id) {
                            cx.fire(id, n.MouseMoved, position());
                        }
                        past = true;
                    }
                };
                if turns.is_empty() {
                    here.iter().copied().for_each(&mut hold);
                } else {
                    here = Vec::new();
                    for &id in asked.iter().filter(|&&id| ranks.of(cx, id) == rank) {
                        if met.list.contains(&id) {
                            hold(id);
                        }
                        if turns.contains(&id) {
                            drag::move_to(cx, id, x, y)?;
                            met = Met::at(cx, x, y);
                        }
                        if met.list.contains(&id) {
                            here.push(id);
                        }
                    }
                    match reach.groups.iter_mut().find(|(r, _)| *r == rank) {
                        Some((_, objects)) => objects.clone_from(&here),
                        None => reach.groups.push((rank, here.clone())),
                    }
                }
                let cut = selecting.or(focused).and_then(|text_box| here.iter().position(|&o| o == text_box));
                let below = |index: usize| cut.is_some_and(|c| index > c);
                for (index, &id) in here.iter().enumerate() {
                    if before.contains(&id) {
                        if below(index) || reach.is_sunk(id) {
                            cx.i.skipped.borrow_mut().insert(id);
                        } else {
                            cx.i.skipped.borrow_mut().remove(&id);
                            cx.fire(id, n.InputChanged, vec![Value::Instance(movement)]);
                        }
                        if cx.i.stale.borrow_mut().remove(&id) {
                            cx.i.touch(id);
                        }
                    }
                }
                for &id in &before {
                    if !here.contains(&id) {
                        mouse_left(cx, id, x, y, movement);
                    }
                }
                for (index, &id) in here.iter().enumerate() {
                    if !before.contains(&id) {
                        // (below a focused TextBox too: measured, T2)
                        if below(index) || reach.is_sunk(id) {
                            entered_below(cx, id, x, y);
                            continue;
                        }
                        cx.i.hovered_set.borrow_mut().insert(id);
                        cx.i.released_idle.borrow_mut().remove(&id);
                        cx.i.below_held.borrow_mut().remove(&id);
                        cx.i.release_look.borrow_mut().remove(&id);
                        // (stale where it was before it went to this ScreenGui: U05 pergui)
                        cx.i.stale.borrow_mut().remove(&id);
                        cx.i.touch(id);
                        cx.fire(id, n.MouseEnter, position());
                        cx.fire(id, n.InputBegan, vec![Value::Instance(movement)]);
                        cx.flush_one(id);
                    }
                }
            }
        }
        // (what an Active object above keeps the movement from turns stale, what a frame keeps it from does not; the lists of
        // ScreenGuis no longer shown stay as they are)
        let unkept = met.walk(cx, ranks);
        let mut over: Vec<(InstanceId, InstanceId)> = reach
            .groups
            .iter()
            .flat_map(|(rank, objects)| objects.iter().map(move |&id| (id, *rank)))
            .map(|(id, rank)| (id, ranks.root(rank).unwrap_or_else(|| cx.root_of(id))))
            .collect();
        for &(id, root) in &previous {
            let rank = ranks.of_root(root);
            if rank.is_none() || !reach.handles(rank) {
                // (an object the move reaches in another ScreenGui's list is hovered there)
                if rank.is_some() && !unkept.handles(rank) && !over.iter().any(|&(o, _)| o == id) {
                    cx.i.stale.borrow_mut().insert(id);
                }
                over.push((id, root));
            }
        }
        *cx.i.hovered.borrow_mut() = over;
    }
    // (a move a frame keeps is processed, measured T1)
    processed |= kept;
    Ok(Hovered { met, kept, processed })
}

// Touch (--device touch: pointer button 1 is a finger, any number of them): touch.rs

/// A button / wheel event at (X, Y): the mouse position follows, the hover state does not.
fn ensure_at(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let mut mouse = cx.i.mouse.get();
    let changed = x != mouse.x || y != mouse.y;
    if changed || !mouse.positioned {
        mouse.x = x;
        mouse.y = y;
        mouse.positioned = true;
        cx.i.mouse.set(mouse);
        if changed {
            cx.update_legacy_mouse()?;
        }
    }
    Ok(())
}

/// Applies a waiting mouse position (per frame, and before the pointer leaves).
fn process_move(cx: &Cx) -> LuaResult<()> {
    if cx.touch_device() {
        return touch::process_moves(cx);
    }
    if locked_motion(cx)? {
        return Ok(());
    }
    let mut mouse = cx.i.mouse.get();
    if mouse.relative_pending {
        // (a free mouse's relative motion moves the cursor)
        mouse.x += mouse.relative.0;
        mouse.y += mouse.relative.1;
        mouse.relative = (0.0, 0.0);
        mouse.relative_pending = false;
        mouse.pending = true;
        cx.i.mouse.set(mouse);
    }
    if mouse.pending {
        move_to(cx, mouse.x, mouse.y)?;
    }
    Ok(())
}

/// The mouse while UserInputService.MouseBehavior locks it (LockCenter, LockCurrentPosition), measured on a 0.747 client
/// (VirtualInputManager moves on the sim's frame clock, two sessions alike; PLAY-2): the cursor stays where it was locked
/// (LockCenter: the screen's centre, where it moves at the lock's first input phase with an InputChanged of no motion, even
/// from the centre, as the first input phase after the lock ends fires one where it stayed; LockCurrentPosition fires none at
/// either), and each input phase with motion fires one InputChanged of MouseMovement at that point whose Delta is the frame's
/// relative motion, summed, times MouseDeltaSensitivity (an absolute move gives none); GetMouseDelta reads that motion until
/// the next input phase, and none in a frame without it or while the mouse is free. Whether the mouse is locked.
fn locked_motion(cx: &Cx) -> LuaResult<bool> {
    let n = &cx.i.n;
    let Some(uis) = cx.service("UserInputService") else { return Ok(false) };
    let mut mouse = cx.i.mouse.get();
    let was_centred = mouse.centred;
    // (a move in the input phase where the centre lock ends fires its own Change in place of that one: not measured)
    let moved = mouse.pending || mouse.relative_pending;
    let (behavior, sensitivity) = {
        let state = cx.engine.state.borrow();
        let behavior = match state.dom.raw_get(uis, n.MouseBehavior) {
            Some(Value::EnumItem(item)) => Some(*item),
            _ => None,
        };
        let sensitivity = match state.dom.raw_get(uis, n.MouseDeltaSensitivity) {
            Some(Value::Number(value)) => *value,
            _ => 1.0,
        };
        (behavior, sensitivity)
    };
    let reflection = &cx.engine.reflection;
    let centre = behavior.is_some() && behavior == reflection.enum_item("MouseBehavior", "LockCenter");
    if !centre && (behavior.is_none() || behavior != reflection.enum_item("MouseBehavior", "LockCurrentPosition")) {
        if was_centred {
            mouse.centred = false;
            cx.i.mouse.set(mouse);
            if !moved && mouse.inside {
                move_to_with(cx, mouse.x, mouse.y, Some((0.0, 0.0)))?;
            }
        }
        return Ok(false);
    }
    let (x, y) = if centre {
        let (width, height) = cx.engine.profile().device.viewport();
        (width / 2.0, height / 2.0)
    } else {
        (mouse.processed_x, mouse.processed_y)
    };
    let recentred = centre && (!was_centred || mouse.processed_x != x || mouse.processed_y != y || !mouse.inside);
    let released = was_centred && !centre && !moved;
    let motion = (mouse.relative.0 * sensitivity, mouse.relative.1 * sensitivity);
    mouse.x = x;
    mouse.y = y;
    mouse.pending = false;
    mouse.relative = (0.0, 0.0);
    mouse.relative_pending = false;
    mouse.centred = centre;
    // (a locked mouse is the window's: its first InputChanged is a Change, measured, as the recentring's is)
    mouse.inside = true;
    if recentred || released {
        cx.i.mouse.set(mouse);
        move_to_with(cx, x, y, Some((0.0, 0.0)))?;
        return Ok(true);
    }
    if moved {
        mouse.frame_delta = (motion.0 as f32, motion.1 as f32);
        cx.i.mouse.set(mouse);
        move_to_with(cx, x, y, Some(motion))?;
    } else {
        cx.i.mouse.set(mouse);
    }
    Ok(true)
}

/// The pointer left the viewport: hovered objects are left, the movement input ends.
fn leave(cx: &Cx) -> LuaResult<()> {
    process_move(cx)?;
    let mut mouse = cx.i.mouse.get();
    mouse.positioned = false;
    if !mouse.inside {
        cx.i.mouse.set(mouse);
        return Ok(());
    }
    let n = &cx.i.n;
    let movement = cx.input_object("MouseMovement", "MouseMovement");
    cx.set_input(movement, "End", vector3(mouse.x, mouse.y - cx.inset(), 0.0), Some(vector3(0.0, 0.0, 0.0)));
    mouse.inside = false;
    cx.i.mouse.set(mouse);
    let ranks = walk::Ranks::new(cx);
    let (hovered, kept): (Pairs, Pairs) =
        std::mem::take(&mut *cx.i.hovered.borrow_mut()).into_iter().partition(|&(_, root)| ranks.of_root(root).is_some());
    *cx.i.hovered.borrow_mut() = kept;
    cx.i.stale.borrow_mut().clear();
    for (id, _) in hovered {
        cx.i.hovered_set.borrow_mut().remove(&id);
        if cx.i.selected.get() == Some(id) {
            cx.i.selection_hover.set(false);
        }
        cx.i.released_idle.borrow_mut().remove(&id);
        cx.i.below_held.borrow_mut().remove(&id);
        cx.i.touch(id);
        if cx.alive(id) {
            cx.fire(id, n.MouseLeave, vec![Value::Number(mouse.x), Value::Number(mouse.y)]);
            cx.fire(id, n.InputEnded, vec![Value::Instance(movement)]);
        }
    }
    for (_, press) in cx.i.presses.borrow_mut().iter_mut() {
        press.clickable = false;
    }
    cx.flush_states();
    cx.fire_uis(n.InputEnded, vec![Value::Instance(movement), Value::Bool(false)]);
    Ok(())
}

// Mouse buttons


/// A gamepad's buttons, D-pad and sticks arrive as Gamepad1, a keyboard's keys as Keyboard.
fn key_input_type(code_name: &str) -> &'static str {
    const GAMEPAD: [&str; 18] = ["ButtonA", "ButtonB", "ButtonX", "ButtonY", "ButtonL1", "ButtonL2", "ButtonL3", "ButtonR1", "ButtonR2", "ButtonR3",
        "ButtonStart", "ButtonSelect", "DPadUp", "DPadDown", "DPadLeft", "DPadRight", "Thumbstick1", "Thumbstick2"];
    if GAMEPAD.contains(&code_name) { "Gamepad1" } else { "Keyboard" }
}

/// Hands a replayed key or mouse button going down or up to the engine's InputActions (r-engine's
/// services::input_actions::deliver: the actions bound to it take it as a client delivers it, after
/// UserInputService's own events, which the callers fire first). Mouse buttons are the KeyCode items
/// a binding names them by.
fn deliver_to_actions(cx: &Cx, key: Option<EnumItemId>, down: bool) {
    if let Some(key) = key {
        services::input_actions::deliver(cx.engine, key, down);
    }
}

/// The KeyCode item an InputBinding names mouse button `button` (1 left, 2 right, 3 middle) by.
fn button_key(cx: &Cx, button: f64) -> Option<EnumItemId> {
    let name = if button == 2.0 {
        "MouseRightButton"
    } else if button == 3.0 {
        "MouseMiddleButton"
    } else {
        "MouseLeftButton"
    };
    cx.engine.reflection.enum_item("KeyCode", name)
}

fn button_type(button: f64) -> &'static str {
    if button == 2.0 {
        BUTTON_TYPES[1]
    } else if button == 3.0 {
        BUTTON_TYPES[2]
    } else {
        BUTTON_TYPES[0]
    }
}

fn position_delta(cx: &Cx, object: InstanceId, x: f64, y: f64) -> (Value, Value) {
    let previous = match cx.get(object, cx.i.n.Position) {
        Some(Value::Vector3(v)) => v,
        _ => dom::Vector3::new(0.0, 0.0, 0.0),
    };
    let position = dom::Vector3::new(x as f32, (y - cx.inset()) as f32, 0.0);
    let delta = dom::Vector3::new(position.x - previous.x, position.y - previous.y, position.z - previous.z);
    (Value::Vector3(position), Value::Vector3(delta))
}

/// What a mouse button's press or release reaches ([`press_reach`])
struct Reach {
    /// The objects it fires InputBegan on
    receivers: Vec<InstanceId>,
    /// What takes it: a GuiButton, a TextBox, a scroll bar's ScrollingFrame, or for a left press an object with a UIDragDetector
    sink: Option<InstanceId>,
    /// The ScreenGuis it is handed to, with every object of theirs whose shape holds the point
    walk: walk::Walk,
    /// Per group of the walk, how many of its objects are above the sink or the sink itself
    ends: Vec<usize>,
    /// The ScrollingFrames that hear it, above the sink or as the sink (Under::asked), topmost first
    scrollers: Vec<InstanceId>,
}

/// The objects a press or release of `button` meets at (x, y): by their shapes, and for the left button the TextBoxes by
/// their rects and the ScrollingFrames of `bars` (a thumb under the point)
fn press_list(cx: &Cx, button: f64, x: f64, y: f64, bar: impl Fn(InstanceId) -> bool) -> Vec<Under> {
    cx.under(x, y, |u| button == 1.0 && if u.area == Area::TextBox { u.rect } else { u.asked || bar(u.id) })
}

/// A mouse button's press or release, ScreenGui by ScreenGui from the top (measured in a 0.747 client, P6d): in each the
/// objects under the cursor down to its first GuiButton / TextBox (the sink) get the press (an Active Frame above a
/// button keeps nothing from it); a ScreenGui with a sink or an Active object under the cursor is the last. The middle
/// button (3) has no sink: every object under the cursor in that last ScreenGui gets it (measured, P6e).
///
/// The left button meets a TextBox by its unturned, unrounded rect (measured, OT3): where only its rect holds the point
/// it takes focus and keeps the press from what is below it, without an event of its own; where only its shape does (a
/// turned one's corner) it is no sink and its Active does not count. A scroll bar's thumb (`bars`: its ScrollingFrame) is
/// a sink too: it keeps the press from the objects below the frame, a button above it keeps it from the thumb.
///
/// An object with a UIDragDetector is a left press's sink, whatever it is; a button or TextBox with one is none for anything
/// else, a left release among it: that goes to the button below. A TextBox is a sink of left presses, the focused one of the
/// second button's too, and of the release whose press it took, alone (measured, T2; `release`: the sink of the press it ends).
///
/// While a UIDragDetector's drag holds the left button (`held`: its object and ScreenGui), the other buttons take no sink in that
/// ScreenGui and only the dragged object stops them there (measured, U05 dragx: a button below the dragged object, or beside it,
/// fires no MouseButton2Down and stops nothing).
fn press_reach(
    cx: &Cx,
    ranks: &walk::Ranks,
    list: &[Under],
    button: f64,
    bars: &[InstanceId],
    release: Option<Option<InstanceId>>,
    held: Option<(InstanceId, usize)>,
) -> Reach {
    let mut out = Reach {
        receivers: Vec::new(),
        sink: None,
        walk: walk::Walk { floor: None, groups: Vec::new(), sunk: FxHashSet::default() },
        ends: Vec::new(),
        scrollers: Vec::new(),
    };
    let ids: Vec<InstanceId> = list.iter().map(|u| u.id).collect();
    let of = |id: InstanceId| list.iter().find(|u| u.id == id);
    let shaped = |id: InstanceId| of(id).is_some_and(|u| u.shape);
    let takes = |id: InstanceId| match of(id) {
        Some(_) if button > 2.0 => false,
        Some(u) if u.area == Area::Scroller && button == 1.0 && bars.contains(&id) => true,
        Some(u) if drag::has_detector(cx, id) => button == 1.0 && release.is_none() && u.shape,
        Some(u) if u.area == Area::TextBox => match release {
            Some(taken) => taken == Some(id) && if button == 1.0 { u.rect } else { u.shape },
            None if button == 1.0 => u.rect,
            None => u.shape && cx.i.text.focused.get() == Some(id),
        },
        Some(u) if u.area == Area::Scroller => false,
        Some(u) => u.shape && cx.is(id, cx.i.c.GuiButton),
        None => false,
    };
    for (rank, objects) in walk::groups(cx, ranks, &ids) {
        let dragged_here = held.filter(|&(_, at)| button != 1.0 && rank == Some(at)).map(|(target, _)| target);
        let found = if dragged_here.is_some() { None } else { objects.iter().position(|&o| takes(o)) };
        let end = found.map_or(objects.len(), |index| index + 1);
        out.receivers.extend(objects[..end].iter().copied().filter(|&o| shaped(o)));
        out.ends.push(objects[..end].iter().filter(|&&o| shaped(o)).count());
        // (a ScrollingFrame that a UIDragDetector drags does not hear its press: measured, T2)
        let dragged = found.map(|index| objects[index]).filter(|&o| !bars.contains(&o) && drag::has_detector(cx, o));
        out.scrollers.extend(objects[..end].iter().copied().filter(|&o| Some(o) != dragged && of(o).is_some_and(|u| u.asked)));
        // (the middle button passes an inactive button: only an Active object stops it, measured P6e)
        let stops = found.is_some()
            || objects.iter().any(|&o| dragged_here.is_none_or(|target| o == target) && of(o).is_some_and(|u| u.shape && active_to(cx, u, button)));
        if let Some(index) = found {
            out.sink = Some(objects[index]);
        }
        out.walk.groups.push((rank, objects.into_iter().filter(|&o| shaped(o)).collect()));
        if stops {
            out.walk.floor = rank;
            break;
        }
    }
    out
}

/// Whether `under` stops a press or release of `button` as an Active object (a TextBox stops the left button by its rect, too)
fn active_to(cx: &Cx, under: &Under, button: f64) -> bool {
    sinks_mouse(cx, under.id) && (button != 1.0 || under.area != Area::TextBox || under.rect)
}

/// Whether an Active object under a press or release of `button` processes it
fn active_under(cx: &Cx, under: &[Under], button: f64) -> bool {
    under.iter().any(|u| u.shape && active_to(cx, u, button))
}

/// The press's sink takes it: MouseButton1Down / 2Down on a GuiButton (buttons 1 and 2), focus and the caret on a TextBox
/// (button 1), neither on one with a UIDragDetector: its drag begins (button 1)
fn press_sink(cx: &Cx, button: f64, sink: InstanceId, x: f64, y: f64, object: InstanceId) -> LuaResult<()> {
    let n = &cx.i.n;
    if button == 1.0 && drag::has_detector(cx, sink) && !scrolling::on_thumb(cx, sink, x, y) {
        drag::start(cx, sink, x, y);
    } else if cx.is(sink, cx.i.c.GuiButton) && button <= 2.0 {
        if let Some((_, press)) = cx.i.presses.borrow_mut().iter_mut().find(|(key, _)| *key == button) {
            press.button = Some(sink);
            press.clickable = true;
        }
        if button == 1.0 {
            cx.i.armed.borrow_mut().insert(sink);
        }
        cx.i.touch(sink);
        let event = if button == 1.0 { n.MouseButton1Down } else { n.MouseButton2Down };
        cx.fire(sink, event, vec![Value::Number(x), Value::Number(y)]);
    } else if cx.is(sink, cx.i.c.TextBox) && button == 1.0 {
        textbox::press(cx, sink, x, y, object)?;
    }
    Ok(())
}

/// The ScrollingFrame whose thumb a press holds, where it keeps a left press or release at (x, y) from the objects below it: in
/// its cells, along its bar, where nothing clips it
fn held_thumb(cx: &Cx, button: f64, under: &[Under], x: f64, y: f64) -> Option<InstanceId> {
    scrolling::grabbed(cx).filter(|&frame| button == 1.0 && scrolling::along_bar(cx, frame, x, y) && under.iter().any(|u| u.id == frame && u.asked && u.open))
}

/// A mouse button pressed at (x, y); `bound`: MouseButton1 pressed by a key BindActivate bound ([`bound_click`]), which
/// UserInputService and the InputActions do not hear. Whether the GUI or a binding took it.
fn button_down(cx: &Cx, button: f64, x: f64, y: f64, bound: bool) -> LuaResult<bool> {
    ensure_at(cx, x, y)?;
    cx.i.clicked_this_frame.set(true);
    drag::settle(cx, x, y);
    let n = &cx.i.n;
    let type_name = button_type(button);
    let object = cx.input_object(if bound { BOUND_CLICK } else { type_name }, type_name);
    let (position, delta) = position_delta(cx, object, x, y);
    cx.set_input(object, "Begin", position, Some(delta));

    let under = press_list(cx, button, x, y, |id| scrolling::on_thumb(cx, id, x, y));
    let bars: Vec<InstanceId> = under.iter().filter(|u| u.area == Area::Scroller && button == 1.0 && scrolling::on_thumb(cx, u.id, x, y)).map(|u| u.id).collect();
    let list: Vec<InstanceId> = under.iter().filter(|u| u.shape).map(|u| u.id).collect();
    let ranks = walk::Ranks::new(cx);
    // (a thumb an earlier press still holds, its release unheard, follows the press and keeps it: measured, T1)
    let held = held_thumb(cx, button, &under, x, y);
    if held.is_some() {
        scrolling::drag_thumb(cx, x, y)?;
    }
    let stops: Vec<InstanceId> = bars.iter().copied().chain(held).collect();
    let dragging = drag::detected(cx, &ranks).filter(|_| cx.i.presses.borrow().iter().any(|(key, _)| *key == 1.0));
    let Reach { receivers, sink, walk: reach, ends, scrollers } = press_reach(cx, &ranks, &under, button, &stops, None, dragging);
    // (another button's press on a button cancels the left button's click of it: measured, U05 dragx)
    for (key, press) in cx.i.presses.borrow_mut().iter_mut() {
        if *key != button && press.button.is_some_and(|b| receivers.contains(&b)) {
            press.clickable = false;
        }
    }
    if button == 1.0 {
        let mut heard = cx.i.heard.borrow_mut();
        heard.retain(|&id| cx.alive(id) && !scrollers.contains(&id));
        heard.extend(scrollers);
    }
    let processed = active_under(cx, &under, button) || sink.is_some();
    for &id in &receivers {
        cx.i.released_idle.borrow_mut().remove(&id);
        cx.i.below_held.borrow_mut().remove(&id);
        cx.i.held_look.borrow_mut().remove(&id);
        cx.i.let_go.borrow_mut().remove(&id);
        // (Press on what is under it, whatever a frame kept from it: measured, T1; or no move entered yet: U05 taps)
        cx.i.release_look.borrow_mut().remove(&id);
        if cx.i.kept.get() {
            cx.i.hovered_set.borrow_mut().insert(id);
        } else if !cx.i.hovered_set.borrow().contains(&id) {
            cx.i.press_look.borrow_mut().insert(id);
        }
    }
    {
        let mut presses = cx.i.presses.borrow_mut();
        presses.retain(|(key, _)| *key != button);
        let below = if sink.is_some() { reach.groups.last().zip(ends.last()).map_or(Vec::new(), |((_, objects), &end)| objects[end..].to_vec()) } else { Vec::new() };
        let roots = receivers.iter().map(|&o| Some(cx.root_of(o))).collect();
        let sink_root = sink.map(|o| cx.root_of(o));
        presses.push((button, Press { button: None, sink, clickable: false, receivers: receivers.clone(), roots, sink_root, below }));
        if button == 1.0 {
            cx.i.bound_press.set(bound);
        }
        presses.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    }

    // Measured: a click elsewhere releases the focused TextBox first (FocusLost(false, input)), before the InputBegan of what it
    // reaches (T2's jump4); one that reaches no GUI object, after the bindings ran for it (below; U01's stack)
    let release_focus = || {
        if let Some(focused) = textbox::focused_box(cx)
            && sink != Some(focused)
            && button <= 2.0
        {
            textbox::unfocus(cx, focused, false, Some(object), true);
        }
    };
    let release_late = !processed && receivers.is_empty();
    if !release_late {
        release_focus();
    }

    // The sink's MouseButton*Down, focus or DragStart come with its ScreenGui's InputBegan (measured, P6d: a lower ScreenGui's
    // button gets MouseButton1Down after an upper one's objects got InputBegan), and the Draggable objects' DragBegin: there
    // each object in its turn, before the first InputBegan (measured, T2)
    let sink_rank = sink.map(|s| ranks.of(cx, s));
    let mut sink_pending = sink;
    let thumb = sink.filter(|sink| bars.contains(sink));
    let on_bar = button == 1.0 && scrolling::press(cx, thumb.as_slice(), &list, x, y);
    for (rank, objects) in &reach.groups {
        for &id in objects.iter().filter(|id| receivers.contains(id)) {
            if sink_pending == Some(id) {
                press_sink(cx, button, id, x, y, object)?;
                sink_pending = None;
            }
            if button == 1.0 && !on_bar {
                drag::press(cx, id, x, y);
            }
        }
        // (a TextBox may take it by its rect alone)
        if let Some(sink) = sink_pending.filter(|_| sink_rank == Some(*rank)) {
            press_sink(cx, button, sink, x, y, object)?;
            sink_pending = None;
        }
        for &id in objects.iter().filter(|id| receivers.contains(id)) {
            cx.i.touch(id);
            cx.fire(id, n.InputBegan, vec![Value::Instance(object)]);
            cx.flush_one(id);
        }
    }
    cx.flush_states();

    if !bound {
        cx.set_last_input_type(type_name);
    }
    // A press the GUI did not take goes to the bindings (measured, U01: before the focused TextBox's FocusLost)
    let sunk = !processed && context_actions::deliver(cx, object)?;
    if release_late {
        release_focus();
    }
    let processed = processed || sunk;
    // Measured (a 0.747 client, P6e): the legacy Mouse gets Button1Down / Button2Down only for a press the GUI did not
    // process, before UserInputService's InputBegan
    if !processed {
        legacy_button(cx, button, true)?;
    }
    if bound {
        return Ok(processed);
    }
    cx.fire_uis(n.InputBegan, vec![Value::Instance(object), Value::Bool(processed)]);
    // Measured: a press the GUI processed (a GuiButton or TextBox takes it, an Active object is under it) or a binding sank
    // never reaches an InputAction
    if !processed {
        deliver_to_actions(cx, button_key(cx, button), true);
    }
    Ok(processed)
}

/// The legacy Mouse's Button1Down / Up and Button2Down / Up (the middle button has none)
fn legacy_button(cx: &Cx, button: f64, down: bool) -> LuaResult<()> {
    match (button as u8, down) {
        (1, true) => cx.fire_legacy("Button1Down", Vec::new()),
        (1, false) => cx.fire_legacy("Button1Up", Vec::new()),
        (2, true) => cx.fire_legacy("Button2Down", Vec::new()),
        (2, false) => cx.fire_legacy("Button2Up", Vec::new()),
        _ => Ok(()),
    }
}

fn activation_count(cx: &Cx, button: InstanceId) -> f64 {
    let now = cx.now();
    let serial = cx.engine.state.borrow().dom.get(button).map_or(0, |instance| instance.serial);
    let mut table = cx.i.last_activation.borrow_mut();
    let last = match table.get(&button) {
        Some(&(seen, time, count)) if seen == serial => Some((time, count)),
        // never activated: its making counts as an activation with 0 (measured, P6e)
        _ => cx.i.made.borrow().time(serial, now).map(|time| (time, 0.0)),
    };
    let count = match last {
        Some((time, count)) if now - time < CLICK_TIMEOUT => count + 1.0,
        _ => 0.0,
    };
    table.insert(button, (serial, now, count));
    count
}

/// A release's button events on its sink: MouseButton1Click (the press on this button), MouseButton1Up, Activated (the
/// press taken by this button, not dragged); MB2: Click, SecondaryActivated (an inactive button's too, measured P6e), Up.
/// MouseButton*Up fires on the button
/// under the cursor wherever the press began. A 0.747 client (P6d) clicks a button the cursor left and came back to
/// during the press (Studio did not), and activates a button a release ends on only if a press took it before (a press on
/// empty space or on a Frame released over a fresh button gives it MouseButton1Up and InputEnded only, where Studio
/// activated it): MouseButton1Down arms it until its next MouseButton1Up, so a press that ended elsewhere leaves it armed
/// for the next release on it, whatever press that ends (OT3). A Draggable button whose drag the release ends is clicked but
/// not activated, moved or not (T2).
fn release_sink(cx: &Cx, button: f64, sink: InstanceId, current: Option<&Press>, dragged: bool, at: (f64, f64), object: InstanceId) {
    let (x, y) = at;
    let n = &cx.i.n;
    if !cx.is(sink, cx.i.c.GuiButton) || button > 2.0 {
        return;
    }
    // (a button moved to another ScreenGui since the press is not clicked: measured, U05 pergui)
    let clicked = current.is_some_and(|c| c.button == Some(sink) && c.clickable && c.sink_root.is_none_or(|root| root == cx.root_of(sink)));
    let taken = if button == 1.0 { cx.i.armed.borrow_mut().remove(&sink) } else { current.is_some_and(|c| c.sink == Some(sink)) };
    let activates = (button == 2.0 || !cx.is_false(sink, n.Active)) && taken && !dragged;
    cx.i.touch(sink);
    if button == 1.0 {
        if clicked {
            cx.fire(sink, n.MouseButton1Click, Vec::new());
        }
        cx.fire(sink, n.MouseButton1Up, vec![Value::Number(x), Value::Number(y)]);
        if activates {
            let count = activation_count(cx, sink);
            cx.fire(sink, n.Activated, vec![Value::Instance(object), Value::Number(count)]);
            crate::engine::chrome::activated(cx.engine, sink);
        }
    } else {
        if clicked {
            cx.fire(sink, n.MouseButton2Click, Vec::new());
        }
        if activates {
            cx.fire(sink, n.SecondaryActivated, vec![Value::Instance(object)]);
        }
        cx.fire(sink, n.MouseButton2Up, vec![Value::Number(x), Value::Number(y)]);
    }
}

/// A mouse button released at (x, y); `bound` as [`button_down`]'s. Whether the GUI or a binding took it.
fn button_up(cx: &Cx, button: f64, x: f64, y: f64, bound: bool) -> LuaResult<bool> {
    ensure_at(cx, x, y)?;
    let n = &cx.i.n;
    let type_name = button_type(button);
    let object = cx.input_object(if bound { BOUND_CLICK } else { type_name }, type_name);
    let (position, delta) = position_delta(cx, object, x, y);
    cx.set_input(object, "End", position, Some(delta));

    let current = {
        let mut presses = cx.i.presses.borrow_mut();
        let index = presses.iter().position(|(key, _)| *key == button);
        if button == 1.0 {
            cx.i.bound_press.set(false);
        }
        index.map(|index| presses.remove(index).1)
    };
    drag::settle(cx, x, y);
    let ranks = walk::Ranks::new(cx);
    // (the ScreenGui of the object a UIDragDetector drags, when the release ends its drag)
    let detected = drag::detected(cx, &ranks).filter(|_| button == 1.0).map(|(_, rank)| rank);
    let mut dragged = Vec::new();
    if button == 1.0 {
        // Measured: a drag selection in a TextBox ends at the release point even when the moves of
        // the drag had not been applied yet (one-frame drag)
        textbox::drag(cx, x, y)?;
        textbox::release(cx);
        // Measured: DragStopped(x, y) fires before the button events and InputEnded
        dragged = drag::release(cx, x, y);
        drag::release_detected(cx, detected.is_some(), x, y);
    }
    let under = press_list(cx, button, x, y, |_| false);
    let list: Vec<InstanceId> = under.iter().filter(|u| u.shape).map(|u| u.id).collect();
    // The release reaches the ScreenGuis down to the first with a GuiButton / TextBox or an Active object under the
    // cursor, as the press does (press_reach). Its sink: the first GuiButton / TextBox there, but a TextBox above the
    // button the press took lets that button have the release (measured, P6d); a ScrollingFrame whose thumb the press
    // grabbed keeps the release from the objects below it (measured, OT3), in its cells along its bar where nothing clips it (T1).
    let held = held_thumb(cx, button, &under, x, y);
    let dragging = drag::detected(cx, &ranks).filter(|_| button != 1.0 && cx.i.presses.borrow().iter().any(|(key, _)| *key == 1.0));
    let Reach { sink: first_sink, walk: reach, ends, scrollers, .. } =
        press_reach(cx, &ranks, &under, button, held.as_slice(), Some(current.as_ref().and_then(|press| press.sink)), dragging);
    // (a UIDragDetector's drag takes the release that ends it: nothing else hears it, measured T2)
    let first_sink = first_sink.filter(|_| detected.is_none());
    if button == 1.0 && detected.is_none() {
        // Measured (T1): a ScrollingFrame the release does not come to (outside its cells, on a button above it, in a
        // ScreenGui below an Active object) goes on keeping the movement, and its thumb following the mouse
        cx.i.heard.borrow_mut().retain(|id| !scrollers.contains(id));
        if scrolling::grabbed(cx).is_some_and(|frame| scrollers.contains(&frame)) {
            scrolling::release(cx);
        }
    }
    let reached = reach.objects();
    let pressed = current.as_ref().and_then(|c| c.button).filter(|b| detected.is_none() && reached.contains(b));
    let sink = match pressed {
        // (a TextBox passes it to the button the press took)
        Some(_) => first_sink.filter(|&o| !cx.is(o, cx.i.c.TextBox)).or_else(|| reached.iter().copied().find(|&o| cx.is(o, cx.i.c.GuiButton) && !drag::has_detector(cx, o))),
        None => first_sink,
    };
    // (no button hears another button's release during a UIDragDetector's drag, one pressed before the drag too: U05 dragx)
    let sink = sink.filter(|_| dragging.is_none());
    let sink_rank = sink.map(|s| ranks.of(cx, s));

    // Measured (a 0.747 client, P6d): ScreenGui by ScreenGui from the top, the sink's button events, then InputEnded. In a
    // ScreenGui the press reached, InputEnded goes to the objects it reached there (even if the cursor left them); in one
    // it did not, to the objects under the cursor down to its GuiButton / TextBox, which turn Idle though the cursor is on
    // them. The objects the press reached in ScreenGuis the release does not reach get it after UserInputService's
    // InputEnded, and turn Idle.
    // (by the ScreenGui each lay in at the press: one turned off since forgot them, one no longer shown keeps them as they are;
    // U05 pergui)
    let receivers: Vec<(InstanceId, Option<usize>)> = current.as_ref().map_or_else(Vec::new, |c| {
        c.receivers.iter().zip(&c.roots).filter_map(|(&o, root)| root.and_then(|root| ranks.of_root(root)).map(|rank| (o, Some(rank)))).collect()
    });
    if let Some(c) = current.as_ref() {
        let mut held = cx.i.held_look.borrow_mut();
        held.extend(c.receivers.iter().zip(&c.roots).filter(|(_, root)| root.is_none()).map(|(&o, _)| o));
        for &(o, _) in &receivers {
            held.remove(&o);
        }
    }
    let mut ranks_to_visit = if detected.is_some() { vec![detected] } else { walk::visit_order(&reach, &receivers) };
    if let Some(rank) = sink_rank
        && !ranks_to_visit.contains(&rank)
    {
        ranks_to_visit.push(rank);
    }
    // (a TextBox takes a press by its rect without being a receiver)
    let press_rank = current.as_ref().and_then(|c| c.sink_root).map(|root| ranks.of_root(root));
    for rank in ranks_to_visit {
        if let (Some(sink), true) = (sink, sink_rank == Some(rank)) {
            release_sink(cx, button, sink, current.as_ref(), dragged.contains(&sink), (x, y), object);
        }
        let theirs: Vec<InstanceId> = receivers.iter().filter(|(_, r)| *r == rank).map(|(o, _)| *o).collect();
        let pressed_there = !theirs.is_empty();
        if pressed_there {
            // (a UIDragDetector's drag's release lands on hidden objects too: U05 dragx)
            let list: Vec<InstanceId> = if detected.is_some() {
                list.iter().copied().chain(theirs.iter().copied().filter(|&id| hidden_under(cx, id, x, y))).collect()
            } else {
                list.clone()
            };
            for id in theirs {
                // (Hover by what is under the release, whatever a frame kept from it: measured, T1; Idle where it lies in another
                // ScreenGui now: U05 pergui; and so while another button's press holds it: U05 dragx)
                if list.contains(&id) {
                    cx.i.hidden_idle.borrow_mut().remove(&id);
                }
                cx.i.released_idle.borrow_mut().remove(&id);
                cx.i.below_held.borrow_mut().remove(&id);
                if cx.i.presses.borrow().iter().any(|(_, press)| press.receivers.contains(&id)) {
                    cx.i.let_go.borrow_mut().insert(id);
                } else {
                    cx.i.let_go.borrow_mut().remove(&id);
                }
                if list.contains(&id) && ranks.of(cx, id) != rank {
                    cx.i.released_idle.borrow_mut().insert(id);
                }
                if list.contains(&id) {
                    cx.i.stale.borrow_mut().remove(&id);
                }
                // (Idle where the release does not land on it, hovered or not: U05 pergui)
                if cx.i.press_look.borrow_mut().remove(&id) && list.contains(&id) {
                    cx.i.release_look.borrow_mut().insert(id);
                }
                if list.contains(&id) {
                    if cx.i.kept.get() {
                        cx.i.hovered_set.borrow_mut().insert(id);
                    }
                } else {
                    cx.i.hovered_set.borrow_mut().remove(&id);
                }
                cx.i.touch(id);
                if cx.alive(id) {
                    cx.fire(id, n.InputEnded, vec![Value::Instance(object)]);
                }
                cx.flush_one(id);
            }
            // (an earlier release's Idle ends on what else is under the cursor there: measured, T1)
            for &id in reach.group(rank) {
                if cx.i.released_idle.borrow_mut().remove(&id) {
                    cx.flush_one(id);
                }
            }
        }
        // (what the drag kept the movement from shows Hover again if it lay under the press: measured, T2)
        if detected.is_some() {
            let below = current.as_ref().map_or(Vec::new(), |press| press.below.clone());
            let hidden = below.iter().copied().filter(|&id| hidden_under(cx, id, x, y));
            for id in list.iter().copied().filter(|id| below.contains(id)).chain(hidden) {
                cx.i.below_held.borrow_mut().remove(&id);
                cx.i.released_idle.borrow_mut().remove(&id);
                cx.i.hidden_idle.borrow_mut().remove(&id);
                cx.i.hovered_set.borrow_mut().insert(id);
                cx.i.touch(id);
                cx.flush_one(id);
            }
            continue;
        }
        let here = reach.group(rank);
        let end = reach.groups.iter().position(|(r, _)| *r == rank).map_or(0, |index| ends[index]);
        if !pressed_there {
            for &id in &here[..end] {
                cx.i.released_idle.borrow_mut().insert(id);
                cx.i.touch(id);
                cx.fire(id, n.InputEnded, vec![Value::Instance(object)]);
                cx.flush_one(id);
            }
        }
        // (below the sink: what the cursor came to below a held frame shows Hover from then on where the press reached, what it
        // hovers shows Idle where it did not: measured, T1)
        for &id in &here[end..] {
            if pressed_there {
                if cx.i.below_held.borrow_mut().remove(&id) {
                    cx.flush_one(id);
                }
            } else if press_rank != Some(rank) {
                cx.i.released_idle.borrow_mut().insert(id);
                cx.flush_one(id);
            }
        }
    }
    let handles = |rank: Option<usize>| if detected.is_some() { rank == detected } else { reach.handles(rank) };
    let unreached: Vec<InstanceId> = receivers.iter().filter(|(_, rank)| !handles(*rank)).map(|(o, _)| *o).collect();

    // Measured: gameProcessedEvent of the release follows what is under the release point
    if !bound {
        cx.set_last_input_type(type_name);
    }
    // (a button or TextBox does not process the middle button, measured P6e)
    let processed = detected.is_some() || active_under(cx, &under, button) || (button <= 2.0 && sink.is_some());
    let processed = processed || context_actions::deliver(cx, object)?;
    // (the legacy Mouse's Button*Up as its Down: a release the GUI did not process nor a binding sank, before
    // UserInputService's, P6e)
    if !processed {
        legacy_button(cx, button, false)?;
    }
    if !bound {
        cx.fire_uis(n.InputEnded, vec![Value::Instance(object), Value::Bool(processed)]);
    }
    for id in unreached {
        cx.i.released_idle.borrow_mut().insert(id);
        if cx.alive(id) {
            cx.fire(id, n.InputEnded, vec![Value::Instance(object)]);
        }
        cx.flush_one(id);
    }
    // (but a button of a ScreenGui no longer shown keeps its Press: U05 pergui)
    if let Some(pressed) = current.as_ref().and_then(|c| c.button.filter(|&b| c.holds(b, &ranks))) {
        cx.i.touch(pressed);
    }
    cx.flush_states();
    if !bound {
        deliver_to_actions(cx, button_key(cx, button), false);
    }
    Ok(processed)
}

/// The InputObject of MouseButton1 as a bound key presses it ([`bound_click`]): one of its own
const BOUND_CLICK: &str = "BoundMouseButton1";

/// A keyboard's or gamepad's press (`down`) or release `object` that the GUI left and no binding sank: each of BindActivate's keys
/// it is presses or releases MouseButton1 ([`button_down`] / [`button_up`] with `bound`), until the GUI or a binding takes one,
/// which makes the key processed (no legacy KeyDown / KeyUp, UserInputService's event gameProcessed). Measured (E10:
/// parity-backlog/probe/e10-activate, two 0.747 sessions alike): a keyboard's at the mouse, the GUI under it first (a button's
/// MouseButton1Down, Click and Activated; a plain Frame's InputBegan), then MouseButton1's bindings with an InputObject of its own,
/// the tool's Activated, the legacy Mouse's Button1Down; LastInputType, IsMouseButtonPressed and UserInputService hear nothing of
/// it. A gamepad's reaches no GUI (as its buttons reach nothing the mouse is over: U04).
fn bound_click(cx: &Cx, object: InstanceId, down: bool, gamepad: bool) -> LuaResult<bool> {
    let times = context_actions::activations(cx, object);
    let mouse = cx.i.mouse.get();
    for _ in 0..times {
        let taken = if gamepad {
            let click = cx.input_object(BOUND_CLICK, "MouseButton1");
            cx.set_input(click, if down { "Begin" } else { "End" }, vector3(mouse.x, mouse.y - cx.inset(), 0.0), Some(vector3(0.0, 0.0, 0.0)));
            let sunk = context_actions::deliver(cx, click)?;
            if !sunk {
                legacy_button(cx, 1.0, down)?;
            }
            sunk
        } else if down {
            button_down(cx, 1.0, mouse.x, mouse.y, true)?
        } else {
            button_up(cx, 1.0, mouse.x, mouse.y, true)?
        };
        if taken {
            return Ok(true);
        }
    }
    Ok(false)
}

// Mouse wheel

/// Measured (wheel.mjs replayed in Studio, keys-wheel.mjs; a 0.747 client, T1): the wheel goes to the topmost
/// ScrollingFrame under the cursor with ScrollingEnabled; where it cannot move (the end of its range,
/// nothing to scroll) to the nearest ScrollingFrame around it that can (it fires a
/// MouseWheel event of its own and passes it on), else to nothing. The objects under the cursor down to that frame
/// are the receivers: they fire MouseWheelForward / Backward (once per whole notch;
/// ScrollingEnabled = false frames excepted), then, ScreenGui by ScreenGui, get InputChanged(wheel) if
/// they already had the wheel input, objects that had it and are no longer under the cursor get
/// InputEnded(wheel), and receivers new to it get InputBegan(wheel); then
/// UserInputService.InputChanged(wheel, processed).
fn wheel(cx: &Cx, event: &Json) -> LuaResult<()> {
    let (x, y) = screen_point(cx, event);
    ensure_at(cx, x, y)?;
    let notches = match json_number(event.get("notches")) {
        Some(notches) => notches,
        None => json_number(event.get("dy")).map_or(0.0, |dy| -dy / 100.0),
    };
    if notches == 0.0 {
        return Ok(());
    }
    let n = &cx.i.n;
    let object = cx.input_object("MouseWheel", "MouseWheel");
    cx.set_input(object, "Change", vector3(x, y - cx.inset(), notches), Some(vector3(0.0, 0.0, 0.0)));

    // A ScrollingFrame is under the wheel by its unturned, unrounded rect (measured, OT3; `met`): where its shape does not
    // hold the point it scrolls and fires MouseWheelForward / Backward but no Input* event
    let under = cx.under(x, y, |u| u.area == Area::Scroller && u.rect);
    let list: Vec<InstanceId> = under.iter().filter(|u| u.shape).map(|u| u.id).collect();
    // (the ScreenGuis below one with an Active object under the cursor get nothing of it, nor scroll: measured, OT3, T1)
    let ranks = walk::Ranks::new(cx);
    let mut reach = walk::walk_past(cx, &ranks, &list, &[], &|o| sinks_mouse(cx, o), None, false);
    let met: Vec<InstanceId> = under.iter().map(|u| u.id).filter(|&id| reach.handles(ranks.of(cx, id))).collect();
    let shift = modifiers(cx, event).shift;
    let (taker, failed, tried) = scrolling::route(cx, &met, notches, shift, event.get("presentationTaker"));
    let event_name = if notches > 0.0 { n.MouseWheelForward } else { n.MouseWheelBackward };
    let repeats = (notches.abs() + 0.5).floor().max(1.0) as usize;

    // (one that nothing took stops at the ScrollingFrame that could not scroll all the same, at the end of its range or with
    // nothing to scroll: measured, T1)
    let stop = taker.or(tried);
    let wheeled: Vec<InstanceId> = met[..met.iter().position(|&id| Some(id) == stop).map_or(met.len(), |index| index + 1)].to_vec();
    if let Some(floor) = stop.map(|id| ranks.of(cx, id)) {
        reach.groups.retain(|(rank, _)| match (*rank, floor) {
            (Some(rank), Some(floor)) => rank >= floor,
            _ => true,
        });
        reach.floor = floor;
        // (the ScreenGuis below that of the frame that takes it get nothing of it: measured, OT3; what is below the frame in its
        // ScreenGui gets none of it either, and has it from then on: measured, T1)
        reach.sunk.extend(list.iter().copied().filter(|id| !wheeled.contains(id)));
    }
    // ScreenGui by ScreenGui (measured, T1): MouseWheelForward / Backward, InputChanged on what has it, InputEnded on what is not
    // under the cursor any more, InputBegan on what is new to it; the ScreenGuis it does not reach keep what they have
    let turning: Vec<(InstanceId, Option<usize>)> = wheeled.iter().map(|&id| (id, ranks.of(cx, id))).collect();
    let order = cx.i.hit_order(cx.engine);
    let mut had: Vec<(InstanceId, Option<usize>)> = cx.i.wheeled.borrow().iter().map(|&id| (id, ranks.of(cx, id))).collect();
    had.sort_by_key(|&(id, _)| std::cmp::Reverse(order.iter().position(|entry| entry.id == id)));
    let has = |id: InstanceId| had.iter().any(|&(o, _)| o == id);
    let visited: Vec<(InstanceId, Option<usize>)> = had.iter().chain(&turning).copied().collect();
    for rank in walk::visit_order(&reach, &visited) {
        let here = reach.group(rank).to_vec();
        let theirs = || turning.iter().filter(|&&(_, r)| r == rank).map(|&(id, _)| id);
        for id in theirs().filter(|id| failed.contains(id)) {
            cx.fire(id, event_name, vec![Value::Number(x), Value::Number(y)]);
        }
        for _ in 0..repeats {
            for id in theirs() {
                if !(cx.class_name_is(id, cx.i.c.ScrollingFrame) && cx.is_false(id, n.ScrollingEnabled)) {
                    cx.fire(id, event_name, vec![Value::Number(x), Value::Number(y)]);
                }
            }
        }
        for &id in here.iter().filter(|&&id| has(id)) {
            if reach.is_sunk(id) {
                cx.i.wheel_skipped.borrow_mut().insert(id);
            } else {
                cx.i.wheel_skipped.borrow_mut().remove(&id);
                cx.fire(id, n.InputChanged, vec![Value::Instance(object)]);
            }
        }
        for &(id, r) in &had {
            if r == rank && !here.contains(&id) {
                cx.i.wheeled.borrow_mut().retain(|&o| o != id);
                if !cx.i.wheel_skipped.borrow_mut().remove(&id) && cx.alive(id) {
                    cx.fire(id, n.InputEnded, vec![Value::Instance(object)]);
                }
            }
        }
        for &id in here.iter().filter(|&&id| !has(id)) {
            cx.i.wheeled.borrow_mut().push(id);
            if reach.is_sunk(id) {
                cx.i.wheel_skipped.borrow_mut().insert(id);
            } else {
                cx.fire(id, n.InputBegan, vec![Value::Instance(object)]);
            }
        }
    }

    // (the innermost frame with a UIPageLayout, real or pseudo, that the wheel reaches turns its pages when no ScrollingFrame
    // took it: layout/install.rs turn_page)
    if taker.is_none() {
        let step = if notches > 0.0 { -1 } else { 1 };
        for &id in &wheeled {
            if super::layout::turn_page(cx.engine, id, step).is_some() {
                break;
            }
        }
    }
    cx.set_last_input_type("MouseWheel");
    // Measured (a 0.747 client, notes/interaction.md "Mouse wheel"): processed when an Active object or a
    // ScrollingFrame with ScrollingEnabled is under the cursor, whether or not anything scrolled (a frame with
    // nothing to scroll or at the end of its range counts, Active or not; ScrollingEnabled = false does not)
    // (the focused TextBox under the cursor does not take it: measured, U01 and r-engine issue 74's kit, four sessions)
    let focused = textbox::focused_box(cx);
    let processed = list.iter().any(|&id| sinks_mouse(cx, id) && Some(id) != focused) || cx.scroller_under(&met);
    // What the GUI did not take goes to the bindings; what neither took fires the legacy Mouse's WheelForward / Backward before
    // UserInputService's event and turns the InputActions bound to KeyCode.MouseWheel after it (measured, U01; r-engine's
    // services::input_actions::deliver_wheel)
    let processed = processed || context_actions::deliver(cx, object)?;
    if !processed {
        cx.fire_legacy(if notches > 0.0 { "WheelForward" } else { "WheelBackward" }, Vec::new())?;
    }
    cx.fire_uis(n.InputChanged, vec![Value::Instance(object), Value::Bool(processed)]);
    // (then PointerAction: on a playing client after the frame's render-step bindings, `fire_pointer_actions`; in an edit session
    // and on a server at once, not measured)
    if !cx.engine.options.edit_mode() && !cx.engine.options.server() {
        cx.i.pointer_actions.borrow_mut().push((notches, processed));
    } else {
        cx.fire_uis(n.PointerAction, vec![Value::Number(notches), vector2(0.0, 0.0), Value::Number(0.0), Value::Bool(processed)]);
    }
    // (the engine looks for the actions with a walk over the DataModel: a place without an InputAction skips it, so a wheel
    // costs what it did before the wheel reached actions)
    let any_action = || cx.i.c.InputAction.is_some_and(|class| cx.engine.state.borrow_mut().dom.count_of_class(class) > 0);
    if !processed && any_action() {
        services::input_actions::deliver_wheel(cx.engine, notches);
    }
    Ok(())
}

// Keyboard

fn key_code_of(engine: &Engine, name: Option<&Json>) -> Option<EnumItemId> {
    let Some(Json::String(name)) = name else { return None };
    engine.reflection.enum_item("KeyCode", name)
}

/// Shift / Ctrl / Alt of a key event (the event's flags, else the keys held).
pub(crate) struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
}

fn modifiers(cx: &Cx, event: &Json) -> Modifiers {
    let held = |left: &str, right: &str| {
        let keys = cx.i.keys_down.borrow();
        [left, right].iter().any(|name| {
            cx.engine.reflection.enum_item("KeyCode", name).is_some_and(|item| keys.iter().any(|(k, _)| *k == item))
        })
    };
    let flag = |key: &str, left: &str, right: &str| match event.get(key) {
        Some(Json::Null) | None => held(left, right),
        Some(value) => value == &Json::Bool(true),
    };
    Modifiers { shift: flag("shift", "LeftShift", "RightShift"), ctrl: flag("ctrl", "LeftControl", "RightControl") }
}

/// Measured: a key press reaches the objects under the cursor (InputBegan / InputEnded with the
/// key's InputObject, Position = mouse position; one InputObject per KeyCode, reused).
fn key(cx: &Cx, event: &Json) -> LuaResult<()> {
    let Some(code) = key_code_of(cx.engine, event.get("key")) else { return Ok(()) };
    let n = &cx.i.n;
    let code_name = cx.engine.reflection.enum_item_info(code).name.to_string();
    let input_type = key_input_type(&code_name);
    let object = cx.input_object(&format!("Key:{code_name}"), input_type);
    cx.set(object, n.KeyCode, Value::EnumItem(code));
    let mouse = cx.i.mouse.get();
    let position = vector3(mouse.x, mouse.y - cx.inset(), 0.0);
    cx.set_last_input_type(input_type);
    if input_type == "Keyboard" {
        cx.keyboard_used()?;
    }

    // A focused TextBox takes a keyboard's keys, not a gamepad's (measured, U01: ButtonA reaches the bindings and the
    // InputActions with gameProcessed false, the box keeps its focus)
    let typing = input_type == "Keyboard" && textbox::focused_box(cx).is_some();
    // (KeypadEnter is no activation: the selected button stays, the bindings and InputActions get it, measured U01)
    let activation_key = code_name == "Return" || code_name == "ButtonA";
    let selected = cx.i.selected.get();
    // (a selected button's ButtonA activates it over a focused TextBox too; Return goes to the box: measured, U01)
    let can_activate = activation_key && selected.is_some_and(|s| cx.is(s, cx.i.c.GuiButton) && cx.alive(s)) && !typing;
    let is_down = event.get("down") != Some(&Json::Bool(false));
    let center = |id: InstanceId| {
        cx.record(id, |r| (r.x + r.w / 2.0, r.y + r.h / 2.0)).unwrap_or((mouse.x, mouse.y))
    };
    if is_down {
        let repeat = cx.i.keys_down.borrow().iter().any(|(k, _)| *k == code);
        let mut used = false;
        if typing {
            let modifiers = modifiers(cx, event);
            textbox::key(cx, &code_name, &modifiers, object)?;
            used = true;
        }
        if repeat {
            return Ok(());
        }
        // (Tab shows and hides Roblox's player list, as a client's core scripts bind it: its press is processed; whether the
        // game's bindings still get it is not measured, they do)
        let chrome = code_name == "Tab" && !typing && crate::engine::chrome::tab_pressed(cx.engine);
        cx.i.keys_down.borrow_mut().push((code, object));
        // Measured (a connected gamepad's button in a client): Position (0, 0, 1) and Delta (0, 0, 1) going
        // down, (0, 0, 0) and (0, 0, -1) coming up; a keyboard key's Position is the mouse's. A trigger moves first
        // ([`trigger_moved`]), and its Begin's Delta is then 0.
        if is_trigger(&code_name) {
            trigger_moved(cx, object, 1.0)?;
            cx.set_input(object, "Begin", vector3(0.0, 0.0, 1.0), Some(vector3(0.0, 0.0, 0.0)));
        } else if input_type == "Gamepad1" {
            cx.set_input(object, "Begin", vector3(0.0, 0.0, 1.0), Some(vector3(0.0, 0.0, 1.0)));
        } else {
            cx.set_input(object, "Begin", position.clone(), Some(vector3(0.0, 0.0, 0.0)));
        }
        // The GUI takes a key before the bindings (measured, U01): a focused TextBox a keyboard's keys, a selection its
        // navigation presses, a selected button its Return / ButtonA
        if !typing {
            used = navigate_key(cx, &code_name)? || used;
        }
        let activation = can_activate;
        let mut receivers = Vec::new();
        // Measured: Return on a selected button fires MouseButton1Down at the button's centre and
        // the button gets the key's InputBegan; the key is processed
        if activation {
            let selected = selected.unwrap();
            let (cx_, cy_) = center(selected);
            cx.i.key_pressed.set(Some(selected));
            cx.i.touch(selected);
            cx.fire(selected, n.MouseButton1Down, vec![Value::Number(cx_), Value::Number(cy_)]);
            receivers.push(selected);
            cx.fire(selected, n.InputBegan, vec![Value::Instance(object)]);
            used = true;
        }
        // (a keyboard's keys reach what the mouse is over, a gamepad's buttons do not: measured, U04 trigger, two 0.747 sessions,
        // ButtonA / B / X / R1 / R2 / L2 and DPadLeft over a hovered button and frame with nothing selected, K over them)
        let hovered = if input_type == "Keyboard" { cx.i.hovered() } else { Vec::new() };
        for id in hovered {
            if cx.alive(id) && Some(id) != cx.i.selected.get() {
                receivers.push(id);
                cx.fire(id, n.InputBegan, vec![Value::Instance(object)]);
            }
        }
        cx.i.key_receivers.borrow_mut().insert(code, receivers);
        cx.flush_states();
        // What the GUI left goes to the bindings, which may sink it, then presses MouseButton1 for each of BindActivate's keys it
        // is (measured, E10)
        let sunk = !used && (context_actions::deliver(cx, object)? || (!chrome && bound_click(cx, object, true, input_type != "Keyboard")?));
        let used = used || sunk;
        // Measured (U01): the legacy Mouse's KeyDown for a key nothing took, before UserInputService's event; a key a focused
        // TextBox, a selection or a sinking binding took (gameProcessed true) reaches neither it nor an InputAction
        if !used && !chrome && input_type == "Keyboard" {
            cx.fire_legacy("KeyDown", vec![legacy_key(cx, code)])?;
        }
        cx.fire_uis(n.InputBegan, vec![Value::Instance(object), Value::Bool(used || chrome)]);
        if !used && !chrome {
            deliver_to_actions(cx, Some(code), true);
        }
    } else {
        let index = cx.i.keys_down.borrow().iter().position(|(k, _)| *k == code);
        let Some(index) = index else { return Ok(()) };
        cx.i.keys_down.borrow_mut().remove(index);
        if is_trigger(&code_name) {
            trigger_moved(cx, object, 0.0)?;
            cx.set_input(object, "End", vector3(0.0, 0.0, 0.0), Some(vector3(0.0, 0.0, 0.0)));
        } else if input_type == "Gamepad1" {
            cx.set_input(object, "End", vector3(0.0, 0.0, 0.0), Some(vector3(0.0, 0.0, -1.0)));
        } else {
            cx.set_input(object, "End", position, Some(vector3(0.0, 0.0, 0.0)));
        }
        let pressed = if activation_key { cx.i.key_pressed.get() } else { None };
        // The GUI's releases (measured, U01): a focused TextBox's keyboard keys (one pressed before the focus too), the
        // selected button's activation, the navigation keys with a selection; a key released after the focus ended goes on
        // (with a button selected Return's release is the button's, also when the press went to a TextBox: U01)
        let taken = typing || pressed.is_some() || can_activate || navigation_release_processed(cx, &code_name);
        if let Some(button) = pressed {
            // Measured order: MouseButton1Up (centre), InputEnded, MouseButton1Click, Activated
            cx.i.key_pressed.set(None);
            cx.i.touch(button);
            let (cx_, cy_) = center(button);
            cx.fire(button, n.MouseButton1Up, vec![Value::Number(cx_), Value::Number(cy_)]);
        }
        let receivers = cx.i.key_receivers.borrow_mut().remove(&code).unwrap_or_default();
        for id in receivers {
            if cx.alive(id) {
                cx.fire(id, n.InputEnded, vec![Value::Instance(object)]);
            }
        }
        if let Some(button) = pressed.filter(|&b| cx.alive(b)) {
            cx.fire(button, n.MouseButton1Click, Vec::new());
            if !cx.is_false(button, n.Active) {
                let count = activation_count(cx, button);
                cx.fire(button, n.Activated, vec![Value::Instance(object), Value::Number(count)]);
            }
        }
        cx.flush_states();
        let processed = taken || context_actions::deliver(cx, object)? || bound_click(cx, object, false, input_type != "Keyboard")?;
        if !processed && input_type == "Keyboard" {
            cx.fire_legacy("KeyUp", vec![legacy_key(cx, code)])?;
        }
        cx.fire_uis(n.InputEnded, vec![Value::Instance(object), Value::Bool(processed)]);
        // (a release reaches only what the key holds, so one a TextBox took releases nothing)
        deliver_to_actions(cx, Some(code), false);
    }
    Ok(())
}

/// The analog triggers, ButtonL2 and ButtonR2
fn is_trigger(code_name: &str) -> bool {
    code_name == "ButtonL2" || code_name == "ButtonR2"
}

/// A trigger pressed fully (`z` 1) or let go (0): before its InputBegan / InputEnded the trigger's InputObject changes, its
/// Position (0, 0, z) and Delta the move, which the bindings get as a Change and UserInputService as InputChanged, processed
/// when a binding sinks it (measured, U04 trigger, two 0.747 sessions, unbound, passing and sinking bindings; the InputBegan /
/// InputEnded that follow carry Delta 0)
fn trigger_moved(cx: &Cx, object: InstanceId, z: f64) -> LuaResult<()> {
    cx.set_input(object, "Change", vector3(0.0, 0.0, z), Some(vector3(0.0, 0.0, if z > 0.0 { 1.0 } else { -1.0 })));
    let sunk = context_actions::deliver(cx, object)?;
    cx.fire_uis(cx.i.n.InputChanged, vec![Value::Instance(object), Value::Bool(sunk)]);
    // (two events of the client's: InputChanged's handlers run, reading the change, before the binding gets the Begin / End)
    scheduler::flush_deferred(cx.lua, cx.engine)
}

/// The legacy Mouse's KeyDown / KeyUp argument: one byte, the KeyCode's value's low byte (measured, U01: K "k", Return
/// "\r", Left (276) "\x14", Up "\x11", KeypadEnter "\x0f"; a gamepad's buttons fire neither)
fn legacy_key(cx: &Cx, code: EnumItemId) -> Value {
    let byte = (cx.engine.reflection.enum_item_info(code).value as i64 & 0xFF) as u8;
    Value::String(Str::new(&[byte]))
}

/// A key press going down with a selection (or ButtonSelect), as a 0.747 client takes it (measured: notes/interaction.md
/// "Gamepad selection"); returns whether UserInputService gets it as processed.
/// - The D-pad, the arrow keys and WASD move the selection (navigation.rs), connected gamepad or not, and are
///   processed whenever something is selected, even when nothing is there to move to. Holding one does not repeat.
/// - ButtonSelect clears a selection, or with none selects GuiService's pick (navigation.rs auto_select);
///   processed going down when it did either. With AutoSelectGuiEnabled false it does neither.
/// - ButtonA on a selected object that is not a button does nothing and is processed (a button: the activation).
/// - GuiNavigationEnabled false stops the moves, which are then not processed.
fn navigate_key(cx: &Cx, code_name: &str) -> LuaResult<bool> {
    let Some(gui_service) = cx.service("GuiService") else { return Ok(false) };
    let selected = cx.i.selected.get().filter(|&s| cx.alive(s));
    if code_name == "ButtonSelect" {
        if !cx.i.auto_select_enabled.get() {
            return Ok(false);
        }
        if selected.is_some() {
            set_selected(cx, gui_service, None, "None")?;
            return Ok(true);
        }
        let pick = cx.auto_select();
        if pick.is_some() {
            set_selected(cx, gui_service, pick, "None")?;
        }
        return Ok(pick.is_some());
    }
    let Some(from) = selected else { return Ok(false) };
    if code_name == "ButtonA" {
        return Ok(!cx.is(from, cx.i.c.GuiButton));
    }
    let Some(dir) = navigation::Dir::of_key(code_name) else { return Ok(false) };
    if !cx.i.navigation_enabled.get() {
        return Ok(false);
    }
    if let Some(target) = cx.navigate(from, dir) {
        set_selected(cx, gui_service, Some(target), dir.item())?;
    }
    Ok(true)
}

/// Whether the client's GUI navigation holds its inputs (Thumbstick1 and the D-pad's releases processed, the bindings below
/// them): while something is selected and GuiNavigationEnabled is true, whenever either became so (measured, U-CAS-NAV-CANCEL's
/// nav4 / nav5, two 0.747 sessions each: a clear, a selected object destroyed with nothing to move to and GuiNavigationEnabled
/// false let them go; GuiNavigationEnabled true again, or a selection made while it was false, holds them)
fn navigating(cx: &Cx) -> bool {
    cx.i.navigation_enabled.get() && cx.i.selected.get().is_some_and(|s| cx.alive(s))
}

/// A gamepad thumbstick moving to `x`, `y` (each -1 to 1, y up; `stick` 2 is Thumbstick2), as a 0.747 client takes it
/// (measured: notes/interaction.md "Gamepad selection", the thumbstick):
/// - The same position again fires nothing. Any other fires UserInputService.InputChanged (state Change, Position
///   (x, y, 0), Delta from the last position), and (0, 0) InputEnded (state End, Delta back to 0) instead, with one
///   InputObject per stick (UserInputType Gamepad1, KeyCode Thumbstick1 / Thumbstick2) and no InputBegan;
///   gameProcessed is true for Thumbstick1 while the navigation holds it ([`navigating`]) and false for Thumbstick2.
/// - Thumbstick1 moves the selection, before those events, when |x| or |y| reaches 0.6: once, until both fall below 0.6
///   again (holding it, turning it or pushing it the other way does not move again). It moves only with something
///   selected and GuiNavigationEnabled, along the stick's angle (navigation.rs `navigate_stick`).
fn stick(cx: &Cx, event: &Json) -> LuaResult<()> {
    let index = usize::from(json_number(event.get("stick")) == Some(2.0));
    let (x, y) = stick_axes(event);
    let mut sticks = cx.i.sticks.get();
    let (old_x, old_y, armed) = sticks[index];
    if (x, y) == (old_x, old_y) {
        return Ok(());
    }
    let pushed = x.abs() >= 0.6 || y.abs() >= 0.6;
    sticks[index] = (x, y, !pushed);
    cx.i.sticks.set(sticks);
    // (a stick's change makes the gamepad the last input, LastInputTypeChanged before its InputChanged: measured, a 0.747 client
    // with VirtualInputManager's pad, PLAY-2)
    cx.set_last_input_type("Gamepad1");
    if index == 0 && pushed && armed {
        navigate_stick(cx, x, y)?;
    }
    let n = &cx.i.n;
    let code_name = if index == 0 { "Thumbstick1" } else { "Thumbstick2" };
    let object = cx.input_object(&format!("Stick:{code_name}"), "Gamepad1");
    cx.set(object, n.KeyCode, cx.item("KeyCode", code_name));
    let delta = vector3(f64::from(x - old_x), f64::from(y - old_y), 0.0);
    let released = x == 0.0 && y == 0.0;
    cx.set_input(object, if released { "End" } else { "Change" }, vector3(f64::from(x), f64::from(y), 0.0), Some(delta));
    cx.flush_states();
    // Thumbstick1 is the selection's navigation's while it holds the stick ([`navigating`]); what it leaves, Thumbstick2 always,
    // goes to the bindings (measured, U01)
    let processed = (index == 0 && navigating(cx)) || context_actions::deliver(cx, object)?;
    cx.fire_uis(if released { n.InputEnded } else { n.InputChanged }, vec![Value::Instance(object), Value::Bool(processed)]);
    Ok(())
}

/// A `stick` event's x and y (each -1 to 1; missing or not finite: 0)
fn stick_axes(event: &Json) -> (f32, f32) {
    let axis = |key: &str| json_number(event.get(key)).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-1.0, 1.0) as f32;
    (axis("x"), axis("y"))
}

/// A gamepad's button (a `key` event of a Gamepad1 KeyCode) or stick, held for the frame's input step ([`take_pad`]), where a
/// client takes the gamepad's input after the keyboard's and the mouse's (measured, U04 coalesce / coalesce2, two 0.747
/// sessions: a D-pad press or a stick push sent in one frame with a key or a mouse move comes after them, whichever was sent
/// first). One slot per input object, in the order each first came; a stick's change right after a change of it in its slot
/// takes that one's place (the client delivers only the last of them), its return to (0, 0) does not, and a value the stick
/// holds already sends nothing. Returns whether it held the event.
fn queue_pad(cx: &Cx, event: &Json) -> bool {
    let code = match event.get("type").and_then(Json::as_str) {
        Some("stick") => (if json_number(event.get("stick")) == Some(2.0) { "Thumbstick2" } else { "Thumbstick1" }).to_string(),
        Some("key") => {
            let Some(code) = key_code_of(cx.engine, event.get("key")) else { return false };
            let name = cx.engine.reflection.enum_item_info(code).name.to_string();
            if key_input_type(&name) != "Gamepad1" {
                return false;
            }
            name
        }
        _ => return false,
    };
    let is_stick = event.get("type").and_then(Json::as_str) == Some("stick");
    let mut pad = cx.i.pad.borrow_mut();
    let slot = pad.iter().position(|(name, _)| *name == code);
    if is_stick {
        let (x, y) = stick_axes(event);
        let events = slot.map(|slot| &pad[slot].1);
        let last = events.and_then(|events| events.last()).map(stick_axes).unwrap_or_else(|| {
            let held = cx.i.sticks.get()[usize::from(code == "Thumbstick2")];
            (held.0, held.1)
        });
        if (x, y) == last {
            return true;
        }
        if (x, y) != (0.0, 0.0)
            && let Some(slot) = slot
            && let Some(previous) = pad[slot].1.last_mut()
            && stick_axes(previous) != (0.0, 0.0)
        {
            *previous = event.clone();
            return true;
        }
    }
    match slot {
        Some(slot) => pad[slot].1.push(event.clone()),
        None => pad.push((code, vec![event.clone()])),
    }
    true
}

/// The frame's gamepad input ([`queue_pad`]) at its input step, slot by slot, each slot's events in turn and each event's handlers
/// before the next one's (measured, U04 coalesce / coalesce2, two 0.747 sessions: DPadUp's press, a stick push and DPadUp's
/// release sent in one frame come as the press, the release, then the push; Thumbstick2, Thumbstick1, Thumbstick2 as
/// Thumbstick2's one change, then Thumbstick1's; (1, 0), (0, 0), (0, 1) as two pushes that move twice)
fn take_pad(cx: &Cx) -> LuaResult<()> {
    let slots = std::mem::take(&mut *cx.i.pad.borrow_mut());
    for (_, events) in slots {
        for event in events {
            if event.get("type").and_then(Json::as_str) == Some("stick") {
                stick(cx, &event)?;
            } else {
                key(cx, &event)?;
            }
            cx.i.sync_pins(cx.engine);
            scheduler::flush_deferred(cx.lua, cx.engine)?;
        }
    }
    Ok(())
}

/// A Thumbstick1 push past 0.6 with something selected: the selection follows the stick's angle (navigation.rs
/// `navigate_stick`); SelectionLost / SelectionGained carry the push's side as a GuiNavigationDirection
/// (`Dir::of_stick`). GuiNavigationEnabled false stops it.
fn navigate_stick(cx: &Cx, x: f32, y: f32) -> LuaResult<()> {
    let Some(gui_service) = cx.service("GuiService") else { return Ok(()) };
    let Some(from) = cx.i.selected.get().filter(|&s| cx.alive(s)) else { return Ok(()) };
    if !cx.i.navigation_enabled.get() {
        return Ok(());
    }
    let dir = navigation::Dir::of_stick(x, y);
    if let Some(target) = cx.navigate_stick(from, x, y) {
        set_selected(cx, gui_service, Some(target), dir.item())?;
    }
    Ok(())
}

/// gameProcessed of a key's release with something selected (measured per key): true for the D-pad and ButtonA, whose
/// releases the bindings never get; false for the arrow keys, WASD and ButtonSelect, which go on to the bindings, whether
/// the press moved the selection or found nothing there (R100-NAV rel, three 0.747 sessions: nothing, an InputAction, a
/// passing and a sinking binding bound; a sinking binding makes the release processed). P6's nav_keys read the Left / Right
/// releases processed because its place ran the default player scripts, which bind the arrow keys: the same case reads
/// them unprocessed in a place without them (R100-NAV p6ka / p6kb against p6kd).
fn navigation_release_processed(cx: &Cx, code_name: &str) -> bool {
    match code_name {
        "DPadUp" | "DPadDown" | "DPadLeft" | "DPadRight" => navigating(cx),
        "ButtonA" => cx.i.selected.get().is_some_and(|s| cx.alive(s)),
        _ => false,
    }
}

// Dispatch

/// Runs `f` in profile bucket `name` (Profile.Enter / Leave around it).
fn profiled<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    profile::enter(name);
    let result = f();
    profile::leave();
    result
}

/// SettlePresentation: a presented click must see the rows created by CanvasPosition listeners.
/// Profile: the "presentationSettle" bucket, its passes, and hitting the pass limit.
fn settle_presentation(lua: &Lua, engine: &Rc<Engine>) -> LuaResult<()> {
    profile::enter("presentationSettle");
    let result = (|| {
        for _ in 0..8 {
            profile::count("presentationSettlePasses", 1);
            scheduler::flush_deferred(lua, engine)?;
            super::layout::update_all(engine);
            if !engine.state.borrow().sched.has_deferred() {
                return Ok(());
            }
        }
        profile::count("presentationSettleLimit", 1);
        Ok(())
    })();
    profile::leave();
    result
}

impl Input {
    /// Input.Dispatch: one input event, then the deferred queue is flushed.
    pub fn dispatch(self: &Rc<Self>, lua: &Lua, engine: &Rc<Engine>, event: &Json) -> LuaResult<()> {
        if !event.is_object() {
            return Ok(());
        }
        let cx = Cx { lua, engine, i: self };
        if !cx.touch_device() && matches!(event.get("type").and_then(Json::as_str), Some("move" | "down" | "up" | "wheel")) {
            self.mouse_input.set(true);
        }
        // (a gamepad's buttons and sticks wait for the frame's input step: take_pad)
        if queue_pad(&cx, event) {
            return Ok(());
        }
        let result = (|| -> LuaResult<bool> {
            settle_selection(&cx)?;
            match event.get("type").and_then(Json::as_str) {
                // With --device touch, `move` / `down` / `up` (button 1) of `finger` N (0 when left out) are that
                // finger's; other devices have one pointer and ignore `finger`
                Some("move") if cx.touch_device() => {
                    let finger = touch::finger_of(event);
                    let (x, y) = touch::point(&cx, finger, event);
                    touch::moved(&cx, finger, x, y)?;
                }
                Some("move") if event.get("x").is_none() && event.get("y").is_none() && (event.get("dx").is_some() || event.get("dy").is_some()) => {
                    // a relative move (the window's raw motion while the cursor is locked: locked_motion)
                    let mut mouse = self.mouse.get();
                    mouse.relative.0 += json_number(event.get("dx")).unwrap_or(0.0);
                    mouse.relative.1 += json_number(event.get("dy")).unwrap_or(0.0);
                    mouse.relative_pending = true;
                    self.mouse.set(mouse);
                }
                Some("move") => {
                    // Measured: the engine handles a move to the same position like any move
                    let (x, y) = screen_point(&cx, event);
                    set_position(&cx, x, y)?;
                }
                Some(kind @ ("down" | "up")) => {
                    let button = json_number(event.get("button")).unwrap_or(1.0);
                    if button == 1.0 && cx.touch_device() {
                        let finger = touch::finger_of(event);
                        let (x, y) = touch::point(&cx, finger, event);
                        if kind == "down" {
                            touch::down(&cx, finger, x, y)?;
                        } else {
                            touch::up(&cx, finger, x, y)?;
                        }
                    } else {
                        let (x, y) = screen_point(&cx, event);
                        if kind == "down" {
                            button_down(&cx, button, x, y, false)?;
                        } else {
                            button_up(&cx, button, x, y, false)?;
                        }
                    }
                }
                Some("wheel") => wheel(&cx, event)?,
                Some("leave") => leave(&cx)?,
                Some("key") => key(&cx, event)?,
                Some("text") => {
                    if let Some(Json::String(text)) = event.get("text") {
                        textbox::type_text(&cx, text.as_bytes());
                    }
                }
                Some("paste") if matches!(event.get("text"), Some(Json::String(_))) => {
                    textbox::paste(&cx, event["text"].as_str().unwrap().as_bytes());
                }
                Some("stick") => stick(&cx, event)?,
                _ => return Ok(false),
            }
            Ok(true)
        })();
        self.sync_pins(engine);
        if result? {
            scheduler::flush_deferred(lua, engine)?;
            // (a handler's change of the selected object, a click's hiding its button: its check settles with the event)
            if self.check.get().is_some() {
                settle_selection(&cx)?;
                scheduler::flush_deferred(lua, engine)?;
            }
        }
        Ok(())
    }

    /// Per frame at the engine's input phase (`Phase::Input`: after the frame's style pass, before the render-step bindings):
    /// the mouse's pending move, as a client takes the frame's input there, then the gamepad's ([`take_pad`]). Measured in a
    /// 0.747 client with native mouse input (two sessions; r-engine notes/engine.md "ST4b"): MouseEnter, InputChanged and Changed
    /// "GuiState" run before the bindings, which and RenderStepped still read the styled values of before; the state stored
    /// here restyles at the engine's state pass, after the PreRender handlers, in this frame. A touch screen's fingers stay in
    /// the PreRender step.
    fn take_movement(self: &Rc<Self>, lua: &Lua, engine: &Rc<Engine>) -> LuaResult<()> {
        let cx = Cx { lua, engine, i: self };
        settle_selection(&cx)?;
        if !cx.touch_device() {
            // (GetMouseDelta reads this frame's locked motion only: locked_motion)
            let mut mouse = self.mouse.get();
            mouse.frame_delta = (0.0, 0.0);
            self.mouse.set(mouse);
            let (x, y) = self.mouse_location();
            drag::settle(&cx, x, y);
            let result = profiled("pointer", || process_move(&cx));
            self.sync_pins(engine);
            result?;
        }
        if !self.pad.borrow().is_empty() {
            take_pad(&cx)?;
        }
        // A finger that went down or lifted since the last PreRender step (timed input between frames, a script's touch
        // after the render step) recognized its gestures then: a client takes such a touch at this frame's input step and
        // fires them before RenderStepped, the frame its TouchStarted / TouchEnded handlers ran in
        self.gestures.fire(&cx)
    }

    /// Per frame on a playing client at the engine's Tween phase (after the render-step bindings, before RenderStepped and
    /// PreRender): the wheel's PointerActions, each (notches, (0, 0), 0, processed). Measured on a 0.747 client (PLAY-2:
    /// VirtualInputManager's wheel on the sim's frame clock, four takes alike, a binding at RenderPriority.Last + 1 and Heartbeat
    /// and PreRender handlers around it): the wheel's InputChanged runs at the frame's input step and its PointerAction after
    /// that frame's bindings, before PreRender, so Roblox's camera, which zooms by it in its binding, zooms a frame later.
    fn fire_pointer_actions(self: &Rc<Self>, lua: &Lua, engine: &Rc<Engine>) {
        if self.pointer_actions.borrow().is_empty() {
            return;
        }
        let cx = Cx { lua, engine, i: self };
        let actions = std::mem::take(&mut *self.pointer_actions.borrow_mut());
        for (notches, processed) in actions {
            cx.fire_uis(self.n.PointerAction, vec![Value::Number(notches), vector2(0.0, 0.0), Value::Number(0.0), Value::Bool(processed)]);
        }
    }

    /// Per frame (PreRender, virtual time): presented poses, a touch screen's pending moves, smooth scrolling,
    /// caret blink, hidden hovered objects.
    fn step(self: &Rc<Self>, lua: &Lua, engine: &Rc<Engine>, delta: f64) -> LuaResult<()> {
        let cx = Cx { lua, engine, i: self };
        if engine.options.edit_mode() || engine.options.server() {
            self.take_drawn(engine);
        }
        let now = engine.state.borrow().sched.now;
        self.made.borrow_mut().note(engine.state.borrow().dom.created(), now);
        self.touches.begin_frame(now, delta);
        // The selection's check: settled, then armed for this frame on what is selected (a client checks its selection at the
        // first change of the selected object in a frame, and at no other time: one whose ancestor is hidden or whose ScreenGui
        // is disabled stays selected; measured, U04 removal3 / validity)
        // (moved by a change elsewhere, an ancestor's: the client's AbsolutePosition changed, which sets the check off; r-interface's layout
        // stores it unseen unless a script listens. Measured, U04 removal3 "parent moved off screen")
        if let Some((watched, Some(armed))) = self.watch.get() {
            super::layout::update_all(engine);
            let now = cx.rect_of(watched);
            if now.is_some_and(|now| now != armed) {
                self.watch.set(None);
                let invalid = !selection_valid(self, &engine.state.borrow(), watched);
                self.check.set(Some(Check { object: watched, invalid, rect: now }));
            }
        }
        settle_selection(&cx)?;
        self.watch.set(self.selected.get().filter(|&s| cx.alive(s)).map(|s| (s, cx.rect_of(s))));
        // Profile buckets: presentationApply, pointer, scrolling, hover (Input Step)
        let result = (|| -> LuaResult<()> {
            if profiled("presentationApply", || scrolling::flush_presentation(&cx))? {
                settle_presentation(lua, engine)?;
            }
            // (a client steps touch coasting before it handles the frame's touches)
            profiled("scrolling", || touch::step(&cx, delta));
            if engine.options.profile.device.kind().touch() {
                touch::step_bars(&cx);
            }
            // (a mouse's move was taken at the input phase: take_movement)
            if cx.touch_device() {
                let (x, y) = self.mouse_location();
                drag::settle(&cx, x, y);
                touch::frame_start(&cx);
                profiled("pointer", || process_move(&cx))?;
            }
            profiled("scrolling", || scrolling::step(&cx, delta))?;
            profiled("hover", || {
                textbox::step(&cx);
                if !self.hovered.borrow().is_empty() {
                    let shown: Vec<InstanceId> = {
                        let state = engine.state.borrow();
                        let mut seen = FxHashSet::default();
                        self.hovered
                            .borrow()
                            .iter()
                            .filter(|&&(_, root)| self.is_displayed(engine, &state, root))
                            .map(|&(id, _)| id)
                            .filter(|&id| seen.insert(id))
                            .collect()
                    };
                    for id in shown {
                        // (hovered objects the movement no longer reaches keep their state, measured; so do those of a ScreenGui no
                        // longer shown, U05 pergui)
                        if !self.stale.borrow().contains(&id) {
                            cx.update_state(id);
                        }
                    }
                }
            });
            // (a client's PreRender fires the touch gestures its input step recognized, before RenderStepped)
            self.gestures.fire(&cx)
        })();
        self.sync_pins(engine);
        result
    }

    /// Input.EnablePresentation
    pub fn enable_presentation(&self, engine: &Engine, enabled: bool) {
        scrolling::enable_presentation(self, engine, enabled);
    }

    /// Input.ApplyPresentation(packet, phase)
    pub fn apply_presentation(self: &Rc<Self>, lua: &Lua, engine: &Rc<Engine>, packet: &Json, phase: &str) -> LuaResult<bool> {
        let cx = Cx { lua, engine, i: self };
        let applied = profiled("presentationApply", || scrolling::apply_presentation_phase(&cx, packet, phase))?;
        if applied && phase != "frame" && phase != "wheel" {
            settle_presentation(lua, engine)?;
        }
        Ok(applied)
    }

    /// Input.PresentationSnapshot
    pub fn presentation_snapshot(self: &Rc<Self>, lua: &Lua, engine: &Rc<Engine>) -> Option<Json> {
        let cx = Cx { lua, engine, i: self };
        scrolling::snapshot(&cx)
    }

    /// Input.TakeClipboard
    pub fn take_clipboard(&self) -> Option<Vec<u8>> {
        self.text.pending_clipboard.borrow_mut().take()
    }

    /// Input.FocusedTextBox
    pub fn focused_text_box(&self, engine: &Engine) -> Option<InstanceId> {
        let focused = self.text.focused.get()?;
        let state = engine.state.borrow();
        match state.dom.get(focused) {
            Some(instance) if instance.has(flags::DESTROYED) => None,
            _ => Some(focused),
        }
    }

    /// Pins the instances the input holds (the Luau tables keep them alive) so the instance
    /// collector (lua/raw.rs) does not free them while referenced here.
    fn sync_pins(&self, engine: &Engine) {
        let mut held = self.held_scratch.borrow_mut();
        held.clear();
        held.extend(self.hovered.borrow().iter().flat_map(|&(id, root)| [id, root]));
        held.extend(self.wheeled.borrow().iter().copied());
        held.extend(self.heard.borrow().iter().copied());
        for (_, press) in self.presses.borrow().iter() {
            held.extend(press.button);
            held.extend(press.sink);
            held.extend(press.receivers.iter().copied());
        }
        self.touches.held(&mut held);
        for receivers in self.key_receivers.borrow().values() {
            held.extend(receivers.iter().copied());
        }
        held.extend(self.selected.get());
        held.extend(self.key_pressed.get());
        held.extend(self.text.focused.get());
        if let Some(click) = self.text.last_click.borrow().as_ref() {
            held.insert(click.target);
        }
        for active in self.drag.borrow().iter().chain(self.detecting.borrow().iter()) {
            held.insert(active.target);
            held.extend(active.detector);
        }
        if let Some(grab) = self.scroll.grabbed.borrow().as_ref() {
            held.insert(grab.target);
        }
        let mut pinned = self.pinned.borrow_mut();
        if *pinned == *held {
            return;
        }
        let mut state = engine.state.borrow_mut();
        for &id in pinned.iter() {
            if !held.contains(&id) && state.dom.get(id).is_some() {
                state.dom.unpin(id);
            }
        }
        for &id in held.iter() {
            if !pinned.contains(&id) && state.dom.get(id).is_some() {
                state.dom.pin(id);
            }
        }
        std::mem::swap(&mut *pinned, &mut *held);
    }
}

// Scene export (runtime/export/scene.luau ExportInteraction)

/// Measured AutoButtonColor tint (hover-round / press-tint experiments): per channel of
/// BackgroundColor3, Hover = min(255, floor(c * 0.7 * 256)), Press = min(255, floor((c * 0.7 +
/// 0.3) * 256)).
fn quantize(value: f64) -> f64 {
    clamp((value * 256.0).floor(), 0.0, 255.0)
}

pub fn tint(color: dom::Color3, press: bool) -> [f64; 3] {
    let channel = |c: f32| {
        let c = c as f64;
        if press { quantize(c * 0.7 + 0.3) } else { quantize(c * 0.7) }
    };
    [channel(color.r), channel(color.g), channel(color.b)]
}

impl Input {
    /// Input.Visual: scene fields for an instance's interaction visuals: `interaction` = { state,
    /// bg = exact 8-bit background colour } for a tinted GuiButton, `imageUri` (ImageButton
    /// HoverImage / PressedImage); `caret` / `selection` for the focused TextBox. Reads the state
    /// the export holds (the layout records are current).
    pub fn visual(&self, engine: &Engine, state: &State, layout: &super::layout::Layout, id: InstanceId) -> Option<Map<String, Json>> {
        let class = state.dom.at(id).class;
        if self.class_is(class, self.c.TextBox) {
            return textbox::visual(self, engine, state, layout, id);
        }
        if !self.class_is(class, self.c.GuiButton) {
            return None;
        }
        // (GuiState's input state as this layer stores it; the colours and images as drawn: styled.rs)
        let state_name: &str = match state.dom.raw_get(id, self.n.GuiState) {
            Some(Value::EnumItem(item)) => &engine.reflection.enum_item_info(*item).name,
            _ => "Idle",
        };
        if state_name != "Hover" && state_name != "Press" {
            return None;
        }
        let press = state_name == "Press";
        let mut result = Map::new();
        // Measured (hover-image.mjs): an ImageButton shows HoverImage while hovered and
        // PressedImage while pressed (AutoButtonColor or not); the Image property is unchanged
        if self.class_is(class, self.c.ImageButton) {
            let swap = styled::get(state, id, if press { self.n.PressedImage } else { self.n.HoverImage });
            let uri = match swap {
                Some(Value::String(s)) => Some(s.to_str_lossy().into_owned()),
                _ => None,
            };
            if let Some(uri) = uri.filter(|u| !u.is_empty()) {
                result.insert("imageUri".into(), Json::String(uri));
            }
        }
        let color = styled::get(state, id, self.n.BackgroundColor3).and_then(Value::as_color3);
        if let Some(color) = color
            && !matches!(styled::get(state, id, self.n.AutoButtonColor), Some(Value::Bool(false)))
        {
            let bg = tint(color, press);
            result.insert(
                "interaction".into(),
                json!({ "state": state_name, "bg": bg.iter().map(|v| super::export::number(*v)).collect::<Vec<_>>() }),
            );
        }
        if result.is_empty() { None } else { Some(result) }
    }
}

// Install

/// Input.Install: behaviours (UserInputService live state, GuiService.SelectedObject, GuiState,
/// GetGuiObjectsAtPosition, ScrollingFrame and TextBox methods), the invalidation hooks, the
/// input phase's step and the PreRender step. Idempotent.
pub fn install(engine: &Rc<Engine>) {
    if engine.input().borrow().is_some() {
        return;
    }
    let reflection = engine.reflection.clone();
    let input = Rc::new(Input::new(&reflection));
    // (a playing gamepad client's mouse starts off the screen's corner: GetMouseLocation reads (-1, -1) until it moves, and its
    // pointer shows there, measured U16)
    if engine.options.profile.device.kind().name() == "gamepad" && !engine.options.edit_mode() {
        input.mouse.set(Mouse { x: -1.0, y: -1.0, processed_x: -1.0, processed_y: -1.0, ..Mouse::default() });
    }
    *engine.input().borrow_mut() = Some(input.clone());
    if let Ok(state) = engine.state.try_borrow() {
        input.made.borrow_mut().note(state.dom.created(), state.sched.now);
    }
    install_hooks(engine, &input);
    install_behaviors(engine, &input);
    let weak = Rc::downgrade(&input);
    engine.state.borrow_mut().sched.add_hook(
        Phase::Input,
        Rc::new(move |lua, engine, _| match weak.upgrade() {
            Some(input) => input.take_movement(lua, engine),
            None => Ok(()),
        }),
    );
    if !engine.options.edit_mode() && !engine.options.server() {
        let weak = Rc::downgrade(&input);
        engine.state.borrow_mut().sched.add_hook(
            Phase::Tween,
            Rc::new(move |lua, engine, _| {
                if let Some(input) = weak.upgrade() {
                    input.fire_pointer_actions(lua, engine);
                }
                Ok(())
            }),
        );
    }
    // (the frame's draw order as pointer input and GetGuiObjectsAtPosition meet it: on a playing client after the PreRender handlers,
    // before the work they defer, measured U05 hitlist2 "where"; a server's and edit mode's RenderEvents hooks each end in a flush of
    // the deferred queue, so there it is taken at the PreRender step's start instead: `step`)
    if !engine.options.edit_mode() && !engine.options.server() {
        let weak = Rc::downgrade(&input);
        engine.state.borrow_mut().sched.add_hook(
            Phase::RenderEvents,
            Rc::new(move |_, engine, _| {
                if let Some(input) = weak.upgrade() {
                    input.take_drawn(engine);
                }
                Ok(())
            }),
        );
    }
    let weak = Rc::downgrade(&input);
    engine.state.borrow_mut().sched.add_hook(
        Phase::PreRender,
        Rc::new(move |lua, engine, delta| match weak.upgrade() {
            Some(input) => input.step(lua, engine, delta),
            None => Ok(()),
        }),
    );
}

fn install_hooks(engine: &Rc<Engine>, input: &Rc<Input>) {
    let mut hooks = engine.hooks.borrow_mut();
    let weak = Rc::downgrade(input);
    let weak_engine = Rc::downgrade(engine);
    hooks.property_changed.push(Box::new(move |state, id, name| {
        let (Some(input), Some(engine)) = (weak.upgrade(), weak_engine.upgrade()) else { return };
        let Some(instance) = state.dom.get(id) else { return };
        let class = instance.class;
        let n = &input.n;
        // (the selected object's change: the selection's check; a style's value is no change of the object's own)
        if !state.styled_write && state.styled_pseudo.is_none() && !input.repainting.get() {
            watch_changed(&engine, &input, state, id);
        }
        // (a pseudo-instance a style gives `id` changed: its shape or layout may have, styled.rs;
        // UIStroke, UIGradient and UIShadow only draw and never affect hit shapes or layout)
        if let Some(pseudo) = state.styled_pseudo {
            let c = &input.c;
            if !input.hit_dirty.get() && ![c.UIStroke, c.UIGradient, c.UIShadow].contains(&Some(pseudo)) {
                input.invalidate_hit();
            }
            return;
        }
        // (behaviour Changed hooks: GuiObject Interactable, own or styled (the engine fires the GuiState changes of both: r-engine
        // styles/mod.rs flip_gui_state), TextBox Text; a styled Text is no edit of the box's text)
        if name == n.Interactable && input.class_is(class, input.c.GuiObject) {
            input.scroll.bump_snapshot();
            interactable_changed(&engine, &input, state, id);
        }
        if name == n.Visible && input.class_is(class, input.c.GuiObject) {
            input.scroll.bump_snapshot();
            visibility_changed(&engine, &input, state, id);
        }
        if name == n.Enabled && input.class_is(class, input.c.LayerCollector) {
            input.scroll.bump_snapshot();
        }
        // (a ScreenGui turned off forgets what the cursor was over in it, and what a held press reached there: they keep their
        // GuiState; the mouse's objects get MouseMoved at the cursor as it goes, measured, U05 pergui)
        if name == n.Enabled
            && input.class_is(class, input.c.LayerCollector)
            && matches!(state.dom.raw_get(id, n.Enabled), Some(Value::Bool(false)))
        {
            if let Ok(mut hovered) = input.hovered.try_borrow_mut() {
                let mouse = input.mouse.get();
                let touch = engine.options.profile.device.kind().touch();
                for &(object, _) in hovered.iter().filter(|&&(_, root)| root == id) {
                    if !touch && state.dom.get(object).is_some_and(|instance| !instance.has(flags::DESTROYED)) {
                        core::fire_event(state, object, n.MouseMoved, vec![Value::Number(mouse.x), Value::Number(mouse.y)]);
                    }
                }
                hovered.retain(|&(_, root)| root != id);
            }
            if let Ok(mut presses) = input.presses.try_borrow_mut() {
                for (_, press) in presses.iter_mut() {
                    for root in press.roots.iter_mut().filter(|root| **root == Some(id)) {
                        *root = None;
                    }
                }
            }
            input.touches.forget_root(id);
        }
        if name == n.Text && !state.styled_write && input.class_is(class, input.c.TextBox) {
            textbox::text_changed(&engine, &input, state, id);
        }
        if name == n.SelectionStart && input.class_is(class, input.c.TextBox) {
            textbox::selection_changed(&input, id);
        }
        scrolling::property_changed(&engine, &input, state, id, name);
        if !input.hit_dirty.get()
            && input.hit_direct.contains(&name)
            && (name != n.Rotation || input.class_is(class, input.c.GuiBase2d))
        {
            let gui = input.class_is(class, input.c.GuiBase2d)
                || input.class_is(class, input.c.UIComponent)
                || input.class_is(class, input.c.UIBase);
            if gui {
                input.invalidate_hit();
            }
        }
    }));
    let weak = Rc::downgrade(input);
    let weak_engine = Rc::downgrade(engine);
    hooks.hierarchy_changed.push(Box::new(move |state, id, _, _| {
        if let Some(input) = weak.upgrade() {
            input.invalidate_hit();
            scrolling::hierarchy_changed(state, &input, id);
            // (the selected object's parent: a change of it, a destroy's too)
            if let Some(engine) = weak_engine.upgrade() {
                watch_changed(&engine, &input, state, id);
            }
        }
    }));
    // (instance GC, lua/raw.rs: a freed ScrollingFrame's presentation state goes with it)
    let weak = Rc::downgrade(input);
    hooks.instance_freed.push(Box::new(move |_, id| {
        if let Some(input) = weak.upgrade() {
            input.scroll.forget(id);
            input.touches.forget(id);
            input.last_activation.borrow_mut().remove(&id);
            input.touches.forget_bar(id);
            input.skipped.borrow_mut().remove(&id);
            input.armed.borrow_mut().remove(&id);
            input.hidden_idle.borrow_mut().remove(&id);
            input.held_look.borrow_mut().remove(&id);
            input.let_go.borrow_mut().remove(&id);
            input.press_look.borrow_mut().remove(&id);
            input.release_look.borrow_mut().remove(&id);
        }
    }));
}

/// GuiObject.Changed("Visible") (as drawn: a style's change too): the hovered objects a hide hides (the object and those below
/// it) are Idle at once, with Changed "GuiState", and stay Idle when shown again until the mouse moves, though the cursor
/// is still on them (measured in a 0.747 client: the styling captures' st_states case, two sessions; MouseLeave waits for the
/// next move)
fn visibility_changed(engine: &Engine, input: &Input, state: &mut State, id: InstanceId) {
    if input.hovered.borrow().is_empty() {
        return;
    }
    if !matches!(styled::get(state, id, input.n.Visible), Some(Value::Bool(false))) {
        return;
    }
    let hidden: Vec<InstanceId> = input
        .hovered()
        .into_iter()
        .filter(|&hovered| std::iter::successors(Some(hovered), |&at| state.dom.get(at).and_then(|instance| instance.parent)).any(|at| at == id))
        // (an object a drag goes on dragging keeps its Press when an ancestor hides: measured, U05 dragx)
        .filter(|&hovered| {
            let dragged = input.detecting.borrow().as_ref().is_some_and(|active| active.target == hovered)
                || input.drag.borrow().iter().any(|active| active.target == hovered);
            !(dragged && hovered != id && input.pressed_by(hovered))
        })
        .collect();
    let Some(idle) = engine.reflection.enum_item("GuiState", "Idle") else { return };
    for hovered in hidden {
        input.hidden_idle.borrow_mut().insert(hovered);
        let stored = matches!(state.dom.raw_get(hovered, input.n.GuiState), Some(Value::EnumItem(item)) if *item != idle);
        if stored && input.interactable(state, hovered) {
            let hooks = engine.hooks.borrow();
            core::raw_set(state, &engine.reflection, &hooks, hovered, input.n.GuiState, Value::EnumItem(idle));
        } else if stored {
            core::raw_set_silent(state, &engine.reflection, hovered, input.n.GuiState, Value::EnumItem(idle));
        }
    }
}

/// UpdateState from inside Interactable's hook (the state is borrowed by the caller): the input state is stored without a
/// Changed, which the core fired already for every object whose GuiState the change moved (r-engine styles/mod.rs before_changed:
/// one Changed "GuiState" per object and flip, measured in a 0.747 client, r-engine tools/parity/probes/style_reach.luau)
pub(crate) fn update_state_in(engine: &Engine, input: &Input, state: &mut State, id: InstanceId) {
    let Some(instance) = state.dom.get(id) else { return };
    if instance.has(flags::DESTROYED) || !input.class_is(instance.class, input.c.GuiObject) {
        return;
    }
    let name = if !input.interactable(state, id) {
        "Idle"
    } else {
        let shown = engine
            .layout()
            .try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().and_then(|layout| layout.record(id).map(|r| r.visible)))
            .unwrap_or(true);
        if !shown {
            "Idle"
        } else if input.key_pressed.get() == Some(id) {
            "Press"
        } else if engine.options.profile.device.kind().touch() {
            if input.touches.shown.borrow().contains(&id) {
                "Press"
            } else if input.selected.get() == Some(id) {
                "Hover"
            } else {
                "Idle"
            }
        } else {
            input.mouse_state(id)
        }
    };
    let Some(item) = engine.reflection.enum_item("GuiState", name) else { return };
    let same = matches!(state.dom.raw_get(id, input.n.GuiState), Some(Value::EnumItem(current)) if *current == item);
    if !same {
        core::raw_set_silent(state, &engine.reflection, id, input.n.GuiState, Value::EnumItem(item));
    }
}

/// GuiObject.Changed("Interactable"), own or styled: the object and its descendants recompute GuiState (Idle while not
/// Interactable, which the hit test also leaves out: hit.rs `interactable`).
fn interactable_changed(engine: &Engine, input: &Input, state: &mut State, id: InstanceId) {
    let mut stack = vec![id];
    while let Some(current) = stack.pop() {
        update_state_in(engine, input, state, current);
        if let Some(instance) = state.dom.get(current) {
            stack.extend(instance.children.iter().copied());
        }
    }
}

/// Moves GuiService.SelectedObject to `target`. Measured (0.747 clients; U04's order case, two sessions, for a script's write, the
/// D-pad, the stick, ButtonSelect, GuiService:Select and a removal alike): SelectionLost on the old object and SelectionGained on
/// the new one, carrying the GuiNavigationDirection that moved it (`direction`: None for a script, ButtonSelect or a removal);
/// then SelectedObject's Changed; the old object's GuiState (Idle) and SelectionChanged(amISelected, previous, new) on it and each
/// of its GuiBase2d ancestors upward; then the new object's GuiState (Hover) and SelectionChanged on it and those of its
/// ancestors not reached yet. A selection's start (from nothing, or from an object gone, with GuiNavigationEnabled) first cancels
/// the game's top bindings of the navigation's keys (the engine's services::context_actions::selection_started; measured,
/// U-CAS-NAV-CANCEL's nav4 / nav5 and U01's stack3, 0.747 clients: inside the write, its handlers reading the new selection,
/// before SelectedObject's Changed and SelectionGained; a script's write, GuiService:Select and ButtonSelect's pick alike, a
/// move from one object to another or a removal's move never).
fn set_selected(cx: &Cx, gui_service: InstanceId, target: Option<InstanceId>, direction: &str) -> LuaResult<()> {
    select(cx, gui_service, target, direction, true)
}

/// [`set_selected`]; `may_start` false for a removal's move, which sends no Cancels (measured, U04 select_invalid: an object
/// destroyed or hidden with a neighbour to move to)
fn select(cx: &Cx, gui_service: InstanceId, target: Option<InstanceId>, direction: &str, may_start: bool) -> LuaResult<()> {
    let i = cx.i;
    let previous = cx.get(gui_service, i.n.SelectedObject).unwrap_or(Value::Nil);
    let old = previous.as_instance();
    if old == target {
        return Ok(());
    }
    // (the object the selection leaves, gone or not: its signals still fire, as a client's inside the destroy that moves it)
    let left = old.filter(|&o| cx.engine.state.borrow().dom.get(o).is_some());
    let old = old.filter(|&o| cx.alive(o));
    let starts = may_start && target.is_some() && old.is_none() && i.navigation_enabled.get();
    cx.set_silent(gui_service, i.n.SelectedObject, target.map_or(Value::Nil, Value::Instance));
    i.selected.set(target);
    i.selection_hover.set(true);
    // (a watch still armed this frame follows the selection: the new object's first change, its own Hover too, spends it)
    if i.watch.get().is_some() {
        i.watch.set(target.map(|t| (t, cx.rect_of(t))));
    }
    if target.is_some() {
        i.selected_once.set(true);
    }
    if i.quiet_selection.get().is_some_and(|quiet| Some(quiet) != target) {
        i.quiet_selection.set(None);
    }
    if i.key_pressed.get().is_some() && i.key_pressed.get() != target {
        i.key_pressed.set(None);
    }
    if starts {
        services::context_actions::selection_started(cx.lua, cx.engine)?;
    }
    // (a hovered object deselected is Idle until the mouse moves: measured in a 0.747 client with native mouse input, two
    // sessions, ST4b st4_select2's last case, a button selected while hovered; not measured with the D-pad)
    if let Some(old) = old
        && keyboard_and_mouse_play(cx)
        && i.hovered_set.borrow().contains(&old)
    {
        i.hidden_idle.borrow_mut().insert(old);
    }
    let way = cx.item("GuiNavigationDirection", direction);
    if let Some(left) = left {
        cx.fire(left, i.n.SelectionLost, vec![way.clone()]);
    }
    if let Some(target) = target {
        cx.fire(target, i.n.SelectionGained, vec![way]);
    }
    {
        let hooks = cx.engine.hooks.borrow();
        let mut state = cx.engine.state.borrow_mut();
        core::notify_changed(&mut state, &cx.engine.reflection, &hooks, gui_service, i.n.SelectedObject, Some(previous));
    }
    let as_value = |id: Option<InstanceId>| id.map_or(Value::Nil, Value::Instance);
    let mut reached = Vec::new();
    for start in [left, target].into_iter().flatten() {
        cx.update_state(start);
        let chain: Vec<InstanceId> = {
            let state = cx.engine.state.borrow();
            std::iter::successors(Some(start), |&id| state.dom.at(id).parent)
                .take_while(|&id| i.class_is(state.dom.at(id).class, i.c.GuiBase2d))
                .collect()
        };
        for id in chain {
            if reached.contains(&id) {
                continue;
            }
            reached.push(id);
            cx.fire(id, i.n.SelectionChanged, vec![Value::Bool(Some(id) == target), as_value(left), as_value(target)]);
        }
    }
    i.sync_pins(cx.engine);
    Ok(())
}

/// Whether `id` can stay selected, as a client's check of its selection judges it when a change of the object sets it off
/// (measured, U04 removal / removal2 / validity / select_invalid, two 0.747 sessions each): it is in the DataModel under an
/// enabled LayerCollector, it and every GuiObject above it are Visible and Interactable, and it is Selectable. A centre covered by
/// a button or outside a clipping Frame does not matter; the screen is judged when the check settles ([`settle_selection`]).
fn selection_valid(input: &Input, state: &State, id: InstanceId) -> bool {
    let Some(instance) = state.dom.get(id) else { return false };
    if instance.has(flags::DESTROYED) || !input.class_is(instance.class, input.c.GuiObject) {
        return false;
    }
    if !matches!(styled::get(state, id, input.n.Selectable), Some(Value::Bool(true))) {
        return false;
    }
    let mut current = Some(id);
    while let Some(node) = current {
        let class = state.dom.at(node).class;
        if input.class_is(class, input.c.LayerCollector) {
            return !matches!(styled::get(state, node, input.n.Enabled), Some(Value::Bool(false)))
                && state.dom.at(node).parent.is_some_and(|parent| services::in_data_model(state, parent));
        }
        if input.class_is(class, input.c.GuiObject)
            && (matches!(styled::get(state, node, input.n.Visible), Some(Value::Bool(false)))
                || matches!(styled::get(state, node, input.n.Interactable), Some(Value::Bool(false))))
        {
            return false;
        }
        current = state.dom.at(node).parent;
    }
    false
}

/// A change of the object the watch is on (property hooks, and its parent's change): the client checks its selection then, once
/// per frame (measured, U04 removal3, two 0.747 sessions: the first change of the selected object in a frame, of any property, its
/// Name or a colour too, sets the check off inside the write; later ones in that frame, a second change or a new selection's own,
/// set off nothing; nor does any change of another object, an ancestor's included, until a change of the object follows). The
/// verdict is taken here; the move waits for [`settle_selection`].
fn watch_changed(engine: &Engine, input: &Input, state: &State, id: InstanceId) {
    let Some((watched, armed)) = input.watch.get() else { return };
    if watched != id {
        return;
    }
    input.watch.set(None);
    let invalid = !selection_valid(input, state, id);
    let rect = engine
        .layout()
        .try_borrow()
        .ok()
        .and_then(|guard| guard.as_ref().and_then(|layout| layout.record(id).map(|r| navigation::Rect::new(r.x, r.y, r.w, r.h))))
        .or(armed);
    input.check.set(Some(Check { object: id, invalid, rect }));
}

/// Settles a check the watch set off (before the selection is next read, before input, at the frame's steps): a selection that
/// can no longer be selected, or that lies wholly off the screen, moves to the selectable object whose centre is nearest its
/// centre (navigation.rs `nearest`), or to nothing, with SelectionLost / SelectionGained None and no Cancels (measured, U04
/// removal, removal2, removal3, validity, select_invalid; two 0.747 sessions each). A client moves it inside the change; here
/// its signals queue when it settles.
fn settle_selection(cx: &Cx) -> LuaResult<()> {
    let Some(check) = cx.i.check.take() else { return Ok(()) };
    if cx.i.selected.get() != Some(check.object) {
        return Ok(());
    }
    let Some(gui_service) = cx.service("GuiService") else { return Ok(()) };
    let rect = if check.invalid {
        check.rect
    } else {
        // (moved: the screen is judged where the object is now, as the client reads it at the change)
        cx.update_layout();
        let now = cx.rect_of(check.object).or(check.rect);
        match now {
            Some(rect) if cx.off_screen(&rect) => Some(rect),
            _ => return Ok(()),
        }
    };
    let target = rect.and_then(|rect| cx.nearest(&rect, check.object));
    select(cx, gui_service, target, "None", false)
}

/// A script's selection of `target`: the session's first on a keyboard-and-mouse client in a play run, made before the mouse
/// sent any input, holds and shows Idle, with no Changed "GuiState" (ST4b st4_select3n, a sim client without native input;
/// r-interface's input is a real mouse's). One made after the mouse's input holds and shows Hover like every later one (R100-NAV:
/// st4_select2 and st_states again with the client's `--viewport`, two sessions; ST4b's captures, where it did not hold,
/// came from headless clients without one, whose 1 x 1 camera dropped it, F1 / F3 / F4 sessions). Whether it was such a
/// first one.
fn first_selection(cx: &Cx, gui_service: InstanceId, target: InstanceId) -> LuaResult<bool> {
    let i = cx.i;
    if i.selected_once.get() || !keyboard_and_mouse_play(cx) {
        return Ok(false);
    }
    if i.mouse_input.get() {
        return Ok(false);
    }
    i.quiet_selection.set(Some(target));
    set_selected(cx, gui_service, Some(target), "None")?;
    Ok(true)
}

/// A play run on a keyboard-and-mouse device (`--device desktop`), where the measured selection rules hold
fn keyboard_and_mouse_play(cx: &Cx) -> bool {
    !cx.engine.options.edit_mode() && cx.engine.options.profile.device.kind() == crate::engine::client_profile::DeviceKind::Desktop
}

fn lowest_selectable(cx: &Cx, parent: InstanceId) -> Option<InstanceId> {
    let gui_children = |id: InstanceId| {
        let state = cx.engine.state.borrow();
        let mut children = cx.i.gui_children(&state, id);
        children.reverse();
        children
    };
    let mut best: Option<(f64, InstanceId)> = None;
    let mut stack = gui_children(parent);
    while let Some(id) = stack.pop() {
        if cx.is_false(id, cx.i.n.Visible) {
            continue;
        }
        if cx.is_true(id, cx.i.n.Selectable) {
            let order = match cx.get(id, cx.i.n.SelectionOrder) {
                Some(Value::Number(order)) => order,
                _ => 0.0,
            };
            if best.is_none_or(|(lowest, _)| order < lowest) {
                best = Some((order, id));
            }
        }
        stack.extend(gui_children(id));
    }
    best.map(|(_, id)| id)
}

fn enum_named(engine: &Rc<Engine>, value: &LuaValue, wanted: &str) -> bool {
    enum_arg(value).is_some_and(|item| &*engine.reflection.enum_item_info(item).name == wanted)
}

fn enum_arg(value: &LuaValue) -> Option<EnumItemId> {
    match convert::from_lua(value) {
        Value::EnumItem(item) => Some(item),
        _ => None,
    }
}

fn vector2_lua(lua: &Lua, x: f64, y: f64) -> LuaResult<LuaValue> {
    let vector = crate::engine::lune_roblox::datatypes::types::Vector2::from(dom::Vector2::new(x as f32, y as f32));
    Ok(LuaValue::UserData(lua.create_userdata(vector)?))
}

fn method(f: impl Fn(&Lua, &Rc<Engine>, InstanceId, &Args) -> Ret + 'static) -> MethodFn {
    Rc::new(f)
}

/// The UserInputService:CreateVirtualInput() object: scripted input through the same dispatcher.
const VIRTUAL_INPUT: &str = r#"
local Dispatch, MouseLocation = ...
return function()
	local Virtual = {}
	local function Point(Position)
		local X, Y = MouseLocation()
		return (Position and Position.X) or X, (Position and Position.Y) or Y
	end
	function Virtual.SendMousePosition(_, Position)
		local X, Y = Point(Position)
		Dispatch({ type = "move", x = X, y = Y })
	end
	function Virtual.SendMouseButton(_, Position, InputType, IsDown, _Repeat)
		local X, Y = Point(Position)
		local Name = if type(InputType) == "string" then InputType else (InputType and InputType.Name) or "MouseButton1"
		local Button = if Name == "MouseButton2" then 2 elseif Name == "MouseButton3" then 3 else 1
		Dispatch({ type = if IsDown then "down" else "up", button = Button, x = X, y = Y })
	end
	function Virtual.SendMouseDelta(_, Delta)
		local X, Y = MouseLocation()
		Dispatch({ type = "move", x = X + ((Delta and Delta.X) or 0), y = Y + ((Delta and Delta.Y) or 0) })
	end
	function Virtual.SendKey(_, IsPressed, KeyCode, _IsRepeat)
		local Name = if type(KeyCode) == "string" then KeyCode else (KeyCode and KeyCode.Name)
		Dispatch({ type = "key", key = Name, down = IsPressed == true })
	end
	function Virtual.SendTextInput(_, Text)
		Dispatch({ type = "text", text = Text })
	end
	function Virtual.SendPointerAction(_, Position, Action)
		local X, Y = Point(Position)
		local Wheel = type(Action) == "table" and tonumber(Action.Wheel) or 0
		if Wheel ~= 0 then
			Dispatch({ type = "wheel", notches = Wheel, x = X, y = Y })
		end
	end
	return setmetatable(Virtual, { __tostring = function()
		return "VirtualInput"
	end })
end
"#;

fn install_behaviors(engine: &Rc<Engine>, input: &Rc<Input>) {
    let reflection = engine.reflection.clone();
    let mut behaviors = engine.behaviors.borrow_mut();
    let n = &input.n;
    let c = &input.c;
    let valid = |name: NameId| name != NameId::MAX;

    // UserInputService
    if let Some(uis) = c.UserInputService {
        let i = input.clone();
        behaviors.add_method(uis, n.GetMouseLocation, method(move |lua, _, _, _| {
            let (x, y) = i.mouse_location();
            Ok(values([vector2_lua(lua, x, y)?]))
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.GetMouseDelta, method(move |lua, _, _, _| {
            let (x, y) = i.mouse.get().frame_delta;
            Ok(values([vector2_lua(lua, x as f64, y as f64)?]))
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.IsMouseButtonPressed, method(move |_, engine, _, args| {
            let wanted = args.get(1);
            for (index, type_name) in BUTTON_TYPES.iter().enumerate() {
                let item = engine.reflection.enum_item("UserInputType", type_name);
                let matches = match wanted {
                    LuaValue::String(s) => &*s.as_bytes() == type_name.as_bytes(),
                    other => enum_arg(other).is_some() && enum_arg(other) == item,
                };
                if matches {
                    let pressed = (index > 0 || !i.bound_press.get()) && i.presses.borrow().iter().any(|(key, _)| *key == (index + 1) as f64) || (index == 0 && i.touches.any_down());
                    return Ok(values([LuaValue::Boolean(pressed)]));
                }
            }
            Ok(values([LuaValue::Boolean(false)]))
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.GetMouseButtonsPressed, method(move |lua, engine, _, _| {
            let table = lua.create_table()?;
            for (index, type_name) in BUTTON_TYPES.iter().enumerate() {
                let pressed = (index > 0 || !i.bound_press.get()) && i.presses.borrow().iter().any(|(key, _)| *key == (index + 1) as f64) || (index == 0 && i.touches.any_down());
                if pressed {
                    let cx = Cx { lua, engine, i: &i };
                    let object = cx.input_object(type_name, type_name);
                    table.raw_push(instance_value(lua, engine, object)?)?;
                }
            }
            Ok(values([LuaValue::Table(table)]))
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.IsKeyDown, method(move |_, engine, _, args| {
            let code = match args.get(1) {
                LuaValue::String(s) => engine.reflection.enum_item("KeyCode", &s.to_string_lossy()),
                other => enum_arg(other),
            };
            let down = code.is_some_and(|code| i.keys_down.borrow().iter().any(|(k, _)| *k == code));
            Ok(values([LuaValue::Boolean(down)]))
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.GetKeysPressed, method(move |lua, engine, _, _| {
            let table = lua.create_table()?;
            let keys = i.keys_down.borrow().clone();
            for (_, object) in keys {
                table.raw_push(instance_value(lua, engine, object)?)?;
            }
            Ok(values([LuaValue::Table(table)]))
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.GetFocusedTextBox, method(move |lua, engine, _, _| {
            Ok(values([match i.focused_text_box(engine) {
                Some(id) => instance_value(lua, engine, id)?,
                None => LuaValue::Nil,
            }]))
        }));
        let previous = behaviors.find_method(&reflection, uis, n.GetLastInputType).map(|(_, m)| m.clone());
        let i = input.clone();
        behaviors.add_method(uis, n.GetLastInputType, method(move |lua, engine, id, args| {
            if let Some(item) = i.last_input_type.get() {
                return Ok(values([enum_item_value(lua, engine, item)?]));
            }
            // Measured by STORIES: an edit-mode Studio without input reports Focus
            match &previous {
                Some(Method::Rust(f)) => f(lua, engine, id, args),
                Some(Method::Lua(f)) => Ok(f.call::<LuaMultiValue>(args.0.clone())?),
                None => Ok(values([engine.reflection.enum_item("UserInputType", "None").map_or(Ok(LuaValue::Nil), |item| enum_item_value(lua, engine, item))?])),
            }
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.CreateVirtualInput, method(move |lua, engine, _, _| {
            let weak_input = Rc::downgrade(&i);
            let e = engine.clone();
            let dispatch = lua.create_function(move |lua, event: LuaValue| {
                let json: Json = lua.from_value(event)?;
                if let Some(input) = weak_input.upgrade() {
                    input.dispatch(lua, &e, &json)?;
                    // (a script's virtual gamepad input is taken at once, as its keys are: its timing in Studio is not measured)
                    if !input.pad.borrow().is_empty() {
                        take_pad(&Cx { lua, engine: &e, i: &input })?;
                    }
                }
                Ok(())
            })?;
            let weak_input = Rc::downgrade(&i);
            let location = lua.create_function(move |_, ()| {
                Ok(weak_input.upgrade().map_or((0.0, 0.0), |input| input.mouse_location()))
            })?;
            let factory: LuaFunction = lua.load(VIRTUAL_INPUT).set_name("=r-interface.input").call((dispatch, location))?;
            Ok(values([factory.call::<LuaValue>(())?]))
        }));
    }

    // InputObject:IsModifierKeyDown(ModifierKey)
    if let Some(object_class) = c.InputObject {
        let i = input.clone();
        behaviors.add_method(object_class, n.IsModifierKeyDown, method(move |_, engine, _, args| {
            let name = match args.get(1) {
                LuaValue::String(s) => s.to_string_lossy(),
                other => enum_arg(other).map(|item| engine.reflection.enum_item_info(item).name.to_string()).unwrap_or_default(),
            };
            let keys: &[&str] = match name.as_str() {
                "Shift" => &["LeftShift", "RightShift"],
                "Ctrl" => &["LeftControl", "RightControl"],
                "Alt" => &["LeftAlt", "RightAlt"],
                "Meta" => &["LeftSuper", "RightSuper"],
                _ => &[],
            };
            let down = keys.iter().any(|key| {
                engine.reflection.enum_item("KeyCode", key).is_some_and(|item| i.keys_down.borrow().iter().any(|(k, _)| *k == item))
            });
            Ok(values([LuaValue::Boolean(down)]))
        }));
    }

    // ContextActionService dispatch (context_actions.rs)
    context_actions::install(engine, input);

    // The device (--device): what scripts branch on for controller and touch paths
    if let Some(uis) = c.UserInputService {
        if valid(n.PreferredInput) {
            let device = device_preferred(engine);
            let i = input.clone();
            let getter: GetterFn = Rc::new(move |lua, engine, _| {
                let item = if i.keyboard_used.get() { "KeyboardAndMouse" } else { device };
                Ok(engine.reflection.enum_item("PreferredInput", item).map_or(Ok(LuaValue::Nil), |item| enum_item_value(lua, engine, item))?)
            });
            behaviors.add_getter(uis, n.PreferredInput, getter);
        }
        // (MouseIconEnabled reads true until a script turns it off, as the cursor a client starts with shows: reflection's
        // default is false)
        if valid(n.MouseIconEnabled) {
            let i = input.clone();
            let getter: GetterFn = Rc::new(move |_, engine, _| Ok(LuaValue::Boolean(i.mouse_icon_enabled(engine))));
            behaviors.add_getter(uis, n.MouseIconEnabled, getter);
        }
        let connected = engine.options.profile.device.kind().name() == "gamepad";
        // Where a connected controller's glyphs live in Studio's content (Xbox art, the default)
        behaviors.add_method(uis, n.GetImageForKeyCode, method(move |lua, engine, _, args| {
            let code = enum_arg(args.get(1)).map(|item| engine.reflection.enum_item_info(item).name.to_string()).unwrap_or_default();
            let file = match code.as_str() {
                "ButtonL1" => "ButtonLB",
                "ButtonR1" => "ButtonRB",
                "ButtonL2" => "ButtonLT",
                "ButtonR2" => "ButtonRT",
                "ButtonL3" => "ButtonLS",
                "ButtonR3" => "ButtonRS",
                other => other,
            };
            let known = file.starts_with("Button") || file.starts_with("DPad");
            let image = if connected && known { format!("rbxasset://textures/ui/Controls/XboxController/{file}@2x.png") } else { String::new() };
            Ok(values([LuaValue::String(lua.create_string(&image)?)]))
        }));
        behaviors.add_method(uis, n.GetGamepadConnected, method(move |_, engine, _, args| {
            Ok(values([LuaValue::Boolean(connected && enum_named(engine, args.get(1), "Gamepad1"))]))
        }));
        let i = input.clone();
        behaviors.add_method(uis, n.IsGamepadButtonDown, method(move |_, engine, _, args| {
            let down = enum_named(engine, args.get(1), "Gamepad1")
                && enum_arg(args.get(2)).is_some_and(|code| i.keys_down.borrow().iter().any(|(k, _)| *k == code));
            Ok(values([LuaValue::Boolean(down)]))
        }));
    }

    // GuiService:Select(parent): the shown Selectable descendant with the lowest SelectionOrder
    // (first in tree order on a tie); the parent itself is never chosen and no match selects nothing
    if let (Some(gui_service), true) = (c.GuiService, valid(n.Select)) {
        let i = input.clone();
        behaviors.add_method(gui_service, n.Select, method(move |lua, engine, id, args| {
            let Some(parent) = super::lua::instance_id(args.get(1)) else { return Ok(none()) };
            let cx = Cx { lua, engine, i: &i };
            if let Some(target) = lowest_selectable(&cx, parent) {
                set_selected(&cx, id, Some(target), "None")?;
            }
            Ok(none())
        }));
    }

    // GuiService.SelectedObject (measured, select-press.mjs): selecting fires SelectionGained on
    // the new object, SelectionLost on the old one; the selected object shows GuiState Hover. A keyboard-and-mouse
    // client's first selection of the session is its own (first_selection).
    if let (Some(gui_service), true) = (c.GuiService, valid(n.SelectedObject)) {
        let i = input.clone();
        let setter: SetterFn = Rc::new(move |lua, engine, id, value| {
            let target = super::lua::instance_id(&value);
            let is_gui = target.is_some_and(|t| {
                let state = engine.state.borrow();
                i.class_is(state.dom.at(t).class, i.c.GuiObject)
            });
            if !matches!(value, LuaValue::Nil) && !is_gui {
                return raise("Unable to assign property SelectedObject. GuiObject expected");
            }
            let cx = Cx { lua, engine, i: &i };
            let first = match target {
                Some(target) => first_selection(&cx, id, target)?,
                None => false,
            };
            if !first {
                settle_selection(&cx)?;
                set_selected(&cx, id, target, "None")?;
            }
            Ok(())
        });
        behaviors.add_setter(gui_service, n.SelectedObject, setter);
        // (a check the selected object's change set off is settled first: a client moved the selection inside that change)
        let i = input.clone();
        let getter: GetterFn = Rc::new(move |lua, engine, id| {
            let cx = Cx { lua, engine, i: &i };
            settle_selection(&cx).map_err(Flow::Fail)?;
            let value = engine.state.borrow().dom.raw_get(id, i.n.SelectedObject).cloned().unwrap_or(Value::Nil);
            cx.to_lua(&value).map_err(Flow::Fail)
        });
        behaviors.add_getter(gui_service, n.SelectedObject, getter);
    }

    // GuiService.GuiNavigationEnabled / AutoSelectGuiEnabled: the engine answers them (true until a script writes
    // them, as a 0.747 client reads); a script's write also switches navigation / ButtonSelect's toggle off and on
    if let Some(gui_service) = c.GuiService {
        for (name, label, which) in [(n.GuiNavigationEnabled, "GuiNavigationEnabled", true), (n.AutoSelectGuiEnabled, "AutoSelectGuiEnabled", false)] {
            if !valid(name) {
                continue;
            }
            let i = input.clone();
            let setter: SetterFn = Rc::new(move |_, engine, id, value| {
                let LuaValue::Boolean(on) = value else {
                    return raise(format!("Unable to assign property {label}. bool expected, got {}", value.type_name()));
                };
                if which { i.navigation_enabled.set(on) } else { i.auto_select_enabled.set(on) }
                super::lua::instance::set_property(engine, id, name, Value::Bool(on));
                Ok(())
            });
            behaviors.add_setter(gui_service, name, setter);
        }
    }

    // GuiService.TouchControlsEnabled / UserInputService.ModalEnabled on a touch device: a 0.747 touch client reads true
    // and false; a write that changes one shows the touch buttons (TouchControlsEnabled true, ModalEnabled false) or hides
    // them inside the assignment, whatever the other holds (measured: Visible read right after it; ModalEnabled true,
    // TouchControlsEnabled false, ModalEnabled false shows them)
    if touch_buttons::enabled(engine) {
        for (class, name, label, controls) in [(c.GuiService, n.TouchControlsEnabled, "TouchControlsEnabled", true), (c.UserInputService, n.ModalEnabled, "ModalEnabled", false)] {
            let Some(class) = class.filter(|_| valid(name)) else { continue };
            let i = input.clone();
            let getter: GetterFn = Rc::new(move |_, _, _| Ok(LuaValue::Boolean(if controls { i.touch_controls.get() } else { i.modal.get() })));
            behaviors.add_getter(class, name, getter);
            let i = input.clone();
            let setter: SetterFn = Rc::new(move |_, engine, id, value| {
                let LuaValue::Boolean(on) = value else {
                    return raise(format!("Unable to assign property {label}. bool expected, got {}", value.type_name()));
                };
                let cell = if controls { &i.touch_controls } else { &i.modal };
                let changed = cell.replace(on) != on;
                super::lua::instance::set_property(engine, id, name, Value::Bool(on));
                if changed {
                    i.touch_shown.set(on == controls);
                    touch_buttons::show(&i).map_err(Flow::Fail)?;
                }
                Ok(())
            });
            behaviors.add_setter(class, name, setter);
        }
    }

    // GuiState is the core's getter (r-engine styles/mod.rs gui_state, which the style pass's :Hover and :Press read too):
    // NonInteractable while the object or a GuiObject above it is not Interactable, else the input state this layer
    // stores (update_state: Hover, Press, Idle). The core also fires Changed "GuiState" when Interactable flips.

    // BasePlayerGui / LayerCollector:GetGuiObjectsAtPosition: every GuiObject at the point, topmost first (measured on Studio's
    // CoreGui), as the last frame drew them (hit_order: measured in a 0.747 client, U05 hitlist; a destroyed object stays listed
    // until then)
    let objects_at = {
        let i = input.clone();
        method(move |lua, engine, id, args| {
            super::layout::update_all(engine);
            // The point is in the space of InputObject.Position and Mouse.Y: below the topbar inset
            // (whole ones: a 0.747 client rounds a fraction to the nearest, a half up)
            let whole = |index| (args.number(index).unwrap_or(f64::NAN) + 0.5).floor();
            let (x, y) = (whole(1), whole(2) + engine.options.profile.device.topbar_inset());
            let order = i.drawn_order(engine);
            let found: Vec<InstanceId> = {
                let state = engine.state.borrow();
                let layout_guard = engine.layout().borrow();
                let layout = layout_guard.as_ref();
                // (but a ScreenGui's Enabled, its DisplayOrder and the objects' corners count as they are now: Roblox's own GUI
                // stays above all)
                let mut roots: Vec<(InstanceId, usize, usize)> = Vec::new();
                for (index, entry) in order.iter().enumerate() {
                    match roots.last_mut() {
                        Some((root, _, end)) if *root == entry.root => *end = index + 1,
                        _ => roots.push((entry.root, index, index + 1)),
                    }
                }
                // (a BillboardGui's objects are not listed: unmeasured, as before they took input)
                roots.retain(|&(root, _, _)| {
                    !matches!(state.dom.raw_get(root, i.n.Enabled), Some(Value::Bool(false)))
                        && (root == id || state.dom.is_descendant_of(root, id))
                        && !i.is_world_root(&state, root)
                });
                if roots.len() > 1 {
                    let chrome = crate::engine::chrome::input_roots(engine);
                    let display = |root: InstanceId| state.dom.raw_get(root, i.n.DisplayOrder).and_then(Value::as_number).unwrap_or(0.0);
                    roots.sort_by(|&(a, _, _), &(b, _, _)| {
                        let (ca, cb) = (chrome.contains(&a), chrome.contains(&b));
                        ca.cmp(&cb).then_with(|| {
                            if ca { std::cmp::Ordering::Equal } else { display(a).partial_cmp(&display(b)).unwrap_or(std::cmp::Ordering::Equal) }
                        })
                    });
                }
                let mut found = Vec::new();
                for &(_, start, end) in roots.iter().rev() {
                    for entry in order[start..end].iter().rev() {
                        if !entry.current(&state) {
                            continue;
                        }
                        if let Some((lx, ly)) = hit::point_in_rect(entry, x, y)
                            && i.in_corners_now(&state, layout, entry, lx, ly)
                        {
                            found.push(entry.id);
                        }
                    }
                }
                found
            };
            let table = lua.create_table()?;
            for found in found {
                table.raw_push(instance_value(lua, engine, found)?)?;
            }
            Ok(values([LuaValue::Table(table)]))
        })
    };
    for class in [c.BasePlayerGui, c.LayerCollector].into_iter().flatten() {
        behaviors.add_method(class, n.GetGuiObjectsAtPosition, objects_at.clone());
    }

    // ScrollingFrame
    if let Some(scrolling_frame) = c.ScrollingFrame {
        let i = input.clone();
        behaviors.add_method(scrolling_frame, n.ScrollToTop, method(move |lua, engine, id, _| {
            let cx = Cx { lua, engine, i: &i };
            scrolling::stop(&cx, id);
            let (x, _) = cx.vector2(id, i.n.CanvasPosition);
            let value = cx.to_lua(&vector2(x, 0.0))?;
            cx.assign(id, "CanvasPosition", value)?;
            Ok(none())
        }));
        // Studio reports zero throughout wheel interpolation, including reversals and resets. The
        // spring's internal derivative is not this public inertial velocity. A client reports a touch drag's
        // coasting velocity (px/s in the finger's direction; zero while dragging and springing back, measured).
        for name in [n.GetScrollVelocity, n.GetSampledInertialVelocity] {
            let i = input.clone();
            behaviors.add_method(scrolling_frame, name, method(move |lua, _, id, _| {
                let (x, y) = i.touches.velocity(id);
                Ok(values([vector2_lua(lua, x, y)?]))
            }));
        }
        for name in [n.ResetScrollVelocity, n.ClearInertialScrolling] {
            let i = input.clone();
            behaviors.add_method(scrolling_frame, name, method(move |lua, engine, id, _| {
                scrolling::stop(&Cx { lua, engine, i: &i }, id);
                Ok(none())
            }));
        }
    }

    // TextBox
    if let Some(text_box) = c.TextBox {
        textbox::install(&mut behaviors, text_box, input);
    }
    drop(behaviors);
    engine.clear_member_cache();
}
