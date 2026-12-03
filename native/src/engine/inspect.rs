//! The storybook's element inspector (app/inspector.rs): the GuiObject under a point of the screen, the topmost one in the
//! hit order as the last frame drew it (what GetGuiObjectsAtPosition answers from, input/hit.rs `drawn_order`, with
//! Roblox's own GUI over every other ScreenGui as for input), and what the inspector shows of an object: its name, class
//! and path, its AbsolutePosition and AbsoluteSize, and where it is drawn.
//!
//! Nothing a story's scripts can see changes. The properties are read as the layout last wrote them, never through their
//! getters: a script's read of AbsolutePosition lays the object out and moves its hits to where it lies now
//! (input::laid_out). Asking for hits starts the input's drawn order of each frame (`hits_asked`), as the pointer over
//! the preview does; nothing runs while the inspector is off.

use serde_json::{Value as Json, json};

use crate::engine::{
    Engine, GuiEngine, InstanceId, State,
    input::{
        self, Input,
        hit::{self, Entry},
    },
    value::Value,
};

/// The GuiObjects drawn at the screen point (`x`, `y`: GUI px from the screen's top left, the space input events and the
/// preview's canvas share), topmost first: how many there are, the topmost one's instance serial, and the one `depth`
/// below it (the last when there are fewer), described
pub fn at(engine: &Engine, x: f64, y: f64, depth: usize) -> Option<(usize, u32, Json)> {
    let input = input::get(engine)?;
    let order = input.drawn_order(engine);
    let state = engine.state.borrow();
    let layout = engine.layout().borrow();
    let mut found: Vec<&Entry> = Vec::new();
    for (start, end) in roots_bottom_up(engine, &input, &state, &order).into_iter().rev() {
        for entry in order[start..end].iter().rev() {
            if !entry.current(&state) {
                continue;
            }
            if let Some((lx, ly)) = hit::point_in_rect(entry, x, y) {
                if input.in_corners_now(&state, layout.as_ref(), entry, lx, ly) {
                    found.push(entry);
                }
            }
        }
    }
    let chosen = found.get(depth).or(found.last())?;
    Some((found.len(), found[0].serial, describe(engine, &state, chosen)))
}

/// The object whose instance serial is `serial` (the inspector's pinned one) as the last frame drew it; None once it is
/// gone or not drawn
pub fn find(engine: &Engine, serial: u32) -> Option<Json> {
    let input = input::get(engine)?;
    let order = input.drawn_order(engine);
    let state = engine.state.borrow();
    order.iter().find(|entry| entry.serial == serial && entry.current(&state)).map(|entry| describe(engine, &state, entry))
}

/// The drawn order's ScreenGuis from the bottom up, each as its range of entries: enabled ones, by DisplayOrder (stable),
/// Roblox's own GUI over the rest, as GetGuiObjectsAtPosition orders them (input/mod.rs `objects_at`)
fn roots_bottom_up(engine: &Engine, input: &Input, state: &State, order: &[Entry]) -> Vec<(usize, usize)> {
    let mut roots: Vec<(InstanceId, usize, usize)> = Vec::new();
    for (index, entry) in order.iter().enumerate() {
        match roots.last_mut() {
            Some((root, _, end)) if *root == entry.root => *end = index + 1,
            _ => roots.push((entry.root, index, index + 1)),
        }
    }
    roots.retain(|&(root, _, _)| !matches!(state.dom.raw_get(root, input.n.Enabled), Some(Value::Bool(false))));
    let chrome = crate::engine::chrome::input_roots(engine);
    let display = |root: InstanceId| state.dom.raw_get(root, input.n.DisplayOrder).and_then(Value::as_number).unwrap_or(0.0);
    roots.sort_by(|&(a, _, _), &(b, _, _)| {
        let (ca, cb) = (chrome.contains(&a), chrome.contains(&b));
        ca.cmp(&cb).then_with(|| if ca { std::cmp::Ordering::Equal } else { display(a).total_cmp(&display(b)) })
    });
    roots.into_iter().map(|(_, start, end)| (start, end)).collect()
}

/// What the inspector shows of an entry: `id` (its instance's serial, to pin it), `name`, `class`, `path` (GetFullName),
/// `position` and `size` (AbsolutePosition and AbsoluteSize, GUI px), and `quad`, its four corners on the screen as drawn
/// (turned with its ancestors)
fn describe(engine: &Engine, state: &State, entry: &Entry) -> Json {
    let instance = state.dom.at(entry.id);
    let vector = |property: &str| {
        let name = engine.reflection.name_id(property)?;
        match state.dom.raw_get(entry.id, name) {
            Some(Value::Vector2(vector)) => Some([vector.x as f64, vector.y as f64]),
            _ => None,
        }
    };
    let [x, y, width, height] = entry.rect;
    let corner = |lx: f64, ly: f64| match &entry.matrix {
        Some(m) => [m[0] * lx + m[2] * ly + m[4], m[1] * lx + m[3] * ly + m[5]],
        None => [lx, ly],
    };
    json!({
        "id": entry.serial,
        "name": instance.name.to_str_lossy(),
        "class": engine.reflection.class(instance.class).name,
        "path": state.dom.full_name(&engine.reflection, entry.id),
        "position": vector("AbsolutePosition"),
        "size": vector("AbsoluteSize"),
        "quad": [corner(x, y), corner(x + width, y), corner(x + width, y + height), corner(x, y + height)],
    })
}
