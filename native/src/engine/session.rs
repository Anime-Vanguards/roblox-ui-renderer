//! Live sessions (port of `runtime/session.luau`): the mounted story keeps running and answers
//! frame / control / scene commands. The native app calls [`Session`] in process (replies are
//! `serde_json::Value`s its SceneStore applies, changed nodes as patches of the ones it holds);
//! `r-interface engine ... --session 1` speaks the stdio session protocol (the browser storybook)
//! ([`run_stdio`]: one JSON command per stdin line, one `@@R-INTERFACE ` reply line each), which the
//! golden live corpus drives (tools/engine/golden.mjs).
//!
//! Commands:
//!   {"cmd":"frame","dt":0.0167,"events":[...],"cadence":"display"?}  input events, then whole
//!        frames of virtual time (display cadence: the elapsed Heartbeats, one render step), layout,
//!        export; the reply carries the scene delta, or `unchanged` when nothing could have changed.
//!        `"server":s` (a loopback display frame, r-interface play's window): the server steps s seconds, or stands at 0
//!   {"cmd":"control","path":["Group","Name"],"value":...}   sets a UI Labs control source
//!   {"cmd":"scene"}   the full one-shot export of the current state
//!   {"cmd":"inspect","inspect":{"at":[x,y],"depth":n,"pinned":id}}   the storybook's element inspector (inspect.rs)
//!        between frames; a frame command's `inspect` asks the same of the frame it draws. The reply's `inspected` holds
//!        `hovered` (the GuiObject drawn at the point `depth` below the topmost, 0 by default), `count` (how many are
//!        there), `top` (the topmost one's instance serial) and `pinned` (the object of that instance serial)
//!   {"cmd":"quit"}
//! The first reply ("ready") also carries the controls and the mount diagnostics. A frame command with `"output": true` (the
//! storybook's output panel, while it is open) gets the engine's output lines written since the last reply that carried them
//! ([`Session::with_output`]).
//!
//! Input events go to [`Session::input`] (runtime/input's Dispatch: engine::input, installed by
//! Engine.Start); without one they are ignored, as the Luau session ignores them without
//! runtime/input. Presentation (predicted scrolling: a frame command's `presentation` packet,
//! events' `presentation` poses, the replies' `presentation` snapshot) and the clipboard of a
//! copy / cut (`clipboard`) go through engine::input as in runtime/session.luau.
//!
//! Frame replies come from the session's retained export (export::retained, Scene.NewCache): only
//! nodes whose inputs changed are rebuilt and sent (patches of their moving keys when the
//! appearance was reused, else whole nodes; in process the delta carries `retained`, which lets
//! SceneStore apply them without comparing), nodes the client holds
//! that the frame did not export are `removed` (outside presentation mode that includes nodes their
//! clip hides entirely, as in the Luau session), draw lists / fonts / header only when they changed.

use std::{
    cell::Cell,
    io::{BufRead, Write},
    rc::Rc,
    time::Instant,
};

use mlua::prelude::*;
use serde_json::{Map, Value as Json, json};

use super::{
    Engine, profile, scheduler,
    story::{self, Project, Story},
};

/// A change a session's hooks saw: the instance, and the property that changed (none: the instance moved)
type Change = (super::InstanceId, Option<super::NameId>);

/// Session.NewStepper: scripted callers accumulate whole fixed intervals; interactive displays
/// (cadence "display") consume the actual elapsed time, so a high-refresh display can present
/// more often than the fixed replay clock.
pub struct Stepper {
    frame: f64,
    pending: f64,
    /// The loopback server's step in the next display frame, when its frame command gives one (`server`: r-interface play's window
    /// keeps a live server's 60 Hz, `R_INTERFACE_PLAY_FIXED_SERVER`): 0 it stands, else it steps that many seconds; None, it steps
    /// with the client, as before
    server: Option<f64>,
}

impl Stepper {
    pub fn new(engine: &Engine) -> Self {
        Stepper { frame: engine.state.borrow().sched.frame_duration, pending: 0.0, server: None }
    }

    /// Advances by `dt` seconds: (render steps run, elapsed fixed intervals).
    pub fn advance(&mut self, lua: &Lua, engine: &Rc<Engine>, dt: f64, cadence: Option<&str>) -> LuaResult<(u32, f64)> {
        let server = self.server.take();
        self.pending += dt.clamp(0.0, 0.25);
        let display = cadence == Some("display");
        if display && !engine.state.borrow().sched.has_recorded_clock() {
            let duration = self.pending;
            self.pending = 0.0;
            // A loopback client's frame steps its server first (the engine's `scheduler::step`); its display step is one
            // engine's alone, and a window playing a place at the display's cadence left the server standing once the
            // place opened (no character spawned, no RemoteFunction answered). So a pair's display frame is one frame of
            // the time that passed, the pair's.
            if engine.loopback().is_some() {
                if duration <= 0.0 {
                    return Ok((0, 0.0));
                }
                match server {
                    // (the window's own rate for its server: it steps once a 60th of a second has gathered, and stands between)
                    Some(server) => super::loopback::step_sides(lua, engine, (server > 0.0).then_some(server), duration)?,
                    None => scheduler::step(lua, engine, Some(duration))?,
                }
                return Ok((1, duration / self.frame));
            }
            return Ok((scheduler::step_display_duration(lua, engine, duration)?, duration / self.frame));
        }
        let frames = (self.pending / self.frame + 1e-6).floor().max(0.0);
        self.pending -= frames * self.frame;
        let frames = frames as u32;
        if display && frames > 0 {
            return Ok((scheduler::step_display(lua, engine, frames)?, frames as f64));
        }
        for _ in 0..frames {
            scheduler::step(lua, engine, Some(self.frame))?;
        }
        Ok((frames, frames as f64))
    }
}

/// An input event handler (runtime/input Dispatch).
pub type InputHandler = Box<dyn FnMut(&Lua, &Rc<Engine>, &Json) -> LuaResult<()>>;

/// A frame's reply as [`Session::frame_typed`] gives it: the JSON reply when the frame is not clean, else the fields of a
/// clean frame's reply (`unchanged`) its caller reads.
#[derive(Debug, Default)]
pub struct TypedFrame {
    /// The JSON reply (a frame that changed the scene); none for a clean frame
    pub reply: Option<Json>,
    /// The render steps the frame took (`frames`)
    pub frames: u32,
    /// `timings.input` and `timings.simulation`, seconds
    pub input: f64,
    pub simulation: f64,
    /// `timings.simulationParts`: the simulation's buckets, seconds, in first-charged order
    pub parts: Vec<(&'static str, f64)>,
    /// `counters.simulationDetail.deferredJobs`
    pub deferred_jobs: u64,
    /// `timings.instances`, `timings.luauHeapBytes`, `timings.processBytes`
    pub instances: u64,
    pub luau_heap: u64,
    pub process_bytes: Option<u64>,
    /// `presentation`: the scrolling as the client presents it
    pub presentation: Option<Json>,
}

/// Timings / counters of the frame being answered (runtime/session.luau Frame profile): input
/// and simulation work excluding layout, and a frame command's input / simulation profiles
/// (engine::profile: `timings.inputParts` / `simulationParts` / `*Layout` / `*Callbacks`,
/// `counters.inputDetail` / `simulationDetail`).
#[derive(Default)]
struct Profile {
    started: Option<Instant>,
    /// Layout.ProfileTime when the command started (timings.layout is the layout since)
    layout_before: Option<f64>,
    input: f64,
    simulation: f64,
    events: usize,
    intervals: f64,
    input_detail: Option<profile::Report>,
    detail: Option<profile::Report>,
}

/// Context.Layout.ProfileTime
fn layout_time(engine: &Engine) -> f64 {
    super::layout::profile_time(engine).unwrap_or(0.0)
}

/// SimulationProfile.Begin(function() return Context.Layout.ProfileTime end); while a layout pass
/// holds the layout state the last read stands.
fn begin_profile(engine: &Rc<Engine>) {
    let engine = Rc::downgrade(engine);
    let last = Cell::new(0.0);
    profile::begin(
        Box::new(move || {
            if let Some(time) = engine.upgrade().and_then(|engine| super::layout::profile_time(&engine)) {
                last.set(time);
            }
            last.get()
        }),
        None,
    );
}

/// The session's `other` fill-up: work the profile's buckets did not see (outside its begin /
/// finish) goes to `other`, so the parts sum to the phase's work.
fn fill_other(report: &mut profile::Report, work: f64) {
    let partitioned: f64 = report.parts.iter().map(|(_, seconds)| seconds).sum();
    report.add_part("other", (work - partitioned).max(0.0));
}

pub struct Session {
    engine: Rc<Engine>,
    project: Project,
    pub story: Story,
    background: [f64; 3],
    /// `--background transparent`: the scene has no background, so frames keep the UI's own alpha
    pub transparent: bool,
    /// `--background sky`: the header carries the sky's descriptor (sky.rs), drawn under the scene
    pub sky: bool,
    stepper: Stepper,
    /// Anything that can change the picture marks the scene dirty; clean frames skip layout + export. A change inside the
    /// 3D world (strictly under Workspace), inside a LayerCollector (a ScreenGui's contents, a BillboardGui's), of
    /// Lighting or under it (the world's look) or outside the DataModel (a tween, a GUI built before it is parented)
    /// leaves it clean: the retained cache marks what of them the export reads in the trees it draws (a drawn
    /// ScreenGui's contents, a ViewportFrame whose camera moved), which [`Session::screen_changed`] reads ([`DirtyRule`])
    dirty: Rc<Cell<bool>>,
    /// The change that marked `dirty`: the instance and the property (none: it moved), for [`Session::built_because`]
    dirtied_by: Rc<Cell<Option<Change>>>,
    /// Set by every change, as `dirty` was before the world's were left out: `R_INTERFACE_SESSION_DIRTY_CHECK=1` builds every
    /// frame it marks and reports a build that changed what the filter left clean
    dirty_all: Rc<Cell<bool>>,
    pub(crate) rule: DirtyRule,
    /// `R_INTERFACE_SESSION_DIRTY_CHECK=1`: frames the filter left clean whose build changed the export
    pub dirty_mismatches: u64,
    /// The process's private bytes for the replies' `timings.processBytes`, measured at most every
    /// [`ProcessBytes::EVERY`] (a system call a frame otherwise)
    process_bytes: ProcessBytes,
    /// The retained export (Scene.NewCache) and the header the client holds
    cache: super::export::retained::Retained,
    sent_header: Option<Json>,
    last_nodes: usize,
    /// In-process clients (SceneStore): replies mark their nodes `delta.retained` (rebuilt nodes,
    /// applied without comparing); the stdio protocol leaves the flag out
    pub patches: bool,
    /// runtime/input Dispatch; None ignores input events
    pub input: Option<InputHandler>,
    /// Presentation enabled by the client (a frame command's `presentation.version == 1`)
    presentation: bool,
    /// Layout seconds during the last frame reply's build (subtracted from timings.export)
    layout_time: f64,
    /// Seconds of the one-shot run before the session (diagnostics timings.run)
    pub run_time: f64,
    /// The StyleLinks that style nothing as the client last heard them (the ready reply's `diagnostics.styleLinks`, then a
    /// frame reply's `styleLinks` when they change: a React root commits its tree after the mount)
    style_links: Vec<String>,
    /// How many of the engine's output lines (its list as it stands) the client has had, in the ready reply's
    /// `diagnostics.output` and the replies' `output` ([`Session::with_output`])
    output_sent: usize,
    /// Lines taken out of the engine's list (`keep_output`) before the client had them
    output_missed: u64,
    /// A session hosted in process (the storybook: cli.rs Host): the engine's output list keeps the newest
    /// [`OUTPUT_LINES`] lines and up to as many again, so a story that prints every frame doesn't grow it for good
    pub keep_output: bool,
}

/// The most output lines one reply's `output` carries, the newest (the storybook's output panel keeps as many: app/output.rs)
pub const OUTPUT_LINES: usize = 5_000;

impl Session {
    /// Node entries the retained export holds (diagnostics and tests)
    pub fn export_entries(&self) -> usize {
        self.cache.entry_count()
    }

    /// Whether the scene may have changed since the last build: a change of what `dirty` does not leave out (a ScreenGui
    /// added, moved, enabled or reordered, a service's property, a StyleSheet's rule), or one the retained cache
    /// marked in the roots the export draws and not only inside a hidden GuiObject (a ViewportFrame whose camera moved is
    /// marked there too: [`super::export::retained::Retained::shown_changes`]). Every change counts under
    /// `R_INTERFACE_SESSION_DIRTY_ALL=1`.
    fn screen_changed(&self) -> bool {
        if self.dirty.get() {
            return true;
        }
        // (a sky drawn behind the GUI is the world's camera and clouds: sky.rs)
        if self.rule == DirtyRule::All || self.sky {
            return self.dirty_all.get();
        }
        // (with what the export draws besides the story's roots: Roblox's own GUI, the touch buttons, nested ScreenGuis)
        !self.cache.shown_changes(&self.engine, &super::export::drawn_roots(&self.engine, &self.story.roots), 1).is_empty()
    }

    /// Why a frame's screen GUI is built ([`Session::screen_changed`]), for the line `R_INTERFACE_SESSION_BUILT_WHY=1` prints
    fn built_because(&self, (changed, checking): (bool, bool)) -> String {
        let name = |id: super::InstanceId| {
            let state = self.engine.state.borrow();
            if state.dom.get(id).is_some() {
                state.dom.full_name(&self.engine.reflection, id)
            } else {
                "a freed instance".to_string()
            }
        };
        if self.dirty.get() {
            return match self.dirtied_by.get() {
                Some((id, Some(property))) => format!("{}.{} changed", name(id), self.engine.reflection.name(property)),
                Some((id, None)) => format!("{} moved", name(id)),
                None => "the session marked it".into(),
            };
        }
        if changed && (self.rule == DirtyRule::All || self.sky) {
            return "a change (every change counts)".into();
        }
        if changed {
            let roots = super::export::drawn_roots(&self.engine, &self.story.roots);
            let names: Vec<String> = self.cache.shown_changes(&self.engine, &roots, 4).into_iter().map(name).collect();
            return format!("a change of {}", names.join(", "));
        }
        if checking {
            return "R_INTERFACE_SESSION_DIRTY_CHECK".into();
        }
        "Roblox's own GUI moves".into()
    }

    /// Session.Run's setup: dirty tracking through the property / hierarchy hooks.
    pub fn new(engine: &Rc<Engine>, project: Project, story: Story, background: [f64; 3], patches: bool) -> Session {
        let dirty = Rc::new(Cell::new(true));
        let dirty_all = Rc::new(Cell::new(true));
        let dirtied_by = Rc::new(Cell::new(None));
        let rule = DirtyRule::from_env();
        {
            let mut hooks = engine.hooks.borrow_mut();
            let world = WorldWatch::new(engine);
            let (flag, all, by, watch) = (dirty.clone(), dirty_all.clone(), dirtied_by.clone(), world.clone());
            hooks.property_changed.push(Box::new(move |state, id, name| {
                all.set(true);
                if !flag.get() && (!watch.left_out(state, id) || watch.shown_on_screen(state, id, name)) {
                    flag.set(true);
                    by.set(Some((id, Some(name))));
                }
            }));
            let (flag, all, by, watch) = (dirty.clone(), dirty_all.clone(), dirtied_by.clone(), world.clone());
            hooks.hierarchy_changed.push(Box::new(move |state, id, old, new| {
                all.set(true);
                // (an instance's place in the tree changed: what lay inside the world or a LayerCollector may not any more)
                watch.forget();
                let within = (old.is_some() || new.is_some()) && [old, new].into_iter().flatten().all(|parent| watch.left_out_or_at(state, parent));
                if !flag.get() && (!within || watch.is_humanoid(state, id)) {
                    flag.set(true);
                    by.set(Some((id, None)));
                }
            }));
            let watch = world;
            hooks.instance_freed.push(Box::new(move |_, _| watch.forget()));
        }
        Session {
            engine: engine.clone(),
            stepper: Stepper::new(engine),
            project,
            story,
            background,
            transparent: false,
            sky: false,
            dirty,
            dirtied_by,
            dirty_all,
            rule,
            dirty_mismatches: 0,
            process_bytes: ProcessBytes::default(),
            cache: super::export::retained::Retained::new(engine),
            sent_header: None,
            last_nodes: 0,
            patches,
            input: super::input::get(engine).map(|input| {
                Box::new(move |lua: &Lua, engine: &Rc<Engine>, event: &Json| input.dispatch(lua, engine, event)) as InputHandler
            }),
            presentation: false,
            layout_time: 0.0,
            run_time: 0.0,
            style_links: Vec::new(),
            output_sent: 0,
            output_missed: 0,
            keep_output: false,
        }
    }

    pub fn engine(&self) -> &Rc<Engine> {
        &self.engine
    }

    /// Context.Status: pending mounts settle first.
    fn status(&mut self, lua: &Lua) -> LuaResult<(String, Option<String>)> {
        self.story.settle(lua, &self.engine)?;
        Ok((self.story.status.clone(), self.story.failure.clone()))
    }

    /// The session's scene header fields (background, status, failure, waiting).
    fn header_fields(&mut self, lua: &Lua) -> LuaResult<Map<String, Json>> {
        let (status, failure) = self.status(lua)?;
        let mut extra = Map::new();
        let background = if self.transparent { Json::Null } else { Json::Array(self.background.iter().map(|v| super::export::number(*v)).collect()) };
        extra.insert("background".into(), background);
        if self.sky {
            extra.insert("sky".into(), super::sky::descriptor(&self.engine));
        }
        // Where a mount that still yields waits (the storybook shows it with crate::hints::waiting_hint)
        if status == "yielded"
            && let Some(at) = &self.story.waiting_at
        {
            extra.insert("waiting".into(), Json::String(at.clone()));
        }
        extra.insert("status".into(), Json::String(status));
        if let Some(failure) = failure {
            extra.insert("failure".into(), Json::String(failure));
        }
        Ok(extra)
    }

    /// The current state's one-shot scene (layout + export) with the session header fields.
    fn build(&mut self, lua: &Lua) -> LuaResult<Json> {
        let extra = self.header_fields(lua)?;
        self.story.find_layers(&self.engine);
        Ok(story::build_scene(&self.engine, &self.story.roots, extra))
    }

    fn message(&self, kind: &str, frames: u32, profile: &Profile, layout: f64) -> Map<String, Json> {
        let mut message = Map::new();
        message.insert("type".into(), json!(kind));
        message.insert("time".into(), super::export::number(self.engine.state.borrow().sched.now));
        message.insert("frames".into(), json!(frames));
        let mut timings = json!({ "input": profile.input, "simulation": profile.simulation, "layout": layout, "export": 0,
            "build": 0, "serialize": 0, "total": 0, "exported": 0, "nodes": self.last_nodes });
        let mut counters = json!({ "inputEvents": profile.events, "simulationFrames": frames, "elapsedIntervals": profile.intervals,
            "nodes": self.last_nodes, "exported": 0, "changed": 0, "removed": 0 });
        for (detail, prefix, key) in [(&profile.input_detail, "input", "inputDetail"), (&profile.detail, "simulation", "simulationDetail")] {
            let Some(detail) = detail else { continue };
            timings[format!("{prefix}Parts")] = detail.parts_json();
            timings[format!("{prefix}Layout")] = json!(detail.layout);
            if let Some(callbacks) = detail.callbacks_json() {
                timings[format!("{prefix}Callbacks")] = callbacks;
            }
            counters[key] = detail.counts_json();
        }
        message.insert("timings".into(), timings);
        message.insert("counters".into(), counters);
        message
    }

    /// The dirty filter's reading for a reply: whether the screen changed, and whether a frame it leaves clean is built
    /// anyway to check it (`R_INTERFACE_SESSION_DIRTY_CHECK=1`).
    fn dirty_reading(&self) -> (bool, bool) {
        let changed = self.screen_changed();
        (changed, self.rule == DirtyRule::Check && !changed && self.dirty_all.get())
    }

    /// Whether a `kind` reply with the dirty filter's `reading` is a clean frame's (`unchanged`): nothing on the screen
    /// changed, no check is due, and Roblox's own GUI is still (it moves on its own: chrome.rs).
    fn clean(&self, kind: &str, (changed, checking): (bool, bool)) -> bool {
        kind == "frame" && !changed && !checking && !super::chrome::animating(&self.engine)
    }

    /// A clean frame's reply as fields ([`Session::frame_typed`]): what its JSON's `timings`, `counters` and
    /// `presentation` would say.
    fn typed_clean(&self, lua: &Lua, frames: u32, profile: &Profile) -> TypedFrame {
        let detail = profile.detail.as_ref();
        let presentation = match (self.presentation, super::input::get(&self.engine)) {
            (true, Some(input)) => input.presentation_snapshot(lua, &self.engine),
            _ => None,
        };
        TypedFrame {
            reply: None,
            frames,
            input: profile.input,
            simulation: profile.simulation,
            parts: detail.map(|detail| detail.parts.clone()).unwrap_or_default(),
            deferred_jobs: detail.and_then(|detail| detail.count("deferredJobs")).unwrap_or(0),
            instances: self.engine.state.borrow().dom.live_count() as u64,
            luau_heap: lua.used_memory() as u64,
            process_bytes: self.process_bytes.get(),
            presentation,
        }
    }

    /// Session Frame: a reply for `kind` after `frames` render steps, with the scene delta (or
    /// `unchanged` for a clean "frame").
    fn frame_reply(&mut self, lua: &Lua, kind: &str, frames: u32, extra: Map<String, Json>, profile: Profile) -> LuaResult<Json> {
        let started = Instant::now();
        let _reply_scope = crate::microprofile::scope("Build reply");
        let layout_before = profile.layout_before.unwrap_or_else(|| layout_time(&self.engine));
        let mut message = self.message(kind, frames, &profile, layout_time(&self.engine) - layout_before);
        let reading = self.dirty_reading();
        let (_, checking) = reading;
        if self.clean(kind, reading) {
            message.insert("unchanged".into(), Json::Bool(true));
            self.insert_presentation(lua, &mut message);
            message.extend(extra);
            self.finish_timings(lua, &mut message, &profile, started, 0.0);
            return Ok(Json::Object(message));
        }
        if kind == "frame" && explaining() {
            eprintln!("profile: screen GUI built: {}", self.built_because(reading));
        }
        // Frame replies: the session cache's export (runtime/session.luau Scene.Build with Cache), of an `--all-layers`
        // run's layers as they are now (a ScreenGui parented or enabled since marked the scene dirty)
        self.story.find_layers(&self.engine);
        let fields = self.header_fields(lua)?;
        let build_layout_before = layout_time(&self.engine);
        {
            let _scope = crate::microprofile::scope("Layout");
            story::layout(&self.engine, &self.story.roots);
        }
        let mut export_scope = crate::microprofile::scope("Export scene");
        let update = self.cache.build(&self.engine, &self.story.roots);
        export_scope.set_detail(update.misses as u64);
        drop(export_scope);
        let build = started.elapsed().as_secs_f64();
        // Layout.ProfileTime during the build (the pass, and lazy layout during export)
        self.layout_time = layout_time(&self.engine) - build_layout_before;
        // Cleared after layout + export: their own writes (Absolute*, TextBounds) are not changes
        self.dirty.set(false);
        self.dirtied_by.set(None);
        self.dirty_all.set(false);
        if checking && (!update.nodes.is_empty() || !update.removed.is_empty() || update.layers.is_some() || update.fonts.is_some() || !update.images.is_empty()) {
            self.dirty_mismatches += 1;
            let frame = self.engine.state.borrow().sched.frame;
            eprintln!(
                "r-interface: R_INTERFACE_SESSION_DIRTY_CHECK: frame {frame}, left clean by the filter, changed the export ({} nodes, {} removed{}{}{})",
                update.nodes.len(),
                update.removed.len(),
                if update.layers.is_some() { ", layers" } else { "" },
                if update.fonts.is_some() { ", fonts" } else { "" },
                if update.images.is_empty() { "" } else { ", images" }
            );
        }
        if kind == "frame" {
            let links = story::style_link_problems(&self.engine);
            if links != self.style_links {
                message.insert("styleLinks".into(), json!(links));
                self.style_links = links;
            }
        }
        self.insert_presentation(lua, &mut message);
        message.extend(extra);
        let delta_started = Instant::now();
        let misses = update.misses;
        let delta_scope = crate::microprofile::scope("Serialize delta");
        self.delta(&mut message, update, fields);
        drop(delta_scope);
        let delta = delta_started.elapsed().as_secs_f64();
        self.finish_timings(lua, &mut message, &profile, started, build);
        if let Some(Json::Object(timings)) = message.get_mut("timings") {
            timings.insert("layout".into(), json!(layout_time(&self.engine) - layout_before));
            timings.insert("export".into(), json!((build - self.layout_time).max(0.0)));
            timings.insert("serialize".into(), json!(delta));
            timings.insert("exported".into(), json!(misses));
        }
        Ok(Json::Object(message))
    }

    /// PresentationSnapshot (only while the client enabled presentation)
    fn insert_presentation(&self, lua: &Lua, message: &mut Map<String, Json>) {
        if !self.presentation {
            return;
        }
        if let Some(input) = super::input::get(&self.engine)
            && let Some(snapshot) = input.presentation_snapshot(lua, &self.engine)
        {
            message.insert("presentation".into(), snapshot);
        }
    }

    /// Reply: every reply carries the clipboard text of a copy / cut since the previous one.
    fn with_clipboard(&self, mut reply: Json) -> Json {
        if let Some(input) = super::input::get(&self.engine)
            && let Some(text) = input.take_clipboard()
            && let Json::Object(map) = &mut reply
        {
            map.insert("clipboard".into(), Json::String(String::from_utf8_lossy(&text).into_owned()));
        }
        reply
    }

    fn finish_timings(&self, lua: &Lua, message: &mut Map<String, Json>, profile: &Profile, started: Instant, build: f64) {
        if let Some(Json::Object(timings)) = message.get_mut("timings") {
            // Gauges (the profiler's `instances` / `luauHeapMB` counters): the live instances, in the
            // DataModel or not, and the Luau heap. A story that leaks what it rebuilds shows here.
            timings.insert("instances".into(), json!(self.engine.state.borrow().dom.live_count()));
            timings.insert("luauHeapBytes".into(), json!(lua.used_memory()));
            if let Some(private) = self.process_bytes.get() {
                timings.insert("processBytes".into(), json!(private));
            }
            if crate::memtrace::reporting() {
                timings.insert("memory".into(), crate::memtrace::live_json());
                let (userdata, anchored, _) = super::lua::raw::stats(&self.engine);
                timings.insert("counts".into(), json!({
                    "userdata": userdata, "anchored": anchored,
                    "valueCache": super::lua::raw::value_cache_len(&self.engine),
                    "layout": self.engine.layout().borrow().as_ref().map(|layout| layout.counts()),
                    "signals": self.engine.state.borrow().signals.counts().0,
                    "connections": self.engine.state.borrow().signals.counts().1,
                    "dom": self.engine.state.borrow().dom.storage(),
                }));
            }
            timings.insert("build".into(), json!(build));
            timings.insert("export".into(), json!(build));
            timings.insert("total".into(), json!(started.elapsed().as_secs_f64()));
            timings.insert("nodes".into(), json!(self.last_nodes));
            // (Reply: since the command started, or since the reply started for "ready")
            let frame_started = profile.started.unwrap_or(started);
            timings.insert("frameTotal".into(), json!(frame_started.elapsed().as_secs_f64()));
        }
    }

    /// ReplyDelta: what changed since the previous reply (the retained export's update) and the
    /// header when it changed.
    fn delta(&mut self, message: &mut Map<String, Json>, update: super::export::retained::Update, fields: Map<String, Json>) {
        self.last_nodes = update.exported;
        let mut delta = Map::new();
        let changed_count = update.nodes.len();
        let removed_count = update.removed.len();
        delta.insert("nodes".into(), Json::Array(update.nodes));
        delta.insert("removed".into(), Json::Array(update.removed.iter().map(|&id| json!(id)).collect()));
        if self.patches {
            delta.insert("retained".into(), Json::Bool(true));
        }
        if let Some(layers) = update.layers {
            delta.insert("layers".into(), layers);
        }
        if let Some(fonts) = update.fonts {
            delta.insert("fonts".into(), fonts);
        }
        if !update.images.is_empty() {
            delta.insert("images".into(), Json::Array(update.images.into_iter().map(Json::String).collect()));
        }
        let mut header = Map::new();
        header.insert("viewport".into(), super::export::viewport_json(&self.engine));
        header.extend(fields);
        if self.presentation {
            header.insert(
                "presentation".into(),
                json!({ "version": 1, "retained": true, "rotationClipping": self.engine.options.clips_descendants_supports_rotation }),
            );
        }
        let header = Json::Object(header);
        if self.sent_header.as_ref() != Some(&header) {
            self.sent_header = Some(header.clone());
            delta.insert("header".into(), header);
        }
        message.insert("delta".into(), Json::Object(delta));
        if let Some(Json::Object(counters)) = message.get_mut("counters") {
            counters.insert("changed".into(), json!(changed_count));
            counters.insert("removed".into(), json!(removed_count));
            counters.insert("nodes".into(), json!(self.last_nodes));
            counters.insert("exported".into(), json!(update.misses));
        }
    }

    /// The first reply: the controls, whether input is emulated, and the mount diagnostics.
    pub fn ready(&mut self, lua: &Lua) -> LuaResult<Json> {
        let (_, specs) = self.story.controls();
        let describe: LuaFunction = self.project.host.get("DescribeControls")?;
        let controls: LuaValue = describe.call(specs)?;
        let controls: Json = lua.from_value(controls)?;
        let diagnostics = story::diagnostics(&self.engine, &self.project, &self.story, self.run_time);
        // (the lines in `diagnostics.output`; one the reply's own frame writes comes in a later `output`)
        self.output_sent = self.engine.state.borrow().output.entries.len();
        self.style_links = diagnostics["styleLinks"].as_array().into_iter().flatten().filter_map(Json::as_str).map(str::to_string).collect();
        let mut extra = Map::new();
        extra.insert("controls".into(), match controls {
            Json::Object(map) if map.is_empty() => Json::Array(Vec::new()),
            other => other,
        });
        extra.insert("input".into(), Json::Bool(self.input.is_some()));
        extra.insert("supportsPresentation".into(), Json::Bool(self.input.is_some() && super::input::get(&self.engine).is_some()));
        extra.insert("diagnostics".into(), diagnostics);
        let reply = self.frame_reply(lua, "ready", 0, extra, Profile::default())?;
        Ok(self.with_clipboard(reply))
    }

    fn set_control(&mut self, lua: &Lua, path: &Json, value: &Json, strict: bool) -> LuaResult<()> {
        let (controls, specs) = self.story.controls();
        let set: LuaFunction = self.project.host.get("SetControl")?;
        let options = LuaSerializeOptions::new().serialize_none_to_null(false).serialize_unit_to_null(false).set_array_metatable(false);
        let path = lua.to_value_with(path, options)?;
        let value = lua.to_value_with(value, options)?;
        set.call::<()>((controls, specs, path, value, strict))
    }

    /// {"cmd":"frame"}: input events (and control events, which travel with the frame stream so
    /// they stay ordered with input), then `dt` seconds of virtual time.
    pub fn frame(&mut self, lua: &Lua, dt: f64, cadence: Option<&str>, events: &[Json]) -> Json {
        self.frame_with(lua, dt, cadence, events, None)
    }

    /// {"cmd":"frame"} with the command's `presentation` packet (predicted scrolling).
    pub fn frame_with(&mut self, lua: &Lua, dt: f64, cadence: Option<&str>, events: &[Json], presentation: Option<&Json>) -> Json {
        let _frame_scope = crate::microprofile::scope_detail("Engine frame", events.len() as u64);
        let result = self.frame_stepped(lua, dt, cadence, events, presentation).and_then(|(frames, extra, profile)| self.frame_reply(lua, "frame", frames, extra, profile));
        if result.is_err() {
            profile::cancel();
        }
        self.with_clipboard(result.unwrap_or_else(|error| error_reply(&error)))
    }

    /// [`Session::frame_with`] for an in-process caller that reads the reply as fields (`r-interface play`'s window): the same
    /// frame as a `frame` command without `inspect` or `output` ([`Session::handle`]), its JSON reply built only when
    /// the frame is not clean (or under `R_INTERFACE_MEMTRACE`, whose replies carry more). `server`: the command's `server`, the
    /// loopback server's step. Errors as the error reply's message.
    pub fn frame_typed(&mut self, lua: &Lua, dt: f64, cadence: Option<&str>, server: Option<f64>, events: &[Json], presentation: Option<&Json>) -> Result<TypedFrame, String> {
        let _frame_scope = crate::microprofile::scope_detail("Engine frame", events.len() as u64);
        self.stepper.server = server;
        let result = self.frame_stepped(lua, dt, cadence, events, presentation).and_then(|(frames, extra, profile)| {
            if !self.clean("frame", self.dirty_reading()) || crate::memtrace::reporting() {
                return self.frame_reply(lua, "frame", frames, extra, profile).map(|reply| TypedFrame { reply: Some(reply), ..TypedFrame::default() });
            }
            Ok(self.typed_clean(lua, frames, &profile))
        });
        if result.is_err() {
            profile::cancel();
        }
        // (what a command's reply takes besides: the clipboard of a copy since the last reply, dropped with a clean
        // frame's as the window drops its replies; the output kept to its lines)
        let result = match result {
            Ok(TypedFrame { reply: Some(reply), .. }) => Ok(TypedFrame { reply: Some(self.with_clipboard(reply)), ..TypedFrame::default() }),
            Ok(typed) => {
                self.with_clipboard(Json::Null);
                Ok(typed)
            }
            Err(error) => {
                self.with_clipboard(Json::Null);
                Err(scheduler::error_message(&error))
            }
        };
        self.trim_output();
        result
    }

    /// Advances the simulation by one frame without building or serializing a GUI scene reply.
    /// Leaves the session marked dirty so the next [`Session::frame`], [`Session::frame_typed`]
    /// or [`Session::capture`] exports the full accumulated delta from the last exported frame.
    pub fn step_no_export(&mut self, lua: &Lua, dt: f64, cadence: Option<&str>, server: Option<f64>, events: &[Json], presentation: Option<&Json>) -> Result<u32, String> {
        self.stepper.server = server;
        let result = super::timing::time("fast_boot: step", || self.frame_stepped(lua, dt, cadence, events, presentation));
        if result.is_err() {
            profile::cancel();
        }
        self.with_clipboard(Json::Null);
        self.trim_output();
        match result {
            Ok((frames, _, _)) => {
                // Mirror `frame_reply`'s dirty-frame layout and owed-charge settlement without
                // building or serializing the GUI scene cache until `capture_gui` runs.
                super::timing::time("fast_boot: layout", || {
                    let reading = self.dirty_reading();
                    if !self.clean("frame", reading) {
                        self.story.find_layers(&self.engine);
                        super::layout::update_all(&self.engine);
                        for root in super::export::drawn_roots(&self.engine, &self.story.roots) {
                            super::layout::ensure(&self.engine, root);
                        }
                        self.dirty.set(false);
                        self.dirtied_by.set(None);
                        self.dirty_all.set(false);
                    }
                });
                Ok(frames)
            }
            Err(error) => Err(scheduler::error_message(&error)),
        }
    }

    /// Forces the next [`Session::capture`] / [`Session::frame`] to rebuild and emit the accumulated delta.
    pub fn mark_dirty(&self) {
        self.dirty.set(true);
    }

    /// A frame's input and steps ([`Session::frame_with`]): the frames stepped, the reply's extra fields and the profile.
    fn frame_stepped(&mut self, lua: &Lua, dt: f64, cadence: Option<&str>, events: &[Json], presentation: Option<&Json>) -> LuaResult<(u32, Map<String, Json>, Profile)> {
        let stepped = Instant::now();
        let layout_before = layout_time(&self.engine);
        let input = super::input::get(&self.engine).filter(|_| self.input.is_some());
        // The input profile: presentation poses and each event's dispatch
        let input_scope = crate::microprofile::scope_detail("Input", events.len() as u64);
        begin_profile(&self.engine);
        if let (Some(input), Some(packet @ Json::Object(_))) = (&input, presentation) {
            let enabled = packet.get("version").and_then(Json::as_f64) == Some(1.0);
            if enabled != self.presentation {
                self.presentation = enabled;
                self.cache.set_presentation(enabled);
                input.enable_presentation(&self.engine, enabled);
                self.dirty.set(true);
            }
        }
        for event in events {
            let pose = event.get("presentation").filter(|p| !p.is_null() && **p != Json::Bool(false));
            if let (true, Some(input), Some(pose)) = (self.presentation, &input, pose) {
                let phase = match event.get("type").and_then(Json::as_str) {
                    Some("wheel") => "wheel",
                    Some("move") => "frame",
                    _ => "input",
                };
                input.apply_presentation(lua, &self.engine, pose, phase)?;
            }
            profile::enter("dispatch");
            profile::count("events", 1);
            if event.get("type").and_then(Json::as_str) == Some("control") {
                let path = event.get("path").cloned().unwrap_or(Json::Array(Vec::new()));
                let value = event.get("value").cloned().unwrap_or(Json::Null);
                self.set_control(lua, &path, &value, false)?;
            } else if event.get("type").and_then(Json::as_str) == Some("resize") {
                // (the window resized: the screen's new size in GUI pixels, layout/install.rs resize_screen)
                let size = |key: &str| event.get(key).and_then(Json::as_f64).unwrap_or(0.0);
                super::layout::resize_screen(&self.engine, size("width"), size("height"));
            } else if let Some(input) = self.input.as_mut() {
                input(lua, &self.engine, event)?;
            }
            profile::leave();
        }
        drop(input_scope);
        let mut input_detail = profile::finish().unwrap_or_default();
        let input_time = stepped.elapsed().as_secs_f64();
        let input_layout = layout_time(&self.engine) - layout_before;
        let input_work = (input_time - input_layout).max(0.0);
        fill_other(&mut input_detail, input_work);
        // The simulation profile: the frame's presentation packet and the stepped frames
        let simulated = Instant::now();
        let simulation_scope = crate::microprofile::scope("Simulation");
        begin_profile(&self.engine);
        if let (true, Some(input)) = (self.presentation, &input) {
            input.apply_presentation(lua, &self.engine, presentation.unwrap_or(&Json::Null), "frame")?;
        }
        let (frames, intervals) = self.stepper.advance(lua, &self.engine, dt, cadence)?;
        drop(simulation_scope);
        let mut detail = profile::finish().unwrap_or_default();
        let step_time = stepped.elapsed().as_secs_f64();
        let simulation_time = simulated.elapsed().as_secs_f64();
        let simulation = (simulation_time - (layout_time(&self.engine) - layout_before - input_layout)).max(0.0);
        fill_other(&mut detail, simulation);
        let mut extra = Map::new();
        extra.insert("stepTime".into(), json!(step_time));
        let profile = Profile {
            started: Some(stepped),
            layout_before: Some(layout_before),
            input: input_work,
            simulation,
            events: events.len(),
            intervals,
            input_detail: Some(input_detail),
            detail: Some(detail),
        };
        Ok((frames, extra, profile))
    }

    /// A frame reply for a clock the caller ran itself (`frames` render steps: a sequence's timeline,
    /// cli.rs run_sequence): the scene delta, or `unchanged` when nothing could have changed.
    pub fn capture(&mut self, lua: &Lua, frames: u32) -> Json {
        let profile = Profile { started: Some(Instant::now()), ..Profile::default() };
        let reply = self.frame_reply(lua, "frame", frames, Map::new(), profile).unwrap_or_else(|error| error_reply(&error));
        self.with_clipboard(reply)
    }

    /// The story's status, failure and scene diagnostics as they stand (a sequence's end: the script
    /// output of every frame, not only the mount's)
    pub fn end_report(&mut self, lua: &Lua) -> Json {
        let (status, failure) = self.status(lua).unwrap_or_else(|error| ("error".into(), Some(scheduler::error_message(&error))));
        let diagnostics = story::diagnostics(&self.engine, &self.project, &self.story, self.run_time);
        let mut report = Map::new();
        let is_yielded = status == "yielded";
        report.insert("status".into(), Json::String(status));
        report.insert("failure".into(), failure.map(Json::String).unwrap_or(Json::Null));
        report.insert("diagnostics".into(), diagnostics);
        if is_yielded {
            if let Some(at) = &self.story.waiting_at {
                report.insert("waiting".into(), Json::String(at.clone()));
            }
            if self.story.wait_in_loop {
                report.insert("waitingInLoop".into(), Json::Bool(true));
            }
        }
        Json::Object(report)
    }

    /// {"cmd":"control"}: sets a UI Labs control source, runs the resumption point, answers a frame.
    pub fn control(&mut self, lua: &Lua, path: &Json, value: &Json) -> Json {
        let started = Instant::now();
        let layout_before = layout_time(&self.engine);
        let result = (|| -> LuaResult<Json> {
            self.set_control(lua, path, value, true)?;
            self.stepper.advance(lua, &self.engine, 0.0, None)?;
            // (no detail profiles: the whole command is input work, excluding layout)
            let input = (started.elapsed().as_secs_f64() - (layout_time(&self.engine) - layout_before)).max(0.0);
            let profile =
                Profile { started: Some(started), layout_before: Some(layout_before), input, events: 1, ..Profile::default() };
            self.frame_reply(lua, "frame", 0, Map::new(), profile)
        })();
        self.with_clipboard(result.unwrap_or_else(|error| error_reply(&error)))
    }

    /// {"cmd":"scene"}: the full one-shot export of the current state (no cache, no culling): a
    /// client that applied every delta must draw exactly this scene.
    pub fn scene(&mut self, lua: &Lua) -> Json {
        let reply = self.scene_reply(lua);
        self.with_clipboard(reply)
    }

    fn scene_reply(&mut self, lua: &Lua) -> Json {
        match self.build(lua) {
            Ok(scene) => {
                let time = super::export::number(self.engine.state.borrow().sched.now);
                let mut reply = Map::new();
                reply.insert("type".into(), Json::String("scene".into()));
                reply.insert("time".into(), time);
                reply.insert("scene".into(), scene);
                Json::Object(reply)
            }
            Err(error) => error_reply(&error),
        }
    }

    /// The element inspector's answer (inspect.rs) added to a reply whose command asked for it (`inspect`)
    fn inspected(&self, mut reply: Json, command: &Json) -> Json {
        let Some(ask) = command.get("inspect") else { return reply };
        let at = ask["at"].as_array().and_then(|xy| Some((xy.first()?.as_f64()?, xy.get(1)?.as_f64()?)));
        let depth = ask["depth"].as_u64().unwrap_or(0) as usize;
        let hits = at.and_then(|(x, y)| super::inspect::at(&self.engine, x, y, depth));
        let pinned = ask["pinned"].as_u64().and_then(|serial| super::inspect::find(&self.engine, serial as u32));
        if let Json::Object(map) = &mut reply {
            let (count, top, hovered) = match hits {
                Some((count, top, hovered)) => (count, Some(top), Some(hovered)),
                None => (0, None, None),
            };
            map.insert("inspected".into(), json!({ "hovered": hovered, "count": count, "top": top, "pinned": pinned }));
        }
        reply
    }

    /// A frame command's `output` (the storybook's output panel, while it is open): the engine's output lines written since the
    /// last reply that carried them, the newest [`OUTPUT_LINES`] of them, each as `r-engine run` writes it (`kind`, `message`,
    /// `time`, `trace`, `side`), and `skipped`: how many before those the client never had. Left out when nothing is new, and
    /// when the command doesn't ask, so a closed panel costs nothing. A session in process (`keep_output`) takes the oldest
    /// lines out of the engine's list once it holds twice as many as a reply can carry.
    fn with_output(&mut self, mut reply: Json, command: &Json) -> Json {
        self.trim_output();
        let state = self.engine.state.borrow();
        let entries = &state.output.entries;
        if command.get("output") != Some(&Json::Bool(true)) {
            return reply;
        }
        let new = entries.len() - self.output_sent.min(entries.len());
        let skipped = self.output_missed + new.saturating_sub(OUTPUT_LINES) as u64;
        let from = entries.len() - new.min(OUTPUT_LINES);
        self.output_sent = entries.len();
        self.output_missed = 0;
        if from == entries.len() && skipped == 0 {
            return reply;
        }
        let lines: Vec<Json> = entries[from..].iter().map(super::output::Entry::json).collect();
        if let Json::Object(map) = &mut reply {
            map.insert("output".into(), json!({ "lines": lines, "skipped": skipped }));
        }
        reply
    }

    /// The output kept to [`OUTPUT_LINES`] lines and up to as many again (a session that keeps it: `keep_output`).
    fn trim_output(&mut self) {
        let mut state = self.engine.state.borrow_mut();
        let entries = &mut state.output.entries;
        if self.keep_output && entries.len() >= 2 * OUTPUT_LINES {
            let taken = entries.len() - OUTPUT_LINES;
            entries.drain(..taken);
            self.output_missed += taken.saturating_sub(self.output_sent) as u64;
            self.output_sent = self.output_sent.saturating_sub(taken);
        }
    }

    /// One decoded command; None for "quit".
    pub fn handle(&mut self, lua: &Lua, command: &Json) -> Option<Json> {
        let reply = match command.get("cmd").and_then(Json::as_str) {
            Some("quit") => return None,
            Some("frame") => {
                let dt = command.get("dt").and_then(json_number).unwrap_or(0.0);
                let cadence = command.get("cadence").and_then(Json::as_str);
                self.stepper.server = command.get("server").and_then(json_number);
                let events = command.get("events").and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]);
                let reply = self.frame_with(lua, dt, cadence, events, command.get("presentation"));
                let reply = self.inspected(reply, command);
                self.with_output(reply, command)
            }
            Some("inspect") => self.inspected(json!({ "type": "inspect" }), command),
            Some("control") => {
                let path = command.get("path").cloned().unwrap_or(Json::Array(Vec::new()));
                let value = command.get("value").cloned().unwrap_or(Json::Null);
                self.control(lua, &path, &value)
            }
            Some("scene") => self.scene(lua),
            // What keeps removed UI alive (lua/leaks.rs)
            Some("leaks") => super::lua::leaks::report(lua, &self.engine).unwrap_or_else(|error| error_reply(&error)),
            other => {
                let name = match other {
                    Some(name) => name.to_string(),
                    None => command.get("cmd").map_or("nil".into(), |v| v.to_string()),
                };
                self.with_clipboard(json!({ "type": "error", "message": format!("unknown command {name}") }))
            }
        };
        Some(reply)
    }
}

/// tonumber of a command field
fn json_number(value: &Json) -> Option<f64> {
    match value {
        Json::Number(n) => n.as_f64(),
        Json::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn error_reply(error: &LuaError) -> Json {
    json!({ "type": "error", "message": scheduler::error_message(error) })
}

pub(crate) const PREFIX: &str = "@@R-INTERFACE ";

/// Luau's serializer writes an empty table as `{}`.
fn empty_arrays_as_objects(value: &mut Json) {
    match value {
        Json::Array(items) if items.is_empty() => *value = Json::Object(Map::new()),
        Json::Array(items) => items.iter_mut().for_each(empty_arrays_as_objects),
        Json::Object(map) => map.values_mut().for_each(empty_arrays_as_objects),
        _ => {}
    }
}

fn write_reply(out: &mut impl Write, buf: &mut Vec<u8>, mut reply: Json, flush: bool) -> std::io::Result<()> {
    empty_arrays_as_objects(&mut reply);
    buf.clear();
    buf.extend_from_slice(PREFIX.as_bytes());
    if let Err(e) = serde_json::to_writer(&mut *buf, &reply) {
        buf.clear();
        buf.extend_from_slice(PREFIX.as_bytes());
        let _ = write!(buf, "{{\"type\":\"error\",\"message\":\"{e}\"}}");
    }
    buf.push(b'\n');
    out.write_all(buf)?;
    if flush {
        out.flush()?;
    }
    Ok(())
}

fn scene_has_editable_images(scene: &Json) -> bool {
    scene
        .get("images")
        .and_then(Json::as_array)
        .is_some_and(|images| images.iter().any(|uri| uri.as_str().is_some_and(|s| s.contains("editable-images/"))))
}

fn strip_scene_volatile(scene: &mut Json) {
    if let Some(diagnostics) = scene.get_mut("diagnostics").and_then(Json::as_object_mut) {
        diagnostics.remove("timings");
        diagnostics.remove("hint");
    }
}

fn write_dedup_scene(out: &mut impl Write, buf: &mut Vec<u8>, prev_scene: &mut Option<Json>, mut reply: Json) -> std::io::Result<()> {
    empty_arrays_as_objects(&mut reply);
    let mut cur_scene = reply.get_mut("scene").map(Json::take).unwrap_or(Json::Null);
    strip_scene_volatile(&mut cur_scene);
    if !cur_scene.is_object() || scene_has_editable_images(&cur_scene) {
        *prev_scene = None;
        if let Some(obj) = reply.as_object_mut() {
            obj.insert("scene".into(), cur_scene);
        }
        buf.clear();
        buf.extend_from_slice(PREFIX.as_bytes());
        serde_json::to_writer(&mut *buf, &reply).map_err(std::io::Error::other)?;
        buf.push(b'\n');
        return out.write_all(buf);
    }
    let Some(prev_obj) = prev_scene.as_ref().and_then(Json::as_object) else {
        buf.clear();
        buf.extend_from_slice(PREFIX.as_bytes());
        buf.extend_from_slice(br#"{"type":"scene","scene":"#);
        serde_json::to_writer(&mut *buf, &cur_scene).map_err(std::io::Error::other)?;
        buf.extend_from_slice(b"}\n");
        out.write_all(buf)?;
        *prev_scene = Some(cur_scene);
        return Ok(());
    };
    let cur_obj = cur_scene.as_object().expect("checked object");
    let mut set = Map::new();
    let mut del: Vec<Json> = Vec::new();
    let mut nodes_patch: Option<Json> = None;
    for key in prev_obj.keys() {
        if !cur_obj.contains_key(key) {
            del.push(Json::String(key.clone()));
        }
    }
    for (key, cur_val) in cur_obj {
        if key == "nodes" {
            if let (Some(Json::Array(prev_nodes)), Json::Array(cur_nodes)) = (prev_obj.get("nodes"), cur_val) {
                let changed: Vec<usize> = (0..cur_nodes.len()).filter(|&i| prev_nodes.get(i) != Some(&cur_nodes[i])).collect();
                if changed.is_empty() && prev_nodes.len() == cur_nodes.len() {
                    continue;
                }
                if changed.len() * 2 <= cur_nodes.len() {
                    let items: Vec<Json> = changed.into_iter().map(|i| Json::Array(vec![Json::from(i), cur_nodes[i].clone()])).collect();
                    let mut np = Map::new();
                    np.insert("len".into(), Json::from(cur_nodes.len()));
                    np.insert("set".into(), Json::Array(items));
                    nodes_patch = Some(Json::Object(np));
                } else {
                    set.insert("nodes".into(), cur_val.clone());
                }
            } else if prev_obj.get("nodes") != Some(cur_val) {
                set.insert("nodes".into(), cur_val.clone());
            }
        } else if prev_obj.get(key) != Some(cur_val) {
            set.insert(key.clone(), cur_val.clone());
        }
    }
    if del.is_empty() && set.is_empty() && nodes_patch.is_none() {
        return out.write_all(b"@@R-INTERFACE {\"type\":\"scene\",\"same\":true}\n");
    }
    let mut patch = Map::new();
    if !del.is_empty() {
        patch.insert("del".into(), Json::Array(del));
    }
    if !set.is_empty() {
        patch.insert("set".into(), Json::Object(set));
    }
    if let Some(np) = nodes_patch {
        patch.insert("nodesPatch".into(), np);
    }
    let mut wrapped = Map::new();
    wrapped.insert("type".into(), Json::String("scene".into()));
    wrapped.insert("patch".into(), Json::Object(patch));
    buf.clear();
    buf.extend_from_slice(PREFIX.as_bytes());
    serde_json::to_writer(&mut *buf, &Json::Object(wrapped)).map_err(std::io::Error::other)?;
    buf.push(b'\n');
    out.write_all(buf)?;
    *prev_scene = Some(cur_scene);
    Ok(())
}

/// A batch live session whose `scene` replies carry the golden check's digest of each scene (golden.rs)
/// in place of the scene. `scenes`: the scene is sent with its digest all the same (the checker's check
/// of these digests against its own).
#[derive(Clone, Copy)]
pub struct SceneDigests<'a> {
    pub normalizer: &'a super::golden::Normalizer,
    pub scenes: bool,
}

/// The latest scene of a session answered with digests: the scene as it is written, its digest (or why
/// it has none here) and whether the scene itself went out
struct DigestedScene {
    scene: Json,
    digest: Result<String, String>,
    sent: bool,
}

/// A `scene` reply as the golden check's digest of its scene: `{"type":"scene","digest":hex}`, with
/// `"scene"` when the checker asked for the scenes too, or `{"type":"scene","undigested":why,"scene":
/// {...}}` for a scene whose digest is the checker's alone to make (golden.rs). The scene was exported
/// in full either way; one that equals the scene before it (timings aside) has that scene's digest.
fn write_digested_scene(out: &mut impl Write, buf: &mut Vec<u8>, last: &mut Option<DigestedScene>, digests: SceneDigests<'_>, mut reply: Json) -> std::io::Result<()> {
    empty_arrays_as_objects(&mut reply);
    let mut scene = reply.get_mut("scene").map(Json::take).unwrap_or(Json::Null);
    strip_scene_volatile(&mut scene);
    let digest = match last.take() {
        Some(previous) if previous.scene == scene => previous.digest,
        _ => digests.normalizer.session_scene_digest(&scene),
    };
    let sent = digests.scenes || digest.is_err();
    buf.clear();
    buf.extend_from_slice(PREFIX.as_bytes());
    match &digest {
        Ok(digest) => {
            buf.extend_from_slice(br#"{"type":"scene","digest":""#);
            buf.extend_from_slice(digest.as_bytes());
            buf.push(b'"');
        }
        Err(why) => {
            buf.extend_from_slice(br#"{"type":"scene","undigested":"#);
            serde_json::to_writer(&mut *buf, why).map_err(std::io::Error::other)?;
        }
    }
    if sent {
        buf.extend_from_slice(br#","scene":"#);
        serde_json::to_writer(&mut *buf, &scene).map_err(std::io::Error::other)?;
    }
    buf.extend_from_slice(b"}\n");
    out.write_all(buf)?;
    *last = Some(DigestedScene { scene, digest, sent });
    Ok(())
}

/// The last scene of a session answered with digests, which the checker records whole: sent at the end
/// (`{"type":"scene","last":true,"scene":{...}}`) when only its digest went out
fn write_last_scene(out: &mut impl Write, buf: &mut Vec<u8>, last: &Option<DigestedScene>) -> std::io::Result<()> {
    let Some(DigestedScene { scene, sent: false, .. }) = last else { return Ok(()) };
    buf.clear();
    buf.extend_from_slice(PREFIX.as_bytes());
    buf.extend_from_slice(br#"{"type":"scene","last":true,"scene":"#);
    serde_json::to_writer(&mut *buf, scene).map_err(std::io::Error::other)?;
    buf.extend_from_slice(b"}\n");
    out.write_all(buf)
}

/// Runs a fixed sequence of session commands (batch live sessions: cli.rs), streaming `@@R-INTERFACE ` reply
/// lines to stdout through a buffered writer. When `dedup_scenes` is set, consecutive `scene` replies
/// emit `"same":true` or minimal node patches while still running the full export on every frame; with
/// `digests`, they are the golden check's digests of the scenes instead ([`SceneDigests`]), from the
/// same full export. `tag`: a threaded batch job's (batch.rs `session_tag`), whose lines carry its id
/// and leave stdout free for the other jobs between them.
pub fn run_commands(lua: &Lua, session: &mut Session, commands: &[Json], dedup_scenes: bool, digests: Option<SceneDigests<'_>>, tag: Option<Option<u64>>) -> Result<(), String> {
    let stdout = std::io::stdout();
    let mut out: Box<dyn Write + '_> = match tag {
        Some(id) => Box::new(super::batch::SessionLines::new(id)),
        None => Box::new(std::io::BufWriter::with_capacity(64 * 1024, stdout.lock())),
    };
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut prev_scene: Option<Json> = None;
    let mut digested: Option<DigestedScene> = None;
    let ready = session.ready(lua).unwrap_or_else(|error| error_reply(&error));
    write_reply(&mut out, &mut buf, ready, false).map_err(|e| e.to_string())?;
    for command in commands {
        if !command.is_object() {
            write_reply(&mut out, &mut buf, json!({ "type": "error", "message": format!("bad command: {command}") }), false).map_err(|e| e.to_string())?;
            continue;
        }
        match (session.handle(lua, command), digests) {
            (Some(reply), Some(digests)) if reply.get("type").and_then(Json::as_str) == Some("scene") => {
                write_digested_scene(&mut out, &mut buf, &mut digested, digests, reply).map_err(|e| e.to_string())?;
            }
            (Some(reply), None) if dedup_scenes && reply.get("type").and_then(Json::as_str) == Some("scene") => {
                write_dedup_scene(&mut out, &mut buf, &mut prev_scene, reply).map_err(|e| e.to_string())?;
            }
            (Some(reply), _) => write_reply(&mut out, &mut buf, reply, false).map_err(|e| e.to_string())?,
            (None, _) => break,
        }
    }
    write_last_scene(&mut out, &mut buf, &digested).map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
}

/// The stdio session loop (runtime/session.luau without a native transport).
pub fn run_stdio(lua: &Lua, session: &mut Session) -> Result<(), String> {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut buf = Vec::with_capacity(64 * 1024);
    let ready = session.ready(lua).unwrap_or_else(|error| error_reply(&error));
    write_reply(&mut out, &mut buf, ready, true).map_err(|e| e.to_string())?;
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let command: Json = match super::lune_json::decode(line) {
            Ok(command @ Json::Object(_)) => command,
            _ => {
                write_reply(&mut out, &mut buf, json!({ "type": "error", "message": format!("bad command: {line}") }), true).map_err(|e| e.to_string())?;
                continue;
            }
        };
        match session.handle(lua, &command) {
            Some(reply) => write_reply(&mut out, &mut buf, reply, true).map_err(|e| e.to_string())?,
            None => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod dedup_tests {
    use super::*;

    /// A session answered with digests: each scene's digest (the one before's when only its timings
    /// changed), the scene itself where the checker must digest it or asked for it, and the last scene
    /// at the end when only its digest went out
    #[test]
    fn digested_scenes_carry_their_digest_and_the_scene_only_when_needed() {
        let normalizer = super::super::golden::Normalizer::from_job(&json!({ "folders": [], "literals": [] })).unwrap();
        let reply = |scene: &Json| json!({ "type": "scene", "time": 1, "scene": scene });
        let lines = |scenes: bool, replies: &[Json]| -> Vec<Json> {
            let (mut out, mut buf, mut last) = (Vec::new(), Vec::new(), None);
            for item in replies {
                write_digested_scene(&mut out, &mut buf, &mut last, SceneDigests { normalizer: &normalizer, scenes }, item.clone()).unwrap();
            }
            write_last_scene(&mut out, &mut buf, &last).unwrap();
            String::from_utf8(out).unwrap().lines().map(|line| serde_json::from_str(line.strip_prefix(PREFIX).unwrap()).unwrap()).collect()
        };
        let first = json!({ "nodes": [{ "id": 1, "children": [] }], "diagnostics": { "timings": { "total": 0.1 }, "output": [] } });
        let again = json!({ "nodes": [{ "id": 1, "children": [] }], "diagnostics": { "timings": { "total": 0.2 }, "hint": "x", "output": [] } });
        let moved = json!({ "nodes": [{ "id": 1, "children": [], "x": 2 }], "diagnostics": { "timings": { "total": 0.1 }, "output": [] } });
        let editable = json!({ "nodes": [], "images": ["C:/state/editable-images/7-1.png"] });
        // (empty arrays are written as objects, as every reply's are; the timings and the hint are no part)
        let written_first = json!({ "nodes": [{ "id": 1, "children": {} }], "diagnostics": { "output": {} } });
        let written_moved = json!({ "nodes": [{ "id": 1, "children": {}, "x": 2 }], "diagnostics": { "output": {} } });
        let digest = normalizer.session_scene_digest(&written_first).unwrap();
        let digest_moved = normalizer.session_scene_digest(&written_moved).unwrap();
        assert_ne!(digest, digest_moved);

        let written = lines(false, &[reply(&first), reply(&again), reply(&editable), reply(&moved)]);
        assert_eq!(written.len(), 5);
        assert_eq!(written[0], json!({ "type": "scene", "digest": digest }));
        assert_eq!(written[1], written[0]);
        assert_eq!(written[2], json!({ "type": "scene", "undigested": "the checker names a scene's editable images by their order", "scene": { "nodes": {}, "images": ["C:/state/editable-images/7-1.png"] } }));
        assert_eq!(written[3], json!({ "type": "scene", "digest": digest_moved }));
        assert_eq!(written[4], json!({ "type": "scene", "last": true, "scene": written_moved }));

        // A last scene the checker already has is not sent again
        let written = lines(false, &[reply(&first), reply(&editable)]);
        assert_eq!(written.len(), 2);
        let written = lines(true, &[reply(&first), reply(&moved)]);
        assert_eq!(written, vec![json!({ "type": "scene", "digest": digest, "scene": written_first }), json!({ "type": "scene", "digest": digest_moved, "scene": written_moved })]);
        assert!(lines(false, &[]).is_empty());
    }

    fn apply_patch(last: &mut Option<Json>, reply: &Json) -> Json {
        if reply.get("same").and_then(Json::as_bool) == Some(true) {
            return last.clone().expect("same without prior scene");
        }
        if let Some(patch) = reply.get("patch").and_then(Json::as_object) {
            let cur = last.as_mut().expect("patch without prior scene").as_object_mut().unwrap();
            if let Some(dels) = patch.get("del").and_then(Json::as_array) {
                for key in dels {
                    if let Some(k) = key.as_str() {
                        cur.remove(k);
                    }
                }
            }
            if let Some(sets) = patch.get("set").and_then(Json::as_object) {
                for (k, v) in sets {
                    cur.insert(k.clone(), v.clone());
                }
            }
            if let Some(np) = patch.get("nodesPatch").and_then(Json::as_object) {
                let len = np["len"].as_u64().unwrap() as usize;
                let nodes = cur.get_mut("nodes").and_then(Json::as_array_mut).unwrap();
                nodes.resize(len, Json::Null);
                for pair in np["set"].as_array().unwrap() {
                    let idx = pair[0].as_u64().unwrap() as usize;
                    nodes[idx] = pair[1].clone();
                }
            }
            return last.clone().unwrap();
        }
        let scene = reply["scene"].clone();
        *last = Some(scene.clone());
        scene
    }

    /// Rebuilding every scene emitted by `write_dedup_scene` (initial full scene, `"same":true`,
    /// `nodesPatch`, key additions/deletions, full `nodes` replacement, and editable-image fallback)
    /// must reproduce exact byte-for-byte JSON identical to the unpatched full scene.
    #[test]
    fn dedup_scene_patches_reconstruct_exact_full_scenes() {
        let frames = vec![
            json!({
                "type": "scene",
                "scene": {
                    "version": 1,
                    "nodes": [
                        {"id": 1, "x": 0},
                        {"id": 2, "x": 10},
                        {"id": 3, "x": 20},
                        {"id": 4, "x": 30}
                    ],
                    "extra": "initial",
                    "diagnostics": {"output": [], "timings": {"total": 0.1}, "hint": "ignore"}
                }
            }),
            // Identical except volatile timings/hint -> must emit "same": true
            json!({
                "type": "scene",
                "scene": {
                    "version": 1,
                    "nodes": [
                        {"id": 1, "x": 0},
                        {"id": 2, "x": 10},
                        {"id": 3, "x": 20},
                        {"id": 4, "x": 30}
                    ],
                    "extra": "initial",
                    "diagnostics": {"output": [], "timings": {"total": 0.9}, "hint": "different"}
                }
            }),
            // Small node change + key delete + key add -> nodesPatch + del + set
            json!({
                "type": "scene",
                "scene": {
                    "version": 1,
                    "nodes": [
                        {"id": 1, "x": 0},
                        {"id": 2, "x": 15},
                        {"id": 3, "x": 20},
                        {"id": 4, "x": 30}
                    ],
                    "added": true,
                    "diagnostics": {"output": []}
                }
            }),
            // Nodes shrink
            json!({
                "type": "scene",
                "scene": {
                    "version": 1,
                    "nodes": [
                        {"id": 1, "x": 0},
                        {"id": 2, "x": 15}
                    ],
                    "added": true,
                    "diagnostics": {"output": []}
                }
            }),
            // >50% nodes changed -> full nodes replacement in patch.set
            json!({
                "type": "scene",
                "scene": {
                    "version": 1,
                    "nodes": [
                        {"id": 10, "x": 100},
                        {"id": 20, "x": 200}
                    ],
                    "added": true,
                    "diagnostics": {"output": []}
                }
            }),
            // Editable image scene -> must emit full scene and reset prev_scene
            json!({
                "type": "scene",
                "scene": {
                    "version": 1,
                    "images": ["editable-images/123-0.png"],
                    "nodes": [{"id": 10, "x": 100}],
                    "diagnostics": {"output": []}
                }
            }),
            // Next frame after editable image -> full scene again
            json!({
                "type": "scene",
                "scene": {
                    "version": 1,
                    "nodes": [{"id": 10, "x": 100}],
                    "diagnostics": {"output": []}
                }
            }),
        ];

        let mut wire = Vec::new();
        let mut buf = Vec::new();
        let mut prev_scene = None;
        let mut expected_scenes = Vec::new();
        for frame in &frames {
            let mut expected = frame.clone();
            empty_arrays_as_objects(&mut expected);
            let mut scene = expected["scene"].clone();
            strip_scene_volatile(&mut scene);
            expected_scenes.push(scene);
            write_dedup_scene(&mut wire, &mut buf, &mut prev_scene, frame.clone()).unwrap();
        }
        let text = String::from_utf8(wire).unwrap();
        let replies: Vec<Json> = text
            .lines()
            .map(|line| serde_json::from_str(line.strip_prefix(PREFIX).expect("@@R-INTERFACE prefix")).unwrap())
            .collect();
        assert_eq!(replies.len(), frames.len());
        assert_eq!(replies[1]["same"], json!(true), "identical frame should emit same:true");
        assert!(replies[2]["patch"]["nodesPatch"].is_object(), "small node edit should emit nodesPatch");
        assert!(replies[5]["scene"].is_object(), "editable-images scene must emit full scene");
        assert!(replies[6]["scene"].is_object(), "frame after editable-images must emit full scene");

        let mut reconstructed_state = None;
        for (idx, (reply, expected)) in replies.iter().zip(expected_scenes.iter()).enumerate() {
            let actual = apply_patch(&mut reconstructed_state, reply);
            assert_eq!(
                serde_json::to_string(&actual).unwrap(),
                serde_json::to_string(expected).unwrap(),
                "frame {idx} reconstructed scene diverged from full scene"
            );
        }
    }
}

/// What marks a session's scene dirty ([`Session::screen_changed`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DirtyRule {
    /// A change outside the 3D world, the LayerCollectors' contents, Lighting and what lies outside the DataModel, or one
    /// the retained cache marks in the roots the export draws, not only inside a hidden GuiObject
    World,
    /// `R_INTERFACE_SESSION_DIRTY_ALL=1`: every change, as before the world's changes were left out
    All,
    /// `R_INTERFACE_SESSION_DIRTY_CHECK=1`: as `World`, and a frame only `All` marks is built too and reported when it changed
    /// the export ([`Session::dirty_mismatches`])
    Check,
}

/// Whether a built frame's reply prints why the screen GUI was built (`R_INTERFACE_SESSION_BUILT_WHY=1`)
fn explaining() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("R_INTERFACE_SESSION_BUILT_WHY").is_ok_and(|value| value == "1"))
}

impl DirtyRule {
    fn from_env() -> DirtyRule {
        if super::env::var("R_INTERFACE_SESSION_DIRTY_ALL").as_deref() == Some("1") {
            DirtyRule::All
        } else if super::env::var("R_INTERFACE_SESSION_DIRTY_CHECK").as_deref() == Some("1") {
            DirtyRule::Check
        } else {
            DirtyRule::World
        }
    }
}

/// Which instances a session's dirty flag leaves out: strictly inside the 3D world (under Workspace, not Workspace itself)
/// or a LayerCollector, Lighting and what lies under it, and instances outside the DataModel; remembered until an
/// instance moves or is freed (only that changes it): a session's dirty hooks ask it of every change.
#[derive(Clone)]
struct WorldWatch(Rc<WorldWatchState>);

struct WorldWatchState {
    /// The engine's Workspace (none before the engine started: nothing is inside then)
    workspace: Option<super::InstanceId>,
    /// The DataModel: an instance with another topmost ancestor is drawn by nothing
    game: Option<super::InstanceId>,
    /// Lighting: the world's look (sky, atmosphere, post effects), which r-object draws; the screen GUI reads none of it
    lighting: Option<super::InstanceId>,
    /// LayerCollector: a ScreenGui's, SurfaceGui's or BillboardGui's contents are left to the retained cache's marks
    layer_collector: Option<super::ClassId>,
    reflection: std::sync::Arc<super::Reflection>,
    known: std::cell::RefCell<rustc_hash::FxHashMap<super::InstanceId, bool>>,
    /// What the screen reads of the world: Roblox's own health bar, a Humanoid's Health and MaxHealth (chrome.rs)
    humanoid: Option<super::ClassId>,
    health: Option<super::NameId>,
    max_health: Option<super::NameId>,
}

impl WorldWatch {
    fn new(engine: &Rc<Engine>) -> WorldWatch {
        let game = engine.state.borrow().collection.game;
        let workspace = game.and_then(|game| super::services::find_service(engine, game, "Workspace"));
        let lighting = game.and_then(|game| super::services::find_service(engine, game, "Lighting"));
        let reflection = &engine.reflection;
        WorldWatch(Rc::new(WorldWatchState {
            workspace,
            game,
            lighting,
            layer_collector: reflection.class_id("LayerCollector"),
            reflection: reflection.clone(),
            known: Default::default(),
            humanoid: reflection.class_id("Humanoid"),
            health: reflection.name_id("Health"),
            max_health: reflection.name_id("MaxHealth"),
        }))
    }

    /// Whether a change of `name` on `id` inside the world is one the screen shows all the same: a Humanoid's Health or
    /// MaxHealth, which Roblox's own health bar reads (chrome.rs follows the local character's).
    fn shown_on_screen(&self, state: &super::State, id: super::InstanceId, name: super::NameId) -> bool {
        (Some(name) == self.0.health || Some(name) == self.0.max_health) && self.is_humanoid(state, id)
    }

    /// Whether `id` is a Humanoid (one coming into or leaving a character changes what the health bar follows).
    fn is_humanoid(&self, state: &super::State, id: super::InstanceId) -> bool {
        self.0.humanoid.is_some() && state.dom.get(id).is_some_and(|instance| Some(instance.class) == self.0.humanoid)
    }

    /// Whether a change of `id` is left to the retained cache's marks of what the screen draws: `id` lies strictly under
    /// Workspace or a LayerCollector, is Lighting or lies under it, or lies outside the DataModel.
    fn left_out(&self, state: &super::State, id: super::InstanceId) -> bool {
        if Some(id) == self.0.lighting {
            return true;
        }
        if let Some(&known) = self.0.known.borrow().get(&id) {
            return known;
        }
        let mut node = state.dom.get(id).and_then(|instance| instance.parent);
        let (mut inside, mut top) = (false, id);
        while let Some(current) = node {
            if Some(current) == self.0.workspace || Some(current) == self.0.lighting || self.is_layer(state, current) {
                inside = true;
                break;
            }
            top = current;
            node = state.dom.get(current).and_then(|instance| instance.parent);
        }
        // (outside the DataModel: a tween, a GUI built before it is parented, which comes in as a change of the tree)
        inside |= self.0.game.is_some_and(|game| top != game);
        self.0.known.borrow_mut().insert(id, inside);
        inside
    }

    /// Whether `id` is Workspace or a LayerCollector, or is left out ([`WorldWatch::left_out`]: a parent an instance moved
    /// from or to).
    fn left_out_or_at(&self, state: &super::State, id: super::InstanceId) -> bool {
        Some(id) == self.0.workspace || self.is_layer(state, id) || self.left_out(state, id)
    }

    /// Whether `id` is a LayerCollector
    fn is_layer(&self, state: &super::State, id: super::InstanceId) -> bool {
        self.0.layer_collector.is_some_and(|class| state.dom.get(id).is_some_and(|instance| self.0.reflection.class(instance.class).is_a(class)))
    }

    fn forget(&self) {
        let mut known = self.0.known.borrow_mut();
        if !known.is_empty() {
            known.clear();
        }
    }
}

/// The process's private bytes as a reply reports them: measured again once [`ProcessBytes::EVERY`] passed since the last
/// measurement (every time under `R_INTERFACE_MEMTRACE`, whose reports read them beside the live counts, and under
/// `R_INTERFACE_PROCESS_BYTES_EVERY_FRAME=1`, as every reply did before).
#[derive(Default)]
struct ProcessBytes(std::cell::Cell<Option<(Instant, Option<u64>)>>);

impl ProcessBytes {
    const EVERY: std::time::Duration = std::time::Duration::from_millis(500);

    fn every_reply() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("R_INTERFACE_PROCESS_BYTES_EVERY_FRAME").is_ok_and(|value| value == "1"))
    }

    fn get(&self) -> Option<u64> {
        if let Some((at, private)) = self.0.get()
            && at.elapsed() < Self::EVERY
            && !crate::memtrace::reporting()
            && !Self::every_reply()
        {
            return private;
        }
        let private = crate::memtrace::process_bytes().map(|(private, _)| private);
        self.0.set(Some((Instant::now(), private)));
        private
    }
}

