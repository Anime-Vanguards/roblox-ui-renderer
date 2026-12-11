//! `r-interface play`'s window drawn straight to its swapchain (window.rs's default; `R_INTERFACE_PLAY_EFRAME=1`: eframe's window):
//! winit's window, a wgpu surface on the device r-object and r-interface draw with, and one render pass that copies the world and then
//! the GUI into the frame's rect as eframe's painter drew them as egui images (egui-wgpu's `egui.wgsl`: each texture's
//! values written as they are, dithered to 8 bits, premultiplied blending), with nothing made or bound again while the
//! textures stay. egui reads the window's input every frame (egui-winit) and lays out the window's own panels; its
//! painter runs only on frames that draw something of egui's (the stats overlay, the console, a flag's note, a notice,
//! an error), in the same pass after the frame.
//!
//! The window does what eframe's did for it: it opens hidden and shows after its first frame, closes one frame after
//! it is asked to (its close button, or a session's `quit`), sleeps 10 ms a frame while minimized, and takes a locked
//! mouse's moves (winit's device events) only while it has the focus. Its frames are drawn as the event loop goes, the
//! first as the window opens, as eframe draws on Windows, never left to the system's paint messages: a hidden window
//! gets none, and the window is hidden until its first frame.
//!
//! `R_INTERFACE_PLAY_INPUT_SCRIPT=<file>` (tests; off unless set): input no window message carries, given in where winit's device
//! events come in ([`InputScript`]).

use std::{
    io::{Read as _, Seek as _, SeekFrom},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use anyhow::{Context as _, Result};
use eframe::egui;
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

use super::{
    desktop::OwnDesktop,
    window::{FrameTextures, PlayApp, letterbox},
};

/// Opens the window `viewport` describes and plays `app` (made once the window is open) in it until it closes.
/// `own_desktop`: the window runs on a desktop of its own (play/desktop.rs).
pub(super) fn run(gpu: Arc<r_object::render::gpu::Gpu>, viewport: egui::ViewportBuilder, vsync: bool, own_desktop: Option<OwnDesktop>, app: impl FnOnce() -> PlayApp + 'static) -> Result<()> {
    let event_loop = EventLoop::new().context("r-interface play's window")?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut window = DirectWindow { start: Some(Start { gpu, viewport, vsync, own_desktop, app: Box::new(app) }), running: None, failed: None, ended: false };
    event_loop.run_app(&mut window).context("r-interface play's window")?;
    match window.failed {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

struct DirectWindow {
    /// What the window opens with, until it opens ([`ApplicationHandler::resumed`])
    start: Option<Start>,
    running: Option<Running>,
    failed: Option<anyhow::Error>,
    /// The window closed or failed: no frame is drawn any more
    ended: bool,
}

impl DirectWindow {
    /// One frame of the window ([`Running::redraw`]): ends the event loop once the window closed, or failed.
    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        if self.ended {
            return;
        }
        let Some(running) = self.running.as_mut() else { return };
        running.script_input();
        match running.redraw() {
            Ok(true) => {}
            Ok(false) => {
                self.ended = true;
                event_loop.exit();
            }
            Err(error) => {
                self.failed = Some(error);
                self.ended = true;
                event_loop.exit();
            }
        }
    }
}

struct Start {
    gpu: Arc<r_object::render::gpu::Gpu>,
    viewport: egui::ViewportBuilder,
    vsync: bool,
    own_desktop: Option<OwnDesktop>,
    app: Box<dyn FnOnce() -> PlayApp>,
}

impl ApplicationHandler for DirectWindow {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let Some(start) = self.start.take() else { return };
        match Running::open(event_loop, start) {
            Ok(running) => {
                self.running = Some(running);
                self.frame(event_loop);
            }
            Err(error) => {
                self.failed = Some(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        // (the system's paint: a frame while Windows moves or sizes the window, whose loop runs no `about_to_wait`)
        if let WindowEvent::RedrawRequested = event {
            self.frame(event_loop);
            return;
        }
        let Some(running) = self.running.as_mut() else { return };
        match &event {
            WindowEvent::CloseRequested => {
                running.info.events.push(egui::ViewportEvent::Close);
                running.closing = true;
            }
            WindowEvent::Resized(size) => {
                running.screen.resize(size.width, size.height);
                running.info_stale = true;
            }
            WindowEvent::Focused(focused) => {
                running.focused = *focused;
                running.info_stale = true;
            }
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Occluded(_) => running.info_stale = true,
            _ => {}
        }
        let _ = running.input.on_window_event(&running.window, &event);
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event
            && let Some(running) = self.running.as_mut()
            && running.focused
        {
            running.input.on_mouse_motion(delta);
        }
    }

    /// The events that came in are handled: the next frame
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.frame(event_loop);
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(mut running) = self.running.take() {
            running.app.exit();
        }
    }
}

struct Running {
    window: Arc<Window>,
    ctx: egui::Context,
    input: egui_winit::State,
    info: egui::ViewportInfo,
    /// The window moved, resized, took or lost the focus: egui's viewport info is read again before the next frame
    info_stale: bool,
    focused: bool,
    /// The window was asked to close: it closes after the next frame
    closing: bool,
    /// What egui's commands asked of the window last frame that it does after this frame's paint (cut, copy, paste)
    actions: Vec<egui_winit::ActionRequested>,
    /// Shown once its first frame is drawn
    shown: bool,
    started: Instant,
    screen: Screen,
    app: PlayApp,
    profile: bool,
    /// `R_INTERFACE_PLAY_INPUT_SCRIPT`'s input
    script: Option<InputScript>,
    /// On a desktop of its own with vsync, where no display paces a present (play/desktop.rs): a frame's time at the
    /// monitor's rate, and when the last paced frame was due
    pace: Option<std::time::Duration>,
    paced: Option<Instant>,
}

impl Running {
    fn open(event_loop: &ActiveEventLoop, start: Start) -> Result<Self> {
        let ctx = egui::Context::default();
        // (eframe's context: a viewport of its own for each window egui opens, two passes when a pass is discarded)
        ctx.set_embed_viewports(false);
        ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(2).expect("two"));
        let attributes = egui_winit::create_winit_window_attributes(&ctx, start.viewport.with_visible(false));
        let window = Arc::new(event_loop.create_window(attributes).context("r-interface play's window")?);
        let max_texture_side = start.gpu.device.limits().max_texture_dimension_2d as usize;
        let input = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, event_loop, Some(window.scale_factor() as f32), event_loop.system_theme(), Some(max_texture_side));
        let mut info = egui::ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &ctx, &window, true);
        let size = window.inner_size();
        let focused = window.has_focus();
        let pace = (start.vsync && start.own_desktop.is_some()).then(|| super::desktop::frame_period(window.current_monitor().and_then(|monitor| monitor.refresh_rate_millihertz())));
        let screen = Screen::new(start.gpu, window.clone(), size.width, size.height, start.vsync)?;
        let app = (start.app)();
        Ok(Self {
            window,
            ctx,
            input,
            info,
            info_stale: false,
            focused,
            closing: false,
            actions: Vec::new(),
            shown: false,
            started: Instant::now(),
            screen,
            app,
            profile: std::env::var_os("R_OBJECT_PROFILE").is_some(),
            script: InputScript::from_env(),
            pace,
            paced: None,
        })
    }

    /// The input script's lines added since the last frame, given in as winit's device events are.
    fn script_input(&mut self) {
        let Some(script) = self.script.as_mut() else { return };
        for line in script.take() {
            match line.get("motion").and_then(serde_json::Value::as_array).map(|delta| delta.iter().filter_map(serde_json::Value::as_f64).collect::<Vec<f64>>()) {
                Some(delta) if delta.len() == 2 => self.input.on_mouse_motion((delta[0], delta[1])),
                _ => eprintln!("r-interface play: R_INTERFACE_PLAY_INPUT_SCRIPT: a line it doesn't take: {line}"),
            }
        }
    }

    /// One frame: egui's input taken, the frame run ([`PlayApp::frame`]), the frame copied to the swapchain and egui's
    /// shapes painted over it when there are any. Whether the window stays open.
    fn redraw(&mut self) -> Result<bool> {
        let began = Instant::now();
        // (a close asked for before this frame: this frame is the last, as eframe's)
        let last = self.closing;
        if self.info_stale {
            egui_winit::update_viewport_info(&mut self.info, &self.ctx, &self.window, false);
            self.info_stale = false;
        }
        let mut raw = self.input.take_egui_input(&self.window);
        raw.time = Some(self.started.elapsed().as_secs_f64());
        raw.viewports = std::iter::once((egui::ViewportId::ROOT, self.info.clone())).collect();
        let taken = Instant::now();
        let mut frame = None;
        let mut app_ms = 0.0;
        let app = &mut self.app;
        let output = self.ctx.run(raw, |ctx| {
            let started = Instant::now();
            app.frame(ctx, |app, ctx, drawn| {
                if drawn.is_some() {
                    frame = drawn;
                }
                app.shown = letterbox(ctx.available_rect(), app.play.viewport());
                if let Some(error) = &app.error {
                    let painter = ctx.layer_painter(egui::LayerId::background());
                    painter.text(app.shown.left_bottom() + egui::vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM, error, egui::FontId::monospace(14.0), egui::Color32::LIGHT_RED);
                }
            });
            app_ms += started.elapsed().as_secs_f64() * 1000.0;
        });
        let ran = Instant::now();
        let egui::FullOutput { platform_output, textures_delta, shapes, pixels_per_point, mut viewport_output } = output;
        self.input.handle_platform_output(&self.window, platform_output);
        self.info.events.clear();
        let shape_count = shapes.len();
        let painted = if shapes.is_empty() { Vec::new() } else { self.ctx.tessellate(shapes, pixels_per_point) };
        if let Some(frame) = frame {
            self.screen.hold(frame);
        }
        let rect = self.app.shown * pixels_per_point;
        let times = self.screen.present(rect, pixels_per_point, &painted, &textures_delta)?;
        if !self.shown {
            self.shown = true;
            self.window.set_visible(true);
            if super::boot_timings_enabled() {
                let since_open_ms = self.started.elapsed().as_secs_f64() * 1000.0;
                eprintln!("[boot] {{\"phase\":\"window_shown\",\"since_open_ms\":{since_open_ms:.2}}}");
            }
        }
        let presented = Instant::now();
        // (eframe's order: what the last frame's commands asked, then this frame's commands, after the paint)
        for action in std::mem::take(&mut self.actions) {
            match action {
                egui_winit::ActionRequested::Cut => self.input.egui_input_mut().events.push(egui::Event::Cut),
                egui_winit::ActionRequested::Copy => self.input.egui_input_mut().events.push(egui::Event::Copy),
                egui_winit::ActionRequested::Paste => {
                    if let Some(contents) = self.input.clipboard_text() {
                        let contents = contents.replace("\r\n", "\n");
                        if !contents.is_empty() {
                            self.input.egui_input_mut().events.push(egui::Event::Paste(contents));
                        }
                    }
                }
                egui_winit::ActionRequested::Screenshot(_) => {}
            }
        }
        if let Some(output) = viewport_output.remove(&egui::ViewportId::ROOT) {
            egui_winit::process_viewport_commands(&self.ctx, &mut self.info, output.commands, &self.window, &mut self.actions);
        }
        if self.info.events.contains(&egui::ViewportEvent::Close) {
            self.closing = true;
        }
        if self.window.is_minimized() == Some(true) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // (on a desktop of its own a present waits for no display: the frame waits out the monitor's rate as vsync would)
        if let Some(period) = self.pace {
            let now = Instant::now();
            let due = self.paced.map_or(now, |last| last + period).max(now);
            if due > now {
                std::thread::sleep(due - now);
            }
            self.paced = Some(due);
        }
        if self.profile {
            let ms = |from: Instant, to: Instant| to.duration_since(from).as_secs_f64() * 1000.0;
            let egui_ms = ms(taken, ran) - app_ms;
            eprintln!(
                "profile: window {:.3} ms beside the frame: input {:.3}, egui {egui_ms:.3}, paint {:.3} (acquire {:.3}, encode {:.3}, submit {:.3}, present {:.3}), commands {:.3}, shapes {shape_count}; screen GUI {} {:.3}, GUI {} {:.3}",
                ms(began, Instant::now()) - app_ms,
                ms(began, taken),
                ms(ran, presented),
                times[0],
                times[1],
                times[2],
                times[3],
                ms(presented, Instant::now()),
                if self.app.play.screen_clean { "clean" } else { "built" },
                self.app.play.times.gui,
                if self.app.play.gui_kept { "kept" } else { "drawn" },
                self.app.play.times.gui_drawn,
            );
        }
        Ok(!last)
    }
}

/// The window's swapchain and what copies the frame into it.
struct Screen {
    gpu: Arc<r_object::render::gpu::Gpu>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The world's textures (r-object draws into one of a few it takes turns with: [`WORLD_TEXTURES`]) and the GUI's (by its
    /// generation: the same texture while it holds) with their bind groups, made the first time each is shown; the last
    /// world texture shown is the last entry
    world: Vec<(wgpu::Texture, wgpu::BindGroup)>,
    gui: Option<(u64, wgpu::BindGroup)>,
    /// egui's painter, made the first time egui has a texture or a shape for it
    egui: Option<egui_wgpu::Renderer>,
    /// The window has no pixels (minimized): nothing is drawn until it has
    empty: bool,
}

/// `R_INTERFACE_PLAY_INPUT_SCRIPT=<file>` (tests; off unless set): input no window message can carry, read from a file as lines
/// are added to it and given in where winit's device events come in. A line `{"motion": [dx, dy]}` is a locked mouse's
/// raw motion (winit's `DeviceEvent::MouseMotion`), taken whether or not the window has the focus: a driver that posts
/// window messages to a window on a desktop of its own (play/desktop.rs) has no other way to move a locked mouse.
struct InputScript {
    file: PathBuf,
    /// The file's bytes taken so far: its whole lines
    taken: u64,
}

impl InputScript {
    fn from_env() -> Option<Self> {
        let file = std::env::var_os("R_INTERFACE_PLAY_INPUT_SCRIPT").filter(|file| !file.is_empty())?;
        let file = PathBuf::from(file);
        eprintln!("r-interface play: input from {} too (R_INTERFACE_PLAY_INPUT_SCRIPT)", file.display());
        Some(Self { file, taken: 0 })
    }

    /// The lines added since the last call, each a JSON value; a line not ended yet waits for its end, and one that isn't
    /// JSON is said and left out.
    fn take(&mut self) -> Vec<serde_json::Value> {
        let Ok(mut file) = std::fs::File::open(&self.file) else { return Vec::new() };
        let mut added = Vec::new();
        if file.seek(SeekFrom::Start(self.taken)).is_err() || file.read_to_end(&mut added).is_err() {
            return Vec::new();
        }
        let Some(end) = added.iter().rposition(|&byte| byte == b'\n') else { return Vec::new() };
        self.taken += end as u64 + 1;
        let lines = String::from_utf8_lossy(&added[..end]).into_owned();
        lines
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .filter_map(|line| match serde_json::from_str(line) {
                Ok(value) => Some(value),
                Err(error) => {
                    eprintln!("r-interface play: R_INTERFACE_PLAY_INPUT_SCRIPT: {error}: {line}");
                    None
                }
            })
            .collect()
    }
}

/// The world textures whose bind groups are kept: r-object's pool hands the same two back in turn.
const WORLD_TEXTURES: usize = 3;

/// The composite's shader: egui-wgpu 0.33's `egui.wgsl` for one image of white tint, its quad one triangle over the
/// viewport (the frame's rect).
const SHADER: &str = r"
@group(0) @binding(0) var frame_texture: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Varyings {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Varyings;
    out.position = vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
    out.uv = corner;
    return out;
}

fn interleaved_gradient_noise(n: vec2<f32>) -> f32 {
    let f = 0.06711056 * n.x + 0.00583715 * n.y;
    return fract(52.9829189 * fract(f));
}

fn dithered(in: Varyings) -> vec4<f32> {
    let color = textureSample(frame_texture, frame_sampler, in.uv);
    var noise = interleaved_gradient_noise(in.position.xy);
    noise = (noise - 0.5) * 0.95;
    return vec4<f32>(color.rgb + noise / 255.0, color.a);
}

@fragment
fn fs_gamma(in: Varyings) -> @location(0) vec4<f32> {
    return dithered(in);
}

@fragment
fn fs_linear(in: Varyings) -> @location(0) vec4<f32> {
    let color = dithered(in);
    let cutoff = color.rgb < vec3<f32>(0.04045);
    let lower = color.rgb / vec3<f32>(12.92);
    let higher = pow((color.rgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return vec4<f32>(select(higher, lower, cutoff), color.a);
}
";

impl Screen {
    fn new(gpu: Arc<r_object::render::gpu::Gpu>, window: Arc<Window>, width: u32, height: u32, vsync: bool) -> Result<Self> {
        let surface = gpu.instance.create_surface(window).context("r-interface play's window surface")?;
        let capabilities = surface.get_capabilities(&gpu.adapter);
        // (egui-wgpu's preferred_framebuffer_format and its surface configuration)
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| matches!(format, wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm))
            .or_else(|| capabilities.formats.first().copied())
            .context("r-interface play's window surface has no format")?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            present_mode: if vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync },
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![format],
            ..surface.get_default_config(&gpu.adapter, width.max(1), height.max(1)).context("r-interface play's window surface isn't supported by the adapter")?
        };
        let empty = width == 0 || height == 0;
        if !empty {
            surface.configure(&gpu.device, &config);
        }
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("r-interface play frame"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("r-interface play frame"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("r-interface play frame"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        // (egui's blending: premultiplied colour, and the destination's alpha kept)
        let blend = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::OneMinusDstAlpha, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("r-interface play frame"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(if format.is_srgb() { "fs_linear" } else { "fs_gamma" }),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview: None,
            cache: gpu.pipeline_cache.as_ref(),
        });
        if gpu.pipeline_cache.is_some() {
            gpu.note_pipeline_made();
        }
        // (egui-wgpu's sampler for a native texture registered with FilterMode::Linear)
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("r-interface play frame"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        Ok(Self { gpu, surface, config, pipeline, layout, sampler, world: Vec::new(), gui: None, egui: None, empty })
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.empty = width == 0 || height == 0;
        if self.empty || (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.gpu.device, &self.config);
    }

    fn bind(&self, view: &wgpu::TextureView) -> wgpu::BindGroup {
        self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r-interface play frame"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) }],
        })
    }

    /// The frame drawn last: its textures bound, the first time each is shown.
    fn hold(&mut self, frame: FrameTextures) {
        match self.world.iter().position(|(texture, _)| *texture == frame.world) {
            Some(at) => {
                let kept = self.world.remove(at);
                self.world.push(kept);
            }
            None => {
                // (a texture of another size: the frame was resized, and r-object's pool holds the old ones no more)
                if self.world.iter().any(|(texture, _)| texture.size() != frame.world.size()) {
                    self.world.clear();
                }
                if self.world.len() == WORLD_TEXTURES {
                    self.world.remove(0);
                }
                let bound = self.bind(&frame.world.create_view(&Default::default()));
                self.world.push((frame.world, bound));
            }
        }
        if self.gui.as_ref().is_none_or(|(generation, _)| *generation != frame.generation) {
            let bound = self.bind(&frame.gui);
            self.gui = Some((frame.generation, bound));
        }
    }

    /// The frame copied into `rect` (the window's pixels) over black, egui's shapes painted over it, and presented. The
    /// ms of the surface's texture taken, the pass encoded, submitted, and presented.
    fn present(&mut self, rect: egui::Rect, pixels_per_point: f32, painted: &[egui::ClippedPrimitive], textures: &egui::TexturesDelta) -> Result<[f64; 4]> {
        if self.empty {
            return Ok([0.0; 4]);
        }
        let (width, height) = (self.config.width, self.config.height);
        let started = Instant::now();
        let target = match self.surface.get_current_texture() {
            Ok(target) => target,
            Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                self.surface.configure(&self.gpu.device, &self.config);
                return Ok([0.0; 4]);
            }
            Err(wgpu::SurfaceError::Timeout | wgpu::SurfaceError::Other) => return Ok([0.0; 4]),
            Err(wgpu::SurfaceError::OutOfMemory) => anyhow::bail!("r-interface play's window surface ran out of memory"),
        };
        let acquired = Instant::now();
        let gpu = self.gpu.clone();
        let view = target.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(self.config.format), ..Default::default() });
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("r-interface play frame") });
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [width, height], pixels_per_point };
        let mut buffers = Vec::new();
        if !textures.set.is_empty() || !painted.is_empty() {
            let format = self.config.format;
            let renderer = self.egui.get_or_insert_with(|| egui_wgpu::Renderer::new(&gpu.device, format, egui_wgpu::RendererOptions::default()));
            for (id, delta) in &textures.set {
                renderer.update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
            if !painted.is_empty() {
                buffers = renderer.update_buffers(&gpu.device, &gpu.queue, &mut encoder, painted, &screen);
            }
        }
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("r-interface play frame"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                })
                .forget_lifetime();
            // (the triangle clipped to the viewport covers the pixels egui's quad of the rect covered)
            if rect.width() > 0.0 && rect.height() > 0.0 {
                pass.set_pipeline(&self.pipeline);
                pass.set_viewport(rect.min.x, rect.min.y, rect.width(), rect.height(), 0.0, 1.0);
                for bound in [self.world.last().map(|(_, bound)| bound), self.gui.as_ref().map(|(_, bound)| bound)].into_iter().flatten() {
                    pass.set_bind_group(0, bound, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
            if !painted.is_empty()
                && let Some(renderer) = &self.egui
            {
                renderer.render(&mut pass, painted, &screen);
            }
        }
        let encoded = Instant::now();
        gpu.queue.submit(buffers.into_iter().chain([encoder.finish()]));
        let submitted = Instant::now();
        target.present();
        let presented = Instant::now();
        if let Some(renderer) = self.egui.as_mut() {
            for id in &textures.free {
                renderer.free_texture(id);
            }
        }
        let ms = |from: Instant, to: Instant| to.duration_since(from).as_secs_f64() * 1000.0;
        Ok([ms(started, acquired), ms(acquired, encoded), ms(encoded, submitted), ms(submitted, presented)])
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    /// A script's lines are taken once each, as they are added; a line still being written waits for its end, and a
    /// line that isn't JSON is left out.
    #[test]
    fn an_input_script_gives_each_line_once_as_it_is_added() {
        let dir = std::env::temp_dir().join(format!("r-interface-input-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("input.jsonl");
        let mut script = InputScript { file: file.clone(), taken: 0 };
        assert!(script.take().is_empty(), "no file yet");
        let mut out = std::fs::File::create(&file).unwrap();
        write!(out, "{{\"motion\": [3, -2]}}\n{{\"motion\": [1,").unwrap();
        out.flush().unwrap();
        assert_eq!(script.take(), vec![serde_json::json!({"motion": [3, -2]})]);
        assert!(script.take().is_empty());
        write!(out, " 1]}}\nnot json\n\n{{\"motion\": [0, 5]}}\n").unwrap();
        out.flush().unwrap();
        assert_eq!(script.take(), vec![serde_json::json!({"motion": [1, 1]}), serde_json::json!({"motion": [0, 5]})]);
        assert!(script.take().is_empty());
        drop(out);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
