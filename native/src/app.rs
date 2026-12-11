use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use egui::{TextureId, Vec2};
use serde_json::{Value, json};

mod app_mode;
mod capture;
mod device;
mod host;
// (pub(crate) as theme is: its widgets take an Icon)
pub(crate) mod icons;
mod inspector;
mod output;
mod panels;
mod panes;
pub(crate) mod theme;
mod viewport_resize;
use capture::Capture;
use panes::{Layout, Pane};
use viewport_resize::ViewportResize;

use crate::{
    NativeOptions,
    assets::{AssetEvent, AssetStore},
    catalog::{Catalog, CatalogView},
    input::{PreviewInput, push},
    presentation::ScrollPresentation,
    profiler::{PhaseSample, ProfileFrame, Profiler},
    render::{
        DrawPreparer, DrawStats,
        gpu::{GpuRenderer, GpuStats},
    },
    runtime::{RuntimeEvent, RuntimeOptions, RuntimeWorker},
    scene::SceneStore,
};

pub fn run(options: NativeOptions) -> Result<()> {
    // Named worker lanes in the MicroProfiler (the raster jobs run on this pool)
    let _ = rayon::ThreadPoolBuilder::new()
        .thread_name(|index| format!("Worker {index}"))
        .build_global();
    let mut restore: Option<Restart> = None;
    let mut options = options;
    let mut restarts: Vec<Instant> = Vec::new();
    // A lost GPU device (a driver reset, another application's GPU hang) cannot be recreated inside
    // eframe: the window closes and a new one starts with a fresh device, the same story and settings
    loop {
        DEVICE_LOST.store(false, std::sync::atomic::Ordering::SeqCst);
        let restart = Arc::new(std::sync::Mutex::new(None));
        let window = restore.as_ref().and_then(|restore| restore.window);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_window(options.clone(), restore.take(), window, restart.clone())
        }));
        // egui-wgpu's panic when it cannot allocate on a device whose loss wgpu has not reported yet
        let staging_failed = result.as_ref().err().is_some_and(|panic| {
            panic
                .downcast_ref::<String>()
                .is_some_and(|message| message.starts_with("Failed to create staging buffer"))
        });
        let lost = DEVICE_LOST.load(std::sync::atomic::Ordering::SeqCst) || staging_failed;
        let next = restart.lock().ok().and_then(|mut slot| slot.take());
        match (result, lost) {
            (Ok(result), false) => return result,
            (Err(panic), false) => std::panic::resume_unwind(panic),
            (result, true) => {
                if let Err(panic) = &result {
                    let message = panic
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| panic.downcast_ref::<&str>().copied())
                        .unwrap_or("panic");
                    eprintln!("r-interface: after the GPU device was lost: {message}");
                }
                // A device that keeps failing (a broken driver) ends the app instead of looping
                restarts.retain(|at: &Instant| at.elapsed() < Duration::from_secs(60));
                restarts.push(Instant::now());
                if restarts.len() > 5 {
                    anyhow::bail!("The GPU device was lost 6 times within a minute");
                }
                eprintln!("r-interface: starting again with a new GPU device");
                if let Some(next) = next {
                    options = next.options.clone();
                    restore = Some(next);
                }
            }
        }
    }
}

fn run_window(
    options: NativeOptions,
    restore: Option<Restart>,
    window: Option<egui::Rect>,
    restart: Arc<std::sync::Mutex<Option<Restart>>>,
) -> Result<()> {
    let title = options.title.clone().unwrap_or_else(|| match (&options.story, options.app) {
        (Some(story), true) => story_name(story),
        _ => "r-interface Storybook".into(),
    });
    let mut viewport = egui::ViewportBuilder::default().with_title(title);
    viewport = if options.app {
        // (app mode asks for the room --viewport needs at --scale once it knows the display's scale: app_mode.rs)
        viewport.with_inner_size([options.viewport[0] as f32, options.viewport[1] as f32]).with_min_inner_size([64.0, 64.0])
    } else {
        viewport.with_inner_size([1360.0, 840.0]).with_min_inner_size([800.0, 600.0])
    };
    if let Some(path) = &options.icon {
        let image = image::open(path).with_context(|| format!("--icon {}", path.display()))?.into_rgba8();
        let (width, height) = image.dimensions();
        viewport = viewport.with_icon(egui::IconData { rgba: image.into_raw(), width, height });
    }
    if options.maximized {
        viewport = viewport.with_maximized(true);
    }
    if let Some(rect) = window {
        viewport = viewport
            .with_position(rect.min)
            .with_inner_size(rect.size());
    }
    // R_INTERFACE_NO_ACTIVATE=1: the window opens without taking the keyboard focus (automated desktop runs)
    if std::env::var("R_INTERFACE_NO_ACTIVATE").as_deref() == Ok("1") {
        viewport = viewport.with_active(false);
    }
    // Test captures (capture.rs): the window opens in the background, off the screen and out of the taskbar, and never
    // takes the focus
    if Capture::active() {
        viewport = viewport.with_active(false).with_taskbar(false).with_position([-20000.0, 0.0]);
        if let Some(size) = Capture::initial_size() {
            viewport = viewport.with_inner_size(size);
        }
    }
    let mut native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport,
        vsync: options.vsync,
        ..Default::default()
    };
    native_options.wgpu_options.present_mode = if options.vsync {
        wgpu::PresentMode::AutoVsync
    } else {
        wgpu::PresentMode::AutoNoVsync
    };
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut native_options.wgpu_options.wgpu_setup {
        let defaults = setup.device_descriptor.clone();
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = defaults(adapter);
            descriptor.required_features |= adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
            descriptor
        });
    }
    eframe::run_native(
        "r-interface Storybook",
        native_options,
        Box::new(move |context| {
            let mut app = NativeApp::new(context, options, restart)?;
            if let Some(restore) = restore {
                app.apply_layout(restore.layout);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
}

/// The project's story list, sorted into its storybooks in the places its stories open in (catalog.rs)
fn load_catalog(options: &NativeOptions) -> Catalog {
    Catalog::load(options.project.clone(), options.roots.clone(), Some(RuntimeOptions::from_native(options, PathBuf::new())))
}

pub struct NativeApp {
    options: NativeOptions,
    catalog: Catalog,
    catalog_view: CatalogView,
    search: String,
    place: String,
    open_path: String,
    runtime: Option<RuntimeWorker>,
    /// A VM with the engine and a place's project already loaded, taken by the next story of
    /// that place so opening or switching stories skips the load.
    standby: Option<RuntimeWorker>,
    scene: SceneStore,
    presentation: ScrollPresentation,
    drawn_motion: Option<Value>,
    assets: AssetStore,
    preparer: DrawPreparer,
    gpu: GpuRenderer,
    draw_stats: Option<GpuStats>,
    prepare_stats: Option<DrawStats>,
    render_state: egui_wgpu::RenderState,
    texture: Option<(TextureId, u64, [u32; 2])>,
    input: PreviewInput,
    viewport_resize: ViewportResize,
    clipboard_echo: Option<String>,
    pending_events: Vec<Value>,
    controls: Vec<Value>,
    /// Whether the open story has controls (its ready reply's), kept while it opens again so the controls pane doesn't
    /// close and open around each reload
    story_controls: bool,
    /// The profiler, which exists only while it records (profiling(): its pane is open, or a `--actions` replay runs).
    /// Closed, there is none to feed or draw, and its history is let go.
    profiler: Option<Profiler>,
    /// Whether profiling is paused (Ctrl+P, or the profiler's own Pause): the profiler and the MicroProfiler both stop
    profile_paused: bool,
    micro: crate::microprofiler_ui::MicroProfilerView,
    micro_frames: u64,
    /// The panes open, their sizes and Fit (panes.rs)
    layout: Layout,
    /// Where the layout is kept and what was last written there (None in a test capture: the defaults, nothing saved)
    saved_layout: Option<(PathBuf, Layout)>,
    /// The story list's field to open a story file by its path (the folder icon), and whether it is to take the keyboard
    open_file: bool,
    open_file_focus: bool,
    /// The text caret the preview shows, for the scene revision it was found in (the IME is placed at it)
    caret: Option<(u64, Option<Value>)>,
    /// A test capture's icon sheet (`icons` step: the media of every icon)
    icon_sheet: bool,
    /// The story list's row of the open story, for the story and the list's rows it was found in
    open_row: Option<(Option<PathBuf>, Option<usize>)>,
    /// What the right panel showed last (the inspector, the controls, the profiler), kept while it slides shut
    side_sections: [bool; 3],
    /// The top bar's two parts' widths in the last frame: its settings (left) and actions (right)
    bar_widths: [f32; 2],
    /// What the story list heads each folder with, for the catalog's revision (panels.rs category_labels)
    category_labels: Option<(u64, std::collections::HashMap<String, String>)>,
    /// The story list's scroll offset and height in the last frame, and the frames left to bring the story just opened
    /// into view there (0: none)
    list_view: (f32, f32),
    reveal_story: u8,
    /// The Device control's top-bar inset changed and is applied once its drag or typing ends
    inset_edited: bool,
    /// The element inspector (Inspect, off by default)
    inspector: inspector::Inspector,
    /// The output panel (the Output pane, Ctrl+4 or F9; closed by default)
    output: output::Output,
    /// The host channel with the program that started the storybook (`--host`; host.rs)
    host: Option<host::Host>,
    /// App mode's window (`--app`; app_mode.rs)
    app_mode: app_mode::AppMode,
    paused: bool,
    loading: bool,
    dirty: bool,
    error: Option<String>,
    draw_error: Option<String>,
    runtime_failed: bool,
    /// What a failed or waiting story's project files say about it (crate::hints), and the failure (true) or the
    /// place a mount waits at (false) it is for
    hint: Option<String>,
    explained: Option<(bool, String)>,
    /// The story's mount output (the ready reply's `diagnostics.output`), where a failed require logged its cause
    mount_output: Value,
    /// The StyleLinks that style nothing (the ready reply's `diagnostics.styleLinks`: no StyleSheet, or one out of the
    /// DataModel), shown in the status bar: why the story draws unstyled
    style_links: Vec<String>,
    font_reloads: u8,
    pending_fonts: Option<Value>,
    status: String,
    started: Instant,
    last_frame: Instant,
    last_request: Instant,
    request_started: Option<Instant>,
    /// Control-to-frame latency (the trace's `controlToFrameMs`): when the earliest queued control change
    /// was made, when the change carried by the request in flight was made, and when the one whose reply
    /// this update applied was made (recorded at the end of the update that draws it)
    control_queued: Option<Instant>,
    control_sent: Option<Instant>,
    control_applied: Option<Instant>,
    /// This update's receive (replies, asset completions) and, within it, the wait for glyph jobs
    receive_ms: f64,
    /// This update's scroll projection (ScrollPresentation::project), part of the preview integration
    project_ms: f64,
    glyph_wait_ms: f64,
    /// The previous update's own duration (the interval measured at the next update covers it)
    previous_update_ms: Option<f64>,
    /// Where the next story opens after the GPU device was lost (run() starts the app again)
    restart: Arc<std::sync::Mutex<Option<Restart>>>,
    /// Frames drawn since start (R_INTERFACE_TEST_DEVICE_LOSS=<n> destroys the device after n frames)
    frames: u64,
    /// `--actions` in the desktop app: timed input played into the preview once the story is shown
    replay: Option<DesktopReplay>,
    /// Test captures of the window's own frames (R_INTERFACE_TEST_SCREENSHOT, R_INTERFACE_TEST_UI, R_INTERFACE_TEST_RECORD: capture.rs)
    capture: Option<Capture>,
    /// R_INTERFACE_TEST_FRAMES: the app's own time per frame (capture.rs)
    frame_log: Option<capture::FrameLog>,
    /// Replies taken while a test script's fixed clock waits for the story's frame (the lockstep), applied first
    held: std::collections::VecDeque<RuntimeEvent>,
}

/// Timed input events (a `--actions` file of {t, type, ...} live session events in canvas logical
/// coordinates: the story target sits `--margin` px in from the canvas corner) fed to the
/// desktop preview as if they came from the pointer, from the first drawn frame of the story; the
/// profiler trace is exported to `--out` one second after the last event (R_INTERFACE_REPLAY_EXIT=1 then closes
/// the window). Measures the real display path (egui, present, vsync) under a scripted scroll.
struct DesktopReplay {
    events: Vec<(f64, Value)>,
    next: usize,
    started: Option<Instant>,
    done: bool,
}

impl DesktopReplay {
    fn load(path: &std::path::Path) -> Result<Self, String> {
        let value: Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let mut events: Vec<(f64, Value)> = value
            .as_array()
            .ok_or("Actions must be an array of timed input events")?
            .iter()
            .filter(|event| event["type"].is_string())
            .map(|event| {
                let mut event = event.clone();
                let t = event["t"].as_f64().unwrap_or(0.0);
                event.as_object_mut().map(|map| map.remove("t"));
                (t, event)
            })
            .collect();
        events.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(Self { events, next: 0, started: None, done: false })
    }
}

/// A new trace file in `dir`: trace-YYYYMMDD-HHMMSS.json (local time), with -2, -3, ... when that exists
fn trace_path(dir: &std::path::Path) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut path = dir.join(format!("trace-{stamp}.json"));
    let mut next = 2;
    while path.exists() {
        path = dir.join(format!("trace-{stamp}-{next}.json"));
        next += 1;
    }
    path
}

/// Makes the profiler when it is `wanted` (paused as profiling is), or lets it go; true when it was made or let go
fn sync_profiler(profiler: &mut Option<Profiler>, wanted: bool, paused: bool) -> bool {
    if profiler.is_some() == wanted {
        return false;
    }
    *profiler = wanted.then(|| {
        let mut profiler = Profiler::default();
        profiler.set_paused(paused);
        profiler
    });
    true
}

/// What an update measured, for the profiler's frame (NativeApp::record_profile)
struct ProfileTimes {
    frame_interval: f64,
    draw_ms: f64,
    panels_ms: f64,
    callback_cpu_ms: Option<f64>,
    control_latency: Option<f64>,
}

/// What a new app window restores after the GPU device was lost
pub struct Restart {
    options: NativeOptions,
    layout: Layout,
    window: Option<egui::Rect>,
}

/// Set by the device-lost callback: the device, its surfaces and every GPU resource are gone
static DEVICE_LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl NativeApp {
    fn new(
        context: &eframe::CreationContext<'_>,
        options: NativeOptions,
        restart: Arc<std::sync::Mutex<Option<Restart>>>,
    ) -> Result<Self> {
        let render_state = context
            .wgpu_render_state
            .clone()
            .context("The native renderer requires a wgpu device")?;
        // egui-wgpu panics without a cause once the device is gone ("Failed to create staging
        // buffer"): report why it was lost or which call failed first
        render_state.device.set_device_lost_callback(|reason, message| {
            eprintln!("r-interface: GPU device lost ({reason:?}): {message}");
            DEVICE_LOST.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        render_state.device.on_uncaptured_error(Arc::new(|error| {
            eprintln!("r-interface: wgpu error: {error}");
        }));
        theme::install(&context.egui_ctx);
        let gpu = GpuRenderer::new(
            Arc::new(render_state.device.clone()),
            Arc::new(render_state.queue.clone()),
        )?;
        // (the GPU's timestamps follow the profiler: update_frame)
        let now = Instant::now();
        // The layout saved by the last run (a test capture starts from the defaults and saves nothing; app mode has no
        // panes, so it neither reads one nor writes one over the storybook's)
        let layout_path = (!Capture::active() && !options.app).then(|| Layout::path(&options.repo));
        let layout = layout_path.as_deref().map(Layout::load).unwrap_or_default();
        // (app mode lists no stories)
        let catalog = if options.app { Catalog::none() } else { load_catalog(&options) };
        let assets = AssetStore::new(options.repo.clone(), options.offline);
        let options_host = options.host;
        let mut app = Self {
            options,
            catalog,
            catalog_view: CatalogView::default(),
            search: String::new(),
            place: "all".into(),
            open_path: String::new(),
            runtime: None,
            standby: None,
            scene: SceneStore::default(),
            presentation: ScrollPresentation::default(),
            drawn_motion: None,
            assets,
            // (a Sky backdrop is drawn on r-object's thread while the preview goes on: the frame is drawn again once it is ready)
            preparer: DrawPreparer::new().without_backdrop_wait(),
            gpu,
            draw_stats: None,
            prepare_stats: None,
            render_state,
            texture: None,
            input: PreviewInput::default(),
            viewport_resize: ViewportResize::default(),
            clipboard_echo: None,
            pending_events: Vec::new(),
            controls: Vec::new(),
            story_controls: false,
            profiler: None,
            profile_paused: false,
            micro: Default::default(),
            micro_frames: 0,
            layout: Layout::default(),
            saved_layout: layout_path.map(|path| (path, layout.clone())),
            open_file: false,
            open_file_focus: false,
            caret: None,
            icon_sheet: false,
            open_row: None,
            side_sections: [false; 3],
            bar_widths: [0.0; 2],
            category_labels: None,
            list_view: (0.0, 0.0),
            reveal_story: 0,
            inset_edited: false,
            inspector: Default::default(),
            output: Default::default(),
            host: options_host.then(|| host::Host::start(&context.egui_ctx)),
            app_mode: Default::default(),
            paused: false,
            loading: false,
            dirty: false,
            error: None,
            draw_error: None,
            runtime_failed: false,
            hint: None,
            explained: None,
            mount_output: Value::Null,
            style_links: Vec::new(),
            font_reloads: 0,
            pending_fonts: None,
            status: "Choose a story to begin".into(),
            started: now,
            last_frame: now,
            last_request: now,
            request_started: None,
            control_queued: None,
            control_sent: None,
            control_applied: None,
            receive_ms: 0.0,
            project_ms: 0.0,
            glyph_wait_ms: 0.0,
            previous_update_ms: None,
            restart,
            frames: 0,
            replay: None,
            capture: Capture::from_env(),
            frame_log: capture::FrameLog::from_env(),
            held: Default::default(),
        };
        app.apply_layout(layout);
        app.gpu.set_timestamp_interval(u32::MAX);
        if let Some(path) = app.options.actions.clone() {
            match DesktopReplay::load(&path) {
                Ok(replay) => app.replay = Some(replay),
                Err(error) => app.error = Some(format!("Actions {}: {error}", path.display())),
            }
        }
        if let (Some(path), true) = (app.options.story.clone(), app.options.app) {
            // App mode opens the story once the window has its size (app_mode.rs); its engine and project load meanwhile
            app.prepare_standby(RuntimeOptions::from_native(&app.options, path));
        } else if let Some(path) = app.options.story.clone() {
            app.open_story(path);
        } else if app.options.scene.is_none() {
            // The standby starts with the project's default place and follows the last opened story.
            let place = crate::places::places(&app.options.project).swap_remove(0).roots.into_iter().next().unwrap_or_else(|| app.options.project.clone());
            app.prepare_standby(RuntimeOptions::from_native(&app.options, place));
        } else if let Some(path) = app.options.scene.clone() {
            match std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    serde_json::from_slice::<Value>(&bytes).map_err(|e| e.to_string())
                }) {
                Ok(value) => match app.scene.apply(&value) {
                    Ok(_) => {
                        app.dirty = true;
                        app.status = format!("Scene: {}", path.display());
                        app.assets.load_manifest(&app.scene, &path);
                        app.assets.request_missing(&app.scene);
                    }
                    Err(error) => app.error = Some(error),
                },
                Err(error) => app.error = Some(error),
            }
        }
        Ok(app)
    }

    fn open_story(&mut self, path: PathBuf) {
        self.viewport_resize.clear();
        let maximum = self.render_state.device.limits().max_texture_dimension_2d;
        if self
            .options
            .viewport
            .iter()
            .any(|size| (*size as f64 * self.options.scale).ceil() > maximum as f64)
        {
            self.error = Some(format!(
                "Viewport × scale exceeds this GPU's {maximum}-pixel texture limit. Reduce the viewport or scale."
            ));
            return;
        }
        if self
            .options
            .story
            .as_ref()
            .is_some_and(|current| current != &path)
        {
            self.options.controls = json!({});
        }
        self.font_reloads = 0;
        self.pending_fonts = None;
        self.options.story = Some(path.clone());
        self.options.scene = None;
        self.scene = SceneStore::default();
        self.presentation = ScrollPresentation::default();
        self.drawn_motion = None;
        self.preparer.reset_resources();
        self.input = PreviewInput::default();
        self.clipboard_echo = None;
        self.pending_events.clear();
        self.controls.clear();
        self.error = None;
        self.draw_error = None;
        self.runtime_failed = false;
        self.hint = None;
        self.explained = None;
        self.mount_output = Value::Null;
        self.style_links.clear();
        self.caret = None;
        self.reveal_story = 30;
        self.inspector.reset();
        self.output.reset();
        self.loading = true;
        self.dirty = false;
        self.paused = false;
        self.last_request = Instant::now();
        self.request_started = None;
        self.control_queued = None;
        self.control_sent = None;
        self.control_applied = None;
        self.status = format!("Loading {}", path.display());
        if let Some((id, _, _)) = self.texture.take() {
            self.render_state.renderer.write().free_texture(&id);
        }
        let runtime_options = RuntimeOptions::from_native(&self.options, path);
        // Replacing the worker stops the previous story on its own thread; the new one does not
        // wait for that teardown.
        let result = match self
            .standby
            .take()
            .filter(|standby| standby.standby_matches(&runtime_options))
        {
            Some(standby) => standby
                .begin_story(runtime_options)
                .map(|()| self.runtime = Some(standby)),
            None => {
                RuntimeWorker::spawn(runtime_options).map(|runtime| self.runtime = Some(runtime))
            }
        };
        if let Err(error) = result {
            self.loading = false;
            self.runtime_failed = true;
            self.error = Some(error);
        }
    }

    fn prepare_standby(&mut self, options: RuntimeOptions) {
        if self
            .standby
            .as_ref()
            .is_some_and(|standby| standby.standby_matches(&options))
        {
            return;
        }
        self.standby = RuntimeWorker::spawn_standby(options).ok();
    }

    fn receive(&mut self, ctx: &egui::Context) {
        self.clipboard_echo = None;
        self.catalog.poll();
        loop {
            let Some(event) = self.held.pop_front().or_else(|| self.runtime.as_ref().and_then(RuntimeWorker::poll)) else {
                break;
            };
            match event {
                RuntimeEvent::Reply(mut reply) => {
                    self.inspector.receive(&reply);
                    self.output.receive(&reply);
                    if let Some(host) = &self.host {
                        host.receive(&reply);
                    }
                    if reply["type"] == "inspect" {
                        continue;
                    }
                    if let Some(text) = reply.get("clipboard").and_then(Value::as_str) {
                        ctx.copy_text(text.to_owned());
                        self.clipboard_echo = Some(text.to_owned());
                        for event in &mut self.pending_events {
                            if event["type"] == "paste" {
                                event["text"] = json!(text);
                            }
                        }
                    }
                    if reply["type"] == "ready" {
                        self.mount_output = reply.pointer("/diagnostics/output").cloned().unwrap_or(Value::Null);
                        self.output.begin(&self.mount_output);
                        self.style_links = reply
                            .pointer("/diagnostics/styleLinks")
                            .and_then(Value::as_array)
                            .map(|lines| lines.iter().filter_map(Value::as_str).map(str::to_string).collect())
                            .unwrap_or_default();
                        self.last_request = Instant::now();
                        // Prepared only after the story is ready, so both loads never compete.
                        if let Some(path) = self.options.story.clone() {
                            self.prepare_standby(RuntimeOptions::from_native(&self.options, path));
                        }
                    }
                    if let Some(started) = self.request_started.take() {
                        self.presentation
                            .observe_response(started.elapsed().as_secs_f64());
                    }
                    if let Some(made) = self.control_sent.take() {
                        self.control_applied.get_or_insert(made);
                    }
                    if let Some(profiler) = &mut self.profiler {
                        profiler.record_runtime(&reply);
                    }
                    if self.font_reloads < 3
                        && let Some(diagnostics) = reply.get("diagnostics")
                        && diagnostics["missingFontAssets"].as_array().is_some_and(|assets| !assets.is_empty())
                    {
                        self.pending_fonts = Some(diagnostics.clone());
                    }
                    if reply["type"] == "error" {
                        self.error = Some(display_value(&reply["message"]));
                        self.loading = false;
                        self.runtime_failed = true;
                        self.story_controls = false;
                        continue;
                    }
                    if let Some(controls) = reply.get("controls").and_then(Value::as_array) {
                        self.controls = controls.clone();
                        self.story_controls = !self.controls.is_empty();
                        restore_control_values(&mut self.controls, &self.options.controls);
                    }
                    if let Some(error) = reply.get("error") {
                        self.error = Some(display_value(error));
                        self.runtime_failed = true;
                    }
                    // (a frame's StyleLinks that style nothing, when they changed since the ready reply's)
                    if let Some(lines) = reply.get("styleLinks").and_then(Value::as_array) {
                        self.style_links = lines.iter().filter_map(Value::as_str).map(str::to_string).collect();
                    }
                    match self.scene.apply_owned(&mut reply) {
                        Ok(outcome) => {
                            if reply["type"] == "ready" {
                                self.assets.begin_scene(&self.scene);
                            }
                            self.dirty |= outcome.changed;
                            self.dirty |= self
                                .presentation
                                .update(&self.scene, reply.get("presentation"));
                            if outcome.changed {
                                self.assets.request_missing(&self.scene);
                            }
                            self.loading = false;
                            self.status = format!("{} nodes · native GPU", self.scene.node_count());
                            if let Some(failure) = self
                                .scene
                                .header()
                                .get("failure")
                                .filter(|failure| !failure.is_null())
                            {
                                self.error = Some(display_value(failure));
                                self.runtime_failed = true;
                            }
                        }
                        Err(error) => {
                            self.error = Some(error);
                            self.runtime_failed = true;
                        }
                    }
                }
                RuntimeEvent::Error(error) => {
                    self.error = Some(error);
                    self.loading = false;
                    self.runtime_failed = true;
                    self.story_controls = false;
                }
                RuntimeEvent::Stopped => {
                    self.loading = false;
                    self.status = "Runtime stopped".into();
                    self.runtime = None;
                }
            }
        }
        let asset_events = self.assets.poll();
        let fonts_changed = asset_events
            .iter()
            .any(|event| matches!(event, AssetEvent::FontsChanged));
        if fonts_changed {
            // Fonts are preloaded when a VM starts; a standby from before the download is stale.
            self.standby = None;
        }
        if fonts_changed
            && self.font_reloads < 3
            && let Some(path) = self.options.story.clone()
        {
            let pass = self.font_reloads + 1;
            self.open_story(path);
            self.font_reloads = pass;
            self.status = "Reloading story with downloaded fonts".into();
        }
        if !asset_events.is_empty() {
            self.dirty = true;
            self.assets.request_missing(&self.scene);
        }
        // (a frame drawn while its Sky backdrop was being drawn: prepare draws it again once the sky is ready)
        if self.preparer.backdrop_pending {
            self.dirty = true;
        }
        // Text whose glyphs are still being rasterized would draw empty for a frame (a flicker the
        // first time a size appears, e.g. a hover tween): wait for them briefly, as Roblox rasterizes
        // glyphs before drawing
        let waited = Instant::now();
        let glyph_events = self.assets.wait_for_glyphs(Duration::from_millis(50));
        self.glyph_wait_ms = waited.elapsed().as_secs_f64() * 1000.0;
        if !glyph_events.is_empty() {
            self.dirty = true;
            self.assets.request_missing(&self.scene);
        }
        if self
            .pending_fonts
            .as_ref()
            .is_some_and(|diagnostics| self.assets.request_fonts(diagnostics))
        {
            self.pending_fonts = None;
        }
    }

    fn add_events(&mut self, events: Vec<Value>) {
        for mut event in events {
            // The OS clipboard command is applied after this display callback. A paste
            // captured before that write must still see the copy we just acknowledged.
            if event["type"] == "paste"
                && let Some(text) = &self.clipboard_echo
            {
                event["text"] = json!(text);
            }
            if event["type"] == "control" {
                let path = event["path"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                self.options.controls[path] = event["value"].clone();
                self.control_queued.get_or_insert_with(Instant::now);
            }
            if event["type"] == "wheel" {
                let shift = self.presentation.wheel_shift(&event);
                let taker = self.presentation.wheel_with_shift(
                    &self.scene,
                    event["x"].as_f64().unwrap_or_default(),
                    event["y"].as_f64().unwrap_or_default(),
                    event["notches"].as_f64().unwrap_or_default(),
                    shift,
                );
                if let Some(taker) = taker {
                    event["presentationTaker"] = json!(taker);
                }
                event["presentation"] = self.presentation.snapshot();
            } else {
                self.presentation.note_key(&event);
                event["presentation"] = self.presentation.snapshot_at(self.drawn_motion.as_ref());
            }
            push(&mut self.pending_events, event);
        }
    }

    fn request_frame(&mut self) {
        if self.loading || self.runtime_failed {
            return;
        }
        let Some(runtime) = &self.runtime else { return };
        if runtime.is_busy() {
            return;
        }
        if self.paused && self.control_queued.is_none() {
            // A paused story draws no frames: the inspector asks between them
            if let Some(command) = self.inspector.command()
                && let Err(error) = runtime.try_command(command)
            {
                self.error = Some(error);
                self.runtime_failed = true;
            }
            return;
        }
        let now = Instant::now();
        let dt = if self.paused {
            0.0
        } else if self.capture.as_ref().is_some_and(Capture::fixed) {
            capture::FRAME
        } else {
            now.duration_since(self.last_request).as_secs_f64().min(0.25)
        };
        let mut command = json!({"cmd":"frame", "dt":dt,
            "cadence":"display", "events":self.pending_events, "presentation":self.presentation.snapshot()});
        // (what the element inspector asks of this frame: nothing while it is off)
        if let Some(ask) = self.inspector.ask() {
            command["inspect"] = ask;
        }
        // (the lines written since the last frame, for the output panel and the host channel: nothing while the panel is
        // closed and there is no channel)
        if let Some(ask) = self.output.ask().or_else(|| self.host.as_ref().map(host::Host::ask)) {
            command["output"] = ask;
        }
        match runtime.try_command(command) {
            Ok(()) => {
                self.pending_events.clear();
                self.last_request = now;
                self.request_started = Some(now);
                self.control_sent = self.control_queued.take();
            }
            Err(error) => {
                self.error = Some(error);
                self.runtime_failed = true;
            }
        }
    }

    fn draw_preview(&mut self, dt: f64) -> f64 {
        self.draw_stats = None;
        self.prepare_stats = None;
        let moved = !self.paused && self.presentation.advance(&self.scene, dt);
        if (!self.dirty && !moved) || self.scene.revision == 0 {
            return 0.0;
        }
        let started = Instant::now();
        let scene = self.presentation.project(&self.scene);
        self.project_ms = started.elapsed().as_secs_f64() * 1000.0;
        let result = self
            .preparer
            .prepare(&scene, &self.assets)
            .map_err(|e| e.to_string())
            .and_then(|packet| self.gpu.render(&packet).map_err(|e| e.to_string()));
        match result {
            Ok(frame) => {
                // (the frame's statistics are the profiler's: copied only while it records)
                if self.profiling() {
                    self.draw_stats = Some(frame.stats.clone());
                    self.prepare_stats = Some(self.preparer.last_stats().clone());
                }
                if self
                    .texture
                    .as_ref()
                    .is_none_or(|(_, generation, _)| *generation != frame.generation)
                {
                    let mut renderer = self.render_state.renderer.write();
                    if let Some((id, _, _)) = self.texture.take() {
                        renderer.free_texture(&id);
                    }
                    let texture = renderer.register_native_texture(
                        &self.render_state.device,
                        &frame.view,
                        wgpu::FilterMode::Linear,
                    );
                    self.texture = Some((texture, frame.generation, [frame.width, frame.height]));
                }
                self.drawn_motion = Some(self.presentation.inspect());
                self.dirty = false;
                self.draw_error = None;
            }
            Err(error) => {
                self.preparer.reset_resources();
                self.draw_error = Some(error);
                self.dirty = false;
            }
        }
        started.elapsed().as_secs_f64() * 1000.0
    }

    /// What a new window restores after a lost device (run())
    fn save_restart(&self, ctx: &egui::Context) {
        if let Ok(mut slot) = self.restart.lock() {
            *slot = Some(Restart {
                options: self.options.clone(),
                layout: self.layout.clone(),
                // The window's outer position and inner size (what the viewport builder takes)
                window: ctx.input(|input| {
                    let viewport = input.viewport();
                    Some(egui::Rect::from_min_size(
                        viewport.outer_rect?.min,
                        viewport.inner_rect?.size(),
                    ))
                }),
            });
        }
    }

    /// Where a yielding story's mount waits (the session header's `waiting`)
    fn waiting(&self) -> Option<String> {
        let header = self.scene.header();
        (header.get("status").and_then(Value::as_str) == Some("yielded"))
            .then(|| header.get("waiting").and_then(Value::as_str).unwrap_or("the story's require").to_string())
    }

    /// The hint for the story's failure or wait, worked out again when either changes (it reads project files)
    fn update_hint(&mut self) {
        let subject = story_problem(self.error.as_deref().filter(|_| self.runtime_failed), &self.mount_output, || self.waiting());
        if subject == self.explained {
            return;
        }
        self.explained = subject;
        // (the host channel hears of each failure the problem card shows)
        if let (Some(host), Some((true, message))) = (&self.host, &self.explained) {
            host.failed(message);
        }
        self.hint = match (&self.explained, &self.options.story) {
            (Some((failed, message)), Some(story)) => {
                let sources = RuntimeOptions::from_native(&self.options, story.clone()).sources();
                if *failed {
                    crate::hints::missing_child_hint(message, &sources, Some(story))
                } else {
                    let warnings: Vec<&str> = self
                        .mount_output
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|e| e["kind"] == "warn")
                        .filter_map(|e| e["message"].as_str())
                        .collect();
                    let cause = crate::hints::parse_wait_cause(&warnings, None);
                    crate::hints::waiting_hint(&sources, Some(story), cause.as_ref())
                }
            }
            _ => None,
        };
    }

    /// Test captures (capture.rs): the window's frames, the script's input and steps; true when a frame of a test
    /// script's fixed clock was played
    fn step_capture(&mut self, ctx: &egui::Context) -> bool {
        let settled = !self.catalog.loading
            && !self.catalog.grouping
            && !self.loading
            && self.assets.pending_count() == 0
            && !self.preparer.backdrop_pending
            && (self.options.story.is_none() || self.texture.is_some() || self.runtime_failed);
        let Some(capture) = self.capture.as_mut() else {
            return false;
        };
        let played = capture.step(ctx, settled);
        for step in capture.take_app_steps() {
            match step {
                capture::AppStep::Png(path) => self.export_png_to(&path),
                capture::AppStep::Other(step) => self.script_step(&step),
            }
        }
        if let Some(capture) = &self.capture {
            capture.paint_pointer(ctx);
        }
        played
    }

    /// A test script's own step for the app (capture.rs R_INTERFACE_TEST_UI)
    fn script_step(&mut self, step: &Value) {
        if step.get("device").is_some() {
            self.device_step(&step["device"]);
        } else if let Some(on) = step["inspect"].as_bool() {
            self.set_pane(Pane::Inspector, on);
        } else if let Some(open) = step["output"].as_bool() {
            self.set_pane(Pane::Output, open);
        } else if let Some(name) = step["pane"].as_str() {
            // `{"pane": "Stories", "open": true}` (without `open`: toggled)
            match Pane::ALL.into_iter().find(|pane| pane.name().eq_ignore_ascii_case(name)) {
                Some(pane) => {
                    let open = step["open"].as_bool().unwrap_or(!self.layout.is_open(pane));
                    self.set_pane(pane, open);
                }
                None => eprintln!("r-interface: R_INTERFACE_TEST_UI: no pane {name:?}"),
            }
        } else if let Some(on) = step["icons"].as_bool() {
            self.icon_sheet = on;
        } else {
            eprintln!("r-interface: R_INTERFACE_TEST_UI: unknown step {step}");
        }
    }

    /// The host channel's commands and this frame's files dragged over or dropped on the window (`--host`; host.rs)
    fn step_host(&mut self, ctx: &egui::Context) {
        let Some(host) = self.host.as_mut() else { return };
        let (hovered, dropped): (Vec<PathBuf>, Vec<PathBuf>) = ctx.input(|input| {
            (
                input.raw.hovered_files.iter().filter_map(|file| file.path.clone()).collect(),
                input.raw.dropped_files.iter().filter_map(|file| file.path.clone()).collect(),
            )
        });
        host.files(&hovered, &dropped);
        let unopened = self.options.app && !self.app_mode.opened;
        for command in host.commands() {
            match command {
                host::Command::Reload => {
                    // (app mode opens the story once the window has its size: a reload before then is that opening)
                    if let (Some(story), false) = (self.options.story.clone(), unopened) {
                        self.open_story(story);
                    }
                }
                // (a control waits while the story loads, or until app mode opens it: its list of controls isn't known
                // yet)
                command @ host::Command::Control { .. } if self.loading || unopened => {
                    if let Some(host) = self.host.as_mut() {
                        host.wait(command);
                    }
                }
                host::Command::Control { path, value } => match host::check_control(&self.controls, &path, &value) {
                    Ok(()) => self.add_events(vec![json!({ "type": "control", "path": path, "value": value })]),
                    Err(message) => {
                        if let Some(host) = &self.host {
                            host.error(message);
                        }
                    }
                },
            }
        }
    }

    /// Whether the profiler records: while its pane is open, or a `--actions` replay runs (its trace is the replay's
    /// result). Otherwise it is neither fed nor drawn, and the GPU takes no timestamps for it.
    fn profiling(&self) -> bool {
        self.profiler.is_some()
    }

    /// Makes the profiler, or lets it go, as its pane opens or closes (a `--actions` replay keeps one throughout: its trace is
    /// the replay's result), with the GPU's timestamps for it
    fn follow_profiler(&mut self) {
        let wanted = self.layout.profiler || self.replay.is_some();
        if sync_profiler(&mut self.profiler, wanted, self.profile_paused) {
            // (a timestamp and a submission-to-completion time for every drawn frame, the profiler's GPU lane; none while it
            // is closed)
            self.gpu.set_timestamp_interval(if wanted { 1 } else { u32::MAX });
        }
    }

    /// Opens or closes a pane (the inspector and the output panel keep their own switch in step)
    fn set_pane(&mut self, pane: Pane, open: bool) {
        self.layout.set(pane, open);
        match pane {
            Pane::Inspector if self.inspector.on != open => self.inspector.set_on(open),
            Pane::Output => self.output.open = open,
            _ => {}
        }
    }

    fn toggle_pane(&mut self, pane: Pane) {
        let open = !self.layout.is_open(pane);
        self.set_pane(pane, open);
    }

    /// A whole layout (a saved one, or the one before the GPU device was lost)
    fn apply_layout(&mut self, layout: Layout) {
        self.layout = layout.clone();
        for pane in Pane::ALL {
            self.set_pane(pane, layout.is_open(pane));
        }
    }

    /// Writes the layout when it changed, once no drag is under way (a pane being resized is saved when it is let go)
    fn save_layout(&mut self, ctx: &egui::Context) {
        let Some((path, saved)) = &mut self.saved_layout else { return };
        if !self.layout.differs(saved) || ctx.input(|input| input.pointer.any_down()) {
            return;
        }
        *saved = self.layout.clone();
        if let Err(error) = self.layout.save(path) {
            eprintln!("r-interface: could not save the window's layout to {}: {error}", path.display());
        }
    }

    /// While a test script runs on the fixed clock, waits for the reply to the frame in flight: the story moves on in
    /// lockstep with the frames, however long they take to draw
    fn lockstep(&mut self) {
        if !self.capture.as_ref().is_some_and(Capture::fixed) || self.request_started.is_none() {
            return;
        }
        if let Some(runtime) = &self.runtime
            && let Ok(event) = runtime.recv_timeout(Duration::from_secs(10))
        {
            self.held.push_back(event);
        }
    }

    /// Feeds the desktop replay's due events (DesktopReplay); exports the trace when it has finished
    fn step_replay(&mut self, ctx: &egui::Context) {
        let Some(replay) = self.replay.as_mut() else {
            return;
        };
        if replay.done || self.loading || self.texture.is_none() {
            return;
        }
        let started = *replay.started.get_or_insert_with(Instant::now);
        let elapsed = started.elapsed().as_secs_f64();
        let mut due = Vec::new();
        while replay.next < replay.events.len() && replay.events[replay.next].0 <= elapsed {
            due.push(replay.events[replay.next].1.clone());
            replay.next += 1;
        }
        let finished = replay.next == replay.events.len()
            && elapsed >= replay.events.last().map_or(0.0, |event| event.0) + 1.0;
        if finished {
            replay.done = true;
        }
        self.add_events(due);
        if finished {
            let path = trace_path(&self.options.out);
            // (a replay always has its profiler: follow_profiler keeps one while `--actions` runs)
            let exported = match &self.profiler {
                Some(profiler) => std::fs::create_dir_all(&self.options.out).and_then(|_| profiler.export(&path)),
                None => Err(std::io::Error::other("the profiler is off")),
            };
            match exported {
                Ok(()) => {
                    self.status = format!("Replay finished; saved {}", path.display());
                    eprintln!("r-interface: replay finished; saved {}", path.display());
                }
                Err(error) => self.error = Some(error.to_string()),
            }
            if std::env::var("R_INTERFACE_REPLAY_EXIT").as_deref() == Ok("1") {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// The profiler's frames to a new trace file in `--out` (trace-<date>-<time>.json: an export never replaces an earlier one)
    fn export_trace(&mut self) {
        let Some(profiler) = &self.profiler else { return };
        let path = trace_path(&self.options.out);
        match std::fs::create_dir_all(&self.options.out).and_then(|_| profiler.export(&path)) {
            Ok(()) => self.status = format!("Saved {}", path.display()),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn export_png(&mut self) {
        let path = self.options.out.join("render.png");
        self.export_png_to(&path);
    }

    /// The preview's pixels, as `r-interface render` writes them, to `path`
    fn export_png_to(&mut self, path: &Path) {
        let result = (|| -> Result<PathBuf> {
            let (_, _, [width, height]) = self.texture.context("Open a story before exporting")?;
            let rgba = self.gpu.readback_png_rgba()?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let path = path.to_path_buf();
            image::save_buffer_with_format(
                &path,
                &rgba,
                width,
                height,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )?;
            Ok(path)
        })();
        match result {
            Ok(path) => self.status = format!("Saved {}", path.display()),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

}

impl eframe::App for NativeApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(capture) = self.capture.as_mut() {
            capture.hook(raw_input);
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // MicroProfiler: record while its view is open and the profiler runs; one marker per frame
        crate::microprofile::set_enabled(self.layout.micro_profiler && !self.profile_paused);
        crate::microprofile::register_thread("Main");
        let started = crate::microprofile::now();
        {
            let _frame_scope = crate::microprofile::scope("Frame");
            self.update_frame(ctx, frame);
        }
        crate::microprofile::frame(self.micro_frames, started, crate::microprofile::now());
        self.micro_frames += 1;
    }
}

impl NativeApp {
    fn update_frame(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let frame_interval = now.duration_since(self.last_frame).as_secs_f64();
        // (a test script's fixed clock: a frame of it, or none while it holds for a recorded frame)
        let dt = match &self.capture {
            Some(capture) if capture.fixed() => if capture.holding() { 0.0 } else { capture::FRAME },
            _ => frame_interval.min(0.25),
        };
        self.last_frame = now;
        // eframe's CPU time for the previous display callback: its update, input and egui painting,
        // without egui-wgpu's surface acquire, queue submission and present
        let callback_cpu_ms = frame.info().cpu_usage.map(|seconds| seconds as f64 * 1000.0);
        if let Some(log) = &mut self.frame_log {
            log.frame(frame_interval * 1000.0, self.previous_update_ms, callback_cpu_ms, self.texture.is_some());
        }
        self.frames += 1;
        // R_INTERFACE_TEST_DEVICE_LOSS=<n>: destroy the device after n frames, once per process (tests recovery; read once, not
        // every frame)
        static TESTED_LOSS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        static LOSS_AFTER: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
        if LOSS_AFTER
            .get_or_init(|| std::env::var("R_INTERFACE_TEST_DEVICE_LOSS").ok().and_then(|value| value.parse::<u64>().ok()))
            .is_some_and(|after| after == self.frames)
            && !TESTED_LOSS.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            eprintln!("r-interface: R_INTERFACE_TEST_DEVICE_LOSS: destroying the GPU device");
            self.render_state.device.destroy();
            // The lost callback runs from a poll
            let _ = self.render_state.device.poll(wgpu::PollType::Poll);
        }
        if DEVICE_LOST.load(std::sync::atomic::Ordering::SeqCst) {
            // Nothing is drawn (egui-wgpu would fail to allocate the frame's buffers on the lost device)
            // and the window closes; run() opens a new one with a new device, the story and settings
            self.save_restart(ctx);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        // Kept current (story, controls, window) in case egui-wgpu panics on a lost device before the
        // loss is reported
        if self.frames % 60 == 1 {
            self.save_restart(ctx);
        }
        // (app mode has none of the storybook's panes: the story gets their keys)
        let app = self.options.app;
        if !app {
            self.shortcuts(ctx);
        }
        self.follow_profiler();
        self.step_host(ctx);
        self.lockstep();
        {
            let _scope = crate::microprofile::scope("Receive replies");
            let received = Instant::now();
            self.receive(ctx);
            self.receive_ms = received.elapsed().as_secs_f64() * 1000.0;
        }
        self.update_hint();
        let panels = Instant::now();
        if !app {
            let _scope = crate::microprofile::scope("UI panels");
            self.chrome(ctx);
        }
        let panels_ms = panels.elapsed().as_secs_f64() * 1000.0;
        let draw_ms = {
            let _scope = crate::microprofile::scope("Draw preview");
            self.draw_preview(dt)
        };
        let resized_viewport = if app {
            self.app_view(ctx);
            None
        } else {
            self.preview(ctx)
        };
        if let Some(viewport) = resized_viewport {
            self.options.viewport = viewport;
            if let Some(story) = self.options.story.clone() {
                self.open_story(story);
            }
        }
        self.step_replay(ctx);
        let played = self.step_capture(ctx);
        // (on a test script's fixed clock the story moves on a frame with each frame of the script, and only then)
        if played || !self.capture.as_ref().is_some_and(Capture::fixed) {
            self.request_frame();
        }
        // A control change whose reply this update applied: its result is in the frame drawn above (or it
        // changed nothing), so the time since the control was changed is the control-to-frame latency
        let control_latency = if self.dirty { None } else { self.control_applied.take().map(|made| made.elapsed().as_secs_f64() * 1000.0) };
        // The profiler's frame: built only while it records (closed, it costs nothing)
        if self.profiling() {
            self.record_profile(ProfileTimes { frame_interval, draw_ms, panels_ms, callback_cpu_ms, control_latency });
        }
        self.save_layout(ctx);
        // Frames while something moves or is on its way: a running story, stories or assets loading, a reply awaited (a
        // paused story's inspector), or the sky behind it being drawn. Idle, the window draws nothing until input arrives
        // (egui asks for the frames its own motion needs); a slow check catches anything that finishes in the background
        // unannounced.
        let waiting = self.runtime.as_ref().is_some_and(RuntimeWorker::is_busy) && !self.runtime_failed;
        if (self.runtime.is_some() && !self.paused && !self.runtime_failed)
            || self.catalog.loading
            || self.assets.pending_count() > 0
            || waiting
            || self.loading
            || self.preparer.backdrop_pending
        {
            ctx.request_repaint();
        } else {
            // (the stories' storybooks, sorted in the background, are shown soon after they come)
            ctx.request_repaint_after(if self.catalog.grouping { Duration::from_millis(250) } else { Duration::from_secs(1) });
        }
        // A device lost since this update started (the lost callback runs from a poll): egui-wgpu
        // would panic allocating this pass's vertex / index buffers on it ("Failed to create staging
        // buffer"). The pass is discarded and the next one (the same frame) draws nothing and closes
        // the window; run() starts a new one with a new device.
        if !DEVICE_LOST.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = self.render_state.device.poll(wgpu::PollType::Poll);
        }
        if DEVICE_LOST.load(std::sync::atomic::Ordering::SeqCst) {
            ctx.request_discard("GPU device lost");
        }
        self.previous_update_ms = Some(now.elapsed().as_secs_f64() * 1000.0);
    }

    /// The profiler's frame for this update: the preview's draw phases and counters, where the callback interval went and
    /// the control-to-frame latency
    fn record_profile(&mut self, times: ProfileTimes) {
        let ProfileTimes { frame_interval, draw_ms, panels_ms, callback_cpu_ms, control_latency } = times;
        let scrolling = self
            .drawn_motion
            .as_ref()
            .and_then(|motion| motion["scrolls"].as_array())
            .and_then(|scrolls| {
                scrolls.iter().find(|scroll| {
                    scroll["owned"] == true
                        && (scroll["position"] != scroll["target"]
                            || scroll["velocity"].as_array().is_some_and(|velocity| {
                                velocity
                                    .iter()
                                    .any(|value| value.as_f64().unwrap_or_default().abs() > 0.01)
                            }))
                })
            });
        let scroll_session = scrolling.map(|scroll| {
            scroll["id"]
                .as_u64()
                .unwrap_or_default()
                .wrapping_mul(1_000_003)
                ^ scroll["epoch"].as_u64().unwrap_or_default()
        });
        let mut counters = std::collections::BTreeMap::new();
        let mut phases = Vec::new();
        if let Some(stats) = &self.prepare_stats {
            phases.extend(
                [
                    ("Draw backgrounds", stats.background_ms),
                    ("Draw images", stats.images_ms),
                    ("Draw text", stats.text_ms),
                    ("Draw strokes", stats.strokes_ms),
                    ("Draw shadows", stats.shadows_ms),
                    ("Draw groups", stats.groups_ms),
                    ("Draw scrollbars", stats.scrollbars_ms),
                    ("Draw node cache", stats.node_cache_ms),
                    ("Draw rasterize (parallel)", stats.deferred_raster_ms),
                    ("Draw other preparation", stats.other_ms),
                ]
                .into_iter()
                .map(|(name, duration_ms)| PhaseSample {
                    name: name.into(),
                    duration_ms,
                }),
            );
            counters.extend(
                [
                    ("drawPreparationMs", stats.total_ms),
                    // Upload preparation is nested in the exclusive categories above.
                    ("drawNestedUploadMs", stats.upload_ms),
                    ("backgroundsPrepared", stats.backgrounds as f64),
                    ("imagesPrepared", stats.images as f64),
                    ("textsPrepared", stats.texts as f64),
                    ("strokesPrepared", stats.strokes as f64),
                    ("shadowsPrepared", stats.shadows as f64),
                    ("groupsPrepared", stats.groups as f64),
                    ("scrollbarsPrepared", stats.scrollbars as f64),
                    ("nodeCacheHits", stats.node_cache_hits as f64),
                    ("nodeCacheMisses", stats.node_cache_misses as f64),
                    ("nodesPrepared", stats.nodes_prepared as f64),
                    ("uploadCacheHits", stats.upload_cache_hits as f64),
                    ("recordTexels", stats.record_texels as f64),
                    ("drawBatches", stats.batches as f64),
                    ("cpuPixelBytesProcessed", stats.pixel_bytes_processed as f64),
                    (
                        "preparedTextureUploadBytes",
                        stats.texture_upload_bytes as f64,
                    ),
                    ("preparedTextureUploads", stats.texture_uploads as f64),
                    ("retainedTextureBytes", stats.retained_texture_bytes as f64),
                    ("retainedRecordBytes", stats.retained_record_bytes as f64),
                ]
                .into_iter()
                .map(|(name, value)| (name.into(), value)),
            );
        }
        if let Some(stats) = &self.prepare_stats {
            crate::profiler::append_draw_details(stats, &mut phases, &mut counters);
            counters.insert("presentation/projectedNodes".into(), self.presentation.projected_nodes as f64);
            counters.insert("presentation/owned".into(), self.presentation.states.values().filter(|s| s.owned).count() as f64);
        }
        if let Some(stats) = &self.draw_stats {
            phases.push(PhaseSample {
                name: "GPU encode and submit (CPU)".into(),
                duration_ms: stats.cpu_ms,
            });
            if let Some(prepared) = &self.prepare_stats {
                phases.push(PhaseSample {
                    name: "Preview integration".into(),
                    duration_ms: (draw_ms - prepared.total_ms - stats.cpu_ms).max(0.0),
                });
                phases.push(PhaseSample {
                    name: "Preview integration/scroll projection (included)".into(),
                    duration_ms: self.project_ms,
                });
            }
            counters.insert("drawCalls".into(), stats.draw_calls as f64);
            counters.insert("drawInstances".into(), stats.instances as f64);
            counters.insert("renderPasses".into(), stats.passes as f64);
            counters.insert("uploadBytes".into(), stats.upload_bytes as f64);
            counters.insert("gpuTextures".into(), stats.textures as f64);
            // GPU queries complete later; keep their provenance explicit instead of
            // attributing a previous submission's duration to this display frame.
            if let Some(duration) = stats.gpu_ms {
                counters.insert("lastCompletedGpuMs".into(), duration);
            }
            if let Some(duration) = stats.gpu_completion_ms {
                counters.insert("gpuSubmitToCompleteMs".into(), duration);
            }
        }
        // Where this callback interval went. The interval runs from the previous update's start to this
        // one's: that update, eframe / egui's CPU work around it (input, tessellation, egui's render
        // encoding: eframe's cpu_usage minus the update), and the rest: egui-wgpu's surface acquire, queue
        // submission and present (eframe leaves exactly these out of cpu_usage) and the event loop. This
        // update's own receive / glyph wait / panels are listed separately.
        let mut interval_parts = vec![
            ("Update/receive replies and assets", self.receive_ms),
            ("Update/glyph wait (included in receive)", self.glyph_wait_ms),
            ("Update/UI panels", panels_ms),
        ];
        if let (Some(previous), Some(cpu)) = (self.previous_update_ms, callback_cpu_ms) {
            interval_parts.extend([
                ("Previous callback/update", previous),
                ("Previous callback/egui and eframe CPU", (cpu - previous).max(0.0)),
                (
                    "Previous callback/acquire, submit, present and event loop",
                    (frame_interval * 1000.0 - cpu.max(previous)).max(0.0),
                ),
            ]);
        }
        phases.extend(interval_parts.into_iter().map(|(name, duration_ms)| PhaseSample {
            name: name.into(),
            duration_ms,
        }));
        if let Some(latency) = control_latency {
            counters.insert("controlToFrameMs".into(), latency);
        }
        let gpu_ms = self.draw_stats.as_ref().and_then(|stats| stats.new_gpu_ms);
        let Some(profiler) = &mut self.profiler else { return };
        profiler.record(ProfileFrame {
            timestamp_ms: self.started.elapsed().as_secs_f64() * 1000.0,
            frame_interval_ms: frame_interval * 1000.0,
            cpu_draw_ms: draw_ms,
            gpu_ms,
            scroll_active: scrolling.is_some() && !self.paused,
            scroll_session,
            counters,
            phases,
            story: self
                .options
                .story
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into(),
            ..Default::default()
        });
    }
}

impl Drop for NativeApp {
    fn drop(&mut self) {
        if let Some(runtime) = &self.runtime {
            runtime.stop();
        }
        if let Some((id, _, _)) = self.texture.take() {
            self.render_state.renderer.write().free_texture(&id);
        }
    }
}

/// What the storybook explains about its story (the problem card and its hint): a failure (true), read as the cause
/// the mount logged behind require()'s wrapper ([`crate::hints::failure_cause`]), or else where a yielding mount waits
/// (false)
fn story_problem(failure: Option<&str>, mount_output: &Value, waiting: impl FnOnce() -> Option<String>) -> Option<(bool, String)> {
    match failure {
        Some(failure) => Some((true, crate::hints::failure_cause(failure, mount_output).to_string())),
        None => waiting().map(|at| (false, at)),
    }
}

/// A story's name as the story list shows it: its file's name without `.story.luau` (or its extension)
fn story_name(story: &Path) -> String {
    let file = story.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    [".story.luau", ".story.lua", ".luau", ".lua"]
        .iter()
        .find_map(|suffix| file.strip_suffix(suffix))
        .map(str::to_string)
        .unwrap_or(file)
}

fn display_value(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
}

fn fitted_preview_size(actual: Vec2, available: Vec2) -> Vec2 {
    let zoom = (available.x.max(0.0) / actual.x).min(available.y.max(0.0) / actual.y);
    actual * zoom
}

fn restore_control_values(controls: &mut [Value], overrides: &Value) {
    for control in controls {
        let path = control["path"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(".");
        let Some(value) = overrides.get(&path) else {
            continue;
        };
        control["value"] = if control["kind"] == "choose" {
            value
                .as_u64()
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| {
                    control["options"]
                        .as_array()
                        .and_then(|options| options.get(index))
                })
                .unwrap_or(value)
                .clone()
        } else {
            value.clone()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitted_preview_stays_inside_narrow_and_short_panels() {
        let actual = Vec2::new(1944.0, 1494.0);
        for available in [
            Vec2::new(200.0, 500.0),
            Vec2::new(900.0, 120.0),
            Vec2::new(1.0, 1.0),
        ] {
            let fitted = fitted_preview_size(actual, available);
            assert!(fitted.x <= available.x && fitted.y <= available.y);
            assert!((fitted.x / fitted.y - actual.x / actual.y).abs() < 0.0001);
        }
    }

    #[test]
    fn retained_overrides_restore_nested_controls_without_changing_unset_defaults() {
        let mut controls = vec![
            json!({"path":["Group","Enabled"],"kind":"boolean","value":false}),
            json!({"path":["Amount"],"kind":"number","value":1}),
            json!({"path":["Title"],"kind":"string","value":"default"}),
            json!({"path":["Tint"],"kind":"color","value":[0,0,0]}),
            json!({"path":["Untouched"],"kind":"number","value":7}),
        ];
        restore_control_values(
            &mut controls,
            &json!({
                "Group.Enabled":true,"Amount":42,"Title":"retained","Tint":[1,0.5,0]
            }),
        );
        assert_eq!(controls[0]["value"], true);
        assert_eq!(controls[1]["value"], 42);
        assert_eq!(controls[2]["value"], "retained");
        assert_eq!(controls[3]["value"], json!([1, 0.5, 0]));
        assert_eq!(controls[4]["value"], 7);
    }

    /// A story whose require failed: the problem card shows the error the required module logged, not the wrapper
    /// require() raised, and its hint is worked out from that error (Packages here is a member nothing mounted)
    #[test]
    fn the_problem_card_shows_the_cause_a_failed_require_logged() {
        const WRAPPER: &str = "Requested module experienced an error while loading";
        let cause = r#"Packages is not a valid member of ReplicatedStorage "ReplicatedStorage""#;
        let output = json!([
            { "kind": "print", "message": "loading" },
            { "kind": "error", "message": cause },
            { "kind": "error", "message": WRAPPER }
        ]);
        let problem = story_problem(Some(WRAPPER), &output, || None).unwrap();
        assert_eq!(problem, (true, cause.to_string()));
        let hint = |message: &str| crate::hints::missing_child_hint(message, &crate::hints::Sources::default(), Some(Path::new("Button.story.luau")));
        assert!(hint(&problem.1).is_some() && hint(WRAPPER).is_none());
        // Another failure is shown as it is, and a wrapper with nothing logged before it stays
        assert_eq!(story_problem(Some("boom"), &output, || None).unwrap().1, "boom");
        assert_eq!(story_problem(Some(WRAPPER), &Value::Null, || None).unwrap().1, WRAPPER);
        assert_eq!(story_problem(None, &output, || Some("Button.story.luau:3".into())), Some((false, "Button.story.luau:3".into())));
    }

    /// The profiler is there only while something wants it: closed, nothing can feed or draw it, and opening it again
    /// starts afresh, paused as profiling is
    #[test]
    fn the_profiler_exists_only_while_it_records() {
        let mut profiler = None;
        assert!(!sync_profiler(&mut profiler, false, false) && profiler.is_none());
        assert!(sync_profiler(&mut profiler, true, true));
        assert!(profiler.as_ref().is_some_and(|profiler| profiler.is_paused() && profiler.is_empty()));
        assert!(!sync_profiler(&mut profiler, true, false), "an open profiler is kept as it is");
        assert!(profiler.as_ref().is_some_and(Profiler::is_paused));
        assert!(sync_profiler(&mut profiler, false, false) && profiler.is_none());
        assert!(sync_profiler(&mut profiler, true, false));
        assert!(profiler.as_ref().is_some_and(|profiler| !profiler.is_paused() && profiler.is_empty()));
    }

    #[test]
    fn retained_choose_index_displays_the_selected_option() {
        let mut controls = vec![json!({
            "path":["Mode"],"kind":"choose","options":["first","second"],"value":"first"
        })];
        restore_control_values(&mut controls, &json!({"Mode":2}));
        assert_eq!(controls[0]["value"], "second");
        restore_control_values(&mut controls, &json!({"Mode":"first"}));
        assert_eq!(controls[0]["value"], "first");
    }
}
