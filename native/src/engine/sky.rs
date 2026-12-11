//! The Sky backdrop's descriptor (`--background sky`, the scene header's `sky`): what r-object needs to draw
//! the sky a Roblox client shows behind its GUI. That is the place's Lighting with everything under it
//! (its Sky, Atmosphere and post effects) and the Terrain's Clouds, seen from a new Camera. A place
//! without a Sky shows Roblox's default sky, whose textures r-object reads from the Studio install (never
//! from a repo). crate::backdrop draws it.
//!
//! Every property Studio saves is written, a class default too: r-object reads a missing one as its own
//! capture place has it, not as Roblox's default. The instances are written as a recording's scene file
//! writes them (r-engine's record::encode), in the format of r-object's ViewportFrame snapshots (r_object::viewport::Instance).
use super::*;
use rbx_dom_weak::types::Variant;
use serde_json::{Map, Value as Json, json};

/// The descriptor's format (its `version`)
pub const VERSION: u32 = 1;

/// A new Camera's view, which a client with no CurrentCamera draws from: (0, 20, 20) looking at the origin,
/// FieldOfView 70 (r-engine's record::camera_view, measured). The sky depends only on its rotation and field of view.
pub fn default_camera() -> Json {
    let h = f64::from(std::f32::consts::FRAC_1_SQRT_2);
    json!({"mode": "cFrame", "components": [0., 20., 20., 1., 0., 0., 0., h, h, 0., -h, h], "fov": 70.})
}

/// Properties never written: the instance's identity (the builder sets Name and the class), what a sky
/// does not read, and ClockTime, a view of TimeOfDay that r-engine does not keep (r-object reads ClockTime first)
fn skipped(property: &str) -> bool {
    matches!(property, "Parent" | "Name" | "ClassName" | "Tags" | "Attributes" | "Source" | "ClockTime" | "UniqueId" | "HistoryId" | "Technology")
}

/// `id`'s saved properties as r_object::viewport::Instance properties (rbx-dom variants)
fn properties(engine: &Engine, state: &State, id: InstanceId) -> Map<String, Json> {
    let class = state.dom.at(id).class;
    let class_name = &*engine.reflection.class(class).name;
    let mut properties = Map::new();
    // (references are left out: nothing the sky reads points at an instance)
    let mut put = |name: &str, variant: Option<Variant>| {
        if let Some(mut variant) = variant.filter(|variant| !matches!(variant, Variant::Ref(_))) {
            record::encode::localize(engine, &mut variant);
            if let Ok(value) = serde_json::to_value(variant) {
                properties.insert(name.into(), value);
            }
        }
    };
    let content = |name: NameId| engine.reflection.content_sibling(class, name).and_then(|sibling| match state.dom.raw_get(id, sibling) {
        Some(Value::String(uri)) => Some(uri.clone()),
        _ => None,
    });
    // the properties rbx-dom knows, by the type it stores them in
    for (property, data_type) in record::encode::serialized_properties(class_name) {
        if skipped(&property) {
            continue;
        }
        let Some(name) = engine.reflection.name_id(&property) else { continue };
        let variant = match content(name) {
            Some(uri) => record::encode::content_uri_to_variant(&uri, data_type),
            None => state.dom.raw_get(id, name).and_then(|value| record::encode::to_variant(engine, value, data_type, &|_| None)),
        };
        put(&property, variant);
    }
    // the ones Studio saves that rbx-dom does not know (newer Lighting properties), by r-engine's type
    let info = engine.reflection.class(class);
    let mut extra: Vec<(&str, NameId, reflection::EngineType)> = info
        .properties
        .iter()
        .filter_map(|(&name, &index)| {
            let property = engine.reflection.property(index);
            let text = engine.reflection.name(name);
            (property.serialized && !skipped(text) && record::encode::dom_property(class_name, text).is_none()).then_some((text, name, property.engine_type))
        })
        .collect();
    extra.sort_by(|a, b| a.0.cmp(b.0));
    for (text, name, engine_type) in extra {
        let variant = match content(name) {
            Some(uri) => Some(record::encode::content_uri_untyped(&uri)),
            None => state.dom.raw_get(id, name).and_then(|value| record::encode::untyped_variant(engine, value, engine_type)),
        };
        put(text, variant);
    }
    properties
}

fn child(engine: &Engine, state: &State, parent: InstanceId, class: &str) -> Option<InstanceId> {
    state.dom.at(parent).children.iter().copied().find(|&child| &*engine.reflection.class(state.dom.at(child).class).name == class)
}

/// The scene header's `sky`: the place's Lighting and everything under it but GUI and scripts, the
/// Terrain's Clouds, and the camera
pub fn descriptor(engine: &Engine) -> Json {
    let game = engine.world().game;
    let state = engine.state.borrow();
    let mut instances = Vec::new();
    let mut instance = |id: InstanceId, parent: u32, properties: Map<String, Json>| {
        let at = state.dom.at(id);
        instances.push(json!({"id": at.serial, "parent": parent, "class": &*engine.reflection.class(at.class).name, "name": at.name.to_string(), "properties": properties, "references": {}}));
        at.serial
    };
    if let Some(lighting) = child(engine, &state, game, "Lighting") {
        let mut stack = vec![(lighting, 0u32)];
        while let Some((id, parent)) = stack.pop() {
            let class = state.dom.at(id).class;
            if engine.reflection.is_a(class, "GuiBase2d") || engine.reflection.is_a(class, "LuaSourceContainer") {
                continue;
            }
            let serial = instance(id, parent, properties(engine, &state, id));
            stack.extend(state.dom.at(id).children.iter().rev().map(|child| (*child, serial)));
        }
    }
    let workspace = child(engine, &state, game, "Workspace");
    let terrain = workspace.and_then(|workspace| child(engine, &state, workspace, "Terrain").map(|terrain| (workspace, terrain)));
    if let Some((workspace, terrain)) = terrain
        && let Some(clouds) = child(engine, &state, terrain, "Clouds")
    {
        // (r-object finds the Clouds at Workspace.Terrain.Clouds, by name)
        let workspace = instance(workspace, 0, Map::new());
        let terrain = instance(terrain, workspace, Map::new());
        instance(clouds, terrain, properties(engine, &state, clouds));
    }
    // (whether r-object may download the textures of the place's own Sky: the run's --offline)
    json!({"version": VERSION, "camera": default_camera(), "instances": instances, "offline": engine.options.offline})
}
