//! `rur play`'s window: the frame ror and rur draw, shown at the display's rate, and the window's input given to the client
//! as a Roblox client takes it (keys, text, mouse buttons, the wheel and movement, a locked mouse's deltas, touches as
//! fingers, gamepads through gilrs).
//!
//! The window's own keys, which the game doesn't get: Ctrl+Shift+F1..F4 and Ctrl+F6, the stats overlay ([`overlay`]);
//! F8, a flag ([`flag`]: the moment saved as a bundle, then a note typed for it); F9, the Developer Console ([`console`]);
//! F11, full screen. The pointer over the console, or a press outside the game's frame (the MicroProfiler's panel), is
//! the window's, and so are the keys while the console's filter is typed in.

use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    time::Instant,
};

use anyhow::Result;
use eframe::egui;
use serde_json::{Value, json};

use super::{Options, Play, console, flag, keys, overlay, stdio};

/// Opens the window and plays `options`' place in it until the window closes.
pub fn run(options: Options) -> Result<()> {
    let gpu = Arc::new(ror::render::gpu::Gpu::new()?);
    let mut play = Play::open(&options, gpu.clone())?;
    // (the place's server keeps a live server's 60 Hz however fast the window draws; RUR_PLAY_FIXED_SERVER=0 steps it with
    // every frame, as a headless run, a proof and a replay of an older flag do)
    if std::env::var("RUR_PLAY_FIXED_SERVER").as_deref() != Ok("0") {
        play.keep_server_rate();
    }
    let [width, height] = play.pixels();
    let mut viewport = egui::ViewportBuilder::default().with_title("rur play").with_inner_size([width as f32, height as f32]).with_min_inner_size([320.0, 180.0]).with_fullscreen(options.fullscreen);
    // RUR_NO_ACTIVATE=1: the window opens without taking the keyboard focus (automated desktop runs, as the storybook's);
    // RUR_PLAY_OFFSCREEN=1 also puts it off the screen and out of the taskbar (the window's own tests)
    if std::env::var("RUR_NO_ACTIVATE").as_deref() == Ok("1") {
        viewport = viewport.with_active(false);
    }
    if std::env::var("RUR_PLAY_OFFSCREEN").as_deref() == Ok("1") {
        viewport = viewport.with_active(false).with_taskbar(false).with_position([-20000.0, 0.0]);
    }
    let mut native = eframe::NativeOptions { renderer: eframe::Renderer::Wgpu, viewport, vsync: options.vsync, ..Default::default() };
    native.wgpu_options.present_mode = if options.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
    native.wgpu_options.wgpu_setup = egui_wgpu::WgpuSetup::Existing(egui_wgpu::WgpuSetupExisting {
        instance: gpu.instance.clone(),
        adapter: gpu.adapter.clone(),
        device: gpu.device.clone(),
        queue: gpu.queue.clone(),
    });
    let session = options.session.then(stdio::reader);
    let out = options.out.clone();
    let flags = stdio::flags_dir(&options, &options.out);
    let fullscreen = options.fullscreen;
    eframe::run_native(
        "rur play",
        native,
        Box::new(move |context| {
            let mut app = PlayApp::new(context, play, session, out).map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.to_string().into() })?;
            app.flags = flags;
            app.fullscreen = fullscreen;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
}

struct PlayApp {
    play: Play,
    render_state: egui_wgpu::RenderState,
    world: Option<egui::TextureId>,
    gui: Option<(egui::TextureId, u64)>,
    last: Instant,
    /// Where the frame was shown last, in window points
    shown: egui::Rect,
    /// The modifier keys held (LeftShift, LeftControl, LeftAlt)
    modifiers: [bool; 3],
    /// The mouse while the client locks it: where its moves go (the position the client last had, moved by the deltas)
    locked: Option<(f64, f64)>,
    mouse: (f64, f64),
    /// Touches by the window's id, as fingers 0-9
    fingers: HashMap<u64, u32>,
    gamepads: Option<gilrs::Gilrs>,
    /// Sticks' positions as last sent (left, right)
    sticks: [(f32, f32); 2],
    session: Option<mpsc::Receiver<Value>>,
    out: std::path::PathBuf,
    stats: stdio::Stats,
    error: Option<String>,
    /// The stats overlay (Ctrl+Shift+F1..F4, Ctrl+F6)
    overlay: overlay::Overlay,
    /// The Developer Console (F9)
    console: console::Console,
    /// The mouse buttons the game was given down (left, right, middle): their releases are the game's wherever they come
    game_buttons: [bool; 3],
    /// When this frame began (the last frame's record closes at the next's start)
    frame_started: Option<Instant>,
    /// MicroProfiler frame markers
    micro_frames: u64,
    /// Where F8's bundles go, and the bundle waiting for its note (its folder and the note so far)
    flags: std::path::PathBuf,
    noting: Option<(std::path::PathBuf, String)>,
    /// A line shown for a few seconds (a flag saved, or why it failed)
    notice: Option<(String, Instant)>,
    fullscreen: bool,
    /// The frame stepped last drawn while the engine steps the next ([`Play::step_drawing`]); `RUR_PLAY_PIPELINE=0`:
    /// each frame stepped, then drawn
    pipelined: bool,
}

impl PlayApp {
    fn new(context: &eframe::CreationContext<'_>, play: Play, session: Option<mpsc::Receiver<Value>>, out: std::path::PathBuf) -> Result<Self> {
        let render_state = context.wgpu_render_state.clone().ok_or_else(|| anyhow::anyhow!("rur play needs a wgpu device"))?;
        let gamepads = match gilrs::Gilrs::new() {
            Ok(gilrs) => Some(gilrs),
            Err(error) => {
                eprintln!("rur play: no gamepads ({error})");
                None
            }
        };
        if session.is_some() {
            stdio::reply(&json!({"type": "ready", "viewport": play.viewport(), "scale": play.scale()}));
        }
        Ok(Self {
            play,
            render_state,
            world: None,
            gui: None,
            last: Instant::now(),
            shown: egui::Rect::NOTHING,
            modifiers: [false; 3],
            locked: None,
            mouse: (0.0, 0.0),
            fingers: HashMap::new(),
            gamepads,
            sticks: [(0.0, 0.0); 2],
            session,
            out,
            stats: stdio::Stats::default(),
            error: None,
            overlay: overlay::Overlay::default(),
            console: console::Console::default(),
            game_buttons: [false; 3],
            frame_started: None,
            micro_frames: 0,
            flags: std::path::PathBuf::from("play/flags"),
            noting: None,
            notice: None,
            fullscreen: false,
            pipelined: std::env::var("RUR_PLAY_PIPELINE").as_deref() != Ok("0"),
        })
    }

    /// A window point as a GUI pixel of the client's viewport.
    fn logical(&self, pos: egui::Pos2) -> (f64, f64) {
        let [width, height] = self.play.viewport();
        let rect = self.shown;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return (f64::from(pos.x), f64::from(pos.y));
        }
        (f64::from((pos.x - rect.min.x) / rect.width()) * width, f64::from((pos.y - rect.min.y) / rect.height()) * height)
    }

    /// The window's input since the last frame, as the client's input events.
    fn input(&mut self, ctx: &egui::Context) {
        let (events, modifiers) = ctx.input(|input| (input.events.clone(), input.modifiers));
        // (while a flag's note is typed, the keyboard and the mouse are the note's)
        if self.noting.is_some() {
            return;
        }
        let mut events = events;
        let mut flagged = false;
        let mut fullscreen = false;
        let mut console = false;
        events.retain(|event| {
            let egui::Event::Key { key, pressed, repeat, modifiers: held, .. } = event else { return true };
            let plain = !held.ctrl && !held.shift && !held.alt && !held.command;
            let window_key = match key {
                egui::Key::F8 if plain => {
                    flagged |= *pressed && !*repeat;
                    true
                }
                egui::Key::F11 if plain => {
                    fullscreen |= *pressed && !*repeat;
                    true
                }
                egui::Key::F9 if plain => {
                    console |= *pressed && !*repeat;
                    true
                }
                _ => *pressed && !*repeat && self.overlay.key(*key, *held),
            };
            // (the overlay's keys' releases stay the window's too)
            let overlay_release = !*pressed && (held.ctrl || held.command) && matches!(key, egui::Key::F1 | egui::Key::F2 | egui::Key::F3 | egui::Key::F4 | egui::Key::F6);
            !(window_key || overlay_release)
        });
        if fullscreen {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if flagged {
            self.flag();
        }
        if console {
            self.console.toggle();
        }
        // (while the console's filter is typed in, the keys are its; the window's pointer over the console is the
        // console's, and a press outside the game's frame the window's)
        let typing = ctx.wants_keyboard_input();
        let pointer = ctx.input(|input| input.pointer.latest_pos());
        let touch = self.play.engine().profile().device.kind().touch();
        let held = [modifiers.shift, modifiers.ctrl, modifiers.alt];
        for (index, (&now, was)) in held.iter().zip(self.modifiers.iter_mut()).enumerate() {
            if now != *was {
                *was = now;
                self.play.input(json!({"type": "key", "key": keys::MODIFIERS[index], "down": now}));
            }
        }
        let pressed = ctx.input(|input| input.pointer.any_down());
        for event in events {
            match event {
                egui::Event::Key { key, physical_key, pressed, repeat, .. } => {
                    if repeat || (typing && pressed) {
                        continue;
                    }
                    if let Some(code) = keys::key_code(physical_key.unwrap_or(key).name()) {
                        self.play.input(json!({"type": "key", "key": code, "down": pressed, "shift": modifiers.shift, "ctrl": modifiers.ctrl, "alt": modifiers.alt}));
                    }
                }
                egui::Event::Text(_) | egui::Event::Paste(_) if typing => {}
                egui::Event::Text(text) => self.play.input(json!({"type": "text", "text": text})),
                egui::Event::Paste(text) => self.play.input(json!({"type": "paste", "text": text})),
                egui::Event::PointerMoved(pos) if self.locked.is_none() && !self.console.contains(pos) => {
                    let (x, y) = self.logical(pos);
                    self.mouse = (x, y);
                    // (a touch screen's mouse is finger 0, down only while a button is)
                    if !touch || pressed {
                        self.play.input(json!({"type": "move", "x": x, "y": y}));
                    }
                }
                egui::Event::MouseMoved(delta) => {
                    if let Some((x, y)) = self.locked.as_mut() {
                        let scale = self.play.viewport()[0] / f64::from(self.shown.width().max(1.0));
                        *x += f64::from(delta.x) * scale;
                        *y += f64::from(delta.y) * scale;
                        let (x, y) = (*x, *y);
                        self.play.input(json!({"type": "move", "x": x, "y": y}));
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    let button = match button {
                        egui::PointerButton::Primary => 1,
                        egui::PointerButton::Secondary => 2,
                        egui::PointerButton::Middle => 3,
                        _ => continue,
                    };
                    if touch && button != 1 {
                        continue;
                    }
                    let game_down = self.game_buttons[button - 1];
                    if if pressed { self.locked.is_none() && self.windows(pos) } else { !game_down } {
                        continue;
                    }
                    self.game_buttons[button - 1] = pressed;
                    let (x, y) = self.locked.unwrap_or_else(|| self.logical(pos));
                    self.play.input(json!({"type": if pressed { "down" } else { "up" }, "button": button, "x": x, "y": y}));
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
                    if self.locked.is_none() && pointer.is_some_and(|pos| self.windows(pos)) {
                        continue;
                    }
                    let notches = match unit {
                        egui::MouseWheelUnit::Line => f64::from(delta.y),
                        egui::MouseWheelUnit::Page => f64::from(delta.y) * 3.0,
                        egui::MouseWheelUnit::Point => f64::from(delta.y) / 50.0,
                    };
                    let (x, y) = self.locked.unwrap_or(self.mouse);
                    self.play.input(json!({"type": "wheel", "notches": notches, "x": x, "y": y}));
                }
                egui::Event::PointerGone if self.locked.is_none() && !touch => self.play.input(json!({"type": "leave"})),
                egui::Event::Touch { id, phase, pos, .. } if touch => {
                    let (x, y) = self.logical(pos);
                    let finger = match self.fingers.get(&id.0) {
                        Some(&finger) => finger,
                        None => {
                            let taken: Vec<u32> = self.fingers.values().copied().collect();
                            let finger = (0..10).find(|finger| !taken.contains(finger)).unwrap_or(9);
                            self.fingers.insert(id.0, finger);
                            finger
                        }
                    };
                    match phase {
                        egui::TouchPhase::Start => self.play.input(json!({"type": "down", "button": 1, "x": x, "y": y, "finger": finger})),
                        egui::TouchPhase::Move => self.play.input(json!({"type": "move", "x": x, "y": y, "finger": finger})),
                        egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                            self.play.input(json!({"type": "up", "button": 1, "x": x, "y": y, "finger": finger}));
                            self.fingers.remove(&id.0);
                        }
                    }
                }
                _ => {}
            }
        }
        self.gamepad_input();
    }

    /// Whether a point is the window's rather than the game's: over the console, or outside the game's frame (the
    /// MicroProfiler's panel, the bars beside a frame of another shape).
    fn windows(&self, pos: egui::Pos2) -> bool {
        self.console.contains(pos) || !self.shown.contains(pos)
    }

    /// The gamepads' buttons and sticks since the last frame.
    fn gamepad_input(&mut self) {
        let Some(gilrs) = self.gamepads.as_mut() else { return };
        let mut events = Vec::new();
        while let Some(event) = gilrs.next_event() {
            events.push(event);
        }
        for gilrs::Event { id, event, .. } in events {
            match event {
                gilrs::EventType::ButtonPressed(button, _) | gilrs::EventType::ButtonReleased(button, _) => {
                    let down = matches!(event, gilrs::EventType::ButtonPressed(..));
                    if let Some(code) = keys::gamepad_code(&format!("{button:?}")) {
                        self.play.input(json!({"type": "key", "key": code, "down": down}));
                    }
                }
                gilrs::EventType::AxisChanged(..) => {
                    let gamepad = self.gamepads.as_ref().expect("polled above").gamepad(id);
                    let axes = [(gilrs::Axis::LeftStickX, gilrs::Axis::LeftStickY), (gilrs::Axis::RightStickX, gilrs::Axis::RightStickY)];
                    for (stick, (x_axis, y_axis)) in axes.into_iter().enumerate() {
                        let position = (gamepad.value(x_axis), gamepad.value(y_axis));
                        if position != self.sticks[stick] {
                            self.sticks[stick] = position;
                            self.play.input(json!({"type": "stick", "x": position.0, "y": position.1, "stick": stick + 1}));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// F8: the moment saved as a bundle (flag.rs), then a box for its note.
    fn flag(&mut self) {
        let dir = flag::bundle_dir(&self.flags, self.play.frame());
        match self.play.flag(&dir, "") {
            Ok(_) => {
                eprintln!("rur play: flagged {}", dir.display());
                self.noting = Some((dir, String::new()));
            }
            Err(error) => {
                eprintln!("rur play: the flag failed: {error:#}");
                self.notice = Some((format!("the flag failed: {error:#}"), Instant::now()));
            }
        }
    }

    /// The flag's note box (Enter saves the note, Esc leaves it empty), and the last notice.
    fn note(&mut self, ctx: &egui::Context) {
        if let Some((text, since)) = &self.notice {
            if since.elapsed().as_secs_f64() > 6.0 {
                self.notice = None;
            } else {
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("rur-play-notice")));
                let at = egui::pos2(self.shown.center().x, self.shown.bottom() - 24.0);
                let galley = painter.layout_no_wrap(text.clone(), egui::FontId::proportional(15.0), egui::Color32::WHITE);
                let rect = egui::Rect::from_center_size(at, galley.size() + egui::vec2(24.0, 14.0));
                painter.rect_filled(rect, 6.0, egui::Color32::from_rgba_premultiplied(15, 15, 15, 230));
                painter.galley(rect.min + egui::vec2(12.0, 7.0), galley, egui::Color32::WHITE);
            }
        }
        let Some((dir, text)) = self.noting.as_mut() else { return };
        let mut done = None;
        egui::Window::new("Flag")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(format!("Saved this moment in {}", dir.display()));
                ui.label("What did you see? Enter saves the note, Esc leaves it empty.");
                let edit = ui.add(egui::TextEdit::singleline(text).desired_width(520.0).hint_text("a note for whoever looks at it"));
                edit.request_focus();
                if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    done = Some(true);
                } else if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                    done = Some(false);
                }
            });
        if let Some(save) = done {
            let (dir, text) = self.noting.take().expect("noting above");
            if save
                && !text.trim().is_empty()
                && let Err(error) = flag::set_note(&dir, text.trim())
            {
                eprintln!("rur play: the flag's note: {error:#}");
            }
            self.notice = Some((format!("Flag saved: {}", dir.display()), Instant::now()));
        }
    }

    /// The cursor as the client's UserInputService has it: MouseBehavior LockCenter and LockCurrentPosition lock and hide
    /// it (the moves then come as deltas), MouseIconEnabled false hides it. While the console or the MicroProfiler is
    /// open the mouse is the window's, never locked and the cursor shown, and so it is over a point of the window's.
    fn cursor(&mut self, ctx: &egui::Context) {
        let (behavior, icon) = mouse_state(&self.play);
        let free = self.console.open || self.overlay.micro_open();
        let lock = !free && (behavior == "LockCenter" || behavior == "LockCurrentPosition");
        if lock && self.locked.is_none() {
            let [width, height] = self.play.viewport();
            self.locked = Some(if behavior == "LockCenter" { (width / 2.0, height / 2.0) } else { self.mouse });
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::CursorGrab::Confined));
        } else if !lock && self.locked.is_some() {
            self.locked = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::CursorGrab::None));
        }
        if self.locked.is_some() {
            // (the system cursor kept still at the middle of the view: the window has no locked mode on every platform)
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorPosition(self.shown.center()));
        }
        let window = ctx.input(|input| input.pointer.latest_pos()).is_some_and(|pos| self.windows(pos));
        let visible = free || window || (icon && self.locked.is_none());
        ctx.set_cursor_icon(if visible { egui::CursorIcon::Default } else { egui::CursorIcon::None });
    }

    /// Shows a texture of the frame, made an egui texture once and pointed at the new view after.
    fn show(&self, slot: Option<egui::TextureId>, view: &wgpu::TextureView) -> egui::TextureId {
        let mut renderer = self.render_state.renderer.write();
        match slot {
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(&self.render_state.device, view, wgpu::FilterMode::Linear, id);
                id
            }
            None => renderer.register_native_texture(&self.render_state.device, view, wgpu::FilterMode::Linear),
        }
    }
}

/// The client's UserInputService.MouseBehavior (its item's name) and MouseIconEnabled (true until a script turns it off:
/// the input layer's reading, not reflection's default).
fn mouse_state(play: &Play) -> (String, bool) {
    let engine = play.engine();
    let game = engine.world().game;
    let Some(service) = crate::engine::services::find_service(engine, game, "UserInputService") else { return ("Default".into(), true) };
    let state = engine.state.borrow();
    let behavior = engine
        .reflection
        .name_id("MouseBehavior")
        .and_then(|name| state.dom.raw_get(service, name))
        .and_then(|value| match value {
            crate::engine::value::Value::EnumItem(item) => Some(engine.reflection.enum_item_info(*item).name.to_string()),
            _ => None,
        })
        .unwrap_or_else(|| "Default".into());
    drop(state);
    let icon = crate::engine::input::get(engine).is_none_or(|input| input.mouse_icon_enabled(engine));
    (behavior, icon)
}

impl eframe::App for PlayApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64().min(0.25);
        self.last = now;
        // the last frame closes: from its start to this one's, the time its parts leave being the present's
        if let Some(started) = self.frame_started.replace(now) {
            let record = self.play.finish_frame(now.duration_since(started).as_secs_f64() * 1000.0, true);
            self.stats.push(record.times, record.interval);
        }
        crate::microprofile::register_thread("Main");
        let micro_started = crate::microprofile::now();
        let frame_scope = crate::microprofile::scope("Frame");
        self.input(ctx);
        // a session's commands between frames (its frames' input goes into this frame)
        if let Some(session) = &self.session {
            let commands: Vec<Value> = session.try_iter().collect();
            for command in commands {
                if command.get("cmd").and_then(Value::as_str) == Some("quit") {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    continue;
                }
                if command.get("cmd").and_then(Value::as_str) == Some("console") {
                    let reply = self.console.command(&command).unwrap_or_else(|error| json!({"type": "error", "message": format!("{error:#}")}));
                    stdio::reply(&reply);
                    continue;
                }
                if command.get("cmd").and_then(Value::as_str) == Some("overlay") {
                    let reply = self.overlay.command(&command).unwrap_or_else(|error| json!({"type": "error", "message": format!("{error:#}")}));
                    stdio::reply(&reply);
                    continue;
                }
                let reply = stdio::window_command(&mut self.play, &command, &self.out, &self.stats);
                stdio::reply(&reply);
            }
        }
        // (an engine that was stopped still draws its last frame: Play::halted)
        let (stepped, drawn) = if self.play.halted().is_some() {
            // (no engine frame: none of its parts took time)
            let times = &mut self.play.times;
            (times.ree, times.input, times.step, times.gui, times.bridge) = (0.0, 0.0, 0.0, 0.0, 0.0);
            (Ok(Value::Null), self.play.draw())
        } else if self.pipelined && self.play.frame() > 0 {
            // (the first frame steps, then draws: the place's opening moment is never a drawn frame of its log)
            self.play.step_drawing(dt)
        } else {
            let stepped = self.play.step(dt, true);
            (stepped, self.play.draw())
        };
        let drawn = drawn.map(|drawn| (drawn.world.create_view(&Default::default()), drawn.gui, drawn.gui_generation));
        let step_error = stepped.err().map(|error| format!("{error:#}"));
        if let Some(error) = &step_error
            && self.error.as_ref() != Some(error)
        {
            eprintln!("rur play: {error}");
        }
        match drawn {
            Ok((world, gui, generation)) => {
                self.world = Some(self.show(self.world, &world));
                let gui_id = match self.gui {
                    Some((id, kept)) if kept == generation => self.show(Some(id), &gui),
                    Some((id, _)) => {
                        self.render_state.renderer.write().free_texture(&id);
                        self.show(None, &gui)
                    }
                    None => self.show(None, &gui),
                };
                self.gui = Some((gui_id, generation));
                self.error = None;
            }
            Err(error) => {
                if self.error.is_none() {
                    eprintln!("rur play: {error:#}");
                }
                self.error = Some(format!("{error:#}"));
            }
        }
        if let Some(error) = step_error {
            self.error = Some(error);
        }
        if let Some(reason) = self.play.halted() {
            self.error = Some(reason.to_string());
        }
        for line in self.play.output() {
            let kind = line["kind"].as_str().unwrap_or("print");
            if kind != "print" || std::env::var_os("RUR_PLAY_PRINTS").is_some() {
                eprintln!("{kind}: {}", line["message"].as_str().unwrap_or(""));
            }
            self.console.push(&line);
        }
        self.overlay.show_micro(ctx);
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(egui::Color32::BLACK)).show(ctx, |ui| {
            let available = ui.max_rect();
            let [width, height] = self.play.viewport();
            let aspect = (width / height) as f32;
            let size = if available.width() / available.height() > aspect { egui::vec2(available.height() * aspect, available.height()) } else { egui::vec2(available.width(), available.width() / aspect) };
            let rect = egui::Rect::from_center_size(available.center(), size);
            self.shown = rect;
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            if let Some(world) = self.world {
                ui.painter().image(world, rect, uv, egui::Color32::WHITE);
            }
            if let Some((gui, _)) = self.gui {
                ui.painter().image(gui, rect, uv, egui::Color32::WHITE);
            }
            if let Some(error) = &self.error {
                ui.painter().text(rect.left_bottom() + egui::vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM, error, egui::FontId::monospace(14.0), egui::Color32::LIGHT_RED);
            }
        });
        // (closed, the overlay reads nothing: overlay.rs)
        if self.overlay.wants_counts() {
            let counts = overlay::Counts {
                gauges: self.play.gauges(),
                halted: self.play.halted().map(str::to_string),
                physics: !self.play.options().engine.windows(2).any(|pair| pair[0] == "--physics" && pair[1] == "off"),
            };
            self.overlay.show(ctx, self.shown, self.play.history().frames(), &counts);
        }
        self.console.show(ctx, self.shown);
        self.note(ctx);
        self.cursor(ctx);
        drop(frame_scope);
        crate::microprofile::frame(self.micro_frames, micro_started, crate::microprofile::now());
        self.micro_frames += 1;
        ctx.request_repaint();
    }

    fn on_exit(&mut self) {
        if let Some(summary) = self.stats.summary() {
            eprintln!("rur play: frame times {summary}");
        }
    }
}
