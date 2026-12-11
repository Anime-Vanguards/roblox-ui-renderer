//! Mounting what `runtime/main.luau` mounts, shared by the one-shot CLI (cli.rs) and live
//! sessions (session.rs): the project (the emulator's mount: engine start, Studio snapshots, Rojo
//! roots, data roots, package stand-ins, the local player, the Studio hierarchy; with r-interface's story
//! host, `--plugin` and r-interface.json `clientGui` in between), then a story
//! (UI Labs formats: `story` tables with controls and vide, `render` tables, functions), a module
//! or fixture (`function(target)` / an Instance) or a model into the story gui; requires that
//! yield mount when they finish (pending mounts), `--controls`, `--actions` timelines, the
//! R_INTERFACE_ORDER sibling order replay and the scene diagnostics.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use mlua::prelude::*;
use serde_json::{Map, Value as Json, json};

use super::{
    Engine, GuiEngine, InstanceId, K, NameId,
    export,
    lua::{
        self as engine_lua,
        globals::{CallOutcome, call, randomseed},
        instance_value,
    },
    mount, project, scheduler, services,
    value::{Str, Value},
};

const HOST: &str = include_str!("story/host.luau");
const PLUGIN: &str = include_str!("story/plugin.luau");
const FIXTURE_FOLDER: &str = "local Folder = Instance.new('Folder') Folder.Name = 'RInterfaceFixtures' Folder.Parent = game:GetService('ReplicatedStorage') return Folder";
const ACTIONS_SORT: &str = "local List = ... table.sort(List, function(A, B) return (A.t or 0) < (B.t or 0) end) return List";

fn host_bytecode() -> &'static [u8] {
    static BYTECODE: std::sync::OnceLock<Box<[u8]>> = std::sync::OnceLock::new();
    BYTECODE.get_or_init(|| {
        super::alloc::long_lived(|| {
            engine_lua::modules::compiler()
                .compile(HOST)
                .expect("story host bytecode")
                .into_boxed_slice()
        })
    })
}

fn plugin_bytecode() -> &'static [u8] {
    static BYTECODE: std::sync::OnceLock<Box<[u8]>> = std::sync::OnceLock::new();
    BYTECODE.get_or_init(|| {
        super::alloc::long_lived(|| {
            engine_lua::modules::compiler()
                .compile(PLUGIN)
                .expect("story plugin bytecode")
                .into_boxed_slice()
        })
    })
}

fn fixture_folder_bytecode() -> &'static [u8] {
    static BYTECODE: std::sync::OnceLock<Box<[u8]>> = std::sync::OnceLock::new();
    BYTECODE.get_or_init(|| {
        super::alloc::long_lived(|| {
            engine_lua::modules::compiler()
                .compile(FIXTURE_FOLDER)
                .expect("fixture folder bytecode")
                .into_boxed_slice()
        })
    })
}

fn actions_sort_bytecode() -> &'static [u8] {
    static BYTECODE: std::sync::OnceLock<Box<[u8]>> = std::sync::OnceLock::new();
    BYTECODE.get_or_init(|| {
        super::alloc::long_lived(|| {
            engine_lua::modules::compiler()
                .compile(ACTIONS_SORT)
                .expect("actions sort bytecode")
                .into_boxed_slice()
        })
    })
}

/// What to mount (main.luau --story / --module / --fixture / --model).
#[derive(Clone, Debug, PartialEq)]
pub enum SourceKind {
    Story,
    Module,
    Fixture,
    Model,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub kind: SourceKind,
    /// Absolute path (the CLI passes resolved paths)
    pub path: String,
}

/// The mounted project.
pub struct Project {
    /// The story-mounting half of main.luau (story/host.luau), run with the shared globals
    pub host: LuaTable,
    /// Studio hierarchy snapshot in use (diagnostics.studioOnly.hierarchy)
    pub hierarchy: Option<String>,
    /// Seconds from the start to the end of the project mount
    pub mount_time: f64,
    pub started: Instant,
    /// `--plugin`: the dock widgets the plugin stand-in created (exported after the story gui)
    pub plugin_widgets: Option<LuaTable>,
    /// The roots and mounts the project came from, for a failure's hint (crate::hints)
    pub sources: crate::hints::Sources,
    /// A loopback session of several clients (a `--client-profile` roster: roster.rs); None in every other run
    pub roster: Option<super::roster::Session>,
}

/// Where the project comes from.
#[derive(Clone, Debug, Default)]
pub struct ProjectSpec {
    pub roots: Vec<String>,
    /// Studio exports (<Service>.rbxm) loaded into their services
    pub snapshots: Vec<String>,
    pub snapshot_dir: Option<String>,
    /// Explicit mounts after the roots (`--mount` / `--instance`, Rojo project files)
    pub mounts: Vec<project::Mount>,
    /// `--plugin`: a Studio `plugin` global (story/plugin.luau) whose dock widgets are rendered;
    /// the value seeds its settings (a JSON object, else empty)
    pub plugin: Option<Json>,
    /// Where and which manifest bundles mount instead of r-interface.json `modelAssets`' choice
    pub model_assets: project::ModelAssetsOverride,
}

fn lua_error(error: LuaError) -> String {
    error.to_string()
}

/// The projects a batch on unchanging files mounts (`engine-batch --frozen`: cli.rs `SharedCaches`), each as the
/// emulator's template of it ([`mount::DomTemplate`]), the one mounted last first. A job's mount takes the
/// project's listings, its JSON files, its meta files and the other small files that become instances from the
/// template: the first mount of a project takes each from the file system, and every later one, on any of the
/// runner's threads, opens none of them. Each job still makes its own instances from them, by the mount code and in
/// the order of a mount without a template.
///
/// None outside such a batch, and then no mount reads through a template: a render, a live session, a render
/// worker and a batch whose files may change between jobs read the project as it is when they mount it (the
/// emulator's own listings, which it stamps and watches). A template is the project as its first mount found it,
/// so it is only right while the files are promised not to change, and it goes when that promise ends.
/// Mount templates by name
type Templates = Vec<(String, std::sync::Arc<mount::DomTemplate>)>;
static TEMPLATES: std::sync::Mutex<Option<Templates>> = std::sync::Mutex::new(None);

/// No more templates than this are kept, the ones mounted last: each holds a copy of its project's listings
const TEMPLATES_KEPT: usize = 8;

/// Whether mounts share templates of their projects from now on ([`TEMPLATES`]): on while a batch takes its files
/// as unchanging, off (the templates dropped) when it ends.
pub(super) fn share_templates(on: bool) {
    let dropped = std::mem::replace(&mut *TEMPLATES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), on.then(Vec::new));
    drop(dropped);
}

/// The template of `core`'s project, made now if no mount asked for it yet; None while templates are not shared
fn shared_template(core: &mount::ProjectSpec) -> Option<std::sync::Arc<mount::DomTemplate>> {
    let mut templates = TEMPLATES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = templates.as_mut()?;
    // (every field of the spec: two jobs share a template only when they mount the same things the same way)
    let key = format!("{core:?}");
    let entry = match kept.iter().position(|(other, _)| *other == key) {
        Some(at) => kept.remove(at),
        None => {
            kept.truncate(TEMPLATES_KEPT - 1);
            super::alloc::long_lived(|| (key.clone(), mount::DomTemplate::new(core.clone())))
        }
    };
    let template = entry.1.clone();
    super::alloc::long_lived(|| kept.insert(0, entry));
    Some(template)
}

/// Runs `f`, a part of a mount, reading the project's files through `template` when the mount has one
fn through<T>(template: Option<&mount::DomTemplate>, f: impl FnOnce() -> T) -> T {
    match template {
        Some(template) => template.with(f),
        None => f(),
    }
}

/// Engine.Start plus the project mount of main.luau (the emulator's mount::begin_project /
/// Mounting::finish: snapshots, roots, data roots, stand-ins, JoinLocalPlayer, UseStudioHierarchy,
/// manifest bundles) with r-interface's part between the player joining and the Studio hierarchy: the story
/// host (story/host.luau), `--plugin` and r-interface.json clientGui. R_INTERFACE_ENGINE_TIMINGS=1 prints phase
/// timings; R_INTERFACE_ENGINE_DUMP=<file> writes every instance after the mount. In a batch on unchanging
/// files the project's files come from its template ([`TEMPLATES`]).
pub fn mount_project(lua: &Lua, engine: &Rc<Engine>, spec: &ProjectSpec, started: Instant) -> Result<Project, String> {
    let core = mount::ProjectSpec {
        roots: spec.roots.clone(),
        snapshots: spec.snapshots.clone(),
        snapshot_dir: spec.snapshot_dir.clone(),
        mounts: spec.mounts.clone(),
        model_assets: spec.model_assets.clone(),
        ..Default::default()
    };
    let template = shared_template(&core);
    let template = template.as_deref();
    let mounting = match template {
        Some(template) => template.begin(lua, engine, started)?,
        None => mount::begin_project(lua, engine, &core, started)?,
    };

    let host_env = engine.lua.borrow().shared.clone().ok_or("no shared globals")?;
    let host: LuaTable = lua
        .load(host_bytecode())
        .set_mode(mlua::chunk::ChunkMode::Binary)
        .set_name("=r-interface.host")
        .set_environment(host_env.clone())
        .call(())
        .map_err(lua_error)?;
    let plugin_widgets = match &spec.plugin {
        Some(settings) => Some(install_plugin(lua, engine, &host_env, settings).map_err(lua_error)?),
        None => None,
    };

    // The running client's own gui: r-interface.json clientGui may name a ModuleScript whose Mount() builds
    // what a play-testing client has in its PlayerGui. It runs once, when a story in edit mode first
    // reaches the PlayerGui (the emulator's lua/globals.rs missing_child), so stories that wait for
    // the HUD mount as while playing.
    if let Some(Json::String(module_path)) = through(template, || project::project_setting(&spec.roots, "clientGui")) {
        let mount: LuaFunction = host.get("ClientGuiMount").map_err(lua_error)?;
        let require: LuaFunction = engine.prelude().exports.get("Require").map_err(lua_error)?;
        let e = engine.clone();
        let warn = lua
            .create_function(move |_, message: String| {
                e.warn(message);
                Ok(())
            })
            .map_err(lua_error)?;
        let function = lua
            .create_function(move |_, ()| mount.call::<()>((module_path.clone(), require.clone(), warn.clone())))
            .map_err(lua_error)?;
        engine.state.borrow_mut().project.client_gui_mount = Some(function);
    }

    // The place's material generation (MaterialService.Use2022Materials, which scripts cannot read): the
    // root's r-interface.json `use2022Materials`. Without it the DataModel has none, as a place saved without it,
    // where Studio 0.747 draws the pre-2022 materials (ViewportFrames read it: export/viewport.rs).
    if let Some(Json::Bool(on)) = through(template, || project::project_setting(&spec.roots, "use2022Materials")) {
        let game = engine.world().game;
        if let (Ok(service), Some(name)) = (services::get_service(engine, game, "MaterialService"), engine.reflection.name_id("Use2022MaterialsXml")) {
            let mut state = engine.state.borrow_mut();
            super::instance::raw_set_silent(&mut state, &engine.reflection, service, name, Value::Bool(on));
        }
    }

    let core = match template {
        Some(template) => template.finish(mounting, engine)?,
        None => mounting.finish(engine, &core)?,
    };
    let sources = crate::hints::Sources::new(&spec.roots, &spec.mounts);
    Ok(Project { host, hierarchy: core.hierarchy, mount_time: core.mount_time, started: core.started, plugin_widgets, sources, roster: None })
}

/// `--plugin`: the `plugin` global (story/plugin.luau) in the shared environment. Its dock widgets are
/// DockWidgetPluginGuis in CoreGui (not creatable by scripts, so made here). Returns the widget list.
fn install_plugin(lua: &Lua, engine: &Rc<Engine>, shared: &LuaTable, settings: &Json) -> LuaResult<LuaTable> {
    let e = engine.clone();
    let new_widget = lua.create_function(move |lua, name: String| {
        let game = e.world().game;
        let core_gui = services::get_service(&e, game, "CoreGui").map_err(|_| LuaError::runtime("CoreGui"))?;
        let class = e.reflection.class_id("DockWidgetPluginGui").ok_or_else(|| LuaError::runtime("no DockWidgetPluginGui class"))?;
        let widget = {
            let mut state = e.state.borrow_mut();
            let widget = super::instance::create(&mut state, &e.reflection, class);
            super::instance::raw_set_silent(&mut state, &e.reflection, widget, K::Name as NameId, Value::String(Str::from(name)));
            widget
        };
        engine_lua::instance::set_parent(&e, widget, Some(core_gui)).map_err(|_| LuaError::runtime("widget parent"))?;
        instance_value(lua, &e, widget)
    })?;
    let settings = match settings {
        Json::Object(_) => lua.to_value(settings)?,
        _ => LuaValue::Table(lua.create_table()?),
    };
    let (plugin, widgets): (LuaTable, LuaTable) = lua
        .load(plugin_bytecode())
        .set_mode(mlua::chunk::ChunkMode::Binary)
        .set_name("=r-interface.plugin")
        .set_environment(shared.clone())
        .call((new_widget, settings))?;
    shared.raw_set("plugin", plugin)?;
    Ok(widgets)
}

/// `--plugin`: the dock widgets created so far become exported roots (after the story gui), with
/// the size of the viewport and Enabled unless the plugin turned them off.
pub fn add_plugin_widgets(project: &Project, story: &mut Story) {
    let Some(widgets) = &project.plugin_widgets else { return };
    for widget in widgets.sequence_values::<LuaValue>().flatten() {
        if let Some(id) = engine_lua::instance_id(&widget)
            && !story.roots.contains(&id)
        {
            story.roots.push(id);
        }
    }
}

/// A mount call that yielded: it may still finish while virtual time runs.
struct Pending {
    call: engine_lua::globals::Call,
    reported: bool,
}

/// The mounted story and its outcome so far.
pub struct Story {
    /// Exported roots: the story gui (RInterfaceStory), plus a model's own LayerCollectors
    pub roots: Vec<InstanceId>,
    /// `--all-layers`: the roots the run was given, from which [`Story::find_layers`] finds the screen's layers again (a
    /// ScreenGui that comes into the PlayerGui later, or is enabled later, draws as a client draws it)
    pub layers: Option<Vec<InstanceId>>,
    pub status: String,
    pub failure: Option<String>,
    pending: Vec<Pending>,
    /// main.luau's mount state: RequireYielded, and StoryControls / StoryControlSpecs (the UI
    /// Labs control sources and definitions, for live sessions)
    pub state: LuaTable,
    /// Seconds spent in the story require + mount
    pub story_time: f64,
    /// Engine.Order.Summary of the R_INTERFACE_ORDER replay
    pub order: Option<Json>,
    /// The story's file (a `--story` or `--module`), for a failure's hint
    pub source: Option<std::path::PathBuf>,
    /// Where a mount that still yields waits: the first frame of its traceback outside r-interface's own chunks
    pub waiting_at: Option<String>,
    /// What a yielding mount is waiting on (parsed from warnings or the suspended script line), for `hints::waiting_hint`
    pub wait_cause: Option<crate::hints::WaitCause>,
    /// Whether a yielding mount suspended at a wait call inside an inline loop (`while`/`for`/`repeat`)
    pub wait_in_loop: bool,
}

impl Story {
    /// A story with nothing mounted (sessions over scripted content, tests).
    pub fn empty(lua: &Lua) -> LuaResult<Story> {
        Ok(Story {
            roots: Vec::new(),
            layers: None,
            status: "ok".into(),
            failure: None,
            pending: Vec::new(),
            state: lua.create_table()?,
            story_time: 0.0,
            order: None,
            source: None,
            waiting_at: None,
            wait_cause: None,
            wait_in_loop: false,
        })
    }

    /// An `--all-layers` run's roots found again from the ones it was given ([`super::layers::screen_layers`]): the
    /// enabled ScreenGuis under the PlayerGui and CoreGui as they are now. Other runs keep theirs.
    pub fn find_layers(&mut self, engine: &Rc<Engine>) {
        if let Some(given) = &self.layers {
            self.roots = super::layers::screen_layers(engine, given);
        }
    }

    /// The UI Labs control sources (StoryControls) and definitions (StoryControlSpecs).
    pub fn controls(&self) -> (LuaValue, LuaValue) {
        (
            self.state.get("StoryControls").unwrap_or(LuaValue::Nil),
            self.state.get("StoryControlSpecs").unwrap_or(LuaValue::Nil),
        )
    }

    /// main.luau Report: a failed (not merely yielding) call is the scene's failure.
    fn report(&mut self, engine: &Rc<Engine>, call: engine_lua::globals::Call) -> LuaResult<()> {
        match call.outcome()? {
            CallOutcome::Finished(_) => {}
            CallOutcome::Failed(message, trace) => {
                self.status = "error".into();
                self.failure = Some(message.clone());
                engine.output("error", message, trace);
            }
            CallOutcome::Pending => self.pending.push(Pending { call, reported: false }),
        }
        Ok(())
    }

    /// SettlePendingMounts: mounts that finished or failed meanwhile, and a warning for ones that
    /// still yield. Updates the status (live sessions ask again every frame).
    pub fn settle(&mut self, lua: &Lua, engine: &Rc<Engine>) -> LuaResult<()> {
        let mut still = Vec::new();
        for mut entry in std::mem::take(&mut self.pending) {
            match entry.call.outcome()? {
                CallOutcome::Failed(message, trace) => {
                    self.status = "error".into();
                    self.failure.get_or_insert_with(|| message.clone());
                    engine.output("error", message, trace);
                }
                CallOutcome::Pending => {
                    if !entry.reported {
                        entry.reported = true;
                        let trace = engine_lua::traceback(lua, &entry.call.thread);
                        let source = self.source.clone();
                        let first_frame = trace
                            .as_deref()
                            .unwrap_or_default()
                            .lines()
                            .map(str::trim)
                            .find(|frame| !frame.is_empty() && !frame.starts_with("r-interface."));
                        self.waiting_at.get_or_insert_with(|| {
                            first_frame.map_or_else(|| "the story's require".to_string(), |frame| crate::hints::story_frame(frame, source.as_deref()))
                        });
                        if self.wait_cause.is_none()
                            && let Some((line, in_loop)) = first_frame.and_then(|frame| lookup_script_yield_context(engine, frame, source.as_deref()))
                        {
                            self.wait_cause = crate::hints::parse_wait_cause(&[], Some(&line));
                            self.wait_in_loop = in_loop;
                        }
                        engine.output("warn", "story mount is still yielding (waiting on something that never arrives offline)", trace);
                    }
                    still.push(entry);
                }
                CallOutcome::Finished(_) => {}
            }
        }
        if !still.is_empty() && self.status == "ok" {
            self.status = "yielded".into();
        } else if still.is_empty() && self.status == "yielded" {
            self.status = "ok".into();
        }
        self.pending = still;
        Ok(())
    }

    /// Renderer-side phases must not take the run down (main.luau Protected): a failure is the
    /// scene's failure, reported with its message.
    pub fn protected(&mut self, engine: &Rc<Engine>, phase: &str, result: LuaResult<()>) -> bool {
        match result {
            Ok(()) => true,
            Err(error) => {
                let message = format!("{phase}: {}", scheduler::error_message(&error));
                self.status = "error".into();
                self.failure.get_or_insert_with(|| message.clone());
                engine.output("error", message, None);
                false
            }
        }
    }
}

/// Reads the 1-based source line referenced by a Luau traceback frame (`<DataModelPath>:<line> ...`)
/// and checks whether that line is a wait call inside an enclosing loop block.
fn lookup_script_yield_context(engine: &Engine, frame: &str, story_source: Option<&Path>) -> Option<(String, bool)> {
    let location = frame.split(' ').next().unwrap_or(frame).trim();
    let (chunk, line_str) = location.rsplit_once(':')?;
    let line_no: usize = line_str.parse().ok()?;
    if line_no == 0 {
        return None;
    }
    let script_id = {
        let state = engine.state.borrow();
        let mut cur = engine.world().game;
        let mut rest = chunk;
        let mut found = true;
        while !rest.is_empty() {
            let mut best: Option<(InstanceId, &str)> = None;
            for &child in &state.dom.at(cur).children {
                let name = state.dom.at(child).name.to_string();
                if rest == name {
                    best = Some((child, ""));
                    break;
                } else if let Some(after) = rest.strip_prefix(name.as_str()).and_then(|s| s.strip_prefix('.'))
                    && best.is_none_or(|(_, prev)| after.len() < prev.len())
                {
                    best = Some((child, after));
                }
            }
            match best {
                Some((child, next)) => {
                    cur = child;
                    rest = next;
                }
                None => {
                    found = false;
                    break;
                }
            }
        }
        (found && cur != engine.world().game && state.dom.get(cur).is_some()).then_some(cur)
    };
    let bytes = if let Some(id) = script_id {
        engine_lua::modules::source_rc_opts(engine, id, false).map(|s| s.to_vec())
    } else {
        story_source.and_then(|p| std::fs::read(p).ok())
    }?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let line = text.lines().nth(line_no - 1)?.trim().to_string();
    let in_loop = line_is_loop_yield(text, line_no);
    Some((line, in_loop))
}

fn strip_luau_comment_and_strings(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_quote: Option<char> = None;
    while let Some(c) = chars.next() {
        if let Some(q) = in_quote {
            if c == '\\' {
                let _ = chars.next();
            } else if c == q {
                in_quote = None;
            }
            out.push(' ');
            continue;
        }
        if c == '-' && chars.peek() == Some(&'-') {
            break;
        }
        if c == '"' || c == '\'' {
            in_quote = Some(c);
            out.push(' ');
            continue;
        }
        out.push(c);
    }
    out
}

fn line_is_loop_yield(text: &str, line_no: usize) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    let Some(cur_raw) = lines.get(line_no.saturating_sub(1)) else {
        return false;
    };
    let cur = strip_luau_comment_and_strings(cur_raw);
    if cur.contains("InvokeServer") || cur.contains("WaitForChild") {
        return false;
    }
    let looks_like_loop_wait =
        cur.contains("task.wait") || cur.contains("wait(") || cur.contains(":Wait(");
    if !looks_like_loop_wait {
        return false;
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Block {
        Loop,
        Fn,
        Other,
    }
    let mut stack: Vec<Block> = Vec::new();
    for raw in lines.iter().take(line_no) {
        let code = strip_luau_comment_and_strings(raw);
        let tokens: Vec<&str> = code
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|t| !t.is_empty())
            .collect();
        for (i, &tok) in tokens.iter().enumerate() {
            match tok {
                "while" | "for" | "repeat" => stack.push(Block::Loop),
                "function" => stack.push(Block::Fn),
                "if" => {
                    let is_expr = tokens[i + 1..].contains(&"else") && !tokens[i + 1..].contains(&"end");
                    if !is_expr {
                        stack.push(Block::Other);
                    }
                }
                "do" => {
                    let after_loop_head = tokens[..i].iter().rev().any(|&t| t == "while" || t == "for");
                    if !after_loop_head {
                        stack.push(Block::Other);
                    }
                }
                "end" | "until" => {
                    stack.pop();
                }
                _ => {}
            }
        }
    }
    let fn_start = stack.iter().rposition(|&b| b == Block::Fn).map_or(0, |p| p + 1);
    stack[fn_start..].contains(&Block::Loop)
}

/// Where the story gui goes. Play mode: the local player's PlayerGui, where a client's own code puts its GUI (a client
/// gives a game script no CoreGui: r-engine's play runs answer nil for it; there the story's code finds its GUI under
/// the PlayerGui, as PlayerGui:GetGuiObjectsAtPosition and FindFirstAncestorOfClass("PlayerGui") do in a client).
/// Edit mode: CoreGui, where UI Labs mounts a story in Studio. Reached from here, not by the story host's script, the
/// way Roblox's core scripts reach CoreGui. A run without a PlayerGui (none made) falls back to CoreGui.
pub(crate) fn story_container(engine: &Rc<Engine>) -> Result<InstanceId, String> {
    if !engine.options.edit_mode() {
        let player_gui = engine.reflection.class_id("PlayerGui");
        let found = engine.world().local_player.zip(player_gui).and_then(|(player, class)| engine.state.borrow().dom.find_child_of_class(player, class));
        if let Some(found) = found {
            return Ok(found);
        }
    }
    services::get_service(engine, engine.world().game, "CoreGui").map_err(|_| "CoreGui".to_string())
}

/// MakeStoryGui: the ScreenGui (RInterfaceStory in [`story_container`]) and target frame a story mounts into.
fn make_story_gui(lua: &Lua, engine: &Rc<Engine>, project: &Project, margin: f64, target: (f64, f64)) -> Result<(LuaValue, LuaValue, InstanceId, InstanceId), String> {
    let make_gui: LuaFunction = project.host.get("MakeStoryGui").map_err(lua_error)?;
    let container = instance_value(lua, engine, story_container(engine)?).map_err(lua_error)?;
    let (gui, target_frame): (LuaValue, LuaValue) = make_gui.call((margin, target.0, target.1, container)).map_err(lua_error)?;
    let id = |value: &LuaValue| -> Result<InstanceId, String> {
        match value {
            LuaValue::UserData(ud) => engine_lua::raw::instance_of_ud(ud).ok_or_else(|| "MakeStoryGui: instance expected".to_string()),
            _ => Err("MakeStoryGui: instance expected".into()),
        }
    };
    let (gui_id, target_id) = (id(&gui)?, id(&target_frame)?);
    Ok((gui, target_frame, gui_id, target_id))
}

/// Fixtures: standalone modules (outside the project roots) returning function(target), mounted
/// as a ModuleScript under ReplicatedStorage.RInterfaceFixtures. Stories and modules outside the mounted
/// roots are mounted there too (their requires must not depend on where the file sits on disk).
fn mount_fixture(lua: &Lua, engine: &Rc<Engine>, fixture: &str) -> Result<(), String> {
    let source = std::fs::read(fixture).map_err(|e| format!("{fixture}: {e}"))?;
    // An existing folder (a second mount) is looked up without FindFirstChild, which would
    // materialize ReplicatedStorage's Studio-only children
    let game = engine.world().game;
    let existing = {
        let state = engine.state.borrow();
        state.dom.find_child(game, b"ReplicatedStorage").and_then(|storage| state.dom.find_child(storage, b"RInterfaceFixtures"))
    };
    let folder = match existing {
        Some(folder) => folder,
        None => {
            let new_folder: LuaFunction = lua
                .load(fixture_folder_bytecode())
                .set_mode(mlua::chunk::ChunkMode::Binary)
                .set_name("=r-interface.fixture")
                .set_environment(engine.lua.borrow().shared.clone().unwrap())
                .into_function()
                .map_err(lua_error)?;
            let folder: LuaValue = new_folder.call(()).map_err(lua_error)?;
            let LuaValue::UserData(folder) = folder else { return Err("fixture folder".into()) };
            engine_lua::raw::instance_of_ud(&folder).ok_or("fixture folder")?
        }
    };
    let name = PathBuf::from(fixture)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .map(|n| n.trim_end_matches(".luau").trim_end_matches(".lua").to_string())
        .unwrap_or_else(|| "Fixture".into());
    let hooks = engine.hooks.borrow();
    let mut state = engine.state.borrow_mut();
    let class = engine.reflection.class_id("ModuleScript").unwrap();
    let module = super::instance::create(&mut state, &engine.reflection, class);
    super::instance::raw_set_silent(&mut state, &engine.reflection, module, K::Name as NameId, Value::String(Str::from(name)));
    state.dom.at_mut(module).set_source(Some(Rc::from(source.as_slice())));
    super::instance::set_parent(&mut state, &engine.reflection, &hooks, module, Some(folder)).map_err(|e| e.message)?;
    state.dom.at_mut(module).set_source_path(Some(Rc::from(fixture)));
    Ok(())
}

/// `--load Service/Name=<file.rbxm>`: a saved model (a SerializationService blob, a Studio export) whose
/// top-level instances go, with their own names, into the Folder at that path (made, with any missing
/// Folders on the way, when absent) before the story mounts, for it to clone. A run's own option: a
/// standby VM loads nothing.
pub fn load_models(engine: &Rc<Engine>, specs: &[String]) -> Result<(), String> {
    let folder_class = engine.reflection.class_id("Folder").ok_or("no Folder class")?;
    for spec in specs {
        let (at, file) = spec.split_once('=').ok_or_else(|| format!("--load {spec}: expected Service/Name=<file.rbxm>"))?;
        let segments: Vec<&str> = at.split(['/', '\\']).map(str::trim).filter(|s| !s.is_empty()).collect();
        if segments.len() < 2 {
            return Err(format!("--load {spec}: expected Service/Name=<file.rbxm>"));
        }
        if !engine.reflection.class_by_name(segments[0]).is_some_and(|c| c.service) {
            return Err(format!("--load {spec}: {} is not a service", segments[0]));
        }
        let game = engine.world().game;
        let mut parent = services::get_service(engine, game, segments[0]).map_err(|_| format!("--load {spec}: {} is not a service", segments[0]))?;
        for segment in &segments[1..] {
            let existing = engine.state.borrow().dom.find_child(parent, segment.as_bytes());
            parent = match existing {
                Some(child) => child,
                None => {
                    let folder = super::instance::create_named(&mut engine.state.borrow_mut(), &engine.reflection, folder_class, segment);
                    engine_lua::instance::set_parent(engine, folder, Some(parent)).map_err(|_| format!("--load {spec}: cannot make {segment}"))?;
                    folder
                }
            };
        }
        let roots = project::load_model(engine, std::path::Path::new(file)).map_err(|e| format!("--load {spec}: {e}"))?;
        for root in roots {
            engine_lua::instance::set_parent(engine, root, Some(parent)).map_err(|_| format!("--load {spec}: cannot parent the model"))?;
        }
    }
    Ok(())
}

/// Mounts `source` into a fresh story gui (main.luau after the project mount). `controls` are
/// the decoded `--controls` ({"Path.To.Control": value}); `margin` / `target` size the story
/// target like --margin / --viewport.
pub fn mount(
    lua: &Lua,
    engine: &Rc<Engine>,
    project: &Project,
    source: Option<&Source>,
    margin: f64,
    target: (f64, f64),
    controls: Option<&Json>,
) -> Result<Story, String> {
    let story_start = Instant::now();
    let mut story = Story {
        roots: Vec::new(),
        layers: None,
        status: "ok".into(),
        failure: None,
        pending: Vec::new(),
        state: lua.create_table().map_err(lua_error)?,
        story_time: 0.0,
        order: None,
        source: source.filter(|source| matches!(source.kind, SourceKind::Story | SourceKind::Module)).map(|source| std::path::PathBuf::from(&source.path)),
        waiting_at: None,
        wait_cause: None,
        wait_in_loop: false,
    };
    if let Some(controls) = controls {
        let options = LuaSerializeOptions::new().serialize_none_to_null(false).serialize_unit_to_null(false).set_array_metatable(false);
        let decoded = lua.to_value_with(controls, options).map_err(lua_error)?;
        story.state.set("Controls", decoded).map_err(lua_error)?;
    }
    let Some(source) = source else {
        return Ok(story);
    };
    let module = if source.kind == SourceKind::Model {
        None
    } else if source.kind == SourceKind::Fixture {
        mount_fixture(lua, engine, &source.path)?;
        Some(project::find_module_by_path(engine, &source.path).ok_or_else(|| {
            format!("{} is not part of the mounted roots", source.path)
        })?)
    } else {
        let mut found = project::find_module_by_path(engine, &source.path);
        if found.is_none() && std::path::Path::new(&source.path).is_file() {
            mount_fixture(lua, engine, &source.path)?;
            found = project::find_module_by_path(engine, &source.path);
        }
        Some(found.ok_or_else(|| {
            format!("{} is not part of the mounted roots", source.path)
        })?)
    };
    // (the module must exist before the story gui is made, as in main.luau)
    let (_gui, target_frame, gui_id, target_id) = make_story_gui(lua, engine, project, margin, target)?;
    story.roots.push(gui_id);

    let e = engine.clone();
    let begin_mount = lua
        .create_function(move |_, ()| {
            e.state.borrow_mut().sched.begin_mount();
            randomseed(&e)
        })
        .map_err(lua_error)?;

    if source.kind == SourceKind::Model {
        // Scheduler.BeginMount, then the model's roots: LayerCollectors go beside the story gui (exported roots),
        // GuiObjects and Folders into the target
        begin_mount.call::<()>(()).map_err(lua_error)?;
        let roots = project::load_model(engine, std::path::Path::new(&source.path)).map_err(|e| format!("{}: {e}", source.path))?;
        let container = story_container(engine)?;
        let reflection = &engine.reflection;
        let layer_collector = reflection.class_id("LayerCollector");
        let gui_object = reflection.class_id("GuiObject");
        let folder = reflection.class_id("Folder");
        for root in roots {
            let class = engine.state.borrow().dom.at(root).class;
            let info = reflection.class(class);
            if layer_collector.is_some_and(|c| info.is_a(c)) {
                let _ = engine_lua::instance::set_parent(engine, root, Some(container));
                story.roots.push(root);
            } else if gui_object.is_some_and(|c| info.is_a(c)) || Some(class) == folder {
                let _ = engine_lua::instance::set_parent(engine, root, Some(target_id));
            }
        }
        story.story_time = story_start.elapsed().as_secs_f64();
        return Ok(story);
    }

    let module = module.expect("checked above");
    let is_module = source.kind != SourceKind::Story;
    let load_and_mount: LuaFunction = project.host.get("LoadAndMount").map_err(lua_error)?;
    let mount_story: LuaFunction = project.host.get("MountStory").map_err(lua_error)?;
    let require: LuaFunction = engine.prelude().exports.get("Require").map_err(lua_error)?;
    let module_value = instance_value(lua, engine, module).map_err(lua_error)?;
    // A Flipbook story finds its storybook from these (story/host.luau FindStorybook)
    story.state.set("Module", module_value.clone()).map_err(lua_error)?;
    story.state.set("Require", require.clone()).map_err(lua_error)?;
    story.state.set("FindStorybooks", storybook_finder(lua, engine, project).map_err(lua_error)?).map_err(lua_error)?;
    // A story module that yields while loading mounts when it finishes during the run, as UI Labs
    // mounts a story once require returns. Scheduler.BeginMount: math.random restarts from the run's
    // seed right before the mount (after the require: Studio keeps required modules loaded).
    let first = call(
        lua,
        engine,
        load_and_mount,
        LuaMultiValue::from_iter([
            LuaValue::Function(require),
            module_value,
            target_frame.clone(),
            LuaValue::Boolean(is_module),
            LuaValue::Function(begin_mount.clone()),
            LuaValue::Table(story.state.clone()),
        ]),
    )
    .map_err(lua_error)?;
    match first.outcome().map_err(lua_error)? {
        CallOutcome::Finished(results) => {
            begin_mount.call::<()>(()).map_err(lua_error)?;
            let loaded = results.into_iter().next().unwrap_or(LuaValue::Nil);
            let mounted = call(
                lua,
                engine,
                mount_story,
                LuaMultiValue::from_iter([loaded, target_frame, LuaValue::Boolean(is_module), LuaValue::Table(story.state.clone())]),
            )
            .map_err(lua_error)?;
            story.report(engine, mounted).map_err(lua_error)?;
        }
        CallOutcome::Failed(message, trace) => {
            story.status = "error".into();
            story.failure = Some(message.clone());
            engine.output("error", message, trace);
        }
        CallOutcome::Pending => {
            story.state.set("RequireYielded", true).map_err(lua_error)?;
            story.pending.push(Pending { call: first, reported: false });
        }
    }
    story.story_time = story_start.elapsed().as_secs_f64();
    Ok(story)
}

fn path_segments(path: &str) -> Vec<&str> {
    path.split(['/', '\\']).filter(|s| !s.is_empty()).collect()
}

fn segment_matches(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    #[cfg(windows)]
    {
        if a.is_ascii() && b.is_ascii() {
            return a.eq_ignore_ascii_case(b);
        }
        a.to_lowercase() == b.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Strips `dir_segments` from `orig_segments` component-by-component (safe for non-ASCII case
/// folding whose lowercase length can differ from the original character count) and returns the
/// remaining relative segments in their original disk case.
fn strip_dir_prefix<'a>(orig_segments: &[&'a str], dir_segments: &[String]) -> Option<Vec<&'a str>> {
    if orig_segments.len() <= dir_segments.len() {
        return None;
    }
    for (orig, dir) in orig_segments.iter().zip(dir_segments.iter()) {
        if !segment_matches(orig, dir) {
            return None;
        }
    }
    Some(orig_segments[dir_segments.len()..].to_vec())
}

/// Returns true if every directory along `root / parents[0] / ... / parents[k]` is a real
/// directory (not a symlink or Windows NTFS junction), matching `DirEntry::file_type().is_dir()`.
fn all_real_dirs(root: &Path, parents: &[&str], cache: &mut rustc_hash::FxHashMap<PathBuf, bool>) -> bool {
    let mut cur = root.to_path_buf();
    for seg in parents {
        cur.push(seg);
        let real_dir = *cache.entry(cur.clone()).or_insert_with(|| {
            std::fs::symlink_metadata(&cur).map(|meta| meta.file_type().is_dir()).unwrap_or(false)
        });
        if !real_dir {
            return false;
        }
    }
    true
}

/// The folders a storybook is looked for in: the run's roots and mounted folders, each with its path's segments
type StorybookDirs = Vec<(PathBuf, Vec<String>)>;

fn storybook_dirs(project: &Project) -> StorybookDirs {
    let mut dirs: StorybookDirs = Vec::with_capacity(project.sources.roots.len() + project.sources.mounts.len());
    for dir in &project.sources.roots {
        let segs = path_segments(&dir.to_string_lossy()).into_iter().map(str::to_string).collect();
        dirs.push((dir.clone(), segs));
    }
    for (_, path) in &project.sources.mounts {
        if path.is_dir() {
            let segs = path_segments(&path.to_string_lossy()).into_iter().map(str::to_string).collect();
            dirs.push((path.clone(), segs));
        }
    }
    dirs
}

/// The storybook ModuleScripts (`*.storybook.luau` / `.lua`) among the files of the run's roots and mounted folders,
/// by path; Wally's `_Index`, `node_modules` and dot folders are skipped. Walking the already-mounted DOM finds the
/// exact same ModuleScripts without walking the filesystem or loading any instance the project imports lazily, while
/// verifying parent directories of matched storybooks are not symlinks/junctions and sorting by exact on-disk segment
/// case.
fn storybook_ids(engine: &Engine, dirs: &StorybookDirs) -> Vec<InstanceId> {
    let candidates: Vec<(String, InstanceId)> = {
        let state = engine.state.borrow();
        let mut seen: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
        let mut found = Vec::new();
        let mut stack = vec![engine.world().game];
        while let Some(node) = stack.pop() {
            let instance = state.dom.at(node);
            if let Some(source) = instance.source_path()
                && (source.ends_with(".storybook.luau") || source.ends_with(".storybook.lua"))
            {
                let normalized = source.replace('\\', "/");
                #[cfg(windows)]
                let dedup_key = normalized.to_lowercase();
                #[cfg(not(windows))]
                let dedup_key = normalized.clone();
                if seen.insert(dedup_key) {
                    found.push((normalized, node));
                }
            }
            for &child in instance.children.iter().rev() {
                stack.push(child);
            }
        }
        found
    };
    let mut dir_cache: rustc_hash::FxHashMap<PathBuf, bool> = rustc_hash::FxHashMap::default();
    let mut ids: Vec<InstanceId> = Vec::new();
    for (dir_root, dir_segs) in dirs {
        if ids.len() >= 256 {
            break;
        }
        let mut in_dir: Vec<(Vec<&str>, InstanceId)> = Vec::new();
        for (orig, id) in &candidates {
            let orig_segs = path_segments(orig);
            let Some(segments) = strip_dir_prefix(&orig_segs, dir_segs) else { continue };
            let Some((_, parents)) = segments.split_last() else { continue };
            if parents.len() > 16 {
                continue;
            }
            if parents.iter().any(|&seg| seg.starts_with('.') || seg == "_Index" || seg == "node_modules") {
                continue;
            }
            if !all_real_dirs(dir_root, parents, &mut dir_cache) {
                continue;
            }
            in_dir.push((segments, *id));
        }
        // Match `find_storybooks` DFS sorted by exact on-disk `file_name()` case.
        in_dir.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, id) in in_dir {
            if ids.len() >= 256 {
                break;
            }
            ids.push(id);
        }
    }
    ids
}

/// [`storybook_ids`] as a Luau function, called when a Flipbook story asks (story/host.luau FindStorybook)
fn storybook_finder(lua: &Lua, engine: &Rc<Engine>, project: &Project) -> LuaResult<LuaFunction> {
    let dirs = storybook_dirs(project);
    let e = engine.clone();
    lua.create_function(move |lua, ()| {
        let ids = storybook_ids(&e, &dirs);
        let mut modules = Vec::with_capacity(ids.len());
        for id in ids {
            modules.push(instance_value(lua, &e, id)?);
        }
        lua.create_sequence_from(modules)
    })
}

/// A storybook of the project ([`storybook_index`])
#[derive(Clone, Debug, PartialEq)]
pub struct FoundStorybook {
    /// Its file (its ModuleScript's source)
    pub file: PathBuf,
    /// Its `name`, when it gives one
    pub name: Option<String>,
    /// Why it holds no story: it failed to load, did not finish loading, or returned something other than a table
    pub problem: Option<String>,
}

/// The project's storybooks and the one that holds each story ([`storybook_index`])
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StorybookIndex {
    /// In the order a story's mount tries them
    pub storybooks: Vec<FoundStorybook>,
    /// For each story asked about, its storybook's index in `storybooks`
    pub owners: Vec<Option<usize>>,
}

/// What a failed `require` raised, as a person needs to read it: Roblox raises a generic wrapper to require's caller and
/// logs the module's own error (hints::failure_cause), so the first error logged since output entry `logged` that is not
/// the wrapper stands in for it.
fn require_cause(engine: &Engine, logged: usize, message: String) -> String {
    if !crate::hints::is_require_wrapper(&message) {
        return message;
    }
    let state = engine.state.borrow();
    let cause = state.output.entries.iter().skip(logged).filter(|entry| entry.kind == "error").find(|entry| !crate::hints::is_require_wrapper(&entry.message));
    cause.map_or(message, |entry| entry.message.clone())
}

/// Every storybook of the mounted project's roots and mounts, and the one that holds each story file, as the story's
/// mount finds it (story/host.luau FindStorybook: the first storybook, in [`storybook_ids`]' order, whose storyRoots
/// hold the story's module; the rule is host.luau StorybookHolds). Each storybook is required once, as a mount
/// requires it. A story outside the mounted roots has none. For the desktop storybook's story list (catalog.rs), in a
/// VM of its own.
pub fn storybook_index(lua: &Lua, engine: &Rc<Engine>, project: &Project, stories: &[PathBuf]) -> Result<StorybookIndex, String> {
    let require: LuaFunction = engine.prelude().exports.get("Require").map_err(lua_error)?;
    let holds: LuaFunction = project.host.get("StorybookHolds").map_err(lua_error)?;
    let mut storybooks = Vec::new();
    // (the storybooks that loaded as tables, with their index in `storybooks`)
    let mut loaded: Vec<(usize, LuaTable)> = Vec::new();
    for id in storybook_ids(engine, &storybook_dirs(project)) {
        let file = engine.state.borrow().dom.at(id).source_path().map(|source| PathBuf::from(&**source)).unwrap_or_default();
        let module = instance_value(lua, engine, id).map_err(lua_error)?;
        let logged = engine.state.borrow().output.entries.len();
        let outcome = call(lua, engine, require.clone(), LuaMultiValue::from_iter([module])).and_then(|call| call.outcome()).map_err(lua_error)?;
        let (name, problem) = match outcome {
            CallOutcome::Finished(values) => match values.into_iter().next() {
                Some(LuaValue::Table(table)) => {
                    let name = match table.get::<LuaValue>("name") {
                        Ok(LuaValue::String(name)) => Some(name.to_string_lossy()),
                        _ => None,
                    };
                    loaded.push((storybooks.len(), table));
                    (name, None)
                }
                Some(other) => (None, Some(format!("it returns a {}, not a table", other.type_name()))),
                None => (None, Some("it returns nothing".to_string())),
            },
            CallOutcome::Failed(message, _) => (None, Some(require_cause(engine, logged, message))),
            CallOutcome::Pending => (None, Some("it did not finish loading: it waits on something".to_string())),
        };
        storybooks.push(FoundStorybook { file, name, problem });
    }
    if loaded.is_empty() {
        return Ok(StorybookIndex { owners: vec![None; stories.len()], storybooks });
    }
    // The story modules by path, in one walk (the first in depth-first child order, as project::find_module_by_path)
    let key = |path: &str| path.replace('\\', "/").to_lowercase();
    let mut wanted: rustc_hash::FxHashMap<String, Option<InstanceId>> = stories.iter().map(|story| (key(&story.to_string_lossy()), None)).collect();
    {
        let state = engine.state.borrow();
        let mut stack = vec![engine.world().game];
        while let Some(node) = stack.pop() {
            let instance = state.dom.at(node);
            if let Some(source) = instance.source_path()
                && let Some(slot) = wanted.get_mut(&key(source))
                && slot.is_none()
            {
                *slot = Some(node);
            }
            for &child in instance.children.iter().rev() {
                stack.push(child);
            }
        }
    }
    let mut owners = Vec::with_capacity(stories.len());
    for story in stories {
        let Some(id) = wanted.get(&key(&story.to_string_lossy())).copied().flatten() else {
            owners.push(None);
            continue;
        };
        let module = instance_value(lua, engine, id).map_err(lua_error)?;
        // (a storybook whose roots can't be read holds nothing)
        let owner = loaded.iter().find(|(_, storybook)| holds.call::<bool>((storybook.clone(), module.clone())).unwrap_or(false));
        owners.push(owner.map(|(index, _)| *index));
    }
    Ok(StorybookIndex { storybooks, owners })
}

/// An input event handler (runtime/input Dispatch): the input port installs one; without it
/// events are ignored, as the Luau session does without runtime/input.
pub type Dispatch<'a> = &'a mut dyn FnMut(&Lua, &Rc<Engine>, &Json) -> LuaResult<()>;

/// runtime/input Dispatch as a timeline's dispatch callback (engine::input, phase 5).
pub fn input_dispatch(lua: &Lua, engine: &Rc<Engine>, event: &Json) -> LuaResult<()> {
    match super::input::get(engine) {
        Some(input) => input.dispatch(lua, engine, event),
        None => Ok(()),
    }
}

/// The action list of `--actions` (inline JSON or a file), checked against the schema
/// (input/actions.rs); the error names the offending action. The engine CLI calls it before
/// anything runs, so a bad list is a usage error rather than a failed render.
pub fn read_actions(spec: &str) -> Result<Vec<Json>, String> {
    let text = if spec.trim_start().starts_with('[') {
        spec.to_string()
    } else {
        std::fs::read_to_string(spec).map_err(|e| format!("--actions {spec}: {e}"))?
    };
    let actions: Json = super::lune_json::decode(&text).map_err(|e| format!("--actions: not valid JSON: {e}"))?;
    super::input::actions::validate(&actions)?;
    let Json::Array(items) = actions else { unreachable!("validated") };
    Ok(items)
}

/// Session.LoadActions: a JSON list of {"t": seconds, ...event} (inline JSON or a file), in time
/// order. The sort runs in Luau (table.sort with main.luau's comparator: equal times keep the
/// order Luau's sort leaves them in). Click / drag actions and wheels at a node get their list
/// index (`_index`) for their error messages.
pub fn load_actions(lua: &Lua, spec: &str) -> Result<Vec<Json>, String> {
    let mut items = read_actions(spec)?;
    for (index, action) in items.iter_mut().enumerate() {
        if super::input::actions::is_compound(action) {
            action["_index"] = Json::from(index);
        }
    }
    // Sort indices in Luau by each action's t
    let keys = lua.create_table().map_err(lua_error)?;
    for (index, action) in items.iter().enumerate() {
        let entry = lua.create_table().map_err(lua_error)?;
        entry.set("i", index + 1).map_err(lua_error)?;
        if let Some(t) = action.get("t").and_then(Json::as_f64) {
            entry.set("t", t).map_err(lua_error)?;
        }
        keys.raw_push(entry).map_err(lua_error)?;
    }
    let sort: LuaFunction = lua
        .load(actions_sort_bytecode())
        .set_mode(mlua::chunk::ChunkMode::Binary)
        .set_name("=r-interface.actions")
        .into_function()
        .map_err(lua_error)?;
    let sorted: LuaTable = sort.call(keys).map_err(lua_error)?;
    let mut result = Vec::with_capacity(items.len());
    for entry in sorted.sequence_values::<LuaTable>() {
        let index: usize = entry.and_then(|e| e.get("i")).map_err(lua_error)?;
        result.push(items[index - 1].clone());
    }
    Ok(result)
}

/// Session.RunTimeline: runs virtual time to `until`, dispatching each action when the clock
/// reaches its time. A click / drag / wheel at a node (input/actions.rs) is located against the
/// layout of that moment and becomes timed move / down / up / wheel events, dispatched as the
/// clock reaches them (before a later action of the same time); one whose node is not found is
/// skipped, and the run fails at the end with every such error.
pub fn run_timeline(lua: &Lua, engine: &Rc<Engine>, actions: &[Json], until: f64, dispatch: Dispatch) -> LuaResult<()> {
    let mut timeline = Timeline::new(actions.to_vec());
    timeline.advance(lua, engine, until, true, dispatch, &mut |lua, engine, at| scheduler::run_until(lua, engine, at))?;
    timeline.finish()
}

/// Moves virtual time to (at least) a moment: [`scheduler::run_until`], or a sequence's own cadence
pub type StepTo<'a> = &'a mut dyn FnMut(&Lua, &Rc<Engine>, f64) -> LuaResult<()>;

/// An `--actions` timeline that stops at a moment and goes on from there later: [`run_timeline`] runs it
/// to the capture in one call, a sequence (cli.rs run_sequence) to each frame it captures
pub struct Timeline {
    /// In time order (load_actions)
    actions: Vec<Json>,
    next: usize,
    /// Expanded events not dispatched yet, in time order (equal times in insertion order)
    queue: std::collections::VecDeque<(f64, Json)>,
    failures: Vec<String>,
    /// An action or event ran at the end rather than at its own later time ([`Timeline::clamped`])
    clamped: bool,
}

impl Timeline {
    pub fn new(actions: Vec<Json>) -> Timeline {
        Timeline { actions, next: 0, queue: Default::default(), failures: Vec::new(), clamped: false }
    }

    /// Whether the last advance ran an action or event at its `until` instead of at its own later
    /// time (a timeline whose actions end after the capture): a run that goes on from there would
    /// have run it later (cli.rs Kept)
    pub fn clamped(&self) -> bool {
        self.clamped
    }

    fn drain(&mut self, lua: &Lua, engine: &Rc<Engine>, to: f64, until: f64, dispatch: Dispatch, step_to: StepTo) -> LuaResult<()> {
        while self.queue.front().is_some_and(|(time, _)| *time <= to) {
            let (time, event) = self.queue.pop_front().unwrap();
            self.clamped |= time > until + 1e-9;
            let at = time.min(until);
            if at > engine.state.borrow().sched.now {
                step_to(lua, engine, at)?;
            }
            dispatch(lua, engine, &event)?;
        }
        Ok(())
    }

    /// Dispatches what is due by `until` (each action and expanded event when the clock reaches it,
    /// `step_to` moving the clock there), then moves the clock to `until`. With `last` the timeline
    /// ends there: later actions and events happen at `until`, as a capture's own run clamps them.
    pub fn advance(&mut self, lua: &Lua, engine: &Rc<Engine>, until: f64, last: bool, dispatch: Dispatch, step_to: StepTo) -> LuaResult<()> {
        while let Some(action) = self.actions.get(self.next) {
            let time = action.get("t").and_then(Json::as_f64).unwrap_or(0.0);
            if !last && time > until {
                break;
            }
            let action = action.clone();
            self.next += 1;
            self.clamped |= time > until + 1e-9;
            let at = time.min(until);
            self.drain(lua, engine, at, until, &mut *dispatch, &mut *step_to)?;
            if at > engine.state.borrow().sched.now {
                step_to(lua, engine, at)?;
            }
            if !super::input::actions::is_compound(&action) {
                dispatch(lua, engine, &action)?;
                continue;
            }
            let now = engine.state.borrow().sched.now;
            match super::input::actions::expand(engine, &action, now) {
                Ok(events) => {
                    for (time, event) in events {
                        let position = self.queue.iter().position(|(queued, _)| *queued > time).unwrap_or(self.queue.len());
                        self.queue.insert(position, (time, event));
                    }
                    self.drain(lua, engine, now, until, &mut *dispatch, &mut *step_to)?;
                }
                Err(error) => {
                    let index = action.get("_index").and_then(Json::as_u64).map(|i| format!("[{i}]")).unwrap_or_default();
                    let kind = action.get("type").and_then(Json::as_str).unwrap_or("");
                    self.failures.push(format!("--actions{index} ({kind} at t={at}): {error}"));
                }
            }
        }
        self.drain(lua, engine, if last { f64::INFINITY } else { until }, until, &mut *dispatch, &mut *step_to)?;
        step_to(lua, engine, until)
    }

    /// The actions that failed (a node no click found), as one error
    pub fn finish(self) -> LuaResult<()> {
        if self.failures.is_empty() {
            Ok(())
        } else {
            Err(LuaError::runtime(self.failures.join("; ")))
        }
    }
}

/// r-interface compare: Studio's sibling order for lists built in an address-dependent order
/// (R_INTERFACE_ORDER, services/order.rs), applied to the story target after the run.
pub fn apply_order(lua: &Lua, engine: &Rc<Engine>, story: &mut Story) {
    let Some(file) = super::env::var("R_INTERFACE_ORDER") else { return };
    if file.is_empty() {
        return;
    }
    let Some(&gui) = story.roots.first() else { return };
    let target = engine.state.borrow().dom.find_child(gui, b"StoryTarget");
    let Some(target) = target else { return };
    match super::order::apply(lua, engine, target, &file) {
        Ok(summary) => story.order = Some(summary),
        Err(error) => {
            story.protected(engine, "order", Err(error));
        }
    }
}

/// The scene's `diagnostics` (main.luau SceneOptions): output, unemulated members, Studio-only
/// use, the order replay and timings (seconds: project load, story require + mount, frame loop
/// + layout, total).
pub fn diagnostics(engine: &Rc<Engine>, project: &Project, story: &Story, run_time: f64) -> Json {
    diagnostics_fields(
        engine,
        project.hierarchy.as_deref(),
        project.mount_time,
        story.story_time,
        project.started,
        run_time,
        story.order.as_ref(),
        &story.status,
        story.failure.as_deref(),
        story.wait_cause.as_ref(),
        story.source.as_deref(),
        &project.sources,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn diagnostics_fields(
    engine: &Rc<Engine>,
    hierarchy: Option<&str>,
    mount_time: f64,
    story_time: f64,
    started: Instant,
    run_time: f64,
    order: Option<&Json>,
    status: &str,
    failure: Option<&str>,
    wait_cause: Option<&crate::hints::WaitCause>,
    source: Option<&Path>,
    sources: &crate::hints::Sources,
) -> Json {
    let style_links = style_link_problems(engine);
    let state = engine.state.borrow();
    let output: Vec<Json> = state
        .output
        .entries
        .iter()
        .map(|entry| {
            let mut map = Map::new();
            map.insert("kind".into(), json!(entry.kind));
            map.insert("message".into(), json!(entry.message));
            map.insert("time".into(), export::number(entry.time));
            if let Some(trace) = &entry.trace {
                map.insert("trace".into(), json!(trace));
            }
            Json::Object(map)
        })
        .collect();
    let mut missing = state.output.missing.clone();
    missing.sort_by(|a, b| b.1.cmp(&a.1));
    let unemulated: Vec<Json> = missing.iter().map(|(member, count)| json!({ "member": member, "count": count })).collect();
    let project_state = &state.project;
    let mut studio = Map::new();
    if let Some(hierarchy) = hierarchy {
        studio.insert("hierarchy".into(), json!(hierarchy));
    }
    studio.insert("count".into(), json!(project_state.studio_only_count));
    studio.insert("used".into(), json!(project_state.studio_only_used));
    studio.insert("gui".into(), json!(project_state.studio_only_gui));
    // Fonts.Diagnostics / Fonts.MissingAssets (the app downloads the missing font assets), and the families whose
    // text is not drawn because no face of them nor the fallback could be read
    let (fonts, missing_fonts, unavailable): (Vec<Json>, Vec<Json>, Vec<Json>) = match engine.text().borrow().as_ref() {
        Some(text) => (
            text.fonts.diagnostics.iter().map(|(key, message)| json!({ "key": key, "message": message })).collect(),
            text.fonts.missing_assets.iter().map(|id| json!(id)).collect(),
            text.fonts.unavailable.iter().map(|family| json!(family)).collect(),
        ),
        None => (Vec::new(), Vec::new(), Vec::new()),
    };
    let mut timings = Map::new();
    timings.insert("mount".into(), json!(mount_time));
    timings.insert("story".into(), json!(story_time));
    timings.insert("run".into(), json!(run_time));
    timings.insert("total".into(), json!(started.elapsed().as_secs_f64()));
    let mut result = Map::new();
    result.insert("output".into(), Json::Array(output));
    result.insert("unemulated".into(), Json::Array(unemulated));
    result.insert("fonts".into(), Json::Array(fonts));
    result.insert("missingFontAssets".into(), Json::Array(missing_fonts));
    result.insert("studioOnly".into(), Json::Object(studio));
    result.insert("timings".into(), Json::Object(timings));
    // (only when there are any: a machine with Studio's fonts writes the scene it always did)
    if !unavailable.is_empty() {
        result.insert("unavailableFonts".into(), Json::Array(unavailable));
    }
    if let Some(order) = order {
        result.insert("order".into(), order.clone());
    }
    // A failure that reads an instance nothing mounted (a Packages folder), or a mount that still waits: the cause r-interface
    // finds in the project files on disk (crate::hints)
    let errors = state.output.entries.iter().filter(|entry| entry.kind == "error").map(|entry| entry.message.as_str());
    let warnings: Vec<&str> = state
        .output
        .entries
        .iter()
        .filter(|entry| entry.kind == "warn")
        .map(|entry| entry.message.as_str())
        .collect();
    let wait_cause = crate::hints::parse_wait_cause(&warnings, None).or_else(|| wait_cause.cloned());
    let hint = failure
        .into_iter()
        .chain(errors)
        .find_map(|message| crate::hints::missing_child_hint(message, sources, source))
        .or_else(|| (status == "yielded").then(|| crate::hints::waiting_hint(sources, source, wait_cause.as_ref())).flatten());
    if let Some(hint) = hint {
        result.insert("hint".into(), Json::String(hint));
    }
    // (only when there are any, as unavailableFonts)
    if !style_links.is_empty() {
        result.insert("styleLinks".into(), json!(style_links));
    }
    Json::Object(result)
}

/// The StyleLinks under the services styles reach (the Workspace, StarterGui, Lighting, Players and CoreGui) that style
/// nothing, a line each naming the link: one with no StyleSheet, or whose StyleSheet is not in the DataModel (a client and
/// Studio style nothing through either: r-engine `styles`). What it would style then draws unstyled, which a story whose project
/// does not mount its sheet shows as bare frames at their own sizes. Nothing is walked while no StyleLink exists.
pub fn style_link_problems(engine: &Rc<Engine>) -> Vec<String> {
    let reflection = &engine.reflection;
    let (Some(link), Some(sheet)) = (reflection.class_id("StyleLink"), reflection.name_id("StyleSheet")) else { return Vec::new() };
    if engine.state.borrow().dom.tracked_count(link) == 0 {
        return Vec::new();
    }
    let links = engine.state.borrow_mut().dom.instances_of_class(link);
    let state = engine.state.borrow();
    let game = engine.world().game;
    let places: Vec<_> = ["Workspace", "StarterGui", "Lighting", "Players", "CoreGui"].iter().filter_map(|name| reflection.class_id(name)).collect();
    // (the child of the DataModel that `id` is under, when it is in the DataModel)
    let service_of = |id: InstanceId| {
        let mut below = id;
        let mut at = state.dom.get(id).and_then(|instance| instance.parent);
        while let Some(here) = at {
            if here == game {
                return Some(below);
            }
            below = here;
            at = state.dom.get(here).and_then(|instance| instance.parent);
        }
        None
    };
    let mut lines = Vec::new();
    for id in links {
        if !service_of(id).is_some_and(|service| places.contains(&state.dom.at(service).class)) {
            continue;
        }
        let path = || state.dom.full_name(reflection, id);
        match state.dom.raw_get(id, sheet) {
            Some(Value::Instance(target)) if state.dom.get(*target).is_some() => {
                if service_of(*target).is_none() {
                    let sheet = state.dom.full_name(reflection, *target);
                    lines.push(format!("StyleLink {} links StyleSheet {sheet}, which is not in the DataModel, so it styles nothing", path()));
                }
            }
            _ => lines.push(format!("StyleLink {} has no StyleSheet, so it styles nothing", path())),
        }
    }
    lines
}

/// Layout.UpdateAll: the geometry records the export reads (kept in `engine.layout`; the returned
/// marker only sequences the calls). The one place the CLI and live sessions lay out.
pub fn layout(engine: &Rc<Engine>, roots: &[InstanceId]) -> export::Records {
    let _ = roots;
    super::layout::update_all(engine);
    export::Records::default()
}

/// Layout + one-shot export of `roots` (Layout.UpdateAll + Scene.Build): the scene JSON plus the
/// `extra` top-level fields.
pub fn build_scene(engine: &Rc<Engine>, roots: &[InstanceId], extra: Map<String, Json>) -> Json {
    let records = layout(engine, roots);
    export::build(engine, roots, &records, extra)
}

#[cfg(test)]
mod storybook_finder_tests {
    use super::*;

    #[test]
    fn strip_dir_prefix_handles_non_ascii_case_folding() {
        // Turkish capital dotted I (`İ`, U+0130, 1 char) lowercases to `i\u{0307}` (2 chars).
        // Component-based matching must never slice mid-character or lose original disk case.
        let dir = path_segments("C:/Projects/İstanbul/Stories")
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let exact = path_segments("C:/Projects/İstanbul/Stories/Alpha/Main.storybook.luau");
        assert_eq!(strip_dir_prefix(&exact, &dir), Some(vec!["Alpha", "Main.storybook.luau"]));
        #[cfg(windows)]
        {
            let folded = path_segments("c:/projects/i\u{0307}stanbul/stories/Beta/Sub.storybook.luau");
            assert_eq!(strip_dir_prefix(&folded, &dir), Some(vec!["Beta", "Sub.storybook.luau"]));
        }
        let outside = path_segments("C:/Projects/Other/Main.storybook.luau");
        assert_eq!(strip_dir_prefix(&outside, &dir), None);
    }

    #[test]
    fn storybook_finder_matches_disk_case_order_and_skips_links_and_ignored_dirs() {
        let dir = crate::test_dirs::unique("r-interface-storybook-finder");
        let root = dir.join("root");
        let rs = root.join("ReplicatedStorage");
        std::fs::create_dir_all(rs.join("B")).unwrap();
        std::fs::create_dir_all(rs.join("a")).unwrap();
        std::fs::create_dir_all(rs.join(".hidden")).unwrap();
        std::fs::create_dir_all(rs.join("_Index")).unwrap();
        std::fs::create_dir_all(rs.join("node_modules")).unwrap();
        std::fs::write(rs.join("B.storybook.luau"), "return { name = 'BFile' }").unwrap();
        std::fs::write(rs.join("B/x.storybook.luau"), "return { name = 'BDir' }").unwrap();
        std::fs::write(rs.join("A.storybook.luau"), "return { name = 'AFile' }").unwrap();
        std::fs::write(rs.join("a/y.storybook.luau"), "return { name = 'aDir' }").unwrap();
        std::fs::write(rs.join(".hidden/h.storybook.luau"), "return {}").unwrap();
        std::fs::write(rs.join("_Index/i.storybook.luau"), "return {}").unwrap();
        std::fs::write(rs.join("node_modules/n.storybook.luau"), "return {}").unwrap();

        // Also create a real symlink/junction directory pointing outside `root` containing a storybook
        // and verify `all_real_dirs` rejects descending through it (matching `DirEntry::file_type().is_dir()`).
        let target = dir.join("linked-target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("Linked.storybook.luau"), "return {}").unwrap();
        let link_dir = rs.join("Linked");
        #[cfg(windows)]
        let linked_ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &link_dir.to_string_lossy(), &target.to_string_lossy()])
            .output()
            .is_ok_and(|out| out.status.success());
        #[cfg(unix)]
        let linked_ok = std::os::unix::fs::symlink(&target, &link_dir).is_ok();

        let spec = ProjectSpec {
            roots: vec![root.to_string_lossy().replace('\\', "/")],
            ..ProjectSpec::default()
        };
        let engine = super::super::new_engine(super::super::Options::default()).unwrap();
        let lua = Lua::new();
        let project = mount_project(&lua, &engine, &spec, Instant::now()).unwrap();
        let finder = storybook_finder(&lua, &engine, &project).unwrap();
        let list: LuaTable = finder.call(()).unwrap();
        let mut names = Vec::new();
        for item in list.sequence_values::<LuaValue>() {
            let id = engine_lua::instance_id(&item.unwrap()).unwrap();
            names.push(engine.state.borrow().dom.full_name(&engine.reflection, id));
        }
        // Disk-case DFS order: "A.storybook.luau" < "B" (dir containing x) < "B.storybook.luau" < "a" (dir containing y).
        assert_eq!(
            names,
            vec![
                "ReplicatedStorage.A.storybook",
                "ReplicatedStorage.B.x.storybook",
                "ReplicatedStorage.B.storybook",
                "ReplicatedStorage.a.y.storybook",
            ]
        );
        if linked_ok {
            let mut cache = rustc_hash::FxHashMap::default();
            assert!(!all_real_dirs(&root, &["ReplicatedStorage", "Linked"], &mut cache), "junction/symlink dir must be skipped");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod template_tests {
    use super::*;

    /// A mount of `spec` in an engine of its own: every instance (serial, class, full name) in slot order, then the text
    /// the mounted `ReplicatedStorage/Notes.txt` held
    fn mounted(spec: &ProjectSpec) -> Vec<String> {
        let engine = super::super::new_engine(super::super::Options::default()).unwrap();
        let lua = Lua::new();
        let project = mount_project(&lua, &engine, spec, Instant::now()).unwrap();
        let mut lines = Vec::new();
        {
            let state = engine.state.borrow();
            for index in 0..state.dom.slot_count() {
                if let Some(id) = state.dom.id_at_slot(index as u32) {
                    let instance = state.dom.at(id);
                    lines.push(format!("{} {} {}", instance.serial, engine.reflection.class(instance.class).name, state.dom.full_name(&engine.reflection, id)));
                }
            }
        }
        let shared = engine.lua.borrow().shared.clone().unwrap();
        let notes: String = lua.load("return game:GetService('ReplicatedStorage').Notes.Value").set_environment(shared).eval().unwrap();
        lines.push(format!("notes: {notes}"));
        drop(project);
        drop(lua);
        engine.teardown();
        lines
    }

    /// Mounts share a template of their project only in a batch on unchanging files (cli.rs `SharedCaches`): there the
    /// first mount lists and reads the project and every later one, on any thread, makes the same DataModel without
    /// asking the file system, also once a file has changed (what `--frozen` promises does not happen). Any other
    /// mount, before such a batch and after it, reads the project as it is then: a file added or edited since the last
    /// mount is in the next one. In a process of its own: the batch's flags are the process's.
    #[test]
    fn only_a_batch_on_unchanging_files_mounts_from_a_template() {
        let Some(dir) = std::env::var_os("R_INTERFACE_TEST_TEMPLATE_DIR").map(PathBuf::from) else {
            let dir = crate::test_dirs::unique("r-interface-template-test");
            let shared = dir.join("root/ReplicatedStorage");
            std::fs::create_dir_all(shared.join("Deep")).unwrap();
            std::fs::write(shared.join("A.luau"), "return 1").unwrap();
            std::fs::write(shared.join("A.meta.json"), r#"{"ignoreUnknownInstances": true}"#).unwrap();
            std::fs::write(shared.join("Deep/Inner.luau"), "return 2").unwrap();
            std::fs::write(shared.join("Notes.txt"), "first").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["engine::story::template_tests::only_a_batch_on_unchanging_files_mounts_from_a_template", "--exact", "--nocapture", "--test-threads=1"])
                .env("R_INTERFACE_TEST_TEMPLATE_DIR", &dir)
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(output.status.success(), "the child failed:\n{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        };
        let root = dir.join("root");
        let shared = root.join("ReplicatedStorage");
        let spec = ProjectSpec { roots: vec![root.to_string_lossy().replace('\\', "/")], ..ProjectSpec::default() };
        let core = mount::ProjectSpec { roots: spec.roots.clone(), ..Default::default() };
        let has = |lines: &[String], name: &str| lines.iter().any(|line| line.ends_with(name));

        // No batch: no template, and each mount is of the files as they are
        assert!(shared_template(&core).is_none());
        let first = mounted(&spec);
        assert!(has(&first, "ReplicatedStorage.Deep.Inner") && has(&first, "notes: first") && !has(&first, "ReplicatedStorage.B"), "{first:#?}");
        std::fs::write(shared.join("B.luau"), "return 3").unwrap();
        std::fs::write(shared.join("Notes.txt"), "second").unwrap();
        let second = mounted(&spec);
        assert!(has(&second, "ReplicatedStorage.B") && has(&second, "notes: second"), "{second:#?}");
        assert!(shared_template(&core).is_none());

        // A batch on unchanging files: one template for the project, whose first mount takes the files
        let caches = super::super::cli::SharedCaches::keep(true);
        let template = shared_template(&core).expect("a frozen batch shares templates");
        assert_eq!((template.taken(), template.served()), (0, 0));
        assert_eq!(mounted(&spec), second, "a template's mount makes what a mount without one makes");
        let (taken, served) = (template.taken(), template.served());
        assert!(taken > 0, "the first mount lists and reads the project");
        assert_eq!(mounted(&spec), second);
        assert_eq!(template.taken(), taken, "the second mount asked the file system for nothing");
        assert!(template.served() > served);
        let other = {
            let spec = spec.clone();
            std::thread::spawn(move || mounted(&spec)).join().unwrap()
        };
        assert_eq!(other, second);
        assert_eq!(template.taken(), taken, "nor did another thread's mount");
        assert!(std::sync::Arc::ptr_eq(&template, &shared_template(&core).unwrap()), "every mount of the project has the same template");
        // (what a frozen batch is promised does not happen: the template is the project as its first mount found it)
        std::fs::write(shared.join("C.luau"), "return 4").unwrap();
        std::fs::write(shared.join("Notes.txt"), "third").unwrap();
        assert_eq!(mounted(&spec), second);
        assert_eq!(template.taken(), taken);
        // Another project has a template of its own, and only the ones mounted last are kept
        for index in 0..TEMPLATES_KEPT {
            let other = mount::ProjectSpec { roots: vec![format!("{}/other-{index}", dir.to_string_lossy().replace('\\', "/"))], ..Default::default() };
            assert!(!std::sync::Arc::ptr_eq(&template, &shared_template(&other).unwrap()));
        }
        assert_eq!(TEMPLATES.lock().unwrap().as_ref().map(Vec::len), Some(TEMPLATES_KEPT));
        assert!(!std::sync::Arc::ptr_eq(&template, &shared_template(&core).unwrap()), "the template mounted longest ago went");

        // The batch over: no template, and the files as they are now
        drop(caches);
        assert!(shared_template(&core).is_none());
        let after = mounted(&spec);
        assert!(has(&after, "ReplicatedStorage.C") && has(&after, "notes: third"), "{after:#?}");
        std::fs::write(shared.join("Notes.txt"), "fourth").unwrap();
        assert!(has(&mounted(&spec), "notes: fourth"));
    }
}
