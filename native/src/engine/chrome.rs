//! Roblox's own GUI on a playing client's screen: the top bar's menu button and Unibar, the player list, the health bar
//! and the flash of a hit, drawn over the game's GUI as a 0.747 client's core scripts draw them (roblox-sim clients
//! running `StarterScript`: desktop at device scales 1, 1.5, 2 and 3, touch at 1 and 3, gamepad at 1, each case in two
//! sessions; notes/interaction.md "Roblox's own GUI", docs/render.md "Roblox's own GUI").
//!
//! A play run of a client with a top-bar inset (the default in play mode: `--topbar-inset` 58) shows it; edit mode
//! (Studio's edit viewport), a server and `--topbar-inset 0` show none. It is two ScreenGuis outside the DataModel (a
//! client's game scripts cannot reach CoreGui either), named as the client names them: `TopBarApp` (DisplayOrder 6) and
//! `PlayerList` (DisplayOrder 1). They are laid out like any GUI, at no price to the game's scripts, and exported after
//! the run's own layers, in the CoreGui pass: over every PlayerGui ScreenGui whatever its DisplayOrder. Their
//! buttons take the mouse as a client's do (input/hit.rs puts them over every other ScreenGui, the round ones round): the
//! game's GUI under them gets no hover, press or click; what a click there opens is not drawn. Their icons and names are text in the BuilderIcons and BuilderSans fonts and the health
//! bar and the flash are the install's textures: without a Roblox install the shapes are drawn and those are not.
//!
//! What a client draws (GUI pixels, the same at every device scale):
//!   - The menu button (not on a gamepad): a disc of (18, 18, 21) at BackgroundTransparency 0.08, 44 x 44 at (16, 12),
//!     the 24 px BuilderIcons glyph "tilt" in (247, 247, 248) in its middle.
//!   - The Unibar (not on a gamepad): a pill of the same colour at (68, 12), 44 tall, 96 wide holding the
//!     "three-bars-horizontal" glyph (a 36 x 36 box at x 8) and chat's "speech-bubble-align-center" (at x 52: bold while
//!     chat's window shows, regular where it starts closed, a touch screen under 700 x 500); with
//!     chat off (SetCoreGuiEnabled Chat or All false) 52 wide with the first alone. Its right edge moves to the new width
//!     over the frames after the call ([`UNIBAR_LEFT`]), from where an earlier call had it; chat's glyph goes or comes the
//!     frame after it.
//!   - The player list (desktop only: a touch device or a gamepad shows none): at the screen's right edge less 170, 62
//!     down, 165 wide, boxes of (18, 18, 21) at BackgroundTransparency 0.3: an 18 px top with 7 px corners holding the "x"
//!     button, the players' rows ([`list_rows`]: 40 px, a DisplayName in BuilderSans 15 at x 40, 24 px team headers; 304 px
//!     of them show, the rest scrolls), a 7 px bottom with 7 px corners. With leaderstats (an instance named `leaderstats`
//!     in a player holding IntValues, NumberValues, IntConstrainedValues, DoubleConstrainedValues, StringValues or
//!     BoolValues) 77 px wider a stat, four at most, with a
//!     20 px title row ("People" and the stats' names in BuilderSans Medium 12 of (188, 190, 200)) and each value centred in
//!     a 64 px column ([`stat_text`], [`StatTable`]); a stat that comes or goes shows a frame on, two from a Heartbeat
//!     handler ([`Chrome::meet_stats`]). With Teams, teams' headers in a client's order ([`TeamOrder`]). The x button and Tab
//!     hide and show it ([`SLIDE_OUT`]).
//!     SetCoreGuiEnabled PlayerList (or All) false and SetCore("TopbarEnabled", false) hide it at once;
//!     shown again SetCoreGuiEnabled slides it in from a sixth of its width right ([`SLIDE`]), its first frame its top alone
//!     (24 px, 44 with the title row); TopbarEnabled shows it in place, its first two frames its top alone.
//!   - The health bar (every device): while the local character's Humanoid (the last character's while Character is
//!     nil: [`followed_humanoid`]) has less than its MaxHealth (whatever its HealthDisplayType), rbxasset://textures/ui/TopBar/HealthBarBaseTV.png 125 x 20 at the right edge less
//!     141, 24 down, under HealthBarTV.png filled to the health's share in the health's colour ([`health_colour`]), both
//!     sliced (8, 8, 9, 9). SetCoreGuiEnabled Health (or All) false hides it and the flash.
//!   - The flash of a hit: a drop of the local character's Health of at least [`HURT_DROP`] of its MaxHealth shows
//!     rbxasset://textures/ui/TopBar/HurtOverlayAsset.png over the whole screen in (187, 0, 4), over the top bar
//!     ([`hurt_transparency`]); with Health off there is none, and a drop since the health it last showed flashes as it
//!     comes back. A new Character with that much less health flashes too. A drop while an earlier one's flash comes up
//!     changes nothing; one while it is at its fullest keeps it there, one while it fades starts again from where it is.
//!   - When a call shows: one made in PreAnimation, PreSimulation or PostSimulation in the frame those draw, one made in a
//!     Heartbeat handler or after a task.wait a frame later (the Unibar, the list's way back, the bar and the flash). Turning
//!     the list off shows in the call's frame either way.
//!   - The menu button and the Unibar stay whatever a script turns off (All included); SetCore("TopbarEnabled", false)
//!     hides the player list alone.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use rbx_dom_weak::types as dom;
use rustc_hash::FxHashMap;

use super::{
    ClassId, Engine, GuiEngine, InstanceId, NameId, Options, State,
    client_profile::DeviceKind,
    dom::flags,
    instance as core,
    lua::{Args, Flow, Ret, enum_item_value},
    scheduler::Phase,
    services::Method,
    value::{FontValue, Str, Value},
};

/// The Unibar's right edge with chat (a TopbarSafeInsets ScreenGui's band starts there), GUI px
pub const UNIBAR_EDGE: f64 = 164.0;
/// How far chat's glyph widens it
const CHAT_WIDTH: f64 = 44.0;
/// What the Unibar's right edge still has to go of those 44 px, the frames after a call turning chat off or on (the call's
/// own frame first; [`UNIBAR_SLOWER`] a frame after these): calls in between add up, the edge is where the sum cuts down to
/// a whole px. Fitted on a 0.747 client's Unibar frame by frame: every width of 96 trains of 2 to 6 calls (10,184 frames, two
/// sessions on the sim's frame clock, 24 trains on the client's own too).
const UNIBAR_LEFT: [f64; 13] = [CHAT_WIDTH, 18.836, 15.157, 8.643, 5.879, 3.647, 2.341, 1.51, 0.992, 0.639, 0.357, 0.299, 0.232];
const UNIBAR_SLOWER: f64 = 0.64;
/// ... and where it rests
const UNIBAR_REST: f64 = 0.0027;
/// The frames after a call the Unibar moves in, at most
const UNIBAR_FRAMES: u64 = 23;
/// The player list's offset to the right as it is shown again, a share of its width (166 px and 77 a stat), from its first
/// shown frame, then in place: rounded they are the drawn left edges of lists without stats and with one, two and three
/// (28, 40, 53 and 66 px in the first frame; every frame of two sessions on the sim's frame clock)
pub const SLIDE: &[f64] = &[0.1662, 0.1137, 0.0710, 0.0419, 0.0237, 0.0126, 0.0070, 0.0042, 0.0025];
/// Its offset to the right as the dismiss button or Tab hides it, a share of its width (the frame of the event first: two
/// frames in place), then it is gone (31, 79, 118, 144 and 161 px without stats, 59, 152, 227, 278 and 310 with two)
pub const SLIDE_OUT: &[f64] = &[0.0, 0.0, 0.185, 0.475, 0.7094, 0.8688, 0.9688];
/// The least drop of Health, a share of MaxHealth, that flashes (5 of 100 and 10 of 200 do, 4 of 100 and 9 of 200 do
/// not; two sessions alike)
pub const HURT_DROP: f64 = 0.05;

const BAR: (f32, f32, f32) = (18.0 / 255.0, 18.0 / 255.0, 21.0 / 255.0);
const GLYPH: (f32, f32, f32) = (247.0 / 255.0, 247.0 / 255.0, 248.0 / 255.0);
const HEADER: (f32, f32, f32) = (188.0 / 255.0, 190.0 / 255.0, 200.0 / 255.0);
const HURT: (f32, f32, f32) = (187.0 / 255.0, 0.0, 4.0 / 255.0);
const ICONS: &str = "rbxasset://LuaPackages/Packages/_Index/BuilderIcons/BuilderIcons/BuilderIcons.json";
const SANS: &str = "rbxasset://fonts/families/BuilderSans.json";
const HEALTH_BASE: &str = "rbxasset://textures/ui/TopBar/HealthBarBaseTV.png";
const HEALTH_FILL: &str = "rbxasset://textures/ui/TopBar/HealthBarTV.png";
const HURT_IMAGE: &str = "rbxasset://textures/ui/TopBar/HurtOverlayAsset.png";
const POINTER: &str = "rbxasset://textures/Cursors/Gamepad/Pointer.png";
/// The gamepad pointer's ScreenGui's DisplayOrder: over the rest of the GUI (a client draws its pointer last)
const POINTER_ORDER: f64 = 1000.0;

/// A core GUI switch as the game left it (StarterGui:SetCoreGuiEnabled, SetCore("TopbarEnabled")), with the frame of its
/// last change (None: before the first frame, or never changed)
#[derive(Clone, Copy)]
struct Switch {
    on: bool,
    since: Option<u64>,
    /// What it was before its last change
    was: bool,
}

impl Default for Switch {
    fn default() -> Self {
        Switch { on: true, since: None, was: true }
    }
}

impl Switch {
    /// Turned `on` or off in `frame`, as of frame `from`
    fn set(&mut self, on: bool, from: u64, frame: u64) {
        if self.on != on {
            // (a change that has not shown yet is undone)
            if self.since.is_none_or(|since| since < frame) {
                self.was = self.on;
            }
            self.on = on;
            self.since = (frame > 0).then_some(from);
        }
    }

    /// Frames since the last change (None: settled from the start)
    fn age(&self, frame: u64) -> Option<u64> {
        self.since.map(|since| frame.saturating_sub(since))
    }

    /// Whether it is on in `frame`: a change shows after the frame it counts from
    fn shows(&self, frame: u64) -> bool {
        if self.since.is_some_and(|since| since >= frame) { self.was } else { self.on }
    }
}

/// Where the Unibar is on its way after calls turning chat off and on
struct Unibar {
    /// The calls it still moves after: the frame each counts from, and whether it turned chat on
    calls: RefCell<Vec<(u64, bool)>>,
    /// Counts the windows calls fall in: from PreAnimation to the next frame's PreRender handlers
    window: Cell<u64>,
    /// The window of the last call that changed what StarterGui says, and what that is
    said: Cell<(u64, bool)>,
}

impl Default for Unibar {
    fn default() -> Self {
        Unibar { calls: RefCell::default(), window: Cell::new(1), said: Cell::new((0, true)) }
    }
}

impl Unibar {
    /// Whether a call after which StarterGui says `on` shows. The first that changes it does, what later ones in the same window
    /// change does not show (measured, T1: off and on in one handler leaves chat's glyph away while GetCoreGuiEnabled reads
    /// true, until a call in another frame changes it again; 22 cases in two sessions)
    fn takes(&self, on: bool) -> bool {
        let (window, said) = self.said.get();
        if on == said {
            return false;
        }
        self.said.set((self.window.get(), on));
        window != self.window.get()
    }

    /// Chat turned on or off as of frame `from` (a second call there, from the next window, takes the first one back)
    fn turn(&self, on: bool, from: u64) {
        let mut calls = self.calls.borrow_mut();
        if calls.last().is_some_and(|&(frame, _)| frame == from) {
            calls.pop();
            return;
        }
        if left(&calls, from).abs() <= UNIBAR_REST {
            calls.clear();
        }
        calls.push((from, on));
    }

    /// Whether chat's glyph shows in `frame`, chat being `on`: each call's comes or goes the frame after the one it counts from
    fn glyph(&self, on: bool, frame: u64) -> bool {
        let calls = self.calls.borrow();
        calls.iter().rev().find(|&&(from, _)| from < frame).map(|&(_, on)| on).or_else(|| calls.first().map(|&(_, on)| !on)).unwrap_or(on)
    }

    /// Its right edge in `frame`, chat being `on`, GUI px
    fn edge(&self, on: bool, frame: u64) -> f64 {
        let left = left(&self.calls.borrow(), frame);
        let settled = if on { UNIBAR_EDGE } else { UNIBAR_EDGE - CHAT_WIDTH };
        if left.abs() <= UNIBAR_REST { settled } else { (settled + left).floor() }
    }
}

/// How far `calls` have the Unibar's edge from where it settles, in `frame`
fn left(calls: &[(u64, bool)], frame: u64) -> f64 {
    let after = |age: usize| match UNIBAR_LEFT.get(age) {
        Some(&left) => left,
        None => UNIBAR_LEFT[UNIBAR_LEFT.len() - 1] * UNIBAR_SLOWER.powi((age - UNIBAR_LEFT.len()) as i32 + 1),
    };
    calls.iter().map(|&(from, on)| if on { -1.0 } else { 1.0 } * after(frame.saturating_sub(from) as usize)).sum()
}

/// A layer that follows its button's GuiState a frame late: the menu button's, the x button's and one of a row's two (drawn
/// frames of two sessions on the sim's frame clock; the Unibar's items and a row's other layer change in the event's frame)
#[derive(Clone, Copy)]
struct Lagged {
    layer: &'static str,
    /// The GuiState now, and the frame it changed in
    state: &'static str,
    since: u64,
}

impl Default for Lagged {
    fn default() -> Self {
        Lagged { layer: "Idle", state: "Idle", since: 0 }
    }
}

impl Lagged {
    /// Its button's GuiState became `state` in `frame`
    fn follow(&mut self, state: &'static str, frame: u64) {
        self.layer = self.at(frame);
        (self.state, self.since) = (state, frame);
    }

    fn at(&self, frame: u64) -> &'static str {
        if frame > self.since { self.state } else { self.layer }
    }
}

/// A hit's flash: the frame of the drop and the overlay's transparency then (1, or what an earlier flash left: 0 at its
/// fullest)
#[derive(Clone, Copy)]
struct Hit {
    frame: u64,
    from: f64,
}

/// The GUI's state in an engine (Gui::chrome)
#[derive(Default)]
pub struct Chrome {
    chat: Cell<Switch>,
    unibar: Unibar,
    player_list: Cell<Switch>,
    health: Cell<Switch>,
    topbar: Cell<Switch>,
    /// Whether this frame is past its simulation step: its task.wait resumptions and Heartbeat handlers run (a call there
    /// shows a frame later)
    late: Cell<bool>,
    /// The buttons with a [`Lagged`] layer, and the last frame one moves in
    lagged: RefCell<FxHashMap<InstanceId, Lagged>>,
    settling: Cell<u64>,
    /// The player list the user hides and shows (its dismiss button, Tab)
    user_list: Cell<Switch>,
    /// The followed Humanoid's Health as the health bar last saw it (with Health off it sees nothing): a drop is measured
    /// from it. None until a Humanoid is followed
    seen: Cell<Option<f64>>,
    /// The last hit
    hit: Cell<Option<Hit>>,
    /// The client's table of stat names ([`StatTable`])
    stats: RefCell<StatTable<InstanceId>>,
    /// The stats the list is still to meet ([`Chrome::meet_stats`]): the frame each set counts from, and the stats then
    late_stats: RefCell<std::collections::VecDeque<(u64, Vec<PlayerStat>)>>,
    /// The player each stat in the table belonged to when the list met it: a stat that is gone shows there until the list
    /// meets its going
    stat_owners: RefCell<FxHashMap<InstanceId, InstanceId>>,
    /// Where the list puts the teams ([`TeamOrder`])
    teams: RefCell<TeamOrder>,
    /// The character and Humanoid the health bar follows ([`followed_humanoid`])
    followed: Cell<Followed>,
    /// The frame the instances were last set to
    drawn: Cell<u64>,
    tree: RefCell<Option<Tree>>,
}

impl Chrome {
    /// The state of `button`'s layer that follows its GuiState a frame late ([`Lagged`])
    fn late_layer(&self, button: InstanceId, frame: u64) -> &'static str {
        self.lagged.borrow_mut().entry(button).or_default().at(frame)
    }

    /// The list meets the players' stats as they are `now` (a stat or a `leaderstats` folder came or went) in `frame`: they show
    /// from the next frame, a frame later still when the change came past the frame's simulation step (a Heartbeat handler,
    /// after a task.wait); measured on the client's own clock, frame by frame: a stat's column, its value and the title row
    /// come and go in the frame after a RenderStepped or PreSimulation handler's change (a game's GUI shows a RenderStepped
    /// handler's in its own), two frames after a Heartbeat handler's or a task.wait's; a value written shows at once from any
    /// of them. Before the first frame at once.
    fn meet_stats(&self, now: Vec<PlayerStat>, frame: u64) {
        let (Ok(mut waiting), Ok(mut table)) = (self.late_stats.try_borrow_mut(), self.stats.try_borrow_mut()) else { return };
        // (the same stats as the list will have met by then: nothing for it to meet)
        let same = match waiting.back() {
            Some((_, last)) => last.len() == now.len() && now.iter().all(|stat| last.iter().any(|held| held.id == stat.id)),
            None => table.live.len() == now.len() && now.iter().all(|stat| table.live.iter().any(|(held, _)| *held == stat.id)),
        };
        if same {
            return;
        }
        if frame == 0 && waiting.is_empty() {
            self.sync_stats(&mut table, &now);
        } else {
            waiting.push_back((frame + u64::from(self.late.get()), now));
        }
    }

    /// Brings the table to `now`, noting each stat's player
    fn sync_stats(&self, table: &mut StatTable<InstanceId>, now: &[PlayerStat]) {
        let pairs: Vec<(InstanceId, String)> = now.iter().map(|stat| (stat.id, stat.name.clone())).collect();
        table.sync(&pairs);
        let mut owners = self.stat_owners.borrow_mut();
        owners.retain(|id, _| table.live.iter().any(|(held, _)| held == id));
        for stat in now {
            owners.insert(stat.id, stat.owner);
        }
    }

    /// The stats the list has met by `frame` (an export's): the sets whose frame has passed, in order. Whether one is still
    /// to come
    fn stats_met_by(&self, table: &mut StatTable<InstanceId>, frame: u64) -> bool {
        let mut waiting = self.late_stats.borrow_mut();
        while waiting.front().is_some_and(|&(from, _)| from < frame) {
            if let Some((_, now)) = waiting.pop_front() {
                self.sync_stats(table, &now);
            }
        }
        !waiting.is_empty()
    }
}

/// A stat a player has: the value, its name and the player
#[derive(Clone)]
struct PlayerStat {
    id: InstanceId,
    name: String,
    owner: InstanceId,
}

/// Where the player list puts each team (a 0.747 client's core scripts give each team's rows a LayoutOrder; teams made on a sim
/// server and on its client in several orders, frames and sessions): a team the server made (one that came by replication or
/// with the place) takes the next number of a count kept for the session as it comes into Teams; one the client's own scripts
/// made takes -1, so it shows before the server's; the neutral players' rows come last. Teams of one number keep the order
/// they came in (the client's own: a client makes the rows of those that come in one frame in an order of its own, measured
/// for 2, 3 and 4 teams; rur keeps the order they came in). A team that leaves Teams and comes back in another frame takes a
/// new number, one out and back in a frame keeps its own; a rename or a new TeamColor keeps it.
#[derive(Default)]
struct TeamOrder {
    places: FxHashMap<InstanceId, TeamPlace>,
    /// The next server's team's number, and the count of teams that came
    next: i64,
    came: u64,
}

#[derive(Clone, Copy)]
struct TeamPlace {
    order: i64,
    came: u64,
    /// The frame it left Teams in (it keeps its place if it comes back in that frame)
    left: Option<u64>,
}

impl TeamOrder {
    /// `team` came into Teams in `frame` (`own`: made by the client's scripts)
    fn came(&mut self, team: InstanceId, own: bool, frame: u64) {
        if let Some(place) = self.places.get_mut(&team).filter(|place| place.left.is_none_or(|left| left == frame)) {
            place.left = None;
            return;
        }
        let order = if own { -1 } else { self.next };
        self.next += i64::from(!own);
        self.came += 1;
        self.places.insert(team, TeamPlace { order, came: self.came, left: None });
    }

    /// `team` left Teams in `frame`
    fn left(&mut self, team: InstanceId, frame: u64) {
        if let Some(place) = self.places.get_mut(&team) {
            place.left = Some(frame);
        }
    }

    /// The teams in Teams (`teams`, in child order) in the list's order: places for those not seen come (the place's
    /// teams, before any script ran) in child order
    fn sort(&mut self, teams: &mut [(InstanceId, bool)], frame: u64) {
        self.places.retain(|_, place| place.left.is_none_or(|left| left == frame));
        for &(team, own) in teams.iter() {
            if !self.places.contains_key(&team) {
                self.came(team, own, frame);
            }
        }
        teams.sort_by_key(|(team, _)| self.places.get(team).map_or((i64::MAX, u64::MAX), |place| (place.order, place.came)));
    }
}

/// The health bar's Humanoid: the character it was found in, and the share last shown
#[derive(Clone, Copy, Default)]
struct Followed {
    character: Option<InstanceId>,
    humanoid: Option<InstanceId>,
    share: Option<f32>,
}

/// The instances, made once ([`Tree::build`]); every export sets what the moment shows ([`update`])
struct Tree {
    bar: InstanceId,
    list: InstanceId,
    menu: InstanceId,
    menu_hover: InstanceId,
    unibar: InstanceId,
    chat_icon: InstanceId,
    /// The Unibar's items' hit areas ("three-bars-horizontal", chat) and their hover discs
    items: [(InstanceId, InstanceId); 2],
    health: InstanceId,
    fill: InstanceId,
    hurt: InstanceId,
    holder: InstanceId,
    dismiss: InstanceId,
    dismiss_hover: InstanceId,
    title: InstanceId,
    people: InstanceId,
    body: InstanceId,
    window: InstanceId,
    scroll: InstanceId,
    bottom: InstanceId,
    headers: Vec<InstanceId>,
    rows: RefCell<Rows>,
    /// The gamepad's pointer, a gamepad's alone: its ScreenGui and the two copies of its image ([`update`])
    pointer: Option<(InstanceId, [InstanceId; 2])>,
}

/// The player list's rows, made as the moment needs them
#[derive(Default)]
struct Rows {
    players: Vec<PlayerRow>,
    teams: Vec<TeamRow>,
}

/// A player's row: its hit area (a hover and press highlight), the name and the stats' values, and the line under it
#[derive(Clone)]
struct PlayerRow {
    hit: InstanceId,
    name: InstanceId,
    cells: Vec<InstanceId>,
    line: InstanceId,
}

/// A team's header row
#[derive(Clone)]
struct TeamRow {
    frame: InstanceId,
    label: InstanceId,
}

/// Whether this run shows Roblox's GUI: a playing client with a top-bar inset
pub fn shown(engine: &Engine) -> bool {
    shows(&engine.options)
}

fn shows(options: &Options) -> bool {
    !options.edit_mode() && !options.server() && options.profile.device.topbar_inset() > 0.0
}

/// Where the top bar's band right of Roblox's buttons starts (GuiService.TopbarInset's Min.X, where a TopbarSafeInsets
/// ScreenGui is laid out) when the Unibar's right edge is at `edge`: there (164, 120 with chat off), 0 on a gamepad (no
/// buttons); None without the bar. After chat changes it moves with the Unibar, frame by frame ([`Unibar`]).
pub fn band_start(options: &Options, edge: f64) -> Option<f64> {
    if !shows(options) {
        None
    } else if options.profile.device.kind() == DeviceKind::Gamepad {
        Some(0.0)
    } else {
        Some(edge)
    }
}

/// Lays TopbarSafeInsets ScreenGuis out in this frame's band (at a frame's start, and after a SetCoreGuiEnabled call)
fn sync_band(engine: &Engine) {
    let frame = engine.state.borrow().sched.frame;
    let chrome = &engine.gui().chrome;
    let start = band_start(&engine.options, chrome.unibar.edge(chrome.chat.get().on, frame));
    if let Ok(mut guard) = engine.layout().try_borrow_mut() {
        if let Some(layout) = guard.as_mut().filter(|layout| layout.topbar_start != start) {
            layout.topbar_start = start;
            layout.invalidate();
        }
    }
}

/// Mirrors StarterGui's switches (what the engine's own methods keep, asked after each call) into [`Chrome`], and notes
/// the local character's hits.
pub fn install(engine: &Rc<Engine>) {
    let reflection = engine.reflection.clone();
    // (each frame's band, before its render step's bindings: a script's read in the frame sees it)
    engine.state.borrow_mut().sched.add_hook(
        Phase::RenderStep,
        Rc::new(|_, engine, _| {
            engine.gui().chrome.late.set(false);
            if shown(engine) {
                sync_band(engine);
            }
            Ok(())
        }),
    );
    engine.state.borrow_mut().sched.add_hook(
        Phase::Simulation,
        Rc::new(|_, engine, _| {
            engine.gui().chrome.late.set(true);
            Ok(())
        }),
    );
    engine.state.borrow_mut().sched.add_hook(
        Phase::Render,
        Rc::new(|_, engine, _| {
            let window = &engine.gui().chrome.unibar.window;
            window.set(window.get() + 1);
            Ok(())
        }),
    );
    // (the client's table of stat names and the teams' places in the list: one hierarchy hook for both, and only on runs
    // that show Roblox's GUI; each parent check is a single DOM lookup unless it is Players, a Player, leaderstats or Teams)
    if shown(engine) {
        let players_class = reflection.class_id("Players");
        let player_class = reflection.class_id("Player");
        let teams_class = reflection.class_id("Teams");
        let team_class = reflection.class_id("Team");
        let stat_classes: Vec<ClassId> = STAT_CLASSES.iter().filter_map(|name| reflection.class_id(name)).collect();
        if players_class.is_some() || (teams_class.is_some() && team_class.is_some()) {
            let weak: Weak<Engine> = Rc::downgrade(engine);
            engine.hooks.borrow_mut().hierarchy_changed.push(Box::new(move |state: &mut State, id, old, new| {
                let (stats_old, from_teams) = classify_parent(state, players_class, player_class, teams_class, old);
                let (stats_new, to_teams) = classify_parent(state, players_class, player_class, teams_class, new);
                let team_moved = from_teams != to_teams;
                if !stats_old && !stats_new && !team_moved {
                    return;
                }
                let Some(engine) = weak.upgrade() else { return };
                if stats_old || stats_new {
                    if let (Some(players_class), Some(player_class)) = (players_class, player_class) {
                        let now = current_stats_with(state, engine.world().game, players_class, player_class, &stat_classes);
                        engine.gui().chrome.meet_stats(now, state.sched.frame);
                    }
                }
                if team_moved {
                    if let Some(team_class) = team_class {
                        let Some(instance) = state.dom.get(id).filter(|instance| instance.class == team_class) else { return };
                        let own = instance.has(flags::SCRIPT_CREATED);
                        let Ok(mut teams) = engine.gui().chrome.teams.try_borrow_mut() else { return };
                        if let Some(parent) = new.filter(|_| to_teams) {
                            // (the teams there before it that the list has no place for yet, the place's, come first)
                            for &child in state.dom.at(parent).children.iter() {
                                if child != id && state.dom.at(child).class == team_class && !teams.places.contains_key(&child) {
                                    teams.came(child, state.dom.at(child).has(flags::SCRIPT_CREATED), state.sched.frame);
                                }
                            }
                            teams.came(id, own, state.sched.frame);
                        } else {
                            teams.left(id, state.sched.frame);
                        }
                    }
                }
            }));
        }
        // (the layers that follow their button's GuiState a frame late)
        if let Some(gui_state) = reflection.name_id("GuiState") {
            let weak: Weak<Engine> = Rc::downgrade(engine);
            engine.hooks.borrow_mut().property_changed.push(Box::new(move |state: &mut State, id, name| {
                if name != gui_state {
                    return;
                }
                let Some(engine) = weak.upgrade() else { return };
                let chrome = &engine.gui().chrome;
                let Ok(mut lagged) = chrome.lagged.try_borrow_mut() else { return };
                if let Some(button) = lagged.get_mut(&id) {
                    let frame = state.sched.frame;
                    button.follow(layer(&engine, state, id), frame);
                    chrome.settling.set(frame + 1);
                }
            }));
        }
    }
    let (Some(starter), Some(set_enabled), Some(get_enabled), Some(set_core)) = (
        reflection.class_id("StarterGui"),
        reflection.name_id("SetCoreGuiEnabled"),
        reflection.name_id("GetCoreGuiEnabled"),
        reflection.name_id("SetCore"),
    ) else {
        return;
    };
    {
        let mut behaviors = engine.behaviors.borrow_mut();
        let previous_set = behaviors.find_method(&reflection, starter, set_enabled).map(|(_, m)| m.clone());
        let previous_get = behaviors.find_method(&reflection, starter, get_enabled).map(|(_, m)| m.clone());
        let previous_core = behaviors.find_method(&reflection, starter, set_core).map(|(_, m)| m.clone());
        if let (Some(previous_set), Some(previous_get)) = (previous_set, previous_get) {
            behaviors.add_method(starter, set_enabled, Rc::new(move |lua, engine, id, args| {
                let result = call(&previous_set, lua, engine, id, args)?;
                if !engine.options.server() {
                    let frame = engine.state.borrow().sched.frame;
                    let chrome = &engine.gui().chrome;
                    for (name, switch) in [("Chat", &chrome.chat), ("PlayerList", &chrome.player_list), ("Health", &chrome.health)] {
                        let Some(item) = engine.reflection.enum_item("CoreGuiType", name) else { continue };
                        let this = args.0.front().cloned().unwrap_or(mlua::Value::Nil);
                        let asked = Args::new(mlua::MultiValue::from_vec(vec![this, enum_item_value(lua, engine, item)?]));
                        let on = !matches!(call(&previous_get, lua, engine, id, &asked)?.front(), Some(mlua::Value::Boolean(false)));
                        let mut value = switch.get();
                        let late = frame > 0 && chrome.late.get();
                        // (what it counts from: a call in PreAnimation, PreSimulation or PostSimulation shows in the frame those
                        // draw, one in a Heartbeat handler or after a task.wait a frame later; two sessions alike. A list turned
                        // off goes at once)
                        let from = if late { frame + 1 } else { frame };
                        let turned_on = on && !value.on;
                        if name == "Chat" {
                            if frame == 0 {
                                // (the client's core scripts find it so)
                                chrome.unibar.said.set((0, on));
                            } else if !chrome.unibar.takes(on) {
                                continue;
                            } else if on != value.on {
                                chrome.unibar.turn(on, from);
                            }
                        }
                        value.set(on, from, frame);
                        switch.set(value);
                        if name == "Health" && turned_on && frame > 0 {
                            // (what the bar shows as it comes back is a hit when it dropped that much since it last showed)
                            let state = engine.state.borrow();
                            see(chrome, &state, &engine.reflection, from + 1, true);
                        }
                    }
                    // (the band a TopbarSafeInsets ScreenGui is laid out in follows the Unibar: unchanged in the call's frame,
                    // except before the first frame, where the change is settled at once)
                    sync_band(engine);
                }
                Ok(result)
            }));
        }
        if let Some(previous_core) = previous_core {
            behaviors.add_method(starter, set_core, Rc::new(move |lua, engine, id, args| {
                let result = call(&previous_core, lua, engine, id, args)?;
                let name = args.0.get(1).and_then(|value| value.as_string()).map(|text| text.to_string_lossy());
                if !engine.options.server() && name.as_deref() == Some("TopbarEnabled") {
                    let on = !matches!(args.0.get(2), Some(mlua::Value::Boolean(false)) | Some(mlua::Value::Nil) | None);
                    let frame = engine.state.borrow().sched.frame;
                    let chrome = &engine.gui().chrome;
                    let mut value = chrome.topbar.get();
                    value.set(on, if frame > 0 && chrome.late.get() { frame + 1 } else { frame }, frame);
                    chrome.topbar.set(value);
                }
                Ok(result)
            }));
        }
    }
    let (Some(health), Some(max_health), Some(humanoid)) = (reflection.name_id("Health"), reflection.name_id("MaxHealth"), reflection.class_id("Humanoid")) else {
        return;
    };
    // (the Humanoid the bar follows: Character writes and a Humanoid coming into the followed character, as they happen)
    if let (Some(character), Some(player_class)) = (reflection.name_id("Character"), reflection.class_id("Player")) {
        let weak: Weak<Engine> = Rc::downgrade(engine);
        engine.hooks.borrow_mut().property_changed.push(Box::new(move |state: &mut State, id, name| {
            if name != character || state.dom.at(id).class != player_class {
                return;
            }
            let Some(engine) = weak.upgrade() else { return };
            if engine.world().local_player != Some(id) || !shown(&engine) {
                return;
            }
            if let Some(Value::Instance(model)) = state.dom.raw_get(id, character).cloned() {
                if state.dom.get(model).is_some() {
                    let chrome = &engine.gui().chrome;
                    follow(chrome, state, model, humanoid);
                    let frame = state.sched.frame + 1;
                    see(chrome, state, &engine.reflection, frame, chrome.health.get().shows(frame));
                }
            }
        }));
        let weak: Weak<Engine> = Rc::downgrade(engine);
        engine.hooks.borrow_mut().hierarchy_changed.push(Box::new(move |state: &mut State, id, _, new| {
            if state.dom.get(id).is_none_or(|instance| instance.class != humanoid) {
                return;
            }
            let Some(engine) = weak.upgrade() else { return };
            let chrome = &engine.gui().chrome;
            let followed = chrome.followed.get();
            if followed.humanoid.is_none() && followed.character.is_some() && followed.character == new {
                chrome.followed.set(Followed { humanoid: Some(id), ..followed });
                let frame = state.sched.frame + 1;
                see(chrome, state, &engine.reflection, frame, chrome.health.get().shows(frame));
            }
        }));
    }
    let weak: Weak<Engine> = Rc::downgrade(engine);
    engine.hooks.borrow_mut().property_changed.push(Box::new(move |state: &mut State, id, name| {
        if name != health || state.dom.at(id).class != humanoid {
            return;
        }
        let Some(engine) = weak.upgrade() else { return };
        let chrome = &engine.gui().chrome;
        if shown(&engine) && chrome.followed.get().humanoid == Some(id) {
            let frame = state.sched.frame + 1;
            see(chrome, state, &engine.reflection, frame, chrome.health.get().shows(frame));
        }
    }));
}

/// The health bar sees the followed Humanoid's Health (`showing`: with Health off it sees nothing): a drop of at least
/// [`HURT_DROP`] of its MaxHealth since it last saw one, of this Humanoid or an earlier one, is a hit whose flash starts in
/// frame `from` (the frame that draws what a script did), a run's first one a frame earlier (as a client's first is). One while
/// an earlier one's flash comes up is no hit (measured frame by frame, T1: 42 second hits 1 to 42 frames after a first, and 21
/// trains of 4 to 14, two sessions)
fn see(chrome: &Chrome, state: &State, reflection: &super::Reflection, from: u64, showing: bool) {
    let Some(humanoid) = chrome.followed.get().humanoid.filter(|&id| showing && state.dom.get(id).is_some()) else { return };
    let number = |name: &str| reflection.name_id(name).and_then(|id| state.dom.raw_get(humanoid, id)).and_then(Value::as_number);
    let (now, max) = (number("Health").unwrap_or(100.0), number("MaxHealth").unwrap_or(100.0));
    if let Some(before) = chrome.seen.replace(Some(now)) {
        if before - now >= HURT_DROP * max - 1e-9 && before > now {
            let duration = state.sched.frame_duration;
            let last = chrome.hit.get();
            let before = from.saturating_sub(1);
            if last.is_some_and(|hit| hurt_comes_up(hit, before, duration)) {
                return;
            }
            let left = last.and_then(|hit| hurt_transparency(hit, before, duration));
            chrome.hit.set(Some(Hit { frame: from - u64::from(last.is_none()), from: left.unwrap_or(1.0) }));
        }
    }
}

fn call(method: &Method, lua: &mlua::Lua, engine: &Rc<Engine>, id: InstanceId, args: &Args) -> Ret {
    match method {
        Method::Rust(f) => f(lua, engine, id, args),
        Method::Lua(f) => f.call::<mlua::MultiValue>(args.0.clone()).map_err(Flow::from),
    }
}

/// Whether `id` is one of the ScreenGuis of Roblox's GUI
pub fn is_root(engine: &Engine, id: InstanceId) -> bool {
    engine.gui().chrome.tree.try_borrow().is_ok_and(|tree| tree.as_ref().is_some_and(|tree| tree.bar == id || tree.list == id || tree.pointer.is_some_and(|(cursor, _)| cursor == id)))
}

/// The ScreenGuis to draw after the run's own: none unless [`shown`]; made the first time, and set to what the moment
/// shows (laid out here, at no price to the game's scripts)
pub fn roots(engine: &Engine) -> Vec<InstanceId> {
    if !shown(engine) || engine.reflection.class_id("ScreenGui").is_none() {
        return Vec::new();
    }
    let chrome = &engine.gui().chrome;
    let Ok(mut tree) = chrome.tree.try_borrow_mut() else { return Vec::new() };
    if tree.is_none() {
        *tree = Tree::build(engine);
    }
    let Some(tree) = tree.as_ref() else { return Vec::new() };
    update(engine, chrome, tree);
    // (the gamepad's pointer only on a gamepad: other devices export what they did)
    let mut roots = vec![tree.list, tree.bar];
    roots.extend(tree.pointer.map(|(cursor, _)| cursor));
    for &root in &roots {
        super::layout::ensure_uncharged(engine, root);
    }
    roots
}

/// The ScreenGuis input meets over every other (none until the first time they are drawn or laid out: [`prepare`]); they
/// are the last in the draw order, as they are drawn
pub fn input_roots(engine: &Engine) -> Vec<InstanceId> {
    if !shown(engine) {
        return Vec::new();
    }
    match engine.gui().chrome.tree.try_borrow() {
        Ok(tree) => tree.as_ref().map_or_else(Vec::new, |tree| vec![tree.list, tree.bar]),
        Err(_) => Vec::new(),
    }
}

/// Brings the GUI up to date before an input meets it (as a draw would), so that its buttons are where they are drawn
pub fn prepare(engine: &Engine) {
    if shown(engine) {
        roots(engine);
    }
}

/// A button of the GUI was clicked (input.rs): the dismiss button hides the player list (until Tab shows it again)
pub fn activated(engine: &Engine, id: InstanceId) {
    let Ok(tree) = engine.gui().chrome.tree.try_borrow() else { return };
    if tree.as_ref().is_some_and(|tree| tree.dismiss == id) {
        drop(tree);
        toggle_list(engine, false);
    }
}

/// Tab (a keyboard) toggles the player list, as a 0.747 client's core scripts bind it; whether it did: its press is then
/// gameProcessed (its release is not)
pub fn tab_pressed(engine: &Engine) -> bool {
    let kind = engine.options.profile.device.kind();
    let chrome = &engine.gui().chrome;
    // (with the list turned off by the game there is none to toggle; unmeasured)
    if !shown(engine) || kind.touch() || kind == DeviceKind::Gamepad || !chrome.player_list.get().on || !chrome.topbar.get().on {
        return false;
    }
    let on = chrome.user_list.get().on;
    toggle_list(engine, !on);
    true
}

fn toggle_list(engine: &Engine, on: bool) {
    let frame = engine.state.borrow().sched.frame;
    let mut switch = engine.gui().chrome.user_list.get();
    switch.set(on, frame, frame);
    engine.gui().chrome.user_list.set(switch);
}

/// Whether the GUI may have moved on its own since it was last drawn (the Unibar or the player list moving, a switch turned,
/// a flash showing; their last frame included): a session exports such a frame though nothing of the game's changed
pub fn animating(engine: &Engine) -> bool {
    if !shown(engine) {
        return false;
    }
    let chrome = &engine.gui().chrome;
    let frame_duration = engine.state.borrow().sched.frame_duration;
    // (since the frame the picture is of: one that stands for several frames, as at a low frame rate, holds every change
    // between two of them)
    let drawn = chrome.drawn.get();
    let moved = |switch: Switch, frames: u64| switch.since.is_some_and(|since| since + frames >= drawn);
    moved(chrome.chat.get(), UNIBAR_FRAMES)
        || moved(chrome.player_list.get(), SLIDE.len() as u64 + 1)
        || moved(chrome.topbar.get(), 3)
        || moved(chrome.user_list.get(), SLIDE.len().max(SLIDE_OUT.len()) as u64 + 1)
        || moved(chrome.health.get(), 2)
        || drawn <= chrome.settling.get()
        || chrome.hit.get().is_some_and(|hit| hurt_transparency(hit, drawn, frame_duration).is_some())
        || chrome.late_stats.try_borrow().is_ok_and(|waiting| !waiting.is_empty())
}

// ---------------------------------------------------------------------------------------------------------------
// What the moment shows

/// A stat the player list shows: its name and its value's text
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    pub name: String,
    pub text: String,
}

fn update(engine: &Engine, chrome: &Chrome, tree: &Tree) {
    let (frame, frame_duration) = {
        let state = engine.state.borrow();
        (state.sched.frame, state.sched.frame_duration)
    };
    chrome.drawn.set(frame);
    // (the stats the list has met by this frame, whether it shows or not)
    if let Ok(mut table) = chrome.stats.try_borrow_mut() {
        chrome.stats_met_by(&mut table, frame);
    }
    let w = Writer { engine };
    let kind = engine.options.profile.device.kind();
    let (touch, gamepad) = (kind.touch(), kind == DeviceKind::Gamepad);
    // The menu button and the Unibar: chat's glyph and the pill's width
    w.set(tree.menu, "Visible", Value::Bool(!gamepad));
    // (AutoButtonColor tints the disc; a layer over it and its glyph lights both, a frame late)
    let menu_state = chrome.late_layer(tree.menu, frame);
    w.set(tree.menu_hover, "BackgroundTransparency", Value::Number(match menu_state {
        "Press" => 0.88,
        "Hover" => 0.92,
        _ => 1.0,
    }));
    w.set(tree.unibar, "Visible", Value::Bool(!gamepad));
    let chat = chrome.chat.get();
    let edge = chrome.unibar.edge(chat.on, frame);
    let glyph = chrome.unibar.glyph(chat.on, frame);
    w.set(tree.unibar, "Size", udim2(0.0, edge - 68.0, 0.0, 44.0));
    w.set(tree.chat_icon, "Visible", Value::Bool(glyph));
    for (index, (hit, disc)) in tree.items.iter().enumerate() {
        w.set(*hit, "Visible", Value::Bool(index == 0 || glyph));
        let state = layer(engine, &engine.state.borrow(), *hit);
        w.set(*disc, "BackgroundTransparency", Value::Number(if state == "Idle" { 1.0 } else { 0.92 }));
    }
    let dismiss = chrome.late_layer(tree.dismiss, frame);
    w.set(tree.dismiss_hover, "BackgroundTransparency", Value::Number(if dismiss == "Hover" { 0.92 } else { 1.0 }));
    // (chat's glyph is bold while its window shows: closed from the start on a touch screen under 700 x 500)
    let (width, height) = engine.options.profile.device.viewport();
    let closed = touch && (width < 700.0 || height < 500.0);
    w.set(tree.chat_icon, "FontFace", Builder { engine }.font(ICONS, if closed { "Regular" } else { "Bold" }));
    // The player list
    let (list, topbar) = (chrome.player_list.get(), chrome.topbar.get());
    // (shown the frame after a switch turned it on; SetCoreGuiEnabled and the dismiss button's or Tab's toggle slide it in, the
    // first frame its top alone, TopbarEnabled shows it in place, two frames its top alone; the toggle hides it sliding out to
    // the right)
    let user = chrome.user_list.get();
    // (the dismiss button and Tab show it a frame later than SetCoreGuiEnabled does)
    let latest = match (list.age(frame), user.age(frame).map(|age| age.saturating_sub(1))) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let slide = if touch || gamepad || !list.on || !topbar.on {
        None
    } else if !user.on {
        user.age(frame).and_then(|age| SLIDE_OUT.get(age as usize).copied())
    } else {
        match (latest, topbar.age(frame)) {
            (Some(0), _) | (_, Some(0)) => None,
            (Some(age), _) => Some(SLIDE.get(age as usize - 1).copied().unwrap_or(0.0)),
            (None, _) => Some(0.0),
        }
    };
    let top_only = user.on && (latest == Some(1) || matches!(topbar.age(frame), Some(1 | 2)));
    w.set(tree.list, "Enabled", Value::Bool(slide.is_some()));
    if let Some(share) = slide {
        w.set(tree.holder, "ClipsDescendants", Value::Bool(true));
        let stats = leaderstats(engine, chrome);
        let n = stats.len() as f64;
        let (width, header) = (165.0 + 77.0 * n, 150.0 + 11.0 * n);
        let offset = (share * (width + 1.0)).round();
        let content = list_rows(engine, chrome, &stats);
        // (the body: at most 304 px of rows show; the rest scrolls)
        let rows_height = content.iter().map(|row| row.height()).sum::<f64>();
        // (its top alone: no rows, the bottom right under the top and the title row)
        let shown_height = if top_only { 0.0 } else { rows_height.min(LIST_HEIGHT) };
        let body = if stats.is_empty() { 18.0 } else { 38.0 };
        let total = body + shown_height + 7.0;
        w.set(tree.holder, "Position", udim2(1.0, -4.0 - 166.0 - 77.0 * n + offset, 0.0, 62.0));
        w.set(tree.holder, "Size", udim2(0.0, width, 0.0, total));
        w.set(tree.title, "Visible", Value::Bool(!stats.is_empty()));
        w.set(tree.body, "Position", udim2(0.0, 0.0, 0.0, body));
        w.set(tree.body, "Size", udim2(0.0, width, 0.0, shown_height));
        w.set(tree.window, "Position", udim2(0.0, 0.0, 0.0, body));
        w.set(tree.window, "Size", udim2(0.0, width, 0.0, shown_height));
        w.set(tree.scroll, "Size", udim2(0.0, 161.0 + 77.0 * n, 1.0, 0.0));
        w.set(tree.scroll, "CanvasSize", udim2(0.0, 0.0, 0.0, rows_height));
        // (a list that fits asks for no bar images)
        for (property, part) in [("TopImage", "top"), ("MidImage", "middle"), ("BottomImage", "bottom")] {
            let image = if rows_height > LIST_HEIGHT { format!("rbxasset://textures/ui/Scroll/scroll-{part}.png") } else { String::new() };
            w.set(tree.scroll, property, Value::String(Str::from(image.as_str())));
        }
        w.set(tree.bottom, "Position", udim2(0.0, 0.0, 0.0, body + shown_height));
        w.set(tree.people, "Size", udim2(0.0, header, 1.0, 0.0));
        for index in 0..tree.headers.len() {
            let stat = stats.get(index);
            let id = tree.headers[index];
            // (the title row's texts sit 2 px up in it)
            w.set(id, "Visible", Value::Bool(stat.is_some()));
            w.set(id, "Position", udim2(0.0, header + 64.0 * index as f64, 0.0, -2.0));
            w.set(id, "Text", Value::String(Str::from(stat.map_or("", |s| s.name.as_str()))));
        }
        draw_rows(engine, chrome, tree, &content, &stats, header);
    }
    // The health bar and the flash of a hit
    let showing = chrome.health.get().shows(frame);
    let humanoid = followed_humanoid(engine, chrome);
    let share = if showing { humanoid.and_then(|humanoid| hurt_share(engine, chrome, humanoid)) } else { None };
    w.set(tree.health, "Visible", Value::Bool(share.is_some()));
    if let Some(share) = share {
        w.set(tree.fill, "Size", Value::UDim2(dom::UDim2::new(dom::UDim::new(share, 0), dom::UDim::new(1.0, 0))));
        let (r, g, b) = health_colour(share);
        w.set(tree.fill, "ImageColor3", Value::Color3(dom::Color3::new(r, g, b)));
    }
    let flash = chrome.hit.get().filter(|_| showing && humanoid.is_some()).and_then(|hit| hurt_transparency(hit, frame, frame_duration));
    w.set(tree.hurt, "Visible", Value::Bool(flash.is_some()));
    if let Some(transparency) = flash {
        w.set(tree.hurt, "ImageTransparency", Value::Number(transparency));
    }
    // The gamepad's pointer (a gamepad's alone): where the mouse is (from (-1, -1) until it moves; a fraction rounds to the GUI
    // px), hidden while MouseIconEnabled is false
    if let Some((cursor, images)) = tree.pointer {
        let input = super::input::get(engine);
        let shown = input.as_ref().is_none_or(|input| input.mouse_icon_enabled(engine));
        w.set(cursor, "Enabled", Value::Bool(shown));
        if let Some(input) = input.filter(|_| shown) {
            let (x, y) = input.mouse_location();
            for id in images {
                w.set(id, "Position", udim2(0.0, x - 7.0, 0.0, y - 7.0));
            }
        }
    }
}

/// How long a flash comes up
const HURT_RISE: f64 = 0.1;

/// The seconds from a hit's frame to `frame`
fn hurt_time(hit: Hit, frame: u64, frame_duration: f64) -> f64 {
    frame.saturating_sub(hit.frame) as f64 * if frame_duration > 0.0 { frame_duration } else { 1.0 / 60.0 }
}

/// Whether a hit's flash comes up in `frame`
fn hurt_comes_up(hit: Hit, frame: u64, frame_duration: f64) -> bool {
    hit.from > 0.0 && hurt_time(hit, frame, frame_duration) < HURT_RISE - 1e-9
}

/// The flash's ImageTransparency in `frame` (None once it is over): from where it was to 0 over 0.1 s, held two frames more (to
/// 2/15 s; a hit at the fullest holds it one), then back to 1 over 0.5 s, linearly (rendered captures frame by frame: two
/// sessions identical, and a second hit during the first's fade starting from where that left it)
fn hurt_transparency(hit: Hit, frame: u64, frame_duration: f64) -> Option<f64> {
    const HELD: f64 = 2.0 / 15.0;
    let t = hurt_time(hit, frame, frame_duration);
    let held = if hit.from > 0.0 { HELD } else { 1.0 / 60.0 };
    if hurt_comes_up(hit, frame, frame_duration) {
        Some(hit.from * (1.0 - t / HURT_RISE))
    } else if t < held {
        Some(0.0)
    } else if t < held + 0.5 - 1e-9 {
        Some((t - held) / 0.5)
    } else {
        None
    }
}

/// The Humanoid the health bar follows (measured, a 0.747 client: OT2): the local player's Character's (its first
/// Humanoid child, looked for until it has one), kept while Character is nil (the old Humanoid's later health changes
/// and hits still show) and while that Humanoid is out of the character, until another character comes (one without a
/// Humanoid shows no bar)
fn followed_humanoid(engine: &Engine, chrome: &Chrome) -> Option<InstanceId> {
    let player = engine.world().local_player?;
    let state = engine.state.borrow();
    let reflection = &engine.reflection;
    let current = match state.dom.raw_get(player, reflection.name_id("Character")?) {
        Some(Value::Instance(id)) if state.dom.get(*id).is_some() => Some(*id),
        _ => None,
    };
    if let Some(character) = current {
        let before = chrome.followed.get().humanoid;
        follow(chrome, &state, character, reflection.class_id("Humanoid")?);
        if chrome.followed.get().humanoid != before {
            let frame = state.sched.frame;
            see(chrome, &state, reflection, frame.max(1), chrome.health.get().shows(frame));
        }
    }
    chrome.followed.get().humanoid
}

/// The bar follows `character` (a Character write, or the one an export finds): its first Humanoid, or the first to come
fn follow(chrome: &Chrome, state: &State, character: InstanceId, humanoid: ClassId) {
    let mut followed = chrome.followed.get();
    if followed.character != Some(character) {
        followed = Followed { character: Some(character), humanoid: None, share: None };
    }
    if followed.humanoid.is_none() {
        followed.humanoid = state.dom.find_child_of_class(character, humanoid);
    }
    chrome.followed.set(followed);
}

/// The health share of the followed Humanoid while the bar shows: below MaxHealth, whatever its HealthDisplayType
/// (AlwaysOn at full health shows none, AlwaysOff below shows it), dead too (empty); a Humanoid that is gone keeps the
/// share last shown
fn hurt_share(engine: &Engine, chrome: &Chrome, humanoid: InstanceId) -> Option<f32> {
    let state = engine.state.borrow();
    if state.dom.get(humanoid).is_none() {
        return chrome.followed.get().share;
    }
    let reflection = &engine.reflection;
    let number = |name: &str| reflection.name_id(name).and_then(|id| state.dom.raw_get(humanoid, id)).and_then(Value::as_number);
    let (health, max) = (number("Health").unwrap_or(100.0), number("MaxHealth").unwrap_or(100.0));
    let share = (health < max && max > 0.0).then(|| (health / max).clamp(0.0, 1.0) as f32);
    let mut followed = chrome.followed.get();
    followed.share = share;
    chrome.followed.set(followed);
    share
}

/// The fill's colour at a health share: green (27, 252, 107) from 80 %, red (255, 28, 0) to 10 %, between them each
/// channel weighed by the inverse square of the share's distance from red at 10 %, yellow (250, 235, 0) at 50 % and
/// green at 80 % (Shepard's interpolation; measured at 2 % steps and nine more shares, each channel to the level)
pub fn health_colour(share: f32) -> (f32, f32, f32) {
    const POINTS: [(f32, [f32; 3]); 3] = [(0.1, [255.0, 28.0, 0.0]), (0.5, [250.0, 235.0, 0.0]), (0.8, [27.0, 252.0, 107.0])];
    let rgb = if share >= 0.8 {
        POINTS[2].1
    } else if share <= 0.1 {
        POINTS[0].1
    } else if let Some(&(_, at)) = POINTS.iter().find(|(point, _)| (share - point).abs() < 1e-6) {
        at
    } else {
        let mut sum = [0.0f32; 3];
        let mut weights = 0.0;
        for (point, colour) in POINTS {
            let weight = 1.0 / ((share - point) * (share - point));
            weights += weight;
            for channel in 0..3 {
                sum[channel] += weight * colour[channel];
            }
        }
        sum.map(|value| value / weights)
    };
    (rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0)
}

/// The stat classes the list shows (no other ValueBase gives a column: an ObjectValue, a Color3Value, a BrickColorValue, a
/// Vector3Value, a CFrameValue, a RayValue and a BinaryStringValue were tried)
const STAT_CLASSES: [&str; 6] = ["IntValue", "NumberValue", "IntConstrainedValue", "DoubleConstrainedValue", "StringValue", "BoolValue"];

/// A stat's number (None for a stat that holds none). A constrained value is within its limits, as a client's Value reads
/// (the engine keeps what a script wrote)
fn stat_number(state: &State, reflection: &super::Reflection, stat: InstanceId) -> Option<f64> {
    let class = reflection.class(state.dom.get(stat)?.class).name.as_ref();
    if !matches!(class, "IntValue" | "NumberValue" | "IntConstrainedValue" | "DoubleConstrainedValue") {
        return None;
    }
    let number = |name: &str| reflection.name_id(name).and_then(|id| state.dom.raw_get(stat, id)).and_then(Value::as_number);
    let value = number("Value").unwrap_or(0.0);
    if !class.ends_with("ConstrainedValue") {
        return Some(value);
    }
    let value = number("MaxValue").map_or(value, |max| value.min(max));
    Some(number("MinValue").map_or(value, |min| value.max(min)))
}

/// The players' stats the list knows of now, in the order a client meets them: each player in Players' order, its
/// `leaderstats` child's values in child order (with their names now)
fn current_stats(state: &State, reflection: &super::Reflection, game: InstanceId) -> Vec<PlayerStat> {
    let (Some(players_class), Some(player_class)) = (reflection.class_id("Players"), reflection.class_id("Player")) else { return Vec::new() };
    let classes: Vec<ClassId> = STAT_CLASSES.iter().filter_map(|name| reflection.class_id(name)).collect();
    current_stats_with(state, game, players_class, player_class, &classes)
}

fn current_stats_with(state: &State, game: InstanceId, players_class: ClassId, player_class: ClassId, classes: &[ClassId]) -> Vec<PlayerStat> {
    let mut out = Vec::new();
    let Some(players) = state.dom.find_child_of_class(game, players_class) else { return out };
    for &player in state.dom.at(players).children.iter() {
        if state.dom.at(player).class != player_class {
            continue;
        }
        let Some(folder) = state.dom.find_child(player, b"leaderstats") else { continue };
        for &child in state.dom.at(folder).children.iter() {
            if classes.contains(&state.dom.at(child).class) {
                out.push(PlayerStat { id: child, name: state.dom.at(child).name.to_str_lossy().into_owned(), owner: player });
            }
        }
    }
    out
}

/// Whether a parent change to or from `parent` can affect the player list's stats or teams: `(may_change_stats, is_teams)`.
/// Only `Players`, a `Player` under `Players`, or a `leaderstats` child of such a `Player` can change [`current_stats`], and
/// only `Teams` can hold a `Team`; every other parent exits after one DOM lookup.
#[inline]
fn classify_parent(
    state: &State,
    players_class: Option<ClassId>,
    player_class: Option<ClassId>,
    teams_class: Option<ClassId>,
    parent: Option<InstanceId>,
) -> (bool, bool) {
    let Some(id) = parent else { return (false, false) };
    let Some(instance) = state.dom.get(id) else { return (false, false) };
    let class = instance.class;
    let is_teams = teams_class == Some(class);
    let stats = if players_class == Some(class) {
        true
    } else if player_class == Some(class) {
        instance.parent.and_then(|parent| state.dom.get(parent)).is_some_and(|parent| players_class == Some(parent.class))
    } else if instance.name.as_bytes() == b"leaderstats" {
        instance
            .parent
            .and_then(|parent| state.dom.get(parent))
            .filter(|parent| player_class == Some(parent.class))
            .and_then(|parent| parent.parent)
            .and_then(|parent| state.dom.get(parent))
            .is_some_and(|parent| players_class == Some(parent.class))
    } else {
        false
    };
    (stats, is_teams)
}

/// A stat's priority in the columns' sort: first with an `IsPrimary` BoolValue child set, else its `Priority` NumberValue
/// or IntValue child's value, else 0; higher first (a client put C first with Priority 10, last with -10, first with
/// IsPrimary)
fn stat_priority(state: &State, reflection: &super::Reflection, stat: InstanceId) -> f64 {
    if state.dom.get(stat).is_none() {
        return 0.0;
    }
    let value = reflection.name_id("Value");
    let read = |name: &[u8]| state.dom.find_child(stat, name).and_then(|child| value.and_then(|value| state.dom.raw_get(child, value)).cloned());
    if matches!(read(b"IsPrimary"), Some(Value::Bool(true))) {
        return f64::INFINITY;
    }
    read(b"Priority").and_then(|value| value.as_number()).unwrap_or(0.0)
}

/// A stat value's text as the list writes it ([`stat_text`])
fn stat_value_text(state: &State, reflection: &super::Reflection, stat: InstanceId) -> String {
    let value = reflection.name_id("Value").and_then(|id| state.dom.raw_get(stat, id));
    if let Some(number) = stat_number(state, reflection, stat) {
        return stat_text(number);
    }
    let Some(instance) = state.dom.get(stat) else { return "-".into() };
    match (reflection.class(instance.class).name.as_ref(), value) {
        ("StringValue", Some(Value::String(text))) => text.to_str_lossy().into_owned(),
        ("StringValue", _) => String::new(),
        ("BoolValue", Some(Value::Bool(true))) => "1".into(),
        _ => "0".into(),
    }
}

/// The list's columns: the names in the client's table ([`StatTable`]) in its order, four at most
fn columns(engine: &Engine, chrome: &Chrome) -> Vec<String> {
    let state = engine.state.borrow();
    let reflection = &engine.reflection;
    let mut table = chrome.stats.borrow_mut();
    // (what the list has met by this frame; with nothing more to come, what there is now)
    if !chrome.stats_met_by(&mut table, state.sched.frame) {
        chrome.sync_stats(&mut table, &current_stats(&state, reflection, engine.world().game));
    }
    let live = table.live.clone();
    let priority = |name: &str| live.iter().find(|(_, held)| held == name).map_or(0.0, |&(id, _)| stat_priority(&state, reflection, id));
    let mut names = table.order(&priority);
    names.truncate(4);
    names
}

/// The player a stat belongs to (its folder's parent); for one that is gone, the player it had when the list met it (it shows
/// there until the list meets its going: [`Chrome::meet_stats`])
fn stat_owner(chrome: &Chrome, state: &State, stat: InstanceId) -> Option<InstanceId> {
    let live = state.dom.get(stat).and_then(|stat| stat.parent).and_then(|folder| state.dom.get(folder)).and_then(|folder| folder.parent);
    live.or_else(|| chrome.stat_owners.borrow().get(&stat).copied())
}

/// `player`'s value of the stat named `name` as the list writes it (its first of that name), "-" when it has none
fn player_stat(engine: &Engine, chrome: &Chrome, player: InstanceId, name: &str) -> String {
    let state = engine.state.borrow();
    let table = chrome.stats.borrow();
    let mine = table.live.iter().find(|(id, held)| held == name && stat_owner(chrome, &state, *id) == Some(player));
    mine.map_or_else(|| "-".to_string(), |&(id, _)| stat_value_text(&state, &engine.reflection, id))
}

/// The local player's stats as the list shows them: one per column, with the local player's value ("-" without one)
fn leaderstats(engine: &Engine, chrome: &Chrome) -> Vec<Stat> {
    let names = columns(engine, chrome);
    let Some(local) = engine.world().local_player else { return Vec::new() };
    names.into_iter().map(|name| Stat { text: player_stat(engine, chrome, local, &name), name }).collect()
}

/// The client's table of stat names: one table for the whole session, a stat's name set in it when the client meets the
/// stat (a `leaderstats` folder's values in child order as it comes, then each value added to it) and set to nil when the
/// stat goes (once no stat of that name is left). The columns are its names in `pairs` order, sorted by priority with
/// Luau's table.sort, which moves equal names about from four on; so the order depends on the session's history (a name
/// that was in the table before comes back into its old slot), not on the order the values came in this time. Measured:
/// 85 of 85 sets of one to six names in one session (each made in child order, reversed and one value at a time),
/// replayed through one table this way; a table that keeps every name fits 25 (OT2, notes/interaction.md "Roblox's own
/// GUI"). The name kept is the one the stat had when it came: a client does not follow a rename.
pub struct StatTable<K> {
    lua: Option<(mlua::Lua, mlua::Table)>,
    /// The stats in the table now: (the stat, its name when it came)
    pub live: Vec<(K, String)>,
}

impl<K> Default for StatTable<K> {
    fn default() -> Self {
        StatTable { lua: None, live: Vec::new() }
    }
}

impl<K: Copy + PartialEq> StatTable<K> {
    fn set(&mut self, name: &str, present: bool) {
        if self.lua.is_none() {
            let lua = mlua::Lua::new();
            let Ok(table) = lua.create_table() else { return };
            self.lua = Some((lua, table));
        }
        if let Some((_, table)) = &self.lua {
            let _ = if present { table.raw_set(name, true) } else { table.raw_set(name, mlua::Value::Nil) };
        }
    }

    /// Brings the table to the stats there are `now` (in the order a client meets them): what went first, then what came
    pub fn sync(&mut self, now: &[(K, String)]) {
        let gone: Vec<String> = self.live.iter().filter(|(id, _)| !now.iter().any(|(held, _)| held == id)).map(|(_, name)| name.clone()).collect();
        self.live.retain(|(id, _)| now.iter().any(|(held, _)| held == id));
        for name in gone {
            if !self.live.iter().any(|(_, held)| *held == name) {
                self.set(&name, false);
            }
        }
        for (id, name) in now {
            if !self.live.iter().any(|(held, _)| held == id) {
                self.live.push((*id, name.clone()));
                self.set(name, true);
            }
        }
    }

    /// The table's names in its `pairs` order, sorted by `priority` (higher first) with Luau's table.sort
    pub fn order(&self, priority: &dyn Fn(&str) -> f64) -> Vec<String> {
        let Some((lua, table)) = &self.lua else { return Vec::new() };
        let names: Vec<String> = table.pairs::<String, mlua::Value>().filter_map(Result::ok).map(|(name, _)| name).collect();
        let priorities: FxHashMap<String, f64> = names.iter().map(|name| (name.clone(), priority(name))).collect();
        let sorted = || -> mlua::Result<Vec<String>> {
            let array = lua.create_sequence_from(names.iter().map(String::as_str))?;
            let compare = lua.create_function(move |_, (a, b): (String, String)| {
                Ok(priorities.get(&a).copied().unwrap_or(0.0) > priorities.get(&b).copied().unwrap_or(0.0))
            })?;
            let sort: mlua::Function = lua.globals().get::<mlua::Table>("table")?.get("sort")?;
            sort.call::<()>((array.clone(), compare))?;
            array.sequence_values::<String>().collect()
        };
        sorted().unwrap_or(names)
    }
}

/// The most the list's rows show at once, px (the rest scrolls)
const LIST_HEIGHT: f64 = 304.0;
/// The hover and press highlight of Roblox's buttons
const STATE_LAYER: (f32, f32, f32) = (208.0 / 255.0, 217.0 / 255.0, 251.0 / 255.0);
const LOCAL_TEXT: (f32, f32, f32) = GLYPH;
const OTHER_TEXT: (f32, f32, f32) = (213.0 / 255.0, 215.0 / 255.0, 221.0 / 255.0);

/// A row of the player list
enum ListRow {
    /// A team's header (its name and colour; the neutral players' own "Neutral")
    Team { name: String, color: (f32, f32, f32) },
    /// A player (and whether a line separates it from the player row below it)
    Player { id: InstanceId, name: String, local: bool, line: bool },
}

impl ListRow {
    fn height(&self) -> f64 {
        match self {
            ListRow::Team { .. } => 24.0,
            ListRow::Player { line, .. } => 40.0 + if *line { 1.0 } else { 0.0 },
        }
    }
}

/// The rows of the player list: players sorted by the first column when its values are numbers (highest first, those
/// without it last), then by DisplayName (without case; equal names in Players' order: a client's order of them differs
/// between sessions), and with Teams in the game, under their teams' headers (a team without players too; [`TeamOrder`]), the
/// players of no team last under "Neutral" (a 0.747 client: OT2, U07)
fn list_rows(engine: &Engine, chrome: &Chrome, stats: &[Stat]) -> Vec<ListRow> {
    let reflection = &engine.reflection;
    let state = engine.state.borrow();
    let local = engine.world().local_player;
    let text = |id: InstanceId, name: &str| match reflection.name_id(name).and_then(|prop| state.dom.raw_get(id, prop)) {
        Some(Value::String(text)) => text.to_str_lossy().into_owned(),
        _ => String::new(),
    };
    let display = |id: InstanceId| {
        let shown = text(id, "DisplayName");
        if shown.is_empty() { state.dom.at(id).name.to_str_lossy().into_owned() } else { shown }
    };
    let (Some(players_class), Some(player_class)) = (reflection.class_id("Players"), reflection.class_id("Player")) else { return Vec::new() };
    let game = engine.world().game;
    let players: Vec<InstanceId> = match state.dom.find_child_of_class(game, players_class) {
        Some(service) => state.dom.at(service).children.iter().copied().filter(|&child| state.dom.at(child).class == player_class).collect(),
        None => Vec::new(),
    };
    let mut seen: Vec<InstanceId> = players;
    if let Some(local) = local {
        if !seen.contains(&local) && state.dom.get(local).is_some() {
            seen.push(local);
        }
    }
    let mut named: Vec<(InstanceId, String)> = seen.into_iter().map(|id| (id, display(id))).collect();
    named.sort_by_key(|(_, name)| name.to_lowercase());
    if let Some(first) = stats.first() {
        let table = chrome.stats.borrow();
        let value = |player: InstanceId| {
            let stat = table.live.iter().find(|(id, held)| *held == first.name && stat_owner(chrome, &state, *id) == Some(player))?.0;
            stat_number(&state, reflection, stat)
        };
        let key = |player: InstanceId| value(player).unwrap_or(f64::NEG_INFINITY);
        named.sort_by(|a, b| key(b.0).partial_cmp(&key(a.0)).unwrap_or(std::cmp::Ordering::Equal));
    }
    let player_row = |id: InstanceId, name: &str| ListRow::Player { id, name: name.to_string(), local: local == Some(id), line: false };
    // Teams, in the list's order ([`TeamOrder`])
    let mut placed: Vec<(InstanceId, bool)> = match (reflection.class_id("Teams"), reflection.class_id("Team")) {
        (Some(teams_class), Some(team_class)) => match state.dom.find_child_of_class(game, teams_class) {
            Some(service) => state
                .dom
                .at(service)
                .children
                .iter()
                .filter(|&&child| state.dom.at(child).class == team_class)
                .map(|&child| (child, state.dom.at(child).has(flags::SCRIPT_CREATED)))
                .collect(),
            None => Vec::new(),
        },
        _ => Vec::new(),
    };
    if placed.len() > 1 {
        chrome.teams.borrow_mut().sort(&mut placed, state.sched.frame);
    }
    let teams: Vec<(InstanceId, String, (f32, f32, f32))> = placed
        .into_iter()
        .map(|(id, _)| {
            let color = match reflection.name_id("TeamColor").and_then(|prop| state.dom.raw_get(id, prop)) {
                Some(Value::Dom(variant)) => match &**variant {
                    dom::Variant::BrickColor(color) => {
                        let color = color.to_color3uint8();
                        (color.r as f32 / 255.0, color.g as f32 / 255.0, color.b as f32 / 255.0)
                    }
                    _ => (1.0, 1.0, 1.0),
                },
                _ => (1.0, 1.0, 1.0),
            };
            (id, state.dom.at(id).name.to_str_lossy().into_owned(), color)
        })
        .collect();
    let mut rows = Vec::new();
    if teams.is_empty() {
        rows.extend(named.iter().map(|(id, name)| player_row(*id, name)));
    } else {
        let team_of = |id: InstanceId| -> Option<InstanceId> {
            let neutral = matches!(reflection.name_id("Neutral").and_then(|prop| state.dom.raw_get(id, prop)), Some(Value::Bool(true)));
            match reflection.name_id("Team").and_then(|prop| state.dom.raw_get(id, prop)) {
                Some(Value::Instance(team)) if !neutral => Some(*team),
                _ => None,
            }
        };
        for (team, name, color) in &teams {
            rows.push(ListRow::Team { name: name.clone(), color: *color });
            rows.extend(named.iter().filter(|(id, _)| team_of(*id) == Some(*team)).map(|(id, name)| player_row(*id, name)));
        }
        let neutral: Vec<&(InstanceId, String)> = named.iter().filter(|(id, _)| team_of(*id).is_none_or(|team| !teams.iter().any(|(t, ..)| *t == team))).collect();
        if !neutral.is_empty() {
            rows.push(ListRow::Team { name: "Neutral".into(), color: (242.0 / 255.0, 243.0 / 255.0, 243.0 / 255.0) });
            rows.extend(neutral.into_iter().map(|(id, name)| player_row(*id, name)));
        }
    }
    // (a line under a player's row when the next row is a player's too)
    for index in 0..rows.len() {
        let next_is_player = matches!(rows.get(index + 1), Some(ListRow::Player { .. }));
        if let ListRow::Player { line, .. } = &mut rows[index] {
            *line = next_is_player;
        }
    }
    rows
}

/// Draws the list's rows in the scrolling frame (made as many as needed; the rest hidden)
fn draw_rows(engine: &Engine, chrome: &Chrome, tree: &Tree, content: &[ListRow], stats: &[Stat], header: f64) {
    let w = Writer { engine };
    let b = Builder { engine };
    let players = content.iter().filter(|row| matches!(row, ListRow::Player { .. })).count();
    let teams = content.len() - players;
    let mut rows = tree.rows.borrow_mut();
    while rows.players.len() < players {
        match b.player_row(tree.scroll, rows.players.len(), tree.headers.len()) {
            Some(row) => {
                chrome.lagged.borrow_mut().insert(row.hit, Lagged::default());
                rows.players.push(row);
            }
            None => return,
        }
    }
    while rows.teams.len() < teams {
        match b.team_row(tree.scroll, rows.teams.len()) {
            Some(row) => rows.teams.push(row),
            None => return,
        }
    }
    let mut y = 0.0;
    let (mut player_index, mut team_index) = (0, 0);
    let width = 161.0 + 77.0 * stats.len() as f64;
    for row in content {
        match row {
            ListRow::Team { name, color } => {
                let entry = &rows.teams[team_index];
                team_index += 1;
                w.set(entry.frame, "Visible", Value::Bool(true));
                w.set(entry.frame, "Position", udim2(0.0, 0.0, 0.0, y));
                w.set(entry.frame, "Size", udim2(0.0, width + 4.0, 0.0, 24.0));
                w.set(entry.frame, "BackgroundColor3", colour(*color));
                w.set(entry.label, "Text", Value::String(Str::from(name.as_str())));
            }
            ListRow::Player { id, name, local, line } => {
                let entry = rows.players[player_index].clone();
                player_index += 1;
                let text = if *local { LOCAL_TEXT } else { OTHER_TEXT };
                w.set(entry.hit, "Visible", Value::Bool(true));
                w.set(entry.hit, "Position", udim2(0.0, 0.0, 0.0, y));
                w.set(entry.hit, "Size", udim2(0.0, width + 4.0, 0.0, 40.0));
                w.set(entry.name, "Text", Value::String(Str::from(name.as_str())));
                w.set(entry.name, "Size", udim2(0.0, header - 46.0, 1.0, 0.0));
                w.set(entry.name, "TextColor3", colour(text));
                w.set(entry.name, "FontFace", b.font(SANS, if *local { "Medium" } else { "Regular" }));
                let state = engine.state.borrow();
                let (frame, now) = (state.sched.frame, layer(engine, &state, entry.hit));
                drop(state);
                // (two layers of the same colour, one of them a frame late: 0.85 together hovered, 0.69 pressed)
                let late = chrome.late_layer(entry.hit, frame);
                let share = |state: &str, hover: f64, press: f64| match state {
                    "Press" => press,
                    "Hover" => hover,
                    _ => 1.0,
                };
                w.set(entry.hit, "BackgroundTransparency", Value::Number(share(now, 0.923, 0.881) * share(late, 0.923, 0.78)));
                for (index, cell) in entry.cells.iter().enumerate() {
                    let stat = stats.get(index);
                    w.set(*cell, "Visible", Value::Bool(stat.is_some()));
                    w.set(*cell, "Position", udim2(0.0, header + 64.0 * index as f64, 0.0, 0.0));
                    w.set(*cell, "TextColor3", colour(text));
                    let value = match stat {
                        Some(stat) if *local => stat.text.clone(),
                        Some(stat) => player_stat(engine, chrome, *id, &stat.name),
                        None => String::new(),
                    };
                    w.set(*cell, "Text", Value::String(Str::from(value.as_str())));
                }
                w.set(entry.line, "Visible", Value::Bool(*line));
                w.set(entry.line, "Position", udim2(0.0, 0.0, 0.0, y + 40.0));
                w.set(entry.line, "Size", udim2(0.0, width + 4.0, 0.0, 1.0));
            }
        }
        y += row.height();
    }
    for entry in rows.players.iter().skip(players) {
        w.set(entry.hit, "Visible", Value::Bool(false));
        w.set(entry.line, "Visible", Value::Bool(false));
    }
    for entry in rows.teams.iter().skip(teams) {
        w.set(entry.frame, "Visible", Value::Bool(false));
    }
}

/// The input state a chrome button is in ("Idle", "Hover", "Press"; input.rs GuiState)
fn layer(engine: &Engine, state: &State, id: InstanceId) -> &'static str {
    let Some(name) = engine.reflection.name_id("GuiState") else { return "Idle" };
    match state.dom.raw_get(id, name).and_then(Value::as_enum) {
        Some(item) => match &*engine.reflection.enum_item_info(item).name {
            "Hover" => "Hover",
            "Press" => "Press",
            _ => "Idle",
        },
        None => "Idle",
    }
}

/// A number stat's text (IntValues and NumberValues alike):
///   - a whole number below a million with thousands separated by commas (-12,345);
///   - a whole number from a million in M, from a billion in B ([`short`]: 1.2M, 12.3M, 999M, 1,000B);
///   - another number (or a whole one past 64 bits) as Luau writes it when that has at most five digits (1.005, 99.999,
///     1,234.5, 0.0001, 1e-07, 1e+21), else
///     short: in K from a thousand, M from a million, B from a billion, and below a thousand bare (12.3K, 1.2, 123, 0.1);
///   - nan and inf as Luau writes them.
pub fn stat_text(value: f64) -> String {
    if !value.is_finite() {
        return luau_number(value);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    let abbreviated = |magnitude: f64| {
        if magnitude >= 1e9 {
            format!("{}B", short(magnitude / 1e9))
        } else if magnitude >= 1e6 {
            format!("{}M", short(magnitude / 1e6))
        } else if magnitude >= 1e3 {
            format!("{}K", short(magnitude / 1e3))
        } else {
            short(magnitude)
        }
    };
    // (whole numbers past what a 64-bit integer holds are written as Luau writes them: 1e+21)
    if value.fract() == 0.0 && magnitude < 9.2e18 {
        if magnitude < 1e6 {
            return format!("{sign}{}", grouped(magnitude as u64));
        }
        return format!("{sign}{}", abbreviated(magnitude));
    }
    let written = luau_number(value);
    if written.chars().filter(char::is_ascii_digit).count() <= 5 {
        // (thousands grouped in the whole part of a plain number)
        if written.contains('e') {
            return written;
        }
        let (whole, rest) = written.trim_start_matches('-').split_once('.').unwrap_or((written.trim_start_matches('-'), ""));
        let whole = whole.parse::<u64>().map_or_else(|_| whole.to_string(), grouped);
        return if rest.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}.{rest}") };
    }
    format!("{sign}{}", abbreviated(magnitude))
}

/// One decimal, cut (not rounded), dropped when it is 0 or the whole part has three digits or more; the whole part
/// grouped
fn short(value: f64) -> String {
    let tenths = (value * 10.0 + 1e-9).floor() as u64;
    let (whole, tenth) = (tenths / 10, tenths % 10);
    if tenth == 0 || whole >= 100 { grouped(whole) } else { format!("{}.{tenth}", grouped(whole)) }
}

/// Thousands separated by commas
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A number as Luau's tostring writes it: the shortest digits that read back the same, in plain notation from 1e-5 up
/// to 1e15 and as `de±XX` beyond (1e-07, 1e+21); nan, inf, -inf
pub fn luau_number(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if (-5..15).contains(&exponent) {
        let plain = format!("{value}");
        return plain;
    }
    format!("{mantissa}e{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs())
}

// ---------------------------------------------------------------------------------------------------------------
// The tree

struct Writer<'a> {
    engine: &'a Engine,
}

impl Writer<'_> {
    /// A property write with the engine's notifications (layout), when the value changes
    fn set(&self, id: InstanceId, property: &str, value: Value) {
        let Some(name) = self.engine.reflection.name_id(property) else { return };
        if self.engine.state.borrow().dom.raw_get(id, name).is_some_and(|old| old.same(&value)) {
            return;
        }
        super::lua::instance::set_property(self.engine, id, name, value);
    }
}

fn udim2(sx: f64, ox: f64, sy: f64, oy: f64) -> Value {
    Value::UDim2(dom::UDim2::new(dom::UDim::new(sx as f32, ox.round() as i32), dom::UDim::new(sy as f32, oy.round() as i32)))
}

fn colour((r, g, b): (f32, f32, f32)) -> Value {
    Value::Color3(dom::Color3::new(r, g, b))
}

struct Builder<'a> {
    engine: &'a Engine,
}

impl Builder<'_> {
    fn item(&self, enum_name: &str, name: &str) -> Value {
        self.engine.reflection.enum_item(enum_name, name).map_or(Value::Nil, Value::EnumItem)
    }

    fn font(&self, family: &str, weight: &str) -> Value {
        match (self.engine.reflection.enum_item("FontWeight", weight), self.engine.reflection.enum_item("FontStyle", "Normal")) {
            (Some(weight), Some(style)) => Value::Font(Rc::new(FontValue { family: Str::from(family), weight, style })),
            _ => Value::Nil,
        }
    }

    /// An instance of `class` named `name` with `properties`, in `parent` (the engine's notifications run for the move);
    /// one without a parent is pinned (kept while the engine holds it outside the tree)
    fn make(&self, class: &str, name: &str, parent: Option<InstanceId>, properties: Vec<(&str, Value)>) -> Option<InstanceId> {
        let engine = self.engine;
        let class: ClassId = engine.reflection.class_id(class)?;
        let id = {
            let mut state = engine.state.borrow_mut();
            let id = core::create_named(&mut state, &engine.reflection, class, name);
            for (property, value) in properties {
                if value.is_nil() {
                    continue;
                }
                let Some(property): Option<NameId> = engine.reflection.name_id(property) else { continue };
                core::raw_set_silent(&mut state, &engine.reflection, id, property, value);
            }
            id
        };
        match parent {
            Some(parent) => {
                let hooks = engine.hooks.borrow();
                let mut state = engine.state.borrow_mut();
                core::set_parent(&mut state, &engine.reflection, &hooks, id, Some(parent)).ok()?;
            }
            None => engine.state.borrow_mut().dom.pin(id),
        }
        Some(id)
    }

    /// A UICorner of `scale` / `offset` at every corner (the four radii a script's CornerRadius writes)
    fn corner(&self, parent: InstanceId, scale: f64, offset: f64) -> Option<InstanceId> {
        let radius = || Value::UDim(dom::UDim::new(scale as f32, offset as i32));
        self.make("UICorner", "UICorner", Some(parent), vec![
            ("TopLeftRadius", radius()),
            ("TopRightRadius", radius()),
            ("BottomRightRadius", radius()),
            ("BottomLeftRadius", radius()),
        ])
    }

    /// A frame of the bar's colour at `transparency`
    fn panel(&self, name: &str, parent: InstanceId, position: Value, size: Value, transparency: f64) -> Option<InstanceId> {
        self.make("Frame", name, Some(parent), vec![
            ("Position", position),
            ("Size", size),
            ("BackgroundColor3", colour(BAR)),
            ("BackgroundTransparency", Value::Number(transparency)),
            ("BorderSizePixel", Value::Number(0.0)),
        ])
    }

    /// A text of `font` at `size` in `colour3`, centred in its box unless `left`
    #[allow(clippy::too_many_arguments)]
    fn label(&self, name: &str, parent: InstanceId, position: Value, size: Value, text: &str, font: Value, text_size: f64, colour3: (f32, f32, f32), left: bool) -> Option<InstanceId> {
        self.make("TextLabel", name, Some(parent), vec![
            ("Position", position),
            ("Size", size),
            ("BackgroundTransparency", Value::Number(1.0)),
            ("BorderSizePixel", Value::Number(0.0)),
            ("Text", Value::String(Str::from(text))),
            ("FontFace", font),
            ("TextSize", Value::Number(text_size)),
            ("TextColor3", colour(colour3)),
            ("TextXAlignment", if left { self.item("TextXAlignment", "Left") } else { Value::Nil }),
        ])
    }

    /// An image over its box, sliced (8, 8, 9, 9) when `sliced`
    fn image(&self, name: &str, parent: InstanceId, position: Value, size: Value, image: &str, sliced: bool) -> Option<InstanceId> {
        self.make("ImageLabel", name, Some(parent), vec![
            ("Position", position),
            ("Size", size),
            ("BackgroundTransparency", Value::Number(1.0)),
            ("BorderSizePixel", Value::Number(0.0)),
            ("Image", Value::String(Str::from(image))),
            ("ScaleType", if sliced { self.item("ScaleType", "Slice") } else { Value::Nil }),
            ("SliceCenter", if sliced { Value::Rect(dom::Rect::new(dom::Vector2::new(8.0, 8.0), dom::Vector2::new(9.0, 9.0))) } else { Value::Nil }),
        ])
    }

    /// A button without its own look (an ImageButton with no image: input tints nothing), not in the gamepad's
    /// selection: what its state shows its colour and transparency say ([`layer`])
    fn button(&self, name: &str, parent: InstanceId, position: Value, size: Value, colour3: (f32, f32, f32), transparency: f64) -> Option<InstanceId> {
        self.make("ImageButton", name, Some(parent), vec![
            ("Position", position),
            ("Size", size),
            ("BackgroundColor3", colour(colour3)),
            ("BackgroundTransparency", Value::Number(transparency)),
            ("BorderSizePixel", Value::Number(0.0)),
            ("AutoButtonColor", Value::Bool(false)),
            ("Selectable", Value::Bool(false)),
            ("Active", Value::Bool(true)),
        ])
    }

    /// A player's row in the list: a hit area (with its hover and press highlight), the name at x 40, the values in the
    /// stats' columns and the line under it
    fn player_row(&self, scroll: InstanceId, index: usize, columns: usize) -> Option<PlayerRow> {
        let hit = self.button(&format!("PlayerEntry_{index}"), scroll, udim2(0.0, 0.0, 0.0, 0.0), udim2(0.0, 161.0, 0.0, 40.0), STATE_LAYER, 1.0)?;
        let name = self.label("PlayerName", hit, udim2(0.0, 40.0, 0.0, 0.0), udim2(0.0, 104.0, 1.0, 0.0), "", self.font(SANS, "Medium"), 15.0, GLYPH, true)?;
        self.set_now(name, "TextTruncate", self.item("TextTruncate", "AtEnd"));
        let mut cells = Vec::new();
        for column in 0..columns {
            let cell = self.label(&format!("PlayerStatDisplay_{column}"), hit, udim2(0.0, 0.0, 0.0, 0.0), udim2(0.0, 64.0, 1.0, 0.0), "", self.font(SANS, "Medium"), 15.0, GLYPH, false)?;
            self.set_now(cell, "TextTruncate", self.item("TextTruncate", "AtEnd"));
            cells.push(cell);
        }
        let line = self.panel("Line", scroll, udim2(0.0, 0.0, 0.0, 40.0), udim2(0.0, 161.0, 0.0, 1.0), 0.84)?;
        self.set_now(line, "BackgroundColor3", colour(STATE_LAYER));
        self.set_now(line, "Visible", Value::Bool(false));
        Some(PlayerRow { hit, name, cells, line })
    }

    /// A team's header row: its colour at half transparency, the name
    fn team_row(&self, scroll: InstanceId, index: usize) -> Option<TeamRow> {
        let frame = self.panel(&format!("Team_{index}"), scroll, udim2(0.0, 0.0, 0.0, 0.0), udim2(0.0, 161.0, 0.0, 24.0), 0.5)?;
        let label = self.label("TeamName", frame, udim2(0.0, 16.0, 0.0, 0.0), udim2(0.0, 135.0, 1.0, 0.0), "", self.font(SANS, "Medium"), 15.0, GLYPH, true)?;
        self.set_now(label, "TextTruncate", self.item("TextTruncate", "AtEnd"));
        Some(TeamRow { frame, label })
    }

    fn screen(&self, name: &str, order: f64) -> Option<InstanceId> {
        self.make("ScreenGui", name, None, vec![
            ("DisplayOrder", Value::Number(order)),
            ("ScreenInsets", self.item("ScreenInsets", "DeviceSafeInsets")),
            ("ZIndexBehavior", self.item("ZIndexBehavior", "Sibling")),
            ("ResetOnSpawn", Value::Bool(false)),
        ])
    }
}

impl Tree {
    fn build(engine: &Engine) -> Option<Tree> {
        let b = Builder { engine };
        let icons = |weight| b.font(ICONS, weight);
        let sans = || b.font(SANS, "Medium");
        // The top bar, the health bar, the flash (last: over the rest)
        let bar = b.screen("TopBarApp", 6.0)?;
        let menu = b.button("MenuIcon", bar, udim2(0.0, 16.0, 0.0, 12.0), udim2(0.0, 44.0, 0.0, 44.0), BAR, 0.08)?;
        b.corner(menu, 1.0, 0.0)?;
        b.label("Icon", menu, udim2(0.0, 10.0, 0.0, 10.0), udim2(0.0, 24.0, 0.0, 24.0), "tilt", icons("Regular"), 24.0, GLYPH, false)?;
        b.set_now(menu, "AutoButtonColor", Value::Bool(true));
        let menu_hover = b.panel("StateOverlayRound", menu, udim2(0.0, 0.0, 0.0, 0.0), udim2(1.0, 0.0, 1.0, 0.0), 1.0)?;
        b.set_now(menu_hover, "BackgroundColor3", colour(STATE_LAYER));
        b.corner(menu_hover, 1.0, 0.0)?;
        let unibar = b.panel("Unibar", bar, udim2(0.0, 68.0, 0.0, 12.0), udim2(0.0, 96.0, 0.0, 44.0), 0.08)?;
        b.corner(unibar, 1.0, 0.0)?;
        b.label("Menu", unibar, udim2(0.0, 8.0, 0.0, 4.0), udim2(0.0, 36.0, 0.0, 36.0), "three-bars-horizontal", icons("Regular"), 24.0, GLYPH, false)?;
        let chat_icon = b.label("Chat", unibar, udim2(0.0, 52.0, 0.0, 4.0), udim2(0.0, 36.0, 0.0, 36.0), "speech-bubble-align-center", icons("Bold"), 24.0, GLYPH, false)?;
        // (the Unibar's items' hit areas, with the disc a hover shows)
        let mut items = Vec::new();
        for (name, x) in [("IconHitArea_nine_dot", 8.0), ("IconHitArea_chat", 52.0)] {
            let hit = b.button(name, unibar, udim2(0.0, x, 0.0, 4.0), udim2(0.0, 36.0, 0.0, 36.0), STATE_LAYER, 1.0)?;
            b.corner(hit, 1.0, 0.0)?;
            let disc = b.panel("Hover", hit, udim2(0.0, 0.0, 0.0, 0.0), udim2(1.0, 0.0, 1.0, 0.0), 1.0)?;
            b.set_now(disc, "BackgroundColor3", colour(STATE_LAYER));
            b.corner(disc, 1.0, 0.0)?;
            items.push((hit, disc));
        }
        let items = [items[0], items[1]];
        let health = b.image("HealthBar", bar, udim2(1.0, -141.0, 0.0, 24.0), udim2(0.0, 125.0, 0.0, 20.0), HEALTH_BASE, true)?;
        let fill = b.image("Fill", health, udim2(0.0, 0.0, 0.0, 0.0), udim2(1.0, 0.0, 1.0, 0.0), HEALTH_FILL, true)?;
        let hurt = b.image("HurtOverlay", bar, udim2(0.0, 0.0, 0.0, 0.0), udim2(1.0, 0.0, 1.0, 0.0), HURT_IMAGE, false)?;
        b.set_now(hurt, "ImageColor3", colour(HURT));
        b.set_now(hurt, "Visible", Value::Bool(false));
        // The player list: a top of 18 px cut from a 36 px box with rounded corners, the title row, the player's row, a
        // bottom of 7 px cut from a 14 px box
        let list = b.screen("PlayerList", 1.0)?;
        let holder = b.make("Frame", "Children", Some(list), vec![
            ("Position", udim2(1.0, -170.0, 0.0, 62.0)),
            ("Size", udim2(0.0, 165.0, 0.0, 200.0)),
            ("BackgroundTransparency", Value::Number(1.0)),
        ])?;
        let clip = |name: &str, y: f64, height: f64| {
            b.make("Frame", name, Some(holder), vec![
                ("Position", udim2(0.0, 0.0, 0.0, y)),
                ("Size", udim2(1.0, 0.0, 0.0, height)),
                ("BackgroundTransparency", Value::Number(1.0)),
                ("ClipsDescendants", Value::Bool(true)),
            ])
        };
        let top = clip("TopRoundedRect", 0.0, 18.0)?;
        let top_box = b.panel("DismissIconFrame", top, udim2(0.0, 0.0, 0.0, 0.0), udim2(1.0, 0.0, 0.0, 36.0), 0.3)?;
        b.corner(top_box, 0.0, 7.0)?;
        let dismiss = b.button("DismissButton", top_box, udim2(0.0, 1.0, 0.0, 1.0), udim2(0.0, 20.0, 0.0, 20.0), STATE_LAYER, 1.0)?;
        // (its hit area is square, its highlight rounded)
        let dismiss_hover = b.panel("Hover", dismiss, udim2(0.0, 0.0, 0.0, 0.0), udim2(1.0, 0.0, 1.0, 0.0), 1.0)?;
        b.set_now(dismiss_hover, "BackgroundColor3", colour(STATE_LAYER));
        b.corner(dismiss_hover, 0.0, 8.0)?;
        b.label("imageLabel", dismiss, udim2(0.0, 2.0, 0.0, 2.0), udim2(0.0, 16.0, 0.0, 16.0), "x", icons("Regular"), 16.0, GLYPH, false)?;
        let title = b.panel("TitleBar", holder, udim2(0.0, 0.0, 0.0, 18.0), udim2(1.0, 0.0, 0.0, 20.0), 0.3)?;
        let people = b.label("playersHeader", title, udim2(0.0, 0.0, 0.0, -2.0), udim2(0.0, 161.0, 1.0, 0.0), "People", sans(), 12.0, HEADER, true)?;
        b.make("UIPadding", "Padding", Some(people), vec![("PaddingLeft", Value::UDim(dom::UDim::new(0.0, 15)))])?;
        let mut headers = Vec::new();
        for index in 0..4 {
            let header = b.label(&format!("stat_{index}"), title, udim2(0.0, 0.0, 0.0, -2.0), udim2(0.0, 64.0, 1.0, 0.0), "", sans(), 12.0, HEADER, false)?;
            b.set_now(header, "TextTruncate", b.item("TextTruncate", "AtEnd"));
            headers.push(header);
        }
        let body = b.panel("Body", holder, udim2(0.0, 0.0, 0.0, 18.0), udim2(1.0, 0.0, 0.0, 40.0), 0.3)?;
        // (the rows: a scrolling frame 4 px narrower than the list, its bar 8 wide)
        // (a frame that clips the rows to the list's own width, the scrolling frame in it 4 px narrower: it does not clip,
        // so a separator spans the list)
        let window = b.make("Frame", "ScrollingFrameClippingFrame", Some(holder), vec![
            ("Position", udim2(0.0, 0.0, 0.0, 18.0)),
            ("Size", udim2(1.0, 0.0, 0.0, 40.0)),
            ("BackgroundTransparency", Value::Number(1.0)),
            ("ClipsDescendants", Value::Bool(true)),
        ])?;
        let scroll = b.make("ScrollingFrame", "ScrollingFrame", Some(window), vec![
            ("Position", udim2(0.0, 0.0, 0.0, 0.0)),
            ("Size", udim2(0.0, 161.0, 1.0, 0.0)),
            ("BackgroundTransparency", Value::Number(1.0)),
            ("BorderSizePixel", Value::Number(0.0)),
            ("ClipsDescendants", Value::Bool(false)),
            ("ScrollBarThickness", Value::Number(8.0)),
            ("ScrollBarImageColor3", colour((216.0 / 255.0, 216.0 / 255.0, 216.0 / 255.0))),
            ("ScrollBarImageTransparency", Value::Number(0.5)),
            ("CanvasSize", udim2(0.0, 0.0, 0.0, 40.0)),
            ("ScrollingDirection", b.item("ScrollingDirection", "Y")),
            ("ElasticBehavior", b.item("ElasticBehavior", "Never")),
            ("Selectable", Value::Bool(false)),
        ])?;
        let bottom = clip("BottomRoundedRect", 58.0, 7.0)?;
        let bottom_box = b.panel("1", bottom, udim2(0.0, 0.0, 0.0, -8.0), udim2(1.0, 0.0, 0.0, 14.0), 0.3)?;
        b.corner(bottom_box, 0.0, 7.0)?;
        // The gamepad's pointer, over the rest: the install's texture twice, one over the other, 14 x 14 centred on the mouse
        // (made on a gamepad alone: other devices' GUI stays as it was, instance for instance)
        let pointer = if engine.options.profile.device.kind() == DeviceKind::Gamepad {
            let cursor = b.screen("GamepadPointer", POINTER_ORDER)?;
            let at = udim2(0.0, -8.0, 0.0, -8.0);
            let first = b.image("Pointer", cursor, at.clone(), udim2(0.0, 14.0, 0.0, 14.0), POINTER, false)?;
            let second = b.image("Pointer", cursor, at, udim2(0.0, 14.0, 0.0, 14.0), POINTER, false)?;
            Some((cursor, [first, second]))
        } else {
            None
        };
        Some(Tree {
            bar,
            list,
            menu,
            menu_hover,
            unibar,
            chat_icon,
            items,
            health,
            fill,
            hurt,
            holder,
            dismiss,
            dismiss_hover,
            title,
            people,
            body,
            window,
            scroll,
            bottom,
            headers,
            rows: RefCell::default(),
            pointer,
        })
    }
}

impl Builder<'_> {
    fn set_now(&self, id: InstanceId, property: &str, value: Value) {
        if let Some(name) = self.engine.reflection.name_id(property) {
            core::raw_set_silent(&mut self.engine.state.borrow_mut(), &self.engine.reflection, id, name, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texts a 0.747 client's player list writes for stats (two sessions alike)
    #[test]
    fn stat_texts_are_the_clients() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0"), (7.0, "7"), (999.0, "999"), (1000.0, "1,000"), (1234.0, "1,234"), (9999.0, "9,999"), (10000.0, "10,000"),
            (12345.0, "12,345"), (99999.0, "99,999"), (100000.0, "100,000"), (123456.0, "123,456"), (999999.0, "999,999"),
            (1000000.0, "1M"), (1234567.0, "1.2M"), (9999999.0, "9.9M"), (12345678.0, "12.3M"), (100000000.0, "100M"),
            (999999999.0, "999M"), (1000000000.0, "1B"), (1234567890.0, "1.2B"), (1e12, "1,000B"), (1.5e15, "1,500,000B"),
            (-1.0, "-1"), (-999.0, "-999"), (-1000.0, "-1,000"), (-1234.0, "-1,234"), (-12345.0, "-12,345"), (-1234567.0, "-1.2M"),
            (1050000.0, "1M"), (1099999.0, "1M"), (1100000.0, "1.1M"), (1999999.0, "1.9M"), (2000000.0, "2M"), (10500000.0, "10.5M"),
            (99999999.0, "99.9M"), (123456789.0, "123M"), (1100000000.0, "1.1B"), (9999999999.0, "9.9B"), (12345678901.0, "12.3B"),
            (999999999999.0, "999B"), (-1000000.0, "-1M"), (-1999999.0, "-1.9M"), (-1234567890.0, "-1.2B"),
            (0.5, "0.5"), (0.123456, "0.1"), (1.25, "1.25"), (12.5, "12.5"), (99.99, "99.99"), (1234.5, "1,234.5"), (12345.678, "12.3K"),
            (1e6 + 0.5, "1M"), (-0.5, "-0.5"), (1e-7, "1e-07"), (1.0 / 3.0, "0.3"), (1.234567, "1.2"), (12.3456, "12.3"), (123.456, "123"),
            (2.5, "2.5"), (1.005, "1.005"), (0.05, "0.05"), (0.001, "0.001"), (0.0001, "0.0001"), (5e-5, "0"), (9.99, "9.99"), (9.999, "9.999"),
            (99.999, "99.999"), (999.9, "999.9"), (999.99, "999.99"), (1000.5, "1,000.5"), (9999.9, "9,999.9"), (10000.5, "10K"),
            (99999.9, "99.9K"), (123456.7, "123K"), (1.25e6, "1.2M"), (1e9, "1B"), (3.75, "3.75"), (0.25, "0.25"), (0.75, "0.75"),
            (0.125, "0.125"), (-1.25, "-1.25"), (-0.123, "-0.123"), (-12345.6, "-12.3K"), (1e15, "1,000,000B"), (1e21, "1e+21"),
            (f64::NAN, "nan"), (f64::INFINITY, "inf"),
        ];
        let wrong: Vec<String> = cases.iter().filter(|(value, text)| stat_text(*value) != *text).map(|(value, text)| format!("{value}: {} (client {text})", stat_text(*value))).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The health bar's colour at 2 % steps as a client fills it (a few of the 60 measured shares)
    #[test]
    fn health_colours_are_the_clients() {
        let level = |share: f32| {
            let (r, g, b) = health_colour(share);
            [(r * 255.0).round() as i32, (g * 255.0).round() as i32, (b * 255.0).round() as i32]
        };
        assert_eq!(level(1.0), [27, 252, 107]);
        assert_eq!(level(0.8), [27, 252, 107]);
        assert_eq!(level(0.5), [250, 235, 0]);
        assert_eq!(level(0.4), [239, 216, 6]);
        assert_eq!(level(0.2), [249, 54, 3]);
        assert_eq!(level(0.05), [255, 28, 0]);
        assert_eq!(level(0.0), [255, 28, 0]);
    }

    /// The columns' order: one table for the session (names set as stats come, nil when they go), pairs order, then
    /// Luau's table.sort by priority. A 0.747 client's session of 85 sets made one after another (each in child order,
    /// reversed and one value at a time; then a Priority 10 / -10 / IsPrimary child on C), replayed in the same order
    fn replay(runs: &[(&str, &str)]) -> Vec<String> {
        let mut table = StatTable::<u32>::default();
        let mut next = 0;
        let mut wrong = Vec::new();
        for &(made, shown) in runs {
            let (names, priority) = made.split_once('@').map_or((made, 0.0), |(names, priority)| (names, priority.parse::<f64>().unwrap()));
            let now: Vec<(u32, String)> = names.split(',').map(|name| {
                next += 1;
                (next, name.to_string())
            }).collect();
            table.sync(&now);
            let mut order = table.order(&|name: &str| if name == "C" { priority } else { 0.0 });
            order.truncate(4);
            if order.join(",") != shown {
                wrong.push(format!("{made}: {} (client {shown})", order.join(",")));
            }
            table.sync(&[]);
        }
        wrong
    }

    #[test]
    fn stat_order_follows_a_clients_session() {
        let wrong = replay(&[
            ("Coins,Gems", "Gems,Coins"), ("Gems,Coins", "Gems,Coins"), ("Kills,Deaths", "Deaths,Kills"),
            ("Deaths,Kills", "Deaths,Kills"), ("Z,Y", "Y,Z"), ("Y,Z", "Y,Z"), ("Points,Time", "Time,Points"),
            ("Time,Points", "Time,Points"), ("Cash,Level", "Level,Cash"), ("Level,Cash", "Level,Cash"),
            ("Wins,Losses", "Losses,Wins"), ("Losses,Wins", "Losses,Wins"), ("Gold,Silver", "Silver,Gold"),
            ("Silver,Gold", "Silver,Gold"), ("HP,MP", "HP,MP"), ("MP,HP", "HP,MP"), ("Score,Rank", "Score,Rank"),
            ("Rank,Score", "Score,Rank"), ("Stage", "Stage"), ("Level,XP,Gold", "Level,XP,Gold"),
            ("Gold,XP,Level", "Level,XP,Gold"), ("Wins,Coins,Rebirths", "Wins,Rebirths,Coins"),
            ("Rebirths,Coins,Wins", "Wins,Rebirths,Coins"), ("A,B,C", "A,C,B"), ("C,B,A", "A,C,B"),
            ("Coins,Rank,Speed", "Speed,Rank,Coins"), ("Speed,Rank,Coins", "Speed,Rank,Coins"),
            ("Kills,Deaths,Assists", "Kills,Assists,Deaths"), ("Assists,Deaths,Kills", "Kills,Assists,Deaths"),
            ("X,Y,Z", "Y,X,Z"), ("Z,Y,X", "Y,X,Z"), ("Cash,Gems,Level", "Gems,Level,Cash"),
            ("Level,Gems,Cash", "Gems,Level,Cash"), ("Stage,Time,Coins", "Time,Stage,Coins"),
            ("Coins,Time,Stage", "Time,Stage,Coins"), ("One,Two,Three,Four", "One,Three,Four,Two"),
            ("Four,Three,Two,One", "One,Three,Four,Two"), ("W,X,Y,Z", "Y,W,X,Z"), ("Z,Y,X,W", "Y,W,X,Z"),
            ("A,B,C,D", "A,C,D,B"), ("D,C,B,A", "A,C,D,B"), ("Kills,Deaths,Wins,Coins", "Deaths,Wins,Kills,Coins"),
            ("Coins,Wins,Deaths,Kills", "Deaths,Wins,Kills,Coins"), ("Level,XP,Gold,Gems", "Gems,XP,Level,Gold"),
            ("Gems,Gold,XP,Level", "Gems,XP,Level,Gold"), ("North,South,East,West", "West,East,South,North"),
            ("West,East,South,North", "West,East,South,North"), ("Red,Green,Blue,Alpha", "Alpha,Blue,Green,Red"),
            ("Alpha,Blue,Green,Red", "Alpha,Blue,Green,Red"), ("Cash,Rank,Speed,Time", "Speed,Time,Rank,Cash"),
            ("Time,Speed,Rank,Cash", "Speed,Time,Rank,Cash"), ("A,B,C,D,E", "A,E,B,C"), ("E,D,C,B,A", "A,E,B,C"),
            ("One,Two,Three,Four,Five", "Four,Five,One,Two"), ("Five,Four,Three,Two,One", "Four,Five,One,Two"),
            ("Kills,Deaths,Wins,Coins,Gems", "Kills,Deaths,Wins,Gems"),
            ("Gems,Coins,Wins,Deaths,Kills", "Kills,Deaths,Wins,Gems"), ("A,B,C,D,E,F", "A,E,D,B"),
            ("F,E,D,C,B,A", "A,E,D,B"), ("Alpha,Beta,Gamma,Delta,Epsilon,Zeta", "Beta,Delta,Gamma,Epsilon"),
            ("Zeta,Epsilon,Delta,Gamma,Beta,Alpha", "Beta,Delta,Gamma,Epsilon"),
            ("Points,Level,Time", "Level,Time,Points"), ("Time,Level,Points", "Level,Time,Points"),
            ("Money,Wins", "Money,Wins"), ("Wins,Money", "Money,Wins"), ("a,b,c,d", "a,b,c,d"), ("d,c,b,a", "a,b,c,d"),
            ("Strength,Speed,Rebirths,Coins", "Speed,Strength,Rebirths,Coins"),
            ("Coins,Rebirths,Speed,Strength", "Speed,Strength,Rebirths,Coins"), ("P1,P2,P3,P4", "P2,P4,P3,P1"),
            ("P4,P3,P2,P1", "P2,P4,P3,P1"), ("A,B,C,D", "A,C,D,B"), ("D,C,B,A", "A,C,D,B"),
            ("One,Two,Three,Four", "One,Three,Four,Two"), ("Four,Three,Two,One", "One,Three,Four,Two"),
            ("Coins,Gems", "Gems,Coins"), ("Gems,Coins", "Gems,Coins"),
            ("Kills,Deaths,Wins,Coins", "Deaths,Wins,Kills,Coins"),
            ("Coins,Wins,Deaths,Kills", "Deaths,Wins,Kills,Coins"), ("A,B,C,D,E", "A,E,B,C"), ("E,D,C,B,A", "A,E,B,C"),
            ("A,B,C@10.0", "C,A,B"), ("A,B,C@-10.0", "A,B,C"), ("A,B,C@inf", "C,A,B"), ("A,B,C", "A,C,B"),
        ]);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A second session in another order: the same sets made reversed first then in child order, the client's columns
    /// follow the names' first order (Gems,Coins first: Coins,Gems; round 1's Coins,Gems first: Gems,Coins); its one set
    /// whose re-add the client's garbage collector had cut off from the old slot is left out
    #[test]
    fn stat_order_follows_the_first_order_a_session_met() {
        let wrong = replay(&[
            ("Gems,Coins", "Coins,Gems"), ("Deaths,Kills", "Kills,Deaths"), ("Kills,Deaths", "Kills,Deaths"), ("Level,Cash", "Cash,Level"),
            ("Cash,Level", "Cash,Level"), ("Four,Three,Two,One", "Three,Four,One,Two"), ("One,Two,Three,Four", "Three,Four,One,Two"),
            ("D,C,B,A", "A,C,D,B"), ("A,B,C,D", "A,C,D,B"), ("Coins,Time,Stage", "Stage,Time,Coins"), ("Stage,Time,Coins", "Stage,Time,Coins"),
            ("E,D,C,B,A", "A,E,B,C"), ("A,B,C,D,E", "A,E,B,C"), ("d,c,b,a", "a,b,c,d"), ("a,b,c,d", "a,b,c,d"), ("Time,Level,Points", "Time,Level,Points"),
            ("Points,Level,Time", "Time,Level,Points"), ("Coins,Gems", "Gems,Coins"), ("Coins,Gems", "Gems,Coins"),
        ]);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The teams' places as a 0.747 client gives them (U07: teams made on a sim server and its client, the rows' LayoutOrder
    /// read; two sessions alike): the server's in the order they came (made Zeta, Alpha, Lime and parented Lime, Zeta, Alpha),
    /// one out and back in another frame last, out and back in one frame where it was, the client's own before every server's
    /// in the order they came, a later server's team last
    #[test]
    fn teams_take_the_places_a_client_gives_them() {
        let id = |index: u32| InstanceId { index, generation: 1 };
        let (lime, zeta, alpha, mine, mid, echo) = (id(1), id(2), id(3), id(4), id(5), id(6));
        let mut order = TeamOrder::default();
        let shown = |order: &mut TeamOrder, teams: &[(InstanceId, bool)], frame: u64| -> Vec<InstanceId> {
            let mut teams = teams.to_vec();
            order.sort(&mut teams, frame);
            teams.into_iter().map(|(team, _)| team).collect()
        };
        for team in [lime, zeta, alpha] {
            order.came(team, false, 10);
        }
        // (child order would be Zeta, Alpha, Lime had they been made so: the order they came decides)
        assert_eq!(shown(&mut order, &[(zeta, false), (alpha, false), (lime, false)], 11), [lime, zeta, alpha]);
        order.left(zeta, 20);
        order.came(zeta, false, 25);
        assert_eq!(shown(&mut order, &[(lime, false), (alpha, false), (zeta, false)], 26), [lime, alpha, zeta]);
        order.left(alpha, 30);
        order.came(alpha, false, 30);
        assert_eq!(shown(&mut order, &[(lime, false), (zeta, false), (alpha, false)], 31), [lime, alpha, zeta]);
        order.came(mine, true, 40);
        order.came(mid, true, 50);
        order.came(echo, false, 60);
        let now = [(lime, false), (zeta, false), (alpha, false), (mine, true), (mid, true), (echo, false)];
        assert_eq!(shown(&mut order, &now, 61), [mine, mid, lime, alpha, zeta, echo]);
        // (a team gone from Teams has no place; one the list meets in Teams without having seen it come takes the next)
        order.left(lime, 70);
        let unseen = id(7);
        assert_eq!(shown(&mut order, &[(zeta, false), (unseen, false), (mine, true)], 71), [mine, zeta, unseen]);
        assert!(!order.places.contains_key(&lime));
    }

    /// The flash: in over 0.1 s, held to 2/15 s, out over 0.5 s (the client's captures frame by frame); a second hit starts
    /// from where the first left it
    #[test]
    fn hurt_flash_fades_in_and_out() {
        let hit = Hit { frame: 10, from: 1.0 };
        let at = |frame| hurt_transparency(hit, frame, 1.0 / 60.0);
        assert_eq!(at(10), Some(1.0));
        assert!((at(13).unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(at(16), Some(0.0));
        assert_eq!(at(18), Some(0.0));
        assert!((at(19).unwrap() - 1.0 / 30.0).abs() < 1e-9);
        assert!((at(47).unwrap() - 29.0 / 30.0).abs() < 1e-9);
        assert_eq!(at(48), None);
        let again = Hit { frame: 20, from: 1.0 / 30.0 };
        assert!((hurt_transparency(again, 23, 1.0 / 60.0).unwrap() - 1.0 / 60.0).abs() < 1e-9);
    }

    /// Every width of the Unibar a 0.747 client drew in trains of 2 to 6 calls turning chat off and on (data/studio/
    /// topbar-motion.json: the calls' frames, and the width read each Heartbeat from the frame before the first; the calls
    /// were made in a Heartbeat handler, so a call in frame n counts from frame n + 1)
    #[test]
    fn the_unibar_follows_calls_in_between_as_a_client_does() {
        let data: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/topbar-motion.json")).expect("topbar-motion.json");
        let (mut frames, mut wrong) = (0, Vec::new());
        for train in data["chat"].as_array().unwrap() {
            let mut on = train["on"] == true;
            let unibar = Unibar::default();
            let calls: Vec<u64> = train["calls"].as_array().unwrap().iter().map(|call| call.as_u64().unwrap()).collect();
            for (frame, width) in train["widths"].as_array().unwrap().iter().enumerate() {
                // (a call made in frame n shows from n + 1 on: the widths before it are read in n)
                let frame = frame as u64;
                if calls.iter().any(|&call| call + 1 == frame) {
                    on = !on;
                    unibar.turn(on, frame);
                }
                frames += 1;
                if unibar.edge(on, frame) - 68.0 != width.as_f64().unwrap() {
                    wrong.push((train["calls"].to_string(), frame, unibar.edge(on, frame) - 68.0, width.as_f64().unwrap()));
                }
            }
        }
        assert!(frames > 2000, "{frames}");
        assert!(wrong.is_empty(), "{} of {frames}: {wrong:?}", wrong.len());
    }

    /// Of the calls in one window the first that changes what StarterGui says shows (a 0.747 client: off and on in a handler
    /// leaves chat off, on and off leaves it on); one from a Heartbeat handler and one in the next frame's simulation step
    /// leave the Unibar where it is
    #[test]
    fn calls_in_one_frame_show_as_in_a_client() {
        let unibar = Unibar::default();
        let takes = |calls: &[bool]| -> Vec<bool> {
            unibar.window.set(unibar.window.get() + 1);
            calls.iter().map(|&on| unibar.takes(on)).collect()
        };
        assert_eq!(takes(&[false, true]), [true, false]);
        assert_eq!(takes(&[true, false, true]), [false, true, false]);
        assert_eq!(takes(&[false, false, true]), [true, false, false]);
        assert_eq!(takes(&[false]), [true]);
        unibar.turn(false, 10);
        unibar.turn(true, 10);
        assert_eq!(unibar.edge(true, 11), 164.0);
        unibar.turn(false, 20);
        assert_eq!((unibar.edge(false, 20), unibar.edge(false, 21), unibar.edge(false, 60)), (164.0, 138.0, 120.0));
        // (chat's glyph goes and comes the frame after each)
        unibar.turn(true, 70);
        unibar.turn(false, 71);
        assert_eq!([69, 70, 71, 72, 73].map(|frame| unibar.glyph(false, frame)), [false, false, true, false, false]);
    }

    /// The flash of every train of hits a 0.747 client showed (data/studio/topbar-motion.json: the frames of the hits, made in a
    /// Heartbeat handler, and the overlay's ImageTransparency read each Heartbeat from the first hit's): hits while it comes up
    /// change nothing, at its fullest they hold it, in its fade they start it again
    #[test]
    fn hits_during_a_flash_show_as_in_a_client() {
        let data: serde_json::Value = serde_json::from_str(include_str!("../../../data/studio/topbar-motion.json")).expect("topbar-motion.json");
        let duration = 1.0 / 60.0;
        let (mut frames, mut wrong) = (0, Vec::new());
        for train in data["hits"].as_array().unwrap() {
            let hits: Vec<u64> = train["hits"].as_array().unwrap().iter().map(|hit| hit.as_u64().unwrap()).collect();
            // (an earlier flash, over: the session's first is a frame ahead)
            let mut hit = Some(Hit { frame: 0, from: 1.0 });
            let start = 1000;
            for (frame, read) in train["transparency"].as_array().unwrap().iter().enumerate() {
                let frame = start + frame as u64;
                if hits.iter().any(|&at| start + at + 1 == frame) {
                    let last = hit.unwrap();
                    if !hurt_comes_up(last, frame - 1, duration) {
                        hit = Some(Hit { frame, from: hurt_transparency(last, frame - 1, duration).unwrap_or(1.0) });
                    }
                }
                frames += 1;
                let shown = hurt_transparency(hit.unwrap(), frame, duration).unwrap_or(1.0);
                if (shown - read.as_f64().unwrap()).abs() > 1e-4 {
                    wrong.push((train["hits"].to_string(), frame - start, shown, read.as_f64().unwrap()));
                }
            }
        }
        assert!(frames > 2000, "{frames}");
        assert!(wrong.is_empty(), "{} of {frames}: {:?}", wrong.len(), &wrong[..wrong.len().min(12)]);
    }
}

#[cfg(test)]
mod run_tests {
    use serde_json::Value as Json;

    /// The scene of `fixture` (fixtures/) at 900 x 500 with `extra` options
    fn scene(fixture: &str, extra: &[&str]) -> Json {
        let repo = crate::engine::default_repo();
        let mut list: Vec<String> = vec![
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
            "--fixture".into(), repo.join("fixtures").join(fixture).to_string_lossy().into_owned(),
            "--viewport".into(), "900x500".into(), "--time".into(), "1.5".into(), "--no-snapshots".into(),
        ];
        list.extend(extra.iter().map(|arg| arg.to_string()));
        crate::engine::cli::run_once(&crate::engine::cli::parse(&list).unwrap()).unwrap().scene
    }

    /// The node at `path` (its rect and whether it shows)
    fn node<'a>(scene: &'a Json, path: &str) -> Option<&'a Json> {
        scene["nodes"].as_array().unwrap().iter().find(|node| node["path"] == path)
    }

    fn rect(scene: &Json, path: &str) -> Vec<f64> {
        node(scene, path).unwrap_or_else(|| panic!("no {path}"))["rect"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()
    }

    /// Whether the node at `path` shows (a hidden one may not be exported at all)
    fn visible(scene: &Json, path: &str) -> bool {
        node(scene, path).is_some_and(|node| node["visible"] != false)
    }

    fn text(scene: &Json, path: &str) -> String {
        node(scene, path).unwrap_or_else(|| panic!("no {path}"))["props"]["text"].as_str().unwrap_or("").to_string()
    }

    /// A play run draws Roblox's top bar, player list (with the leaderstats) and health bar over the game's GUI, last, in
    /// the CoreGui pass; edit mode and a play run without a top-bar inset draw none
    #[test]
    fn a_play_run_draws_roblox_gui() {
        let play = scene("chrome-topbar.luau", &["--mode", "play"]);
        assert_eq!(rect(&play, "TopBarApp.MenuIcon"), [16.0, 12.0, 44.0, 44.0]);
        assert_eq!(rect(&play, "TopBarApp.Unibar"), [68.0, 12.0, 96.0, 44.0]);
        assert!(visible(&play, "TopBarApp.Unibar.Chat"));
        // (two stats: 165 + 2 x 77 wide at the right edge less 170 + 2 x 77)
        assert_eq!(rect(&play, "PlayerList.Children")[..3], [576.0, 62.0, 319.0]);
        assert_eq!(text(&play, "PlayerList.Children.ScrollingFrameClippingFrame.ScrollingFrame.PlayerEntry_0.PlayerName"), "Player");
        let columns: Vec<(String, String)> = (0..2)
            .map(|index| (text(&play, &format!("PlayerList.Children.TitleBar.stat_{index}")), text(&play, &format!("PlayerList.Children.ScrollingFrameClippingFrame.ScrollingFrame.PlayerEntry_0.PlayerStatDisplay_{index}"))))
            .collect();
        assert_eq!(columns, [("Rank".to_string(), "Gold".to_string()), ("Coins".to_string(), "12,345".to_string())]);
        assert_eq!(rect(&play, "TopBarApp.HealthBar"), [759.0, 24.0, 125.0, 20.0]);
        assert_eq!(rect(&play, "TopBarApp.HealthBar.Fill")[2], 37.5);
        let layers = play["layers"].as_array().unwrap();
        let last: Vec<(f64, bool)> = layers[layers.len() - 2..].iter().map(|layer| (layer["displayOrder"].as_f64().unwrap(), layer["playerGui"] == true)).collect();
        assert_eq!(last, [(1.0, false), (6.0, false)], "the player list and the top bar last, in the CoreGui pass");
        for (name, extra) in [("edit", &["--mode", "edit"][..]), ("no inset", &["--mode", "play", "--topbar-inset", "0"][..])] {
            let none = scene("chrome-topbar.luau", extra);
            assert!(node(&none, "TopBarApp").is_none() && node(&none, "PlayerList").is_none(), "{name}");
        }
    }

    /// A play run of `body` (a fixture's, run once; `at(n, f)` calls f in the n-th `signal` of the run, frame n - 1) at frame
    /// `frame`, 1280 x 720
    fn played(name: &str, signal: &str, body: &str, frame: u32) -> Json {
        let source = format!(
            r##"return function(Target)
	local Players, RunService, StarterGui = game:GetService("Players"), game:GetService("RunService"), game:GetService("StarterGui")
	local Me = Players.LocalPlayer
	local function rig(health)
		local model = Instance.new("Model")
		local humanoid = Instance.new("Humanoid")
		humanoid.Health = health
		humanoid.Parent = model
		model.Parent = workspace
		return model, humanoid
	end
	local function stat(class, name, value)
		local folder = Me:FindFirstChild("leaderstats")
		if not folder then
			folder = Instance.new("Folder")
			folder.Name = "leaderstats"
			folder.Parent = Me
		end
		local v = Instance.new(class)
		v.Name = name
		v.Value = value
		v.Parent = folder
		return v
	end
	local function core(name, on)
		StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType[name], on)
	end
	local steps, n = {{}}, 0
	local function at(frame, f)
		steps[frame] = f
	end
	{body}
	RunService.{signal}:Connect(function()
		n += 1
		if steps[n] then
			steps[n]()
		end
	end)
	return function() end
end
"##
        );
        let dir = std::env::temp_dir().join(format!("rur-chrome-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{name}-{signal}.luau"));
        std::fs::write(&file, source).unwrap();
        let repo = crate::engine::default_repo();
        let list: Vec<String> = vec![
            "--repo".into(), repo.to_string_lossy().into_owned(),
            "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
            "--fixture".into(), file.to_string_lossy().into_owned(),
            "--viewport".into(), "1280x720".into(), "--time".into(), format!("{}", f64::from(frame) / 60.0), "--no-snapshots".into(),
            "--mode".into(), "play".into(),
        ];
        crate::engine::cli::run_once(&crate::engine::cli::parse(&list).unwrap()).unwrap().scene
    }

    /// The player list's left edge (None while it is hidden)
    fn list_left(scene: &Json) -> Option<f64> {
        visible(scene, "PlayerList").then(|| rect(scene, "PlayerList.Children")[0]).filter(|_| visible(scene, "PlayerList.Children"))
    }

    /// The flash's ImageTransparency (None without one)
    fn flash(scene: &Json) -> Option<f64> {
        node(scene, "TopBarApp.HurtOverlay").filter(|node| node["visible"] != false).and_then(|node| node["image"]["transparency"].as_f64())
    }

    /// SetCoreGuiEnabled PlayerList on again slides the list in by its width, a frame after a Heartbeat handler's call and in
    /// the frame of a PreSimulation handler's (every frame of two sessions on the sim's frame clock), the first frame its top
    /// alone (most of the calls on the client's own clock); SetCore TopbarEnabled shows its top alone for two frames
    #[test]
    fn the_player_list_comes_back_as_in_a_client() {
        let stats = ["", "stat(\"IntValue\", \"Coins\", 1)", "stat(\"IntValue\", \"Coins\", 1) stat(\"StringValue\", \"Rank\", \"Gold\")"];
        // (the drawn left edges from the first shown frame on)
        let lefts: [&[f64]; 3] = [
            &[1138.0, 1129.0, 1122.0, 1117.0, 1114.0, 1112.0, 1111.0, 1111.0, 1110.0],
            &[1073.0, 1061.0, 1050.0, 1043.0, 1039.0, 1036.0, 1035.0, 1034.0, 1034.0, 1033.0],
            &[1009.0, 992.0, 979.0, 969.0, 964.0, 960.0, 958.0, 957.0, 957.0, 956.0],
        ];
        for (stats, lefts) in stats.iter().zip(lefts) {
            let body = format!("{stats}\n\tat(20, function() core(\"PlayerList\", false) end)\n\tat(30, function() core(\"PlayerList\", true) end)");
            for (signal, first) in [("Heartbeat", 31), ("PreSimulation", 30)] {
                let name = format!("list-{}", lefts.len() + lefts[0] as usize);
                assert_eq!(list_left(&played(&name, signal, &body, first - 1)), None, "{signal}");
                for (index, &left) in lefts.iter().enumerate() {
                    let scene = played(&name, signal, &body, first + index as u32);
                    assert_eq!(list_left(&scene), Some(left), "{signal}, frame {index}");
                    // (its first frame its top alone)
                    let tall = rect(&scene, "PlayerList.Children")[3];
                    assert_eq!(tall == if stats.is_empty() { 25.0 } else { 45.0 }, index == 0, "{signal}, frame {index}: {tall}");
                }
            }
            let height = if stats.is_empty() { 25.0 } else { 45.0 };
            let body = format!("{stats}\n\tat(20, function() StarterGui:SetCore(\"TopbarEnabled\", false) end)\n\tat(30, function() StarterGui:SetCore(\"TopbarEnabled\", true) end)");
            for (signal, first) in [("Heartbeat", 31), ("PreSimulation", 30)] {
                let name = format!("top-{height}-{}", lefts[0]);
                let tops: Vec<Option<f64>> = (0..4).map(|index| {
                    let scene = played(&name, signal, &body, first - 1 + index);
                    list_left(&scene).map(|_| rect(&scene, "PlayerList.Children")[3])
                }).collect();
                let whole = tops[3].unwrap();
                assert_eq!(tops, [None, Some(height), Some(height), Some(whole)], "{signal}");
                assert!(whole > height + 10.0);
            }
        }
    }

    /// Drops of Health while the Health core GUI is off flash as it comes back, if it is that much less than it last showed
    /// (40 of 100 does, 3 does not, one healed again does not, a new Character's does); a call in a Heartbeat handler shows
    /// from the next frame, one in PreSimulation in its own; a flash goes on behind it; a new Character with less health
    /// flashes (frames of two sessions on the sim's frame clock)
    #[test]
    fn drops_while_health_is_off_flash_as_it_comes_back() {
        let run = |signal: &str, name: &str, off: &str, frame: u32| {
            // (the first hit of a run, over by then: its flash is a frame ahead of later ones)
            let body = format!(
                "local model, hum = rig(100)\n\tMe.Character = model\n\tat(2, function() hum.Health = 90 end)\n\tat(80, function() core(\"Health\", false) end)\n\tat(85, function() {off} end)\n\tat(95, function() core(\"Health\", true) end)"
            );
            played(name, signal, &body, frame)
        };
        for (signal, first) in [("Heartbeat", 96), ("PreSimulation", 95)] {
            let hidden = run(signal, "drop", "hum.Health = 50", first - 1);
            assert!(!visible(&hidden, "TopBarApp.HealthBar") && flash(&hidden).is_none(), "{signal}");
            let shown = run(signal, "drop", "hum.Health = 50", first);
            assert!(visible(&shown, "TopBarApp.HealthBar"), "{signal}");
            // (from transparency 1 in its first frame to 0 in a tenth of a second)
            for (frames, transparency) in [(1, 5.0 / 6.0), (3, 0.5), (5, 1.0 / 6.0)] {
                let now = flash(&run(signal, "drop", "hum.Health = 50", first + frames)).expect("a flash");
                assert!((now - transparency).abs() < 1e-3, "{signal}, {frames}: {now}");
            }
        }
        for (name, off, flashes) in [
            ("small", "hum.Health = 87", false),
            ("healed", "hum.Health = 50 hum.Health = 90", false),
            ("new", "model:Destroy() Me.Character = (rig(50))", true),
        ] {
            assert_eq!(flash(&run("Heartbeat", name, off, 100)).is_some(), flashes, "{name}");
        }
        // the bar and the flash go a frame after a Heartbeat handler's call, and the flash goes on meanwhile
        let body = "local model, hum = rig(100)\n\tMe.Character = model\n\tat(20, function() hum.Health = 60 end)\n\tat(25, function() core(\"Health\", false) end)\n\tat(35, function() core(\"Health\", true) end)";
        let seen: Vec<Option<f64>> = [25, 26, 35, 36].map(|frame| flash(&played("behind", "Heartbeat", body, frame))).to_vec();
        assert!(seen[0].is_some() && seen[1].is_none() && seen[2].is_none(), "{seen:?}");
        // (17 frames into the run's first hit)
        assert!((seen[3].unwrap() - (17.0 / 60.0 - 2.0 / 15.0) / 0.5).abs() < 1e-3, "{seen:?}");
        // a new Character with less health, the GUI on
        let body = "local model = rig(80)\n\tMe.Character = model\n\tat(20, function() model:Destroy() Me.Character = (rig(25)) end)";
        assert!(flash(&played("character", "Heartbeat", body, 22)).is_some());
        let body = "local model = rig(20)\n\tMe.Character = model\n\tat(20, function() model:Destroy() Me.Character = (rig(80)) end)";
        assert!(flash(&played("healthier", "Heartbeat", body, 22)).is_none());
    }

    /// IntConstrainedValue and DoubleConstrainedValue stats give columns as IntValues and NumberValues do, and sort the rows
    #[test]
    fn constrained_values_are_stats() {
        let body = "for _, c in { { \"IntConstrainedValue\", \"Gems\", 1500 }, { \"DoubleConstrainedValue\", \"Share\", 0.3333 } } do\n\t\tlocal v = stat(c[1], c[2], 0)\n\t\tv.MaxValue = 1000\n\t\tv.Value = c[3]\n\tend";
        let scene = played("constrained", "Heartbeat", body, 30);
        let mut columns: Vec<(String, String)> = (0..2)
            .map(|index| (text(&scene, &format!("PlayerList.Children.TitleBar.stat_{index}")), text(&scene, &format!("PlayerList.Children.ScrollingFrameClippingFrame.ScrollingFrame.PlayerEntry_0.PlayerStatDisplay_{index}"))))
            .collect();
        columns.sort();
        assert_eq!(columns, [("Gems".to_string(), "1,000".to_string()), ("Share".to_string(), "0.3333".to_string())]);
    }

    /// A stat that comes or goes in a RenderStepped or PreSimulation handler shows in the next frame, one in a Heartbeat handler
    /// a frame later: its column, its value and the title row; a value written shows at once (U07: a 0.747 client on its own
    /// clock, frame by frame, two sessions alike). A gone stat shows its value in that frame.
    #[test]
    fn stats_come_and_go_a_frame_late_after_the_simulation_step() {
        const CELL: &str = "PlayerList.Children.ScrollingFrameClippingFrame.ScrollingFrame.PlayerEntry_0.PlayerStatDisplay_0";
        let body = "local coins\n\tat(20, function() coins = stat(\"IntValue\", \"Coins\", 5) end)\n\tat(30, function() coins.Value = 12 end)\n\tat(40, function() coins:Destroy() end)\n\tat(50, function() stat(\"IntValue\", \"Kills\", 3) end)\n\tat(60, function() Me.leaderstats:Destroy() end)";
        // (a run's n-th RenderStepped is in the frame its n-th export draws, its n-th PreSimulation and Heartbeat a frame before)
        for (signal, late) in [("Heartbeat", 1), ("PreSimulation", 0), ("RenderStepped", 1)] {
            let at = |frame: u32| played("stats-late", signal, body, frame);
            let (left, cell) = (|scene: &Json| list_left(scene).unwrap(), |scene: &Json| text(scene, CELL));
            assert_eq!(left(&at(19 + late)), 1110.0, "{signal}");
            let first = at(20 + late);
            assert_eq!((left(&first), cell(&first), text(&first, "PlayerList.Children.TitleBar.stat_0")), (1033.0, "5".into(), "Coins".into()), "{signal}");
            assert_eq!(cell(&at(29)), "5", "{signal}");
            assert_eq!(cell(&at(30)), "12", "{signal}");
            let gone = at(39 + late);
            assert_eq!((left(&gone), cell(&gone)), (1033.0, "12".into()), "{signal}");
            assert_eq!(left(&at(40 + late)), 1110.0, "{signal}");
            assert_eq!(left(&at(49 + late)), 1110.0, "{signal}");
            assert_eq!(left(&at(50 + late)), 1033.0, "{signal}");
            assert_eq!(left(&at(59 + late)), 1033.0, "{signal}");
            let after = at(60 + late);
            assert_eq!((left(&after), visible(&after, "PlayerList.Children.TitleBar")), (1110.0, false), "{signal}");
        }
    }

    /// The team headers the list shows, top to bottom
    fn team_heads(scene: &Json) -> Vec<String> {
        let rows = scene["nodes"].as_array().unwrap().iter().filter(|node| {
            let path = node["path"].as_str().unwrap_or("");
            path.contains(".ScrollingFrame.Team_") && !path.ends_with(".TeamName") && node["visible"] != false
        });
        let mut heads: Vec<(f64, String)> = rows
            .map(|row| {
                let label = format!("{}.TeamName", row["path"].as_str().unwrap());
                (row["rect"][1].as_f64().unwrap(), text(scene, &label))
            })
            .collect();
        heads.sort_by(|a, b| a.0.total_cmp(&b.0));
        heads.into_iter().map(|(_, name)| name).collect()
    }

    /// The teams in the list as a 0.747 client places them (U07): a loopback run's server makes Zeta and Alpha before the
    /// join and Echo later, and moves Zeta out of Teams and back; the client makes Lime. The client's own team shows first,
    /// the server's in the order they came, Zeta last once it came again; the players of no team under "Neutral", last
    #[test]
    fn teams_show_where_a_client_puts_them() {
        const SERVER: &str = "return {\n\tServer = function(Context)\n\t\tlocal Teams = game:GetService(\"Teams\")\n\t\tlocal function team(name, color)\n\t\t\tlocal made = Instance.new(\"Team\")\n\t\t\tmade.Name = name\n\t\t\tmade.TeamColor = BrickColor.new(color)\n\t\t\tmade.AutoAssignable = false\n\t\t\tmade.Parent = Teams\n\t\t\treturn made\n\t\tend\n\t\tlocal zeta = team(\"Zeta\", \"Bright red\")\n\t\tteam(\"Alpha\", \"Bright blue\")\n\t\ttask.wait(0.4)\n\t\tteam(\"Echo\", \"Magenta\")\n\t\ttask.wait(0.4)\n\t\tzeta.Parent = nil\n\t\ttask.wait(0.1)\n\t\tzeta.Parent = Teams\n\tend,\n}\n";
        const FIXTURE: &str = "return function(Target)\n\ttask.delay(0.1, function()\n\t\tlocal made = Instance.new(\"Team\")\n\t\tmade.Name = \"Lime\"\n\t\tmade.TeamColor = BrickColor.new(\"Lime green\")\n\t\tmade.AutoAssignable = false\n\t\tmade.Parent = game:GetService(\"Teams\")\n\tend)\nend\n";
        let directory = std::env::temp_dir().join(format!("rur-teams-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let root = directory.join("root");
        std::fs::create_dir_all(root.join("ReplicatedStorage")).unwrap();
        let (server, fixture) = (directory.join("server.luau"), directory.join("teams.luau"));
        std::fs::write(&server, SERVER).unwrap();
        std::fs::write(&fixture, FIXTURE).unwrap();
        let repo = crate::engine::default_repo();
        let at = |time: &str| {
            let list: Vec<String> = [
                "--repo", &repo.to_string_lossy(), "--roots", &root.to_string_lossy(), "--fixture", &fixture.to_string_lossy(), "--viewport", "1280x720",
                "--time", time, "--no-snapshots", "--mode", "play", "--run-context", "loopback", "--server-harness", &server.to_string_lossy(),
            ]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
            team_heads(&crate::engine::cli::run_once(&crate::engine::cli::parse(&list).unwrap()).unwrap().scene)
        };
        assert_eq!(at("0.3"), ["Lime", "Zeta", "Alpha", "Neutral"]);
        assert_eq!(at("0.7"), ["Lime", "Zeta", "Alpha", "Echo", "Neutral"]);
        assert_eq!(at("1.3"), ["Lime", "Alpha", "Echo", "Zeta", "Neutral"]);
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// SetCoreGuiEnabled Chat and PlayerList false: one button in the Unibar, no list; GuiService's inset stays 58
    #[test]
    fn the_game_turns_pieces_off() {
        let off = scene("chrome-off.luau", &["--mode", "play"]);
        assert_eq!(rect(&off, "TopBarApp.Unibar"), [68.0, 12.0, 52.0, 44.0]);
        assert!(!visible(&off, "TopBarApp.Unibar.Chat"));
        assert!(!visible(&off, "PlayerList"));
        assert!(!visible(&off, "TopBarApp.HealthBar"));
        let story = off["nodes"].as_array().unwrap().iter().find(|node| node["name"] == "Inset").unwrap();
        assert_eq!(story["props"]["text"], "inset 58");
    }

    /// A TopbarSafeInsets ScreenGui's band follows the Unibar frame by frame after chat goes off and on, as a client's
    /// AbsolutePosition reads each Heartbeat from the call's frame: a call in PreSimulation moves it from the next frame
    /// on, one in a Heartbeat handler a frame later
    #[test]
    fn the_band_follows_the_unibar() {
        let run = scene("chrome-band.luau", &["--mode", "play", "--time", "2.4"]);
        let read = |name: &str| -> Vec<f64> {
            let node = run["nodes"].as_array().unwrap().iter().find(|node| node["name"] == name).unwrap();
            node["props"]["text"].as_str().unwrap().split(' ').skip(1).map(|value| value.parse().unwrap()).collect()
        };
        // (the Unibar's right edge, the frames after a call, the call's own first)
        const OFF: &[f64] = &[164.0, 138.0, 135.0, 128.0, 125.0, 123.0, 122.0, 121.0, 120.0];
        const ON: &[f64] = &[
            120.0, 145.0, 148.0, 155.0, 158.0, 160.0, 161.0, 162.0, 163.0, 163.0, 163.0, 163.0, 163.0, 163.0, 163.0, 163.0, 163.0, 163.0, 163.0,
            163.0, 163.0, 163.0, 164.0,
        ];
        for (name, steps, settled, held) in [
            ("PreSimulationOff", OFF, 120.0, 0),
            ("PreSimulationOn", ON, 164.0, 0),
            ("HeartbeatOff", OFF, 120.0, 1),
            ("HeartbeatOn", ON, 164.0, 1),
        ] {
            let seen = read(name);
            assert!(seen[..held].iter().all(|&edge| edge == steps[0]), "{name} {seen:?}");
            assert_eq!(seen[held..held + steps.len()], *steps, "{name}");
            assert!(seen[held + steps.len()..].iter().all(|&edge| edge == settled), "{name} {seen:?}");
        }
    }

    /// After Character = nil the bar keeps following the last character's Humanoid: its later drop to 30 % shows
    #[test]
    fn the_health_bar_follows_the_last_character() {
        let run = scene("chrome-health-follow.luau", &["--mode", "play"]);
        assert!(visible(&run, "TopBarApp.HealthBar"));
        assert_eq!(rect(&run, "TopBarApp.HealthBar.Fill")[2], 37.5);
    }

    /// Roblox's buttons take the mouse: the game's full-screen button under them keeps the hover it had, gets no click on
    /// the menu button (processed for UserInputService), gets the moves past the menu disc's corner, and the Unibar's item
    /// under the mouse shows its disc; Tab and the dismiss button hide the list
    #[test]
    fn roblox_buttons_take_the_mouse() {
        let moves = r#"[{"t":0.1,"type":"move","x":640,"y":400},{"t":0.3,"type":"move","x":38,"y":34},
            {"t":0.35,"type":"down","button":1,"x":38,"y":34},{"t":0.4,"type":"up","button":1,"x":38,"y":34}ACTIONS]"#;
        let run = |more: &str| scene("chrome-input.luau", &["--mode", "play", "--actions", &moves.replace("ACTIONS", more)]);
        let counts = |scene: &Json| scene["nodes"].as_array().unwrap().iter().find(|node| node["name"] == "Counts").unwrap()["props"]["text"].as_str().unwrap().to_string();
        let transparency = |scene: &Json, path: &str| node(scene, path).unwrap_or_else(|| panic!("no {path}"))["bg"]["transparency"].as_f64().unwrap();
        let menu = run("");
        assert_eq!(counts(&menu), "enter 1 leave 0 down 0 up 0 click 0 menu gp 1");
        assert!((transparency(&menu, "TopBarApp.MenuIcon.StateOverlayRound") - 0.92).abs() < 1e-6, "hovered");
        // (the disc's corner is the game's: the press there reaches its button)
        let corner = run(r#",{"t":0.6,"type":"move","x":17,"y":13},{"t":0.7,"type":"down","button":1,"x":17,"y":13},{"t":0.8,"type":"up","button":1,"x":17,"y":13}"#);
        assert_eq!(counts(&corner), "enter 1 leave 0 down 1 up 1 click 1 menu gp 2");
        let item = run(r#",{"t":1.0,"type":"move","x":94,"y":34}"#);
        assert!((transparency(&item, "TopBarApp.Unibar.IconHitArea_nine_dot.Hover") - 0.92).abs() < 1e-6);
        for hide in [r#",{"t":0.6,"type":"key","key":"Tab","down":true},{"t":0.7,"type":"key","key":"Tab","down":false}"#, r#",{"t":0.6,"type":"down","button":1,"x":741,"y":73},{"t":0.7,"type":"up","button":1,"x":741,"y":73}"#] {
            assert!(!visible(&run(hide), "PlayerList"), "{hide}");
        }
        assert!(visible(&menu, "PlayerList"));
    }

    /// A hover's and a press's first frame: the menu button's and the x button's layer and one of a row's two come a frame later
    /// than the event, the Unibar's items' and a row's other with it (frames of two sessions on the sim's frame clock)
    #[test]
    fn highlights_follow_their_buttons_frame_by_frame() {
        // (the transparency of `path` in the frame before the mouse is on (x, y), the first it is and the next; with `press` in
        // a press's first frame there and the next)
        let at = |path: &str, x: f64, y: f64, press: bool| -> Vec<f64> {
            let actions = format!(
                r#"[{{"t":0.1,"type":"move","x":640,"y":400}},{{"t":{},"type":"move","x":{x},"y":{y}}}{}]"#,
                60.5 / 60.0,
                if press { format!(r#",{{"t":{},"type":"down","button":1,"x":{x},"y":{y}}}"#, 99.5 / 60.0) } else { String::new() },
            );
            // (a capture runs later actions too: no frame before the press)
            let frames: &[u32] = if press { &[100, 101] } else { &[61, 62, 63] };
            frames
                .iter()
                .map(|&frame| {
                    let time = format!("{}", f64::from(frame) / 60.0);
                    let scene = scene("chrome-input.luau", &["--mode", "play", "--time", &time, "--actions", &actions]);
                    // (a layer at 1 may not be exported at all)
                    let shown = node(&scene, path).and_then(|node| node["bg"]["transparency"].as_f64()).unwrap_or(1.0);
                    (shown * 1000.0).round() / 1000.0
                })
                .collect()
        };
        assert_eq!(at("TopBarApp.MenuIcon.StateOverlayRound", 38.0, 34.0, false), [1.0, 1.0, 0.92], "the menu button");
        assert_eq!(at("TopBarApp.MenuIcon.StateOverlayRound", 38.0, 34.0, true), [0.92, 0.88], "the menu button pressed");
        assert_eq!(at("TopBarApp.Unibar.IconHitArea_nine_dot.Hover", 94.0, 34.0, false), [1.0, 0.92, 0.92], "a Unibar item");
        let row = "PlayerList.Children.ScrollingFrameClippingFrame.ScrollingFrame.PlayerEntry_0";
        assert_eq!(at(row, 800.0, 100.0, false), [1.0, 0.923, 0.852], "a row");
        assert_eq!(at(row, 800.0, 100.0, true), [0.813, 0.687], "a row pressed");
        assert_eq!(at("PlayerList.Children.TopRoundedRect.DismissIconFrame.DismissButton.Hover", 741.0, 73.0, false), [1.0, 1.0, 0.92], "the x button");
    }

    /// A touch device shows no player list (and closes chat's window on a small screen: chat's glyph regular); a gamepad
    /// neither the menu button nor the Unibar
    #[test]
    fn devices_show_their_pieces() {
        let touch = scene("chrome-topbar.luau", &["--mode", "play", "--device", "touch"]);
        assert!(!visible(&touch, "PlayerList"));
        assert!(visible(&touch, "TopBarApp.MenuIcon") && visible(&touch, "TopBarApp.HealthBar"));
        let pad = scene("chrome-topbar.luau", &["--mode", "play", "--device", "gamepad"]);
        assert!(!visible(&pad, "TopBarApp.MenuIcon") && !visible(&pad, "TopBarApp.Unibar") && !visible(&pad, "PlayerList"));
        assert!(visible(&pad, "TopBarApp.HealthBar"));
    }

    /// A gamepad client's pointer (CHROME-GAMEPAD-RING, U16; parity-backlog probe/rur-U16): the install's
    /// Cursors/Gamepad/Pointer.png twice, one over the other, 14 x 14 centred on the mouse, over the rest: from (-1, -1) (the
    /// quarter of it in the corner) until the mouse moves, then where it went; none while MouseIconEnabled is false, nor off
    /// a gamepad
    #[test]
    fn a_gamepad_client_draws_its_pointer() {
        let pad = scene("chrome-topbar.luau", &["--mode", "play", "--device", "gamepad"]);
        assert!(visible(&pad, "GamepadPointer"));
        let pointers: Vec<&Json> = pad["nodes"].as_array().unwrap().iter().filter(|node| node["path"] == "GamepadPointer.Pointer").collect();
        assert_eq!(pointers.len(), 2);
        // (with Studio, the install's file at the client's density; without it, as on public CI, there is no install to find
        // that file in, and the image keeps its 1x URI, which a render names among the images that failed to load)
        let studio = crate::engine::text::fonts::discover_content_root().is_some();
        for pointer in pointers {
            let image = &pointer["image"];
            if studio {
                assert_eq!(image["source"], super::POINTER);
            } else {
                assert_eq!(image["uri"], super::POINTER);
                assert!(image.get("source").is_none(), "{image}");
            }
        }
        assert_eq!(rect(&pad, "GamepadPointer.Pointer"), [-8.0, -8.0, 14.0, 14.0]);
        let moved = scene("chrome-topbar.luau", &["--mode", "play", "--device", "gamepad", "--actions", r#"[{ "t": 0.5, "type": "move", "x": 300, "y": 300 }]"#]);
        assert_eq!(rect(&moved, "GamepadPointer.Pointer"), [293.0, 293.0, 14.0, 14.0]);
        // (a fixture turning the mouse icon off; scene() takes an absolute path as it is)
        let fixture = std::env::temp_dir().join(format!("rur-pointer-off-{}.luau", std::process::id()));
        std::fs::write(&fixture, r#"return function() game:GetService("UserInputService").MouseIconEnabled = false end"#).unwrap();
        let off = scene(&fixture.to_string_lossy(), &["--mode", "play", "--device", "gamepad"]);
        let _ = std::fs::remove_file(&fixture);
        assert!(!visible(&off, "GamepadPointer"));
        for device in ["desktop", "touch"] {
            assert!(!visible(&scene("chrome-topbar.luau", &["--mode", "play", "--device", device]), "GamepadPointer"), "{device}");
        }
    }
}
