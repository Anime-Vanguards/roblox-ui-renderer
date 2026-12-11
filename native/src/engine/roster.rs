//! Several players' screens in one loopback run: `--mode play --run-context loopback --client-profile <roster>` (a JSON array of
//! client profiles, the emulator's launch.rs). Every roster entry is a real client of the one server, each an engine of its own
//! with r-interface's GUI layer, laid out at its own profile's viewport and device (the emulator's loopback.rs `start_others`). The
//! story or fixture mounts on the first entry, the run's own client; the harness's `Client(Context)` runs on every client and
//! its `Server(Context)` once, in the order an `r-engine run` starts them (record/run.rs `begin_session`); without a harness the
//! place's own scripts boot on each side.
//!
//! One `--actions` timeline drives the session, its clock the server's from the join (so the others go on when the first
//! client leaves and its clock stops): an action's `client` names the player (a user id) whose client it goes to, the first
//! when it names none. Actions at the same moment go in list order. A click, drag or wheel at a node finds the node in its
//! client's own layout, and each event it becomes goes to that client. `--render-client <userId>` picks the client whose
//! screen the scene (and PNG) shows, the first by default: another client's is every enabled ScreenGui of its PlayerGui and
//! CoreGui (layers.rs `screen_layers`). The scene's `diagnostics.output` holds every side's lines in the order written, each
//! client's with `side: "client"` and its `userId`, the server's with `side: "server"`.
//!
//! The harness's entries are kept to the last frame: one that fails after a yield (a late assertion on another client's
//! screen) fails the run. A run of one client (a roster of one included) runs as before, none of this.

use std::{collections::VecDeque, rc::Rc};

use mlua::prelude::*;
use serde_json::{Map, Value as Json};

use super::{Engine, GuiEngine, Options, export, record::run::SessionCalls, scheduler};

/// What `--render-client` and an action's `client` name: a player by user id. `what` names the option or the action for an
/// error that lists the run's clients.
fn check_id(id: f64, ids: &[f64], what: &str) -> Result<(), String> {
    if ids.contains(&id) {
        return Ok(());
    }
    let listed: Vec<String> = ids.iter().map(|id| format!("{id}")).collect();
    Err(format!("{what}: no client of the run is user {id} (its clients: {})", listed.join(", ")))
}

/// The user ids of a run's clients, in roster order: the run's own client's, then a roster's others
pub fn ids(options: &Options) -> Vec<f64> {
    std::iter::once(options.profile.identity.user_id()).chain(options.roster.iter().map(|profile| profile.identity.user_id())).collect()
}

/// `--render-client` and the actions' `client` fields (`actions`, checked), checked before anything boots: each needs a loopback
/// run and names one of its clients (`options`, as prepared: its profile and roster)
pub fn check_selectors(render_client: Option<f64>, actions: Option<&[Json]>, options: &Options) -> Result<(), String> {
    let loopback = options.run_context == super::RunContext::Loopback;
    let ids = ids(options);
    if let Some(id) = render_client {
        if !loopback {
            return Err("--render-client picks a client of a loopback run: pass --mode play --run-context loopback".into());
        }
        check_id(id, &ids, "--render-client")?;
    }
    for (index, action) in actions.unwrap_or_default().iter().enumerate() {
        let Some(id) = action.get("client").and_then(Json::as_f64) else { continue };
        let kind = action.get("type").and_then(Json::as_str).unwrap_or("");
        if !loopback {
            return Err(format!("--actions[{index}] ({kind}): `client` picks a client of a loopback run: pass --mode play --run-context loopback"));
        }
        check_id(id, &ids, &format!("--actions[{index}] ({kind}) client"))?;
    }
    Ok(())
}

/// A session of several clients in progress: the harness's entries, the timeline's zero and the client captured
pub struct Session {
    /// The harness's entries (the emulator's begin_session), checked once after the last frame
    calls: std::cell::RefCell<Option<SessionCalls>>,
    /// The server's clock when the players joined
    joined_at: f64,
    /// The client whose screen is captured: its place in the roster
    render: usize,
}

/// The session's clients in roster order (the first, the story's, then the others): each one's VM, engine and user id
fn clients(lua: &Lua, engine: &Rc<Engine>) -> Vec<(Lua, Rc<Engine>, f64)> {
    let first = (lua.clone(), engine.clone(), engine.options.profile.identity.user_id());
    std::iter::once(first).chain(engine.other_clients().into_iter().map(|(lua, engine)| {
        let id = engine.options.profile.identity.user_id();
        (lua, engine, id)
    }))
    .collect()
}

/// Whether a client's player has left (Context.Leave): it steps no more
fn left(engine: &Engine) -> bool {
    engine.loopback().is_some_and(|endpoint| endpoint.bridge.left.get())
}

/// The server's clock
fn server_now(engine: &Engine) -> f64 {
    engine.peer_server().map_or(0.0, |(_, server)| server.state.borrow().sched.now)
}

impl Session {
    /// The session of a story's client `engine` (its VM `lua`) once it is linked to its server: the roster's other clients
    /// (`options.roster`, the run's options as prepared) started with r-interface's GUI layer and linked, the server's part of
    /// `harness` started and the players joined, then each client's part (the emulator's `begin_session`). `draw_scale`: the
    /// story's (`--glyph-scale`), each client's too. `render_client`: the client captured (checked: [`check_selectors`]).
    pub fn begin(lua: &Lua, engine: &Rc<Engine>, options: &Options, latency: u32, harness: Option<&std::path::Path>, draw_scale: Option<f64>, render_client: Option<f64>) -> Result<Session, String> {
        super::loopback::start_others(&super::new_engine, options, engine, latency, &|_, _| {})?;
        for (_, other) in engine.other_clients() {
            other.gui().draw_scale.set(draw_scale);
        }
        let frame = engine.state.borrow().sched.frame_duration;
        let frame = if frame > 0.0 { frame } else { 1.0 / 60.0 };
        let calls = super::record::run::begin_session(lua, engine, harness, frame, 600)?;
        let ids = ids(options);
        let render = render_client.and_then(|id| ids.iter().position(|known| *known == id)).unwrap_or(0);
        Ok(Session { calls: std::cell::RefCell::new(Some(calls)), joined_at: server_now(engine), render })
    }

    /// The timeline's clock: the server's seconds since the join
    fn now(&self, engine: &Engine) -> f64 {
        server_now(engine) - self.joined_at
    }

    /// Steps the session (the server, then each client that has not left: the emulator's step_pair) until its clock reaches
    /// `at`
    fn step_to(&self, lua: &Lua, engine: &Rc<Engine>, at: f64) -> LuaResult<()> {
        while self.now(engine) + 1e-9 < at {
            scheduler::step(lua, engine, None)?;
        }
        Ok(())
    }

    /// The run's frames to `until` (seconds from the join), dispatching each of `actions` (`--actions`, checked) to its client
    /// as the clock reaches it ([`super::story::Timeline`]'s rules, by the session's clock). An action whose node is not found,
    /// or whose client has left by then, is skipped, and the run fails at the end with every such error.
    pub fn run(&self, lua: &Lua, engine: &Rc<Engine>, actions: Vec<Json>, until: f64) -> LuaResult<()> {
        let clients = clients(lua, engine);
        // (one timeline: in time order, actions at the same moment in list order)
        let time = |action: &Json| action.get("t").and_then(Json::as_f64).unwrap_or(0.0);
        let mut order: Vec<(usize, Json)> = actions.into_iter().enumerate().collect();
        order.sort_by(|a, b| time(&a.1).total_cmp(&time(&b.1)));
        let destination = |action: &Json| match action.get("client").and_then(Json::as_f64) {
            Some(id) => clients.iter().position(|(_, _, known)| *known == id),
            None => Some(0),
        };
        let mut queue: VecDeque<(f64, usize, usize, Json)> = VecDeque::new();
        let mut failures: Vec<String> = Vec::new();
        let label = |index: usize, action: &Json, at: f64| format!("--actions[{index}] ({} at t={at})", action.get("type").and_then(Json::as_str).unwrap_or(""));
        let dispatch = |client: usize, event: &Json| -> LuaResult<()> {
            let (lua, engine, _) = &clients[client];
            match super::input::get(engine) {
                Some(input) => input.dispatch(lua, engine, event),
                None => Ok(()),
            }
        };
        // (the expanded events due by `to`: each at its own moment, at most `until`, to the client its action named)
        let drain = |queue: &mut VecDeque<(f64, usize, usize, Json)>, failures: &mut Vec<String>, to: f64| -> LuaResult<()> {
            while queue.front().is_some_and(|(at, ..)| *at <= to) {
                let (at, index, client, event) = queue.pop_front().unwrap();
                let at = at.min(until);
                if at > self.now(engine) {
                    self.step_to(lua, engine, at)?;
                }
                if left(&clients[client].1) {
                    failures.push(format!("--actions[{index}]: its {} at t={at} went to user {}, who has left", event.get("type").and_then(Json::as_str).unwrap_or("event"), clients[client].2));
                    continue;
                }
                dispatch(client, &event)?;
            }
            Ok(())
        };
        for (index, action) in order {
            let at = time(&action).min(until);
            drain(&mut queue, &mut failures, at)?;
            if at > self.now(engine) {
                self.step_to(lua, engine, at)?;
            }
            let Some(client) = destination(&action) else {
                failures.push(format!("{}: no client of the run is user {}", label(index, &action, at), action["client"]));
                continue;
            };
            if left(&clients[client].1) {
                failures.push(format!("{}: user {} has left", label(index, &action, at), clients[client].2));
                continue;
            }
            if !super::input::actions::is_compound(&action) {
                dispatch(client, &action)?;
                continue;
            }
            let now = self.now(engine);
            match super::input::actions::expand(&clients[client].1, &action, now) {
                Ok(events) => {
                    for (at, event) in events {
                        let position = queue.iter().position(|(queued, ..)| *queued > at).unwrap_or(queue.len());
                        queue.insert(position, (at, index, client, event));
                    }
                    drain(&mut queue, &mut failures, now)?;
                }
                Err(error) => failures.push(format!("{} on user {}: {error}", label(index, &action, at), clients[client].2)),
            }
        }
        drain(&mut queue, &mut failures, f64::INFINITY)?;
        self.step_to(lua, engine, until)?;
        if failures.is_empty() { Ok(()) } else { Err(LuaError::runtime(failures.join("; "))) }
    }

    /// The run's frames to `until` with no actions
    pub fn run_until(&self, lua: &Lua, engine: &Rc<Engine>, until: f64) -> LuaResult<()> {
        self.step_to(lua, engine, until)
    }

    /// After the last frame: the first harness entry that failed, on any side (each failed entry's error line on its side), and a
    /// captured client that has left (its screen is gone); None when neither
    pub fn finish(&self, lua: &Lua, engine: &Rc<Engine>) -> Result<Option<String>, String> {
        let calls = self.calls.borrow_mut().take();
        let mut failure = match calls {
            Some(calls) => calls.finish()?,
            None => None,
        };
        let clients = clients(lua, engine);
        if let Some((_, captured, id)) = clients.get(self.render)
            && left(captured)
        {
            let message = format!("the captured client, user {id}, has left: its screen is gone (--render-client picks another)");
            engine.output("error", message.clone(), None);
            failure.get_or_insert(message);
        }
        Ok(failure)
    }

    /// The engine whose screen is captured when it is not the story's own (`--render-client` names another client)
    pub fn view(&self, engine: &Rc<Engine>) -> Option<Rc<Engine>> {
        (self.render > 0).then(|| engine.other_clients().into_iter().nth(self.render - 1).map(|(_, engine)| engine)).flatten()
    }
}

/// The scene's `diagnostics.output` of a session: every side's lines in the order written (the story's client holds them all),
/// each as a run of one client writes it, a client's with `side` and `userId`, the server's with `side`
pub fn output(engine: &Engine) -> Json {
    let state = engine.state.borrow();
    let lines: Vec<Json> = state
        .output
        .entries
        .iter()
        .map(|entry| {
            let mut line = Map::new();
            line.insert("kind".into(), Json::from(entry.kind));
            line.insert("message".into(), Json::from(entry.message.clone()));
            line.insert("time".into(), export::number(entry.time));
            if let Some(trace) = &entry.trace {
                line.insert("trace".into(), Json::from(trace.clone()));
            }
            if let Some(side) = entry.side {
                line.insert("side".into(), Json::from(side));
            }
            if let Some(user_id) = entry.user_id {
                line.insert("userId".into(), Json::from(user_id));
            }
            Json::Object(line)
        })
        .collect();
    // (Lune's encoder writes an empty list as `{}`, as the rest of the scene)
    if lines.is_empty() { Json::Object(Map::new()) } else { Json::Array(lines) }
}
