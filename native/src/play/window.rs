//! `rur play`'s window: the frame ror and rur draw, shown at the display's rate, and the window's input given to the client
//! as a Roblox client takes it (keys, text, mouse buttons, the wheel and movement, a locked mouse's deltas, touches as
//! fingers, gamepads through gilrs).

use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    time::Instant,
};

use anyhow::Result;
use eframe::egui;
use serde_json::{Value, json};

use super::{Options, Play, keys, stdio};

/// Opens the window and plays `options`' place in it until the window closes.
pub fn run(options: Options) -> Result<()> {
    let gpu = Arc::new(ror::render::gpu::Gpu::new()?);
    let play = Play::open(&options, gpu.clone())?;
    let [width, height] = play.pixels();
    let mut viewport = egui::ViewportBuilder::default().with_title("rur play").with_inner_size([width as f32, height as f32]).with_min_inner_size([320.0, 180.0]);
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
    eframe::run_native(
        "rur play",
        native,
        Box::new(move |context| {
            let app = PlayApp::new(context, play, session, out).map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.to_string().into() })?;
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
                    if repeat {
                        continue;
                    }
                    if let Some(code) = keys::key_code(physical_key.unwrap_or(key).name()) {
                        self.play.input(json!({"type": "key", "key": code, "down": pressed, "shift": modifiers.shift, "ctrl": modifiers.ctrl, "alt": modifiers.alt}));
                    }
                }
                egui::Event::Text(text) => self.play.input(json!({"type": "text", "text": text})),
                egui::Event::Paste(text) => self.play.input(json!({"type": "paste", "text": text})),
                egui::Event::PointerMoved(pos) if self.locked.is_none() => {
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
                    let (x, y) = self.locked.unwrap_or_else(|| self.logical(pos));
                    self.play.input(json!({"type": if pressed { "down" } else { "up" }, "button": button, "x": x, "y": y}));
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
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

    /// The cursor as the client's UserInputService has it: MouseBehavior LockCenter and LockCurrentPosition lock and hide
    /// it (the moves then come as deltas), MouseIconEnabled false hides it.
    fn cursor(&mut self, ctx: &egui::Context) {
        let (behavior, icon) = mouse_state(&self.play);
        let lock = behavior == "LockCenter" || behavior == "LockCurrentPosition";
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
        let visible = icon && self.locked.is_none();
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

/// The client's UserInputService.MouseBehavior (its item's name) and MouseIconEnabled.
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
    let icon = engine.reflection.name_id("MouseIconEnabled").and_then(|name| state.dom.boolean(service, name)).unwrap_or(true);
    (behavior, icon)
}

impl eframe::App for PlayApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64().min(0.25);
        let interval = now.duration_since(self.last).as_secs_f64() * 1000.0;
        self.last = now;
        self.input(ctx);
        // a session's commands between frames (its frames' input goes into this frame)
        if let Some(session) = &self.session {
            let commands: Vec<Value> = session.try_iter().collect();
            for command in commands {
                if command.get("cmd").and_then(Value::as_str) == Some("quit") {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    continue;
                }
                let reply = stdio::window_command(&mut self.play, &command, &self.out, &self.stats);
                stdio::reply(&reply);
            }
        }
        // (an engine that was stopped still draws its last frame: Play::halted)
        let stepped = if self.play.halted().is_some() { Ok(Value::Null) } else { self.play.step(dt, true) };
        let step_error = stepped.err().map(|error| format!("{error:#}"));
        if let Some(error) = &step_error
            && self.error.as_ref() != Some(error)
        {
            eprintln!("rur play: {error}");
        }
        let drawn = self.play.draw().map(|drawn| (drawn.world.create_view(&Default::default()), drawn.gui, drawn.gui_generation));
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
        }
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
                ui.painter().text(rect.left_top() + egui::vec2(8.0, 8.0), egui::Align2::LEFT_TOP, error, egui::FontId::monospace(14.0), egui::Color32::LIGHT_RED);
            }
        });
        self.cursor(ctx);
        let mut times = self.play.times;
        times.present = (interval - (times.ree + times.bridge + times.ror + times.rur)).max(0.0);
        self.stats.push(times, interval);
        ctx.request_repaint();
    }

    fn on_exit(&mut self) {
        if let Some(summary) = self.stats.summary() {
            eprintln!("rur play: frame times {summary}");
        }
    }
}
