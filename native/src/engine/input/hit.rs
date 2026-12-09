//! Hit-testing (port of `runtime/input/hit.luau`): the GuiObjects under a screen point, topmost
//! first, following the scene exporter's draw order: layer collectors by DisplayOrder,
//! ZIndexBehavior Sibling / Global, rotation matrices, and clipping by ClipsDescendants,
//! ScrollingFrame windows and CanvasGroups.
//!
//! Measured in Studio (notes/interaction.md): every GuiObject under the cursor takes part (occluded
//! ones too), whatever its Active / transparency; Interactable = false objects get no input.
//!
//! The shape of an object is its turned rect (the same one for a negative size), rounded by its first UICorner child
//! (the four corner radii, each at most half the shorter side; a UIStroke adds nothing, a parent's corner rounds nothing
//! of its children): the closed circle of each corner, measured point by point in a 0.747 client
//! (data/studio/hit-shapes.json). A ScrollingFrame's is also within its unturned rect. A mouse press on a TextBox and the
//! wheel, the scroll bar and a finger's drag of a ScrollingFrame go by its unturned rect instead ([`Area`]).
//!
//! Culled objects take no part (measured in a 0.747 client, GetGuiObjectsAtPosition and mouse input
//! agree; notes/interaction.md "Hit-test geometry"): a turned object whose unturned rect lies wholly
//! outside its clip, and an AutomaticSize object whose centre is not strictly inside its clip (turned
//! or not; not inside a ScrollingFrame scrolled away from (0, 0); a text object keeps itself). Such an
//! AutomaticSize object's own children are culled with it unless a layout places them or they are
//! turned; their descendants are not.
//!
//! The draw order is cached until a GUI property (other than the visual-only ones) or the
//! hierarchy changes (the input's PropertyChanged / HierarchyChanged hooks), like the Luau
//! `Hit.Invalidate`. Entries copy their record's rect at build time: every layout change comes
//! with such an invalidating change, so the copy equals the Luau entry's record table.

use std::rc::Rc;

use crate::engine::GuiEngine;
use crate::engine::{
    ClassId, Engine, InstanceId, NameId, Reflection, State,
    layout::{Layout, Record, Transform, absolute_position, ids::F, record::{compose, rotation_about}},
    styled::{self, Part, PartRef},
    styles,
    value::Value,
};

use super::Input;

/// A CanvasGroup the entry is drawn in: its rect, and whether it is culled. A turned one cuts nothing off its descendants
/// (None; measured in a 0.747 client, OT3, though it draws them in its turned rect alone).
#[derive(Clone, Debug)]
pub struct Group {
    pub rect: Option<[f64; 4]>,
    pub culled: bool,
}

/// What an object's unturned, unrounded rect is for, besides its shape
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Area {
    /// Nothing: its shape is all an input meets
    Shape,
    /// A TextBox: the mouse's left button takes focus by the rect alone
    TextBox,
    /// A ScrollingFrame: the wheel, the bar and a finger's drag meet the rect; its shape is within it
    Scroller,
}

/// An object an input may meet at a point ([`Input::under`])
#[derive(Clone, Copy, Debug)]
pub struct Under {
    pub id: InstanceId,
    pub area: Area,
    /// The point is in its shape
    pub shape: bool,
    /// ... in its unturned rect (a TextBox or ScrollingFrame)
    pub rect: bool,
    /// A ScrollingFrame that hears of the mouse here, under it or not, clipped or not: its rect meets the point's cell
    /// ([`Cells`])
    pub asked: bool,
    /// The point is within its clip (a TextBox or ScrollingFrame)
    pub open: bool,
}

/// The cells a client asks objects about the mouse in (measured, T1): a quarter of the view each way, an object in every cell
/// the rect around its turned rect meets, its right and bottom edges included. Who the mouse is on is then asked by shapes,
/// but a ScrollingFrame with the left button held and a Draggable object follow the mouse anywhere in their cells.
#[derive(Clone, Copy)]
pub struct Cells {
    width: f64,
    height: f64,
}

impl Cells {
    pub fn new(engine: &Engine) -> Cells {
        let (width, height) = engine.options.profile.device.viewport();
        Cells { width: width / 4.0, height: height / 4.0 }
    }

    fn column(&self, x: f64) -> i32 {
        ((x / self.width).floor() as i32).clamp(0, 3)
    }

    fn row(&self, y: f64) -> i32 {
        ((y / self.height).floor() as i32).clamp(0, 3)
    }

    /// The left, top, right and bottom of the rect around `entry`'s turned rect
    fn bounds(entry: &Entry) -> [f64; 4] {
        let r = &entry.rect;
        let corners = [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0], r[1] + r[3]), (r[0] + r[2], r[1] + r[3])];
        let m = entry.matrix.unwrap_or(IDENTITY);
        let turned = corners.map(|(x, y)| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]));
        let edge = |pick: fn(f64, f64) -> f64, axis: fn(&(f64, f64)) -> f64| turned.iter().map(axis).fold(axis(&turned[0]), pick);
        // (a turned corner's rounding error is no edge)
        [edge(f64::min, |p| p.0) + EPSILON, edge(f64::min, |p| p.1) + EPSILON, edge(f64::max, |p| p.0) + EPSILON, edge(f64::max, |p| p.1) + EPSILON]
    }

    /// Whether `entry` is in no cell: culled, or wholly outside a CanvasGroup it is drawn in (measured, T2)
    pub fn unplaced(entry: &Entry) -> bool {
        let Some(groups) = entry.groups.as_ref().filter(|_| !entry.culled) else { return entry.culled };
        let [left, top, right, bottom] = Self::bounds(entry);
        let outside = |g: &[f64; 4]| right < g[0] || left > g[0] + g[2] || bottom < g[1] || top > g[1] + g[3];
        groups.iter().any(|group| group.culled || group.rect.as_ref().is_some_and(outside))
    }

    /// Whether `entry` is in the cell of (x, y)
    pub fn holds(&self, entry: &Entry, x: f64, y: f64) -> bool {
        let [left, top, right, bottom] = Self::bounds(entry);
        (self.column(left)..=self.column(right)).contains(&self.column(x))
            && (self.row(top)..=self.row(bottom)).contains(&self.row(y))
            && !Self::unplaced(entry)
    }
}

/// One GuiObject of the draw order.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: InstanceId,
    /// The record's X, Y, W, H (a negative size the other way round)
    pub rect: [f64; 4],
    /// The same at its AbsolutePosition, unturned
    pub flat: [f64; 4],
    pub area: Area,
    /// None = identity
    pub matrix: Option<Transform>,
    pub clip: Option<[f64; 4]>,
    pub culled: bool,
    pub groups: Option<Rc<Vec<Group>>>,
    /// The radii its UICorner rounds its shape by, GUI px: top left, top right, bottom right, bottom left
    pub corners: [f64; 4],
    /// The ScreenGui it is drawn in
    pub root: InstanceId,
    /// Its instance's serial when the order was taken (an instance given its id later is another object)
    pub serial: u32,
}

const IDENTITY: Transform = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

impl Entry {
    /// Whether its instance still exists (destroyed or not): an order taken before a change still holds what the change removed
    pub fn current(&self, state: &State) -> bool {
        state.dom.get(self.id).is_some_and(|instance| instance.serial == self.serial)
    }
}

/// Maps a screen point into the matrix' local (unrotated) space.
pub fn to_local(m: &Option<Transform>, x: f64, y: f64) -> (f64, f64) {
    let Some(m) = m else { return (x, y) };
    let determinant = m[0] * m[3] - m[2] * m[1];
    if determinant == 0.0 {
        return (f64::INFINITY, f64::INFINITY);
    }
    let (dx, dy) = (x - m[4], y - m[5]);
    ((m[3] * dx - m[2] * dy) / determinant, (-m[1] * dx + m[0] * dy) / determinant)
}

/// A rect of a negative width or height the other way round (a 0.747 client hits and clips by it)
fn upright(x: f64, y: f64, w: f64, h: f64) -> [f64; 4] {
    [if w < 0.0 { x + w } else { x }, if h < 0.0 { y + h } else { y }, w.abs(), h.abs()]
}

/// Clipping.Rect(Record, true)
fn clip_rect(record: &Record) -> [f64; 4] {
    let (x, y) = absolute_position(record);
    match record.window {
        Some(window) => [x + window.x - record.x, y + window.y - record.y, window.w, window.h],
        None => upright(x, y, record.w, record.h),
    }
}

/// Clipping.Outside
fn outside(record: &Record, clip: Option<[f64; 4]>) -> bool {
    let Some(clip) = clip else { return false };
    if clip[2] <= 0.0 || clip[3] <= 0.0 {
        return true;
    }
    let (x, y) = absolute_position(record);
    x + record.w <= clip[0] || x >= clip[0] + clip[2] || y + record.h <= clip[1] || y >= clip[1] + clip[3]
}

/// The export's AutoCulled: an AutomaticSize object whose centre is not strictly inside its clip.
fn auto_culled(input: &Input, state: &State, seen: bool, none: Option<u32>, id: InstanceId, record: &Record, clip: Option<[f64; 4]>) -> bool {
    let Some(clip) = clip else { return false };
    let automatic = match styled::seen_get(state, seen, Part::Instance(id), input.n.AutomaticSize) {
        Some(Value::EnumItem(item)) => Some(*item) != none,
        _ => false,
    };
    if !automatic {
        return false;
    }
    let (cx, cy) = (record.x + record.w / 2.0, record.y + record.h / 2.0);
    !(cx > clip[0] && cx < clip[0] + clip[2] && cy > clip[1] && cy < clip[1] + clip[3])
}

struct Item {
    entry: Option<Entry>,
    z: f64,
    sequence: u32,
    group: bool,
    children: Vec<Item>,
}

/// UICorner's class and its radii's names, top left, top right, bottom right, bottom left
#[derive(Clone, Copy)]
pub(crate) struct Corner {
    class: ClassId,
    radii: [NameId; 4],
}

impl Corner {
    pub(crate) fn new(reflection: &Reflection) -> Option<Corner> {
        let name = |name| reflection.name_id(name);
        Some(Corner {
            class: reflection.class_id("UICorner")?,
            radii: [name("TopLeftRadius")?, name("TopRightRadius")?, name("BottomRightRadius")?, name("BottomLeftRadius")?],
        })
    }
}

struct Collect<'a> {
    input: &'a Input,
    root: InstanceId,
    state: &'a State,
    layout: &'a Layout,
    global: bool,
    rotation_clipping: bool,
    sequence: u32,
    /// AutomaticSize.None
    auto_none: Option<u32>,
    corner: Option<Corner>,
    /// Reused child lists across recursion levels
    pool: Vec<Vec<InstanceId>>,
}

/// What a node's children inherit besides the matrix and clip: whether a ScrollingFrame above is scrolled away
/// from (0, 0) (no AutomaticSize culling inside it), and whether the node is an AutomaticSize object culled
/// with its children.
#[derive(Clone, Copy, Default)]
struct Inherit {
    scrolled: bool,
    culled_parent: bool,
}

impl Collect<'_> {
    /// A property as a client draws it (styled.rs: the own value behind one test while no style changed anything)
    #[inline]
    fn get<'s>(&'s self, id: impl Into<PartRef<'s>>, name: NameId) -> Option<&'s Value> {
        styled::seen_ref_get(self.state, self.layout.styled.get(), id.into(), name)
    }

    fn z(&self, id: InstanceId) -> f64 {
        self.get(id, self.input.n.ZIndex).and_then(Value::as_number).unwrap_or(1.0)
    }

    /// OrderedChildren: GuiChildren, sorted by ZIndex (stable) unless Global.
    fn ordered_children_into(&self, id: InstanceId, children: &mut Vec<InstanceId>) {
        children.clear();
        if self.layout.real_child_flags(self.state, id) & (F::GUI_OBJECT | F::FOLDER) == 0 {
            return;
        }
        self.input.gui_children_into(self.state, id, children);
        if !self.global && children.len() > 1 {
            let mut prev = f64::NEG_INFINITY;
            let mut sorted = true;
            for &child in children.iter() {
                let z = self.z(child);
                if prev > z || z.is_nan() {
                    sorted = false;
                    break;
                }
                prev = z;
            }
            if !sorted {
                let mut keyed: Vec<(f64, usize, InstanceId)> = children.iter().enumerate().map(|(i, &c)| (self.z(c), i, c)).collect();
                keyed.sort_by(|a, b| {
                    if a.0 == b.0 { a.1.cmp(&b.1) } else { a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal) }
                });
                children.clear();
                children.extend(keyed.into_iter().map(|k| k.2));
            }
        }
    }

    fn has_layout(&self, id: InstanceId) -> bool {
        self.layout.part_flags(self.state, id) & F::GRID_LAYOUTS != 0
    }

    /// The radii `id`'s first UICorner child (or the pseudo-instance a style gives it, styled.rs) gives its corners: each
    /// corner's scale of the shorter side plus its offset (scaled by the UIScales above), at most half the shorter side (0
    /// without one)
    fn corners(&self, id: InstanceId, w: f64, h: f64, scale: f64) -> [f64; 4] {
        let Some(corner) = self.corner else { return [0.0; 4] };
        let (real, pseudo) = self.layout.child_and_pseudo_flags(self.state, id);
        if (real | pseudo) & F::UI_CORNER == 0 {
            return [0.0; 4];
        }
        self.input.corners_of(self.state, self.layout, corner, id, real, w, h, scale)
    }

    fn area_of(&self, class: ClassId) -> Area {
        if self.input.class_is(class, self.input.c.TextBox) {
            Area::TextBox
        } else if Some(class) == self.input.c.ScrollingFrame {
            Area::Scroller
        } else {
            Area::Shape
        }
    }

    /// A TextLabel, TextButton or TextBox: culled by its centre, it keeps itself (measured, as it draws)
    fn is_text_of(&self, class: ClassId) -> bool {
        let c = &self.input.c;
        [c.TextLabel, c.TextButton, c.TextBox].iter().any(|text| text.is_some() && self.input.class_is(class, *text))
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        &mut self,
        id: InstanceId,
        parent: &mut Item,
        out: &mut Vec<Entry>,
        matrix: Option<Transform>,
        clip: Option<[f64; 4]>,
        groups: Option<Rc<Vec<Group>>>,
        inherit: Inherit,
    ) {
        if self.layout.real_child_flags(self.state, id) & (F::GUI_OBJECT | F::FOLDER) == 0 {
            return;
        }
        let mut children = self.pool.pop().unwrap_or_default();
        self.ordered_children_into(id, &mut children);
        let n = &self.input.n;
        let seen = self.layout.styled.get();
        for &child in &children {
            let Some(record) = self.layout.record(child) else { continue };
            if !record.visible {
                continue;
            }
            let inst = self.state.dom.at(child);
            let class = inst.class;
            let serial = inst.serial;
            let rotation = record
                .own_rotation
                .unwrap_or_else(|| self.get(child, n.Rotation).and_then(Value::as_number).unwrap_or(0.0));
            let child_rotated = record.rotation != 0.0;
            let mut child_matrix = matrix;
            if rotation != 0.0 {
                let about = rotation_about(rotation, record.x + record.w / 2.0, record.y + record.h / 2.0);
                child_matrix = Some(compose(&matrix.unwrap_or(IDENTITY), &about));
            }
            self.sequence += 1;
            let escapes = child_rotated && !self.rotation_clipping;
            let node_clip = if escapes { None } else { clip };
            // Measured: a turned object whose unturned rect is wholly outside its clip is culled (both modes)
            let rotation_culled = child_rotated && outside(record, clip);
            let auto = !inherit.scrolled && node_clip.is_some() && auto_culled(self.input, self.state, seen, self.auto_none, child, record, node_clip);
            let entry = Entry {
                id: child,
                rect: upright(record.x, record.y, record.w, record.h),
                flat: {
                    let (x, y) = absolute_position(record);
                    upright(x, y, record.w, record.h)
                },
                area: self.area_of(class),
                matrix: child_matrix,
                clip: node_clip,
                culled: rotation_culled || (auto && !self.is_text_of(class)) || (inherit.culled_parent && !child_rotated),
                groups: groups.clone(),
                corners: self.corners(child, record.w, record.h, record.scale),
                root: self.root,
                serial,
            };
            let culled = rotation_culled;
            let child_inherit = Inherit {
                scrolled: inherit.scrolled
                    || (Some(class) == self.input.c.ScrollingFrame
                        && self.get(child, n.CanvasPosition).and_then(Value::as_vector2).is_some_and(|p| p.x != 0.0 || p.y != 0.0)),
                culled_parent: auto && !self.has_layout(child),
            };
            let is_group = Some(class) == self.input.c.CanvasGroup;

            let mut child_clip = clip;
            let clips = matches!(self.get(child, n.ClipsDescendants), Some(Value::Bool(true))) || is_group;
            if clips && !child_rotated {
                let rect = clip_rect(record);
                let (mut x1, mut y1) = (rect[0], rect[1]);
                let (mut x2, mut y2) = (rect[0] + rect[2], rect[1] + rect[3]);
                if let Some(c) = clip {
                    x1 = x1.max(c[0]);
                    y1 = y1.max(c[1]);
                    x2 = x2.min(c[0] + c[2]);
                    y2 = y2.min(c[1] + c[3]);
                }
                child_clip = Some([x1, y1, (x2 - x1).max(0.0), (y2 - y1).max(0.0)]);
            }
            let child_groups = if is_group {
                let mut list = groups.as_ref().map(|g| (**g).clone()).unwrap_or_default();
                list.push(Group { rect: (!child_rotated).then(|| upright(record.x, record.y, record.w, record.h)), culled });
                Some(Rc::new(list))
            } else {
                groups.clone()
            };

            if self.global {
                let mut item = Item { entry: Some(entry), z: self.z(child), sequence: self.sequence, group: is_group, children: Vec::new() };
                self.visit(child, &mut item, out, child_matrix, child_clip, child_groups, child_inherit);
                parent.children.push(item);
            } else {
                out.push(entry);
                self.visit(child, parent, out, child_matrix, child_clip, child_groups, child_inherit);
            }
        }
        children.clear();
        if self.pool.len() < 32 {
            self.pool.push(children);
        }
    }
}

fn flatten(item: Item, list: &mut Vec<Item>) {
    for mut child in item.children {
        if child.group {
            list.push(child);
        } else {
            let grandchildren = std::mem::take(&mut child.children);
            let holder = Item { entry: None, z: 0.0, sequence: 0, group: false, children: grandchildren };
            list.push(child);
            flatten(holder, list);
        }
    }
}

fn emit_global(mut item: Item, include_self: bool, out: &mut Vec<Entry>) {
    if include_self {
        if let Some(entry) = item.entry.take() {
            out.push(entry);
        }
    }
    let mut list = Vec::new();
    flatten(item, &mut list);
    // (Z, Sequence) is a total order: any sort gives table.sort's result
    list.sort_by(|a, b| {
        if a.z != b.z { a.z.partial_cmp(&b.z).unwrap_or(std::cmp::Ordering::Equal) } else { a.sequence.cmp(&b.sequence) }
    });
    for child in list {
        if child.group {
            emit_global(child, true, out);
        } else if let Some(entry) = child.entry {
            out.push(entry);
        }
    }
}

impl Input {
    /// Layout.GuiChildren: GuiObject children, looking through Folders.
    pub(crate) fn gui_children(&self, state: &State, id: InstanceId) -> Vec<InstanceId> {
        let mut out = Vec::new();
        self.gui_children_into(state, id, &mut out);
        out
    }

    fn gui_children_into(&self, state: &State, id: InstanceId, out: &mut Vec<InstanceId>) {
        for &child in &state.dom.at(id).children {
            let class = state.dom.at(child).class;
            if self.class_is(class, self.c.GuiObject) {
                out.push(child);
            } else if Some(class) == self.c.Folder {
                self.gui_children_into(state, child, out);
            }
        }
    }

    /// Layout's Container: the PlayerGui / CoreGui / StarterGui / PluginGui holding `id`.
    pub(crate) fn container(&self, state: &State, id: InstanceId) -> Option<InstanceId> {
        let mut current = state.dom.at(id).parent;
        while let Some(node) = current {
            let class = Some(state.dom.at(node).class);
            if class == self.c.PlayerGui
                || class == self.c.CoreGui
                || class == self.c.StarterGui
                || class == self.c.PluginGui
                || class == self.c.DockWidgetPluginGui
            {
                return Some(node);
            }
            current = state.dom.at(node).parent;
        }
        None
    }

    /// Layout.IsDisplayed
    pub(crate) fn is_displayed(&self, engine: &Engine, state: &State, root: InstanceId) -> bool {
        match self.container(state, root) {
            None => false,
            Some(holder) => Some(state.dom.at(holder).class) != self.c.StarterGui || engine.options.edit_mode(),
        }
    }

    /// Layout.FindRoot: the topmost GuiBase2d ancestor-or-self (through Folders), stopping at the first LayerCollector
    /// (a ScreenGui inside a GuiObject is a ScreenGui of its own: layout/mod.rs `find_root`).
    pub(crate) fn find_root(&self, state: &State, id: InstanceId) -> InstanceId {
        let mut root = id;
        if self.class_is(state.dom.at(id).class, self.c.LayerCollector) {
            return root;
        }
        let mut current = state.dom.at(id).parent;
        while let Some(node) = current {
            let class = state.dom.at(node).class;
            if self.class_is(class, self.c.GuiBase2d) {
                root = node;
                if self.class_is(class, self.c.LayerCollector) {
                    break;
                }
            } else if Some(class) != self.c.Folder {
                break;
            }
            current = state.dom.at(node).parent;
        }
        root
    }

    /// Layout.DisplayedRoots: every LayerCollector of CoreGui, StarterGui (edit mode) and the players' PlayerGuis, and the
    /// ScreenGuis nested in GuiObjects there (layers.rs `nested_screen_guis`), by DisplayOrder, then the order input meets
    /// them in: when each came into its container, parents first (layers.rs; measured in a 0.747 client with
    /// GetGuiObjectsAtPosition and clicks: Enabled does not change it, and a ScreenGui made before another but parented
    /// after it is above it), then creation (a snapshot's, which came in through no hook).
    pub(crate) fn displayed_roots(&self, engine: &Engine, state: &State) -> Vec<InstanceId> {
        fn collect(input: &Input, state: &State, holder: InstanceId, out: &mut Vec<InstanceId>) {
            for &child in &state.dom.at(holder).children {
                let class = state.dom.at(child).class;
                if input.class_is(class, input.c.LayerCollector) {
                    out.push(child);
                } else if Some(class) == input.c.Folder {
                    collect(input, state, child, out);
                }
            }
        }
        let game = engine.world().game;
        let mut result = Vec::new();
        for &child in &state.dom.at(game).children {
            let class = Some(state.dom.at(child).class);
            if class == self.c.CoreGui || (class == self.c.StarterGui && engine.options.edit_mode()) {
                collect(self, state, child, &mut result);
            } else if class == self.c.Players {
                for &player in &state.dom.at(child).children {
                    for &holder in &state.dom.at(player).children {
                        if Some(state.dom.at(holder).class) == self.c.PlayerGui {
                            collect(self, state, holder, &mut result);
                        }
                    }
                }
            }
        }
        for id in crate::engine::layers::nested_screen_guis(engine, state) {
            if !result.contains(&id) && self.is_displayed(engine, state, id) {
                result.push(id);
            }
        }
        let chrome = crate::engine::chrome::input_roots(engine);
        let order = |id: InstanceId| state.dom.raw_get(id, self.n.DisplayOrder).and_then(Value::as_number).unwrap_or(0.0);
        let layers = engine.gui().layer_order.borrow();
        result.sort_by(|&a, &b| {
            let (oa, ob) = (order(a), order(b));
            if oa != ob {
                oa.partial_cmp(&ob).unwrap_or(std::cmp::Ordering::Equal)
            } else {
                layers.hit_of(a).cmp(&layers.hit_of(b)).then_with(|| state.dom.at(a).serial.cmp(&state.dom.at(b).serial))
            }
        });
        // (the players' BillboardGuis below every ScreenGui, as the last frame placed them: world.rs)
        if result.iter().any(|&id| Some(state.dom.at(id).class) == self.c.BillboardGui) {
            let world = self.world.borrow();
            let rank = |id: InstanceId| world.iter().position(|place| place.root == id).map_or(0, |at| at + 1);
            let (mut below, screens): (Vec<InstanceId>, Vec<InstanceId>) =
                result.into_iter().partition(|&id| Some(state.dom.at(id).class) == self.c.BillboardGui);
            below.sort_by_key(|&id| rank(id));
            result = below;
            result.extend(screens);
        }
        // (Roblox's own GUI over all of them, in the CoreGui pass, as it is drawn: chrome.rs)
        result.extend(chrome);
        result
    }

    /// Hit.Invalidate(OrderChanged)
    pub(crate) fn invalidate_hit(&self) {
        self.hit_dirty.set(true);
    }

    /// The draw order pointer input meets (measured in 0.747 clients, U05 hitlist, hitlist2, taps): what is shown, in what order,
    /// whether it takes input and its corners as they are now, but where each object lies as the last frame drew it
    /// ([`Input::drawn_order`]). So an object a script made since that frame meets nothing until the next, and one it moved meets
    /// the pointer where it was drawn; one it hid, destroyed or put below another meets it so at once. (An object hidden then has
    /// no place drawn: it keeps its place now.) The live order until a frame was taken.
    pub fn hit_order(&self, engine: &Engine) -> Rc<Vec<Entry>> {
        self.hits_asked.set(true);
        let live = self.draw_order(engine);
        let Some(drawn) = self.drawn.borrow().clone() else { return live };
        if Rc::ptr_eq(&live, &drawn) {
            return live;
        }
        if let Some((l, d, merged)) = self.merged.borrow().as_ref() {
            if Rc::ptr_eq(l, &live) && Rc::ptr_eq(d, &drawn) {
                return merged.clone();
            }
        }
        // (made since: a serial past the frame's count, not a starting instance's, whose serials lie past every count)
        let (made, now) = (self.drawn_made.get(), engine.state.borrow().dom.created());
        let fresh = self.fresh.borrow();
        let merge_entry = |entry: &Entry, old: Option<&Entry>| -> Entry {
            match old {
                Some(old) if old.serial == entry.serial && !fresh.contains(&entry.id) => Entry {
                    rect: old.rect,
                    flat: old.flat,
                    matrix: old.matrix,
                    clip: old.clip,
                    culled: old.culled,
                    groups: old.groups.clone(),
                    ..entry.clone()
                },
                _ => entry.clone(),
            }
        };
        let merged = if live.len() == drawn.len() && live.iter().zip(drawn.iter()).all(|(l, d)| l.id == d.id) {
            if fresh.is_empty()
                && live.iter().zip(drawn.iter()).all(|(l, d)| {
                    (l.serial <= made || l.serial > now)
                        && l.serial == d.serial
                        && l.area == d.area
                        && l.corners == d.corners
                        && l.root == d.root
                })
            {
                *self.merged.borrow_mut() = Some((live, drawn.clone(), drawn.clone()));
                return drawn;
            }
            let merged: Vec<Entry> = live
                .iter()
                .zip(drawn.iter())
                .filter(|(entry, _)| entry.serial <= made || entry.serial > now)
                .map(|(entry, old)| merge_entry(entry, Some(old)))
                .collect();
            Rc::new(merged)
        } else {
            let mut index_guard = self.drawn_index.borrow_mut();
            let at = index_guard.get_or_insert_with(|| drawn.iter().enumerate().map(|(i, entry)| (entry.id, i)).collect());
            let merged: Vec<Entry> = live
                .iter()
                .filter(|entry| entry.serial <= made || entry.serial > now)
                .map(|entry| merge_entry(entry, at.get(&entry.id).map(|&i| &drawn[i])))
                .collect();
            Rc::new(merged)
        };
        *self.merged.borrow_mut() = Some((live, drawn, merged.clone()));
        merged
    }

    /// The draw order as the last frame drew it, taken after its PreRender handlers and before the work they deferred
    /// ([`Input::take_drawn`]), which GetGuiObjectsAtPosition answers from but for a ScreenGui's Enabled and DisplayOrder and the
    /// objects' corners (measured in 0.747 clients, U05 hitlist / hitlist2: what a script made, moved, hid, destroyed or put
    /// below another is listed so from the next frame on). The live order until a frame was taken.
    pub fn drawn_order(&self, engine: &Engine) -> Rc<Vec<Entry>> {
        self.hits_asked.set(true);
        let Some(drawn) = self.drawn.borrow().clone() else { return self.draw_order(engine) };
        if self.fresh.borrow().is_empty() {
            return drawn;
        }
        // (an object a script read the place of since lies where it lies now: `laid_out`)
        let live = self.draw_order(engine);
        if let Some((d, l, cached)) = self.drawn_fresh.borrow().as_ref() {
            if Rc::ptr_eq(d, &drawn) && Rc::ptr_eq(l, &live) {
                return cached.clone();
            }
        }
        let fresh = self.fresh.borrow();
        let at: rustc_hash::FxHashMap<InstanceId, &Entry> = live.iter().filter(|entry| fresh.contains(&entry.id)).map(|entry| (entry.id, entry)).collect();
        let order: Vec<Entry> = drawn
            .iter()
            .map(|entry| match at.get(&entry.id).filter(|now| now.serial == entry.serial) {
                Some(now) => Entry {
                    rect: now.rect,
                    flat: now.flat,
                    matrix: now.matrix,
                    clip: now.clip,
                    culled: now.culled,
                    groups: now.groups.clone(),
                    ..entry.clone()
                },
                None => entry.clone(),
            })
            .collect();
        let result = Rc::new(order);
        *self.drawn_fresh.borrow_mut() = Some((drawn, live, result.clone()));
        result
    }

    /// The frame's draw order, once anything asked for hits (a run without pointer input or GetGuiObjectsAtPosition builds
    /// nothing more)
    pub(crate) fn take_drawn(&self, engine: &Engine) {
        if self.hits_asked.get() {
            crate::engine::layout::update_all(engine);
            self.place_world(engine);
            let order = self.draw_order(engine);
            let created = engine.state.borrow().dom.created();
            let made_changed = self.drawn_made.replace(created) != created;
            let had_fresh = !self.fresh.borrow().is_empty();
            if had_fresh {
                self.fresh.borrow_mut().clear();
            }
            let same = self.drawn.borrow().as_ref().is_some_and(|prev| Rc::ptr_eq(prev, &order));
            if !same {
                *self.drawn.borrow_mut() = Some(order);
                *self.drawn_index.borrow_mut() = None;
            }
            if !same || had_fresh || made_changed {
                *self.merged.borrow_mut() = None;
                *self.drawn_fresh.borrow_mut() = None;
            }
        }
    }

    /// The input moved an object itself (a drag): it meets the pointer where it lies now (measured, T2), so the order is taken
    /// again
    pub(crate) fn retake_drawn(&self, engine: &Engine) {
        if self.drawn.borrow().is_some() {
            self.take_drawn(engine);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn corners_of(&self, state: &State, layout: &Layout, corner: Corner, id: InstanceId, real: u32, w: f64, h: f64, scale: f64) -> [f64; 4] {
        let part = if real & F::UI_CORNER != 0 {
            match state.dom.find_child_of_class(id, corner.class) {
                Some(child) => PartRef::Instance(child),
                None => return [0.0; 4],
            }
        } else {
            match styles::pseudo(state, id).iter().find(|p| p.class == corner.class) {
                Some(p) => PartRef::Pseudo(p),
                None => return [0.0; 4],
            }
        };
        let short = w.abs().min(h.abs());
        let seen = layout.styled.get();
        corner.radii.map(|name| match styled::seen_ref_get(state, seen, part, name) {
            Some(Value::UDim(radius)) => (radius.scale as f64 * short + radius.offset as f64 * scale).clamp(0.0, short / 2.0),
            _ => 0.0,
        })
    }

    /// Whether `(lx, ly)` (already verified within `entry.rect`) lies inside `entry`'s live UICorner radii
    pub(crate) fn in_corners_now(&self, state: &State, layout: Option<&Layout>, entry: &Entry, lx: f64, ly: f64) -> bool {
        let corners = match (layout, self.corner) {
            (Some(layout), Some(corner)) => match layout.record(entry.id) {
                Some(record) => {
                    let (real, pseudo) = layout.child_and_pseudo_flags(state, entry.id);
                    if (real | pseudo) & F::UI_CORNER == 0 {
                        return true;
                    }
                    self.corners_of(state, layout, corner, entry.id, real, entry.rect[2], entry.rect[3], record.scale)
                }
                None => entry.corners,
            },
            _ => entry.corners,
        };
        in_corners(&entry.rect, &corners, lx, ly)
    }

    /// Hit.DrawOrder: all GuiObjects of the displayed ScreenGuis in draw order (bottom first), below them those of the players'
    /// BillboardGuis as the last frame placed them on the screen (world.rs).
    pub fn draw_order(&self, engine: &Engine) -> Rc<Vec<Entry>> {
        let layout_guard = engine.layout().borrow();
        let Some(layout) = layout_guard.as_ref() else { return Rc::new(Vec::new()) };
        let geometry_version = layout.geometry_version;
        let world = self.world.borrow().clone();
        let laid_out = !self.hit_dirty.get() && self.hit_geometry_version.get() == geometry_version;
        if laid_out
            && self.hit_world.borrow().as_ref().is_some_and(|made| Rc::ptr_eq(made, &world))
            && let Some(cached) = self.hit_order.borrow().as_ref()
        {
            return cached.clone();
        }
        let state = engine.state.borrow();
        let screen = match self.hit_screen.borrow().clone().filter(|_| laid_out) {
            Some(screen) => screen,
            None => Rc::new(self.collect_roots(engine, &state, layout, &self.displayed_roots(engine, &state), None)),
        };
        let order = if world.is_empty() {
            screen.clone()
        } else {
            let roots: Vec<InstanceId> = world.iter().map(|place| place.root).collect();
            let mut out = self.collect_roots(engine, &state, layout, &roots, Some(world.as_slice()));
            out.extend(screen.iter().cloned());
            Rc::new(out)
        };
        *self.hit_screen.borrow_mut() = Some(screen);
        *self.hit_world.borrow_mut() = Some(world);
        *self.hit_order.borrow_mut() = Some(order.clone());
        self.hit_geometry_version.set(geometry_version);
        self.hit_dirty.set(false);
        order
    }

    /// The GuiObjects of `roots` in draw order: the ScreenGuis among them, or with `world` those BillboardGuis where it places
    /// them (in its order)
    fn collect_roots(&self, engine: &Engine, state: &State, layout: &Layout, roots: &[InstanceId], world: Option<&[super::world::Place]>) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut pool = Vec::new();
        for (index, &root) in roots.iter().enumerate() {
            let place = world.map(|world| &world[index]);
            let class = state.dom.at(root).class;
            if place.is_none() && !self.class_is(class, self.c.ScreenGui) {
                continue;
            }
            if layout.record(root).is_none() || matches!(state.dom.raw_get(root, self.n.Enabled), Some(Value::Bool(false))) {
                continue;
            }
            let global = self.zindex_global.is_some()
                && state.dom.raw_get(root, self.n.ZIndexBehavior).and_then(Value::as_enum) == self.zindex_global;
            let mut collect = Collect {
                input: self,
                root,
                state,
                layout,
                global,
                rotation_clipping: engine.options.clips_descendants_supports_rotation,
                sequence: 0,
                auto_none: self.auto_none,
                corner: self.corner,
                pool: std::mem::take(&mut pool),
            };
            let start = out.len();
            // (a BillboardGui that clips its content: to its own rect, in its layout's space)
            let clip = place.filter(|place| place.clips).map(|place| [0.0, 0.0, place.laid_out[0], place.laid_out[1]]);
            let mut tree = Item { entry: None, z: 0.0, sequence: 0, group: false, children: Vec::new() };
            collect.visit(root, &mut tree, &mut out, None, clip, None, Inherit::default());
            pool = collect.pool;
            if global {
                emit_global(tree, false, &mut out);
            }
            if let Some(place) = place {
                for entry in &mut out[start..] {
                    place.apply(entry);
                }
            }
        }
        out
    }

    /// Whether `root` is one of the players' BillboardGuis (world.rs), not a ScreenGui
    pub(crate) fn is_world_root(&self, state: &State, root: InstanceId) -> bool {
        state.dom.get(root).is_some_and(|instance| Some(instance.class) == self.c.BillboardGui)
    }

    /// Where the players' BillboardGuis are on the screen this frame (world.rs): a new list when it changed
    fn place_world(&self, engine: &Engine) {
        let places = {
            let layout_guard = engine.layout().borrow();
            let Some(layout) = layout_guard.as_ref() else { return };
            let state = engine.state.borrow();
            let roots = self.displayed_roots(engine, &state);
            super::world::places(self, engine, &state, layout, &roots)
        };
        if **self.world.borrow() != places {
            *self.world.borrow_mut() = Rc::new(places);
        }
    }

    /// Hit.Interactable: an Interactable = false object and all its descendants get no input.
    pub fn interactable(&self, state: &State, id: InstanceId) -> bool {
        let mut current = Some(id);
        while let Some(node) = current {
            let Some(instance) = state.dom.get(node) else { return true };
            if !self.class_is(instance.class, self.c.GuiObject) {
                return true;
            }
            // (own or styled: a rule's Interactable false keeps the mouse off the object and those below it, measured in a
            // 0.747 client, ST4b st4_interact)
            if matches!(styled::get(state, node, self.n.Interactable), Some(Value::Bool(false))) {
                return false;
            }
            current = instance.parent;
        }
        true
    }

    /// Hit.At: the interactable GuiObjects under the screen point, topmost first.
    pub fn hit_at(&self, engine: &Engine, x: f64, y: f64) -> Vec<InstanceId> {
        self.query(engine, x, y, |entry| contains(entry, x, y).then_some(entry.id))
    }

    /// The interactable GuiObjects whose shape holds the screen point, and every TextBox and ScrollingFrame, topmost first
    pub fn under(&self, engine: &Engine, x: f64, y: f64) -> Vec<Under> {
        let cells = Cells::new(engine);
        self.query(engine, x, y, |entry| {
            let shape = contains(entry, x, y);
            let special = entry.area != Area::Shape;
            let under = Under {
                id: entry.id,
                area: entry.area,
                shape,
                rect: special && in_rect(entry, x, y),
                asked: entry.area == Area::Scroller && cells.holds(entry, x, y),
                open: special && !cut_off(entry, x, y),
            };
            (under.shape || (entry.area != Area::Shape && !entry.culled)).then_some(under)
        })
    }

    /// What `pick` takes of the interactable entries, topmost first.
    /// Profile: the "hitTesting" bucket (draw order included), hitQueries, hitEntries, and
    /// hitQueryHits for a repeated query (same draw order and point), which the Luau runtime answers
    /// from its same-point cache (this port recomputes it; the result is the same).
    fn query<R>(&self, engine: &Engine, x: f64, y: f64, pick: impl Fn(&Entry) -> Option<R>) -> Vec<R> {
        crate::engine::profile::enter("hitTesting");
        crate::engine::profile::count("hitQueries", 1);
        let order = self.hit_order(engine);
        {
            let mut last = self.hit_last.borrow_mut();
            let repeated = last.as_ref().is_some_and(|(o, lx, ly)| Rc::ptr_eq(o, &order) && *lx == x && *ly == y);
            if repeated {
                crate::engine::profile::count("hitQueryHits", 1);
            } else {
                crate::engine::profile::count("hitEntries", order.len() as u64);
                *last = Some((order.clone(), x, y));
            }
        }
        let state = engine.state.borrow();
        let result = order
            .iter()
            .rev()
            .filter(|entry| entry.current(&state))
            .filter_map(|entry| pick(entry).filter(|_| self.interactable(&state, entry.id)))
            .collect();
        crate::engine::profile::leave();
        result
    }
}

/// Measured (probes/hit-geometry.luau, 5009 points): rects and clips are closed on all four edges.
const EPSILON: f64 = 1e-6;

/// Whether (x, y) is cut off from the entry: culled, outside a CanvasGroup it is drawn in, or outside its clip
fn cut_off(entry: &Entry, x: f64, y: f64) -> bool {
    if entry.culled {
        return true;
    }
    if let Some(groups) = &entry.groups {
        for group in groups.iter() {
            if group.culled || group.rect.is_some_and(|rect| !within(&rect, x, y)) {
                return true;
            }
        }
    }
    entry.clip.is_some_and(|clip| clip[2] <= 0.0 || clip[3] <= 0.0 || !within(&clip, x, y))
}

fn within(r: &[f64; 4], x: f64, y: f64) -> bool {
    x >= r[0] - EPSILON && y >= r[1] - EPSILON && x <= r[0] + r[2] + EPSILON && y <= r[1] + r[3] + EPSILON
}

/// Hit.Contains: inside the entry's shape (its turned, rounded rect) and its clip.
pub fn contains(entry: &Entry, x: f64, y: f64) -> bool {
    contains_rounded(entry, &entry.corners, x, y)
}

/// [`contains`] with the corners rounded by `corners` instead
pub fn contains_rounded(entry: &Entry, corners: &[f64; 4], x: f64, y: f64) -> bool {
    point_in_rect(entry, x, y).is_some_and(|(lx, ly)| in_corners(&entry.rect, corners, lx, ly))
}

/// If `(x, y)` lies inside `entry`'s unrounded shape and clip, returns its local coordinates `(lx, ly)`
pub fn point_in_rect(entry: &Entry, x: f64, y: f64) -> Option<(f64, f64)> {
    if cut_off(entry, x, y) {
        return None;
    }
    if entry.area == Area::Scroller && entry.matrix.is_some() && !within(&entry.flat, x, y) {
        return None;
    }
    let (lx, ly) = to_local(&entry.matrix, x, y);
    within(&entry.rect, lx, ly).then_some((lx, ly))
}

/// Whether local point `(lx, ly)` (already verified within `r`) lies inside the corner circles `corners`
fn in_corners(r: &[f64; 4], corners: &[f64; 4], lx: f64, ly: f64) -> bool {
    // (the corner's circle where the point is in its square; at most one is, the radii being at most half a side)
    let right = lx > r[0] + r[2] / 2.0;
    let below = ly > r[1] + r[3] / 2.0;
    let radius = corners[match (right, below) {
        (false, false) => 0,
        (true, false) => 1,
        (true, true) => 2,
        (false, true) => 3,
    }];
    let dx = if right { lx - (r[0] + r[2] - radius) } else { r[0] + radius - lx };
    let dy = if below { ly - (r[1] + r[3] - radius) } else { r[1] + radius - ly };
    dx <= 0.0 || dy <= 0.0 || dx * dx + dy * dy <= radius * radius + EPSILON
}

/// Inside the entry's unturned, unrounded rect and its clip ([`Area`])
pub fn in_rect(entry: &Entry, x: f64, y: f64) -> bool {
    !cut_off(entry, x, y) && within(&entry.flat, x, y)
}
