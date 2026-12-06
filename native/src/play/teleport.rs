//! Teleports in `rur play` (docs/play.md "Teleports"): the place a game's server sends the player to opens, as a Roblox client
//! arrives there.
//!
//! The run's server answers its scripts' requests through a handler of rur's (the emulator's `Context.OnRequest`, installed
//! before the place's scripts start: teleport.luau). The launcher's `--requests` module answers first (a stand-in for a web
//! service the game calls over HttpService, say). Then a `TeleportService:TeleportAsync` whose players include the playing one
//! goes through, as the emulator's teleport with a handler does (`ReserveServer` too, where the run plays a project's places),
//! and is followed: a frame after it came
//! back the place closes and the project's place whose place id is the teleport's opens with the same options. The player
//! arrives as a teleport brings it: the client profile's `game.placeId` and `game.privateServerId` are the target's, and its
//! `joinData` holds the source place, the players teleported together and their teleport data (`Player:GetJoinData()` on the
//! new server, `TeleportService:GetLocalPlayerTeleportData()` on the client). Any other teleport request (a place id no place
//! of the project has, a teleport without the playing player, `ReserveServer` in a run of no project's places) gets the
//! answer a play run's server gives with no handler of rur play's: Studio's for a session that reaches no web
//! (engine/cli.rs `studio_teleports`). The request raises, and where the options name a reserved server `OnTeleport`
//! (Failed) and `TeleportInitFailed` fire.
//!
//! A place's id is the game's own data, read as the engine reads it for a run of that place: rur.json's `placeIds` for the
//! place's root, else the Studio project's `studioPlaceId`. Only a project's places are candidates (`--project` and its
//! places); a place file or a Rojo project file has no others.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

use mlua::prelude::*;
use serde_json::{Value, json};

use super::Options;
use crate::engine::{self, Engine};

/// The handler's Luau (the launcher's module first, then the teleport)
const HANDLER: &str = include_str!("teleport.luau");

/// A teleport the server let through for the playing player
#[derive(Clone, Debug, PartialEq)]
pub struct Teleport {
    /// The place id it goes to, and the project's place of that id (`--place`)
    pub place_id: f64,
    pub place: String,
    /// The user ids of the players it takes, the playing player's among them
    pub members: Vec<f64>,
    /// The private server the player arrives in: its `game.PrivateServerId` ("" for a public server)
    pub private_server_id: String,
    /// The options' teleport data, as JSON
    pub teleport_data: Option<Value>,
}

/// The run's teleports: the playing player's, the project's places by place id (read at the first teleport), and the one
/// asked for, with the frames stepped since
pub struct Teleports {
    options: Options,
    player: RefCell<f64>,
    places: RefCell<Option<Vec<(String, f64)>>>,
    pending: RefCell<Option<(Teleport, u32)>>,
}

impl Teleports {
    pub fn new(options: &Options) -> Rc<Teleports> {
        Rc::new(Teleports { options: options.clone(), player: RefCell::new(0.0), places: RefCell::new(None), pending: RefCell::new(None) })
    }

    /// Installs the request handler on a loopback pair's `server` (its VM `lua`), before its scripts start: the
    /// `--requests` module's handler first, then the teleports
    pub fn install(self: &Rc<Self>, lua: &Lua, server: &Rc<Engine>) -> Result<(), String> {
        *self.player.borrow_mut() = server.profile().identity.user_id();
        let requests = match &self.options.requests {
            Some(file) => Some(load_requests(lua, server, file)?),
            None => None,
        };
        let teleports = self.clone();
        let teleported = lua
            .create_function(move |_, (place_id, ids, code, server, data): (f64, Vec<f64>, String, String, Option<String>)| Ok(teleports.asked(place_id, ids, &code, &server, data.as_deref())))
            .map_err(|error| error.to_string())?;
        let teleports = self.clone();
        let reachable = lua.create_function(move |_, ()| Ok(!teleports.places().is_empty())).map_err(|error| error.to_string())?;
        let studio = engine::cli::studio_teleports(lua)?;
        let arguments = vec![requests.map_or(LuaValue::Nil, LuaValue::Function), LuaValue::Function(teleported), LuaValue::Function(reachable), LuaValue::Function(studio)];
        let handler = run_module(lua, server, HANDLER, "=rur.play.teleport", LuaMultiValue::from_vec(arguments))?;
        let LuaValue::Function(handler) = handler else { return Err("rur play's request handler is no function".into()) };
        let on_request = engine::lua::stubs::on_request(lua).ok_or("the server takes no request handler (Context.OnRequest)")?;
        on_request.call::<()>(handler).map_err(|error| error.to_string())
    }

    /// The project's places by place id, read once
    fn places(&self) -> Vec<(String, f64)> {
        self.places.borrow_mut().get_or_insert_with(|| project_places(&self.options)).clone()
    }

    /// A TeleportAsync the server's scripts asked for: whether it goes through (followed: the playing player is in it and a
    /// place of the project has its place id; or another is followed already). Else it gets Studio's answer.
    fn asked(&self, place_id: f64, ids: Vec<f64>, code: &str, server: &str, data: Option<&str>) -> bool {
        if !ids.contains(&*self.player.borrow()) {
            return false;
        }
        if self.pending.borrow().is_some() {
            return true;
        }
        let places = self.places();
        let Some((place, _)) = places.iter().find(|(_, id)| *id == place_id) else {
            let known: Vec<String> = places.iter().map(|(name, id)| format!("{name} {id}")).collect();
            eprintln!(
                "rur play: a teleport to place id {place_id} fails as with no web: no place of the project has it ({})",
                if known.is_empty() { "the run plays no project's place".to_string() } else { format!("its places: {}", known.join(", ")) }
            );
            return false;
        };
        let private_server_id = match (code, server) {
            ("", "") => String::new(),
            ("", "new") => private_server_id(&format!("new {place_id}")),
            ("", given) => given.to_string(),
            (code, _) => private_server_id(code),
        };
        let teleport = Teleport { place_id, place: place.clone(), members: ids, private_server_id, teleport_data: data.and_then(|text| serde_json::from_str(text).ok()) };
        *self.pending.borrow_mut() = Some((teleport, 0));
        true
    }

    /// The teleport to follow now, if one was asked for a frame before the last ([`super::Play::step`] asks after each frame)
    pub fn ready(&self) -> Option<Teleport> {
        let mut pending = self.pending.borrow_mut();
        let (_, frames) = pending.as_mut()?;
        *frames += 1;
        if *frames < 2 {
            return None;
        }
        pending.take().map(|(teleport, _)| teleport)
    }
}

/// A reserved server's private server id, from its access code: an id shaped as Roblox's (a GUID), the same for one code
fn private_server_id(code: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in code.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}", hash >> 32, (hash >> 16) & 0xffff, (hash >> 4) & 0xfff, hash & 0xfff, hash & 0xffff_ffff_ffff)
}

/// The launcher's `--requests` module: a Luau file that returns its handler, `function(Request)`, run on the server as a
/// ModuleScript of its own (`game` and the services as the place's scripts have them)
fn load_requests(lua: &Lua, server: &Rc<Engine>, file: &Path) -> Result<LuaFunction, String> {
    let source = std::fs::read_to_string(file).map_err(|error| format!("--requests {}: {error}", file.display()))?;
    match run_module(lua, server, &source, &format!("@{}", file.display()), LuaMultiValue::new())? {
        LuaValue::Function(handler) => Ok(handler),
        other => Err(format!("--requests {}: the module returns its handler, a function(Request), not {}", file.display(), other.type_name())),
    }
}

/// Runs `source` on `engine` as a ModuleScript's code at a game script's identity: what it returns
fn run_module(lua: &Lua, engine: &Rc<Engine>, source: &str, name: &str, args: LuaMultiValue) -> Result<LuaValue, String> {
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").ok_or("no ModuleScript class")?;
        engine::instance::create_named(&mut state, &engine.reflection, class, "Requests")
    };
    let env = engine::lua::modules::environment(lua, engine, script).map_err(|error| error.to_string())?;
    let function = lua.load(source).set_name(name).set_environment(env).into_function().map_err(|error| format!("{name}: {error}"))?;
    let call = engine::lua::globals::call(lua, engine, function, args).map_err(|error| error.to_string())?;
    match call.outcome().map_err(|error| error.to_string())? {
        engine::lua::globals::CallOutcome::Finished(values) => Ok(values.into_iter().next().unwrap_or(LuaValue::Nil)),
        engine::lua::globals::CallOutcome::Pending => Err(format!("{name}: the module yielded before it returned")),
        engine::lua::globals::CallOutcome::Failed(message, _) => Err(message),
    }
}

/// The places a teleport of a run of `options` can open, by name (`--place`), with their place ids
fn project_places(options: &Options) -> Vec<(String, f64)> {
    let base = without(&options.engine, &["--place", "--place-id", "--client-profile", "--snapshot"]);
    // (a place file's run, a Rojo project file's or mounts alone: no project, no other place)
    if ["--rojo", "--roots", "--mount"].iter().any(|name| given(&options.engine, name)) {
        return Vec::new();
    }
    let Ok(args) = engine::cli::parse_command(&base) else { return Vec::new() };
    let repo = args.repo.as_ref().map(PathBuf::from).unwrap_or_else(engine::default_repo);
    let project = args.project.as_ref().map(PathBuf::from).or_else(|| crate::paths::is_standalone().then(|| crate::paths::default_project(&repo)));
    let names: Vec<String> = project.iter().flat_map(|project| crate::places::places(project)).map(|place| place.name).collect();
    let mut places = Vec::new();
    for name in names {
        let mut words = base.clone();
        words.extend(["--place".to_string(), name.clone()]);
        let id = engine::cli::parse_command(&words).and_then(|args| engine::cli::prepare(&args)).ok().and_then(|prepared| prepared.options.profile.game.place_id);
        if let Some(id) = id.filter(|id| *id > 0.0) {
            places.push((name, id));
        }
    }
    places
}

/// Whether `words` give option `name` (`--name value` or `--name=value`)
fn given(words: &[String], name: &str) -> bool {
    words.iter().any(|word| word == name || word.starts_with(&format!("{name}=")))
}

/// `words` without option `names` and their values
fn without(words: &[String], names: &[&str]) -> Vec<String> {
    let mut kept = Vec::new();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if names.contains(&word.as_str()) {
            words.next();
        } else if !names.iter().any(|name| word.starts_with(&format!("{name}="))) {
            kept.push(word.clone());
        }
    }
    kept
}

/// A whole number as JSON's integer (an id), anything else as it is
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 { json!(value as i64) } else { json!(value) }
}

impl Options {
    /// The options of the run a teleport opens: these, but the target's place (`--place`), its snapshots (`--snapshot
    /// <place>=<file>`; the start place's plain `--snapshot`s stay behind) and a client profile layer of what the player
    /// arrives with: `game.placeId` and `game.privateServerId` the target's, `joinData` the source place and game, the players
    /// teleported together and their teleport data (`source`: the place it leaves, `source_game`: its game id)
    pub fn teleported(&self, teleport: &Teleport, source: f64, source_game: f64) -> Options {
        // (the layer the run arrived with by a teleport goes: this one's replaces it)
        let mut engine = Vec::new();
        let mut words = self.engine.iter().peekable();
        while let Some(word) = words.next() {
            if word == "--client-profile" && self.arrived.is_some() && words.peek().map(|text| text.as_str()) == self.arrived.as_deref() {
                words.next();
            } else {
                engine.push(word.clone());
            }
        }
        let mut engine = without(&engine, &["--place", "--place-id", "--snapshot"]);
        engine.extend(["--place".to_string(), teleport.place.clone()]);
        for (place, file) in &self.place_snapshots {
            if *place == teleport.place {
                engine.extend(["--snapshot".to_string(), file.clone()]);
            }
        }
        let mut join = json!({ "SourcePlaceId": number(source), "SourceGameId": number(source_game), "Members": teleport.members.iter().map(|id| number(*id)).collect::<Vec<_>>() });
        if let Some(data) = &teleport.teleport_data {
            join["TeleportData"] = data.clone();
        }
        let layer = json!({ "game": { "placeId": number(teleport.place_id), "privateServerId": teleport.private_server_id }, "joinData": join }).to_string();
        engine.extend(["--client-profile".to_string(), layer.clone()]);
        Options { engine, arrived: Some(layer), ..self.clone() }
    }
}

/// Splits `--snapshot <place>=<file>` (a place's snapshot) from a plain `--snapshot <file>`: the place's name and the file
pub(super) fn place_snapshot(value: &str) -> Option<(String, String)> {
    let (place, file) = value.split_once('=')?;
    let plain = !place.is_empty() && place.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (plain && !file.is_empty()).then(|| (place.to_string(), file.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(words: &[&str]) -> Options {
        Options::parse(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_place_snapshot_names_its_place() {
        assert_eq!(place_snapshot("game=D:/w/match.rbxl"), Some(("game".into(), "D:/w/match.rbxl".into())));
        assert_eq!(place_snapshot("D:/w/lobby.rbxl"), None);
        assert_eq!(place_snapshot("C:/odd=name.rbxl"), None);
        let parsed = options(&["--project", "p", "--place", "lobby", "--snapshot", "lobby=l.rbxl", "--snapshot", "game=m.rbxl", "--snapshot", "plain.rbxl"]);
        assert_eq!(parsed.place_snapshots, [("lobby".to_string(), "l.rbxl".to_string()), ("game".to_string(), "m.rbxl".to_string())]);
        // (the start place's own, and the plain one)
        let snapshots: Vec<&String> = parsed.engine.iter().zip(parsed.engine.iter().skip(1)).filter(|(word, _)| *word == "--snapshot").map(|(_, file)| file).collect();
        assert_eq!(snapshots, [&"plain.rbxl".to_string(), &"l.rbxl".to_string()]);
    }

    #[test]
    fn a_teleport_opens_its_place_as_the_player_arrives() {
        let parsed = options(&["--project", "p", "--place", "lobby", "--place-id", "5", "--snapshot", "lobby=l.rbxl", "--snapshot", "game=m.rbxl", "--snapshot", "plain.rbxl", "--requests", "r.luau"]);
        let teleport = Teleport { place_id: 2.0, place: "game".into(), members: vec![1.0, 7.0], private_server_id: "id".into(), teleport_data: Some(json!({ "Stage": "S" })) };
        let next = parsed.teleported(&teleport, 5.0, 0.0);
        let words = next.engine.join(" ");
        assert!(words.contains("--place game") && !words.contains("--place lobby") && !words.contains("--place-id"), "{words}");
        assert!(words.contains("--snapshot m.rbxl") && !words.contains("l.rbxl") && !words.contains("plain.rbxl"), "{words}");
        let layer: Value = serde_json::from_str(next.engine.last().unwrap()).unwrap();
        assert_eq!(layer, json!({ "game": { "placeId": 2, "privateServerId": "id" }, "joinData": { "SourcePlaceId": 5, "SourceGameId": 0, "Members": [1, 7], "TeleportData": { "Stage": "S" } } }));
        assert_eq!(next.requests, Some(PathBuf::from("r.luau")));
        // (the next teleport goes from there in turn)
        let back = next.teleported(&Teleport { place: "lobby".into(), ..teleport }, 2.0, 0.0);
        let words = back.engine.join(" ");
        assert!(words.contains("--place lobby") && words.contains("--snapshot l.rbxl") && !words.contains("m.rbxl"), "{words}");
        assert_eq!(back.engine.iter().filter(|word| *word == "--client-profile").count(), 1, "{words}");
    }

    /// A made-up project of two places (a lobby and a match, by their roots' place ids in rur.json), the lobby's server
    /// script teleporting the player: a place id no place has fails as with no web (TeleportInitFailed fires), the handler follows the
    /// teleport to the match with the options' data, and asks the --requests module first
    #[test]
    fn the_server_teleports_the_player_to_a_place_of_the_project() {
        let directory = std::env::temp_dir().join(format!("rur-teleport-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        // (the lobby's root, the match's, and the match's place name)
        let (lobby, game, place) = ("lobby_root", "match_root", "match");
        let scripts = directory.join(lobby).join("ServerScriptService");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(directory.join(game).join("ServerScriptService")).unwrap();
        let project = json!({ "places": [{ "name": "lobby", "roots": [lobby] }, { "name": place, "roots": [game] }], "placeIds": { (lobby): 1001, (game): 2002 } });
        std::fs::write(directory.join("rur.json"), project.to_string()).unwrap();
        std::fs::write(
            scripts.join("Teleporter.server.luau"),
            r#"
local TeleportService = game:GetService("TeleportService")
TeleportService.TeleportInitFailed:Connect(function(_, result, message, placeId)
	print("init failed", result, placeId, message)
end)
game:GetService("Players").PlayerAdded:Connect(function(player)
	task.wait(0.1)
	print("store", pcall(function() return game:GetService("DataStoreService"):GetDataStore("Saves"):GetAsync("k") end))
	local code = TeleportService:ReserveServer(2002)
	local options = Instance.new("TeleportOptions")
	options.ReservedServerAccessCode = code
	options:SetTeleportData({ Stage = "S", Players = { player.UserId } })
	print("nowhere", pcall(TeleportService.TeleportAsync, TeleportService, 3003, { player }, options))
	task.wait(1)
	local ok, result = pcall(TeleportService.TeleportAsync, TeleportService, 2002, { player }, options)
	print("teleported", ok, if ok then result.ReservedServerAccessCode == code else result)
end)
"#,
        )
        .unwrap();
        let requests = directory.join("requests.luau");
        std::fs::write(&requests, "return function(Request)\n\tif Request.Service == \"DataStoreService\" then return \"the stand-in's answer\" end\n\treturn nil\nend\n").unwrap();
        let repo = crate::engine::default_repo();
        let words: Vec<String> = ["--repo", &repo.to_string_lossy(), "--project", &directory.to_string_lossy(), "--place", "lobby", "--no-snapshots", "--requests", &requests.to_string_lossy(), "--viewport", "400x300"]
            .iter()
            .map(|word| word.to_string())
            .collect();
        let options = Options::parse(&words).unwrap();
        let mut args = engine::cli::parse_command(&engine::cli::with_rojo_project(&options.engine).unwrap()).unwrap();
        args.play = true;
        let teleports = Teleports::new(&options);
        let install: &engine::cli::ServerSetup = &|lua, server| teleports.install(lua, server);
        let mut host = engine::cli::Host::start_with(&args, Some(install)).unwrap();
        host.mount(&args).unwrap();
        let mut followed = None;
        for _ in 0..(60 * 4) {
            host.handle(&json!({ "cmd": "frame", "dt": 1.0 / 60.0, "events": [] })).unwrap();
            if let Some(teleport) = teleports.ready() {
                followed = Some(teleport);
                break;
            }
        }
        let lines: Vec<String> = host.engine.state.borrow().output.entries.iter().map(|entry| entry.message.clone()).collect();
        drop(host);
        let target = followed.as_ref().map(|teleport| {
            let next = options.teleported(teleport, 1001.0, 0.0);
            engine::cli::prepare(&engine::cli::parse_command(&engine::cli::with_rojo_project(&next.engine).unwrap()).unwrap()).unwrap()
        });
        let _ = std::fs::remove_dir_all(&directory);
        let printed = |start: &str| lines.iter().find(|line| line.starts_with(start)).cloned().unwrap_or_else(|| panic!("no {start:?} line: {lines:?}"));
        assert_eq!(printed("store "), "store false the stand-in's answer");
        assert_eq!(printed("nowhere "), "nowhere false HTTP unknown error (HttpError: ConnectFail)");
        assert_eq!(printed("init failed "), "init failed Enum.TeleportResult.Failure 3003 HTTP unknown error (HttpError: ConnectFail)");
        assert_eq!(printed("teleported "), "teleported true true");
        let teleport = followed.unwrap_or_else(|| panic!("no teleport followed: {lines:?}"));
        assert_eq!((teleport.place.as_str(), teleport.place_id, teleport.members.len()), (place, 2002.0, 1));
        assert_eq!(teleport.teleport_data, Some(json!({ "Stage": "S", "Players": [teleport.members[0] as u64] })));
        assert_eq!(teleport.private_server_id.len(), 36);
        let target = target.unwrap();
        assert_eq!(target.roots, [std::path::absolute(&directory).unwrap().join(game).to_string_lossy().into_owned()]);
        assert_eq!(target.options.profile.game.place_id, Some(2002.0));
        assert_eq!(target.options.profile.game.private_server_id.as_deref(), Some(teleport.private_server_id.as_str()));
    }

    #[test]
    fn a_reserved_server_has_an_id_of_its_own() {
        let id = private_server_id("reserved-server-1");
        assert_eq!(id, private_server_id("reserved-server-1"));
        assert_ne!(id, private_server_id("reserved-server-2"));
        assert_eq!(id.len(), 36);
        assert_eq!(id.split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
    }
}
