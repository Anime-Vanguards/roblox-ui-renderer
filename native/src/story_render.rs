//! `r-interface render`: a story (module, model, fixture) run once and written into an output directory:
//! scene.json, dependencies.json, the glyph atlas (glyphs.png + glyphs.json), the images it uses
//! (assets/), manifest.json and render.png, drawn by the native renderer. `r-interface render ...`
//! does one in a process of its own; the render service (serve.rs) keeps a [`StoryRenderer`] with its
//! GPU device, glyph and texture state warm and runs the story in a preloaded VM.
//! cli/r-interface.mjs builds summary.json from the scene and the result this returns.
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};

use crate::{
    assets::AssetStore,
    engine::{
        cli::{Args, SceneOutput},
        profiler,
    },
    presentation::ScrollPresentation,
    render::{DrawPreparer, gpu::GpuRenderer},
    resolve::Resolver,
    scene::SceneStore,
};

const ASSET_TIMEOUT: Duration = Duration::from_secs(300);

/// What [`StoryRenderer::write_outputs`] hands back: the result, the scene, its images and the run's (frames, seconds,
/// frames per second)
type Outputs = (Value, Value, Map<String, Value>, (u64, f64, f64));
/// A line [`problem_lines`] finds to print, with the crate::term function that prints it
type ProblemLine = (fn(&str), String);

/// What a render writes besides the scene.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderOptions {
    /// Draw render.png
    pub png: bool,
    /// No downloads: images and fonts from the caches only
    pub offline: bool,
    /// Draw a labelled placeholder for each image that could not be had (placeholder.rs); it is still
    /// reported missing
    pub placeholders: bool,
    /// Draw, but hand the frame back as straight-alpha RGBA (the render service's `pixels: "rgba"`)
    /// instead of encoding render.png
    pub pixels: bool,
    /// Skip writing output directory files (scene.json, dependencies.json, glyphs.png/json, assets/,
    /// manifest.json) when returning RGBA pixels directly without placeholders
    pub no_files: bool,
    /// With `pixels`: leave them on the GPU instead (Pixels::texture), for a caller drawing on the same device
    pub texture: bool,
}

/// A frame as straight-alpha RGBA8 rows (render.png's pixels); or left on the GPU (RenderOptions::texture): the
/// premultiplied RGBA8 its target held, in a texture of its own, `rgba` empty
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub texture: Option<wgpu::Texture>,
}

pub struct StoryRenderer {
    repo: PathBuf,
    resolver: Resolver,
    /// Created on the first scene with text (FreeType, the faces and a bitmap cache)
    glyphs: Option<crate::glyphs::Rasterizer>,
    draw: Option<Draw>,
    /// The GPU device being started on a thread of its own ([`Self::start_gpu`]), which the first draw waits for
    gpu_start: Option<thread::JoinHandle<Result<GpuRenderer>>>,
    /// The render being written draws placeholders for missing images (RenderOptions::placeholders)
    placeholders: bool,
    /// The manifest [`Self::write_outputs`] wrote last, for the directory it wrote it into: the draw of that
    /// directory takes it from here instead of reading manifest.json and glyphs.png back
    written: Option<(PathBuf, crate::assets::SavedManifest)>,
    /// The bytes of decoded images its asset store keeps between renders, when it keeps its own
    /// ([`Self::keep_decoded_images`])
    decoded_budget: Option<usize>,
    /// The bytes its draws' image cache holds at most ([`Self::limit_image_cache`])
    image_limit: Option<usize>,
}

struct Draw {
    gpu: GpuRenderer,
    preparer: DrawPreparer,
    assets: AssetStore,
}

impl StoryRenderer {
    pub fn new(repo: impl Into<PathBuf>) -> Self {
        let repo = repo.into();
        Self {
            resolver: Resolver::new(repo.clone(), false),
            glyphs: None,
            draw: None,
            gpu_start: None,
            placeholders: false,
            written: None,
            decoded_budget: None,
            image_limit: None,
            repo,
        }
    }

    /// Holds its draws' image cache (rasterized layers, mip chains, samples) to `bytes` in all
    /// ([`crate::render::images::ImageCache::limit_to`]): a renderer whose scenes change every render (the play run's
    /// world GUIs). Before its first draw.
    pub fn limit_image_cache(&mut self, bytes: usize) {
        self.image_limit = Some(bytes);
    }

    /// A new preparer for its draws, its image cache limited ([`Self::limit_image_cache`])
    fn new_preparer(&self) -> DrawPreparer {
        let mut preparer = DrawPreparer::new();
        if let Some(limit) = self.image_limit {
            preparer.image_cache.limit_to(limit);
        }
        preparer
    }

    /// Has its asset store keep up to `budget` bytes of decoded images between renders, for it alone
    /// ([`AssetStore::keeping_decoded`]): a renderer whose renders show the same images again in a process that keeps
    /// none for every store (the play run's world GUIs). Before its first draw.
    pub fn keep_decoded_images(&mut self, budget: usize) {
        self.decoded_budget = Some(budget);
    }

    /// A new asset store for its draws (offline: what it draws was resolved as it was written)
    fn new_assets(&self) -> AssetStore {
        match self.decoded_budget {
            Some(budget) => AssetStore::keeping_decoded(self.repo.clone(), true, budget),
            None => AssetStore::new(self.repo.clone(), true),
        }
    }

    /// What this renderer keeps between renders, in bytes (the render service's /memory)
    pub fn memory(&self) -> Value {
        let mut report = Map::new();
        if let Some(draw) = &self.draw {
            report.insert("assetsResident".into(), json!(draw.assets.resident_bytes()));
            if let Some((bytes, entries)) = draw.assets.decoded_memory() {
                report.insert("assetsDecoded".into(), json!({"bytes": bytes, "entries": entries}));
            }
            report.insert("prepare".into(), draw.preparer.memory());
            report.insert("gpu".into(), draw.gpu.memory());
        }
        report.insert("glyphRasterizer".into(), json!(self.glyphs.is_some()));
        Value::Object(report)
    }

    /// Gives back the frame-sized buffers a draw keeps for the next one (the readback buffer) and
    /// lets the GPU free what finished work left (upload staging): the render service, between bursts
    pub fn trim(&self) {
        if let Some(draw) = &self.draw {
            draw.gpu.release_readback();
            let _ = draw.gpu.device().poll(wgpu::PollType::Poll);
        }
    }

    /// Frees what renders keep for the renders after them, once none came for a while: the draw caches
    /// (layers, mips, records, uploaded textures), the decoded images and the asset store's residents.
    /// The GPU device, its pipelines, the glyph rasterizer's faces and the resolver stay, so the next
    /// render only decodes and uploads again what it draws.
    pub fn release(&mut self) {
        if self.draw.is_some() {
            let assets = self.new_assets();
            let preparer = self.new_preparer();
            let draw = self.draw.as_mut().expect("checked above");
            draw.preparer = preparer;
            draw.gpu.release_scene_textures();
            draw.assets = assets;
            let _ = draw.gpu.device().poll(wgpu::PollType::wait_indefinitely());
        }
        crate::assets::clear_decoded_images();
    }

    /// Starts the GPU device ahead of the first PNG (`start`: [`headless_gpu`]; the service does it at startup) on a
    /// thread of its own, and returns at once: renders that draw no PNG go on while it starts, which takes tens of
    /// seconds on a machine without a GPU, and the first draw waits for this device instead of starting another.
    /// `failed` hears of a start that failed; the first draw then reports its error, and the next one starts again.
    pub fn start_gpu(
        &mut self,
        start: impl FnOnce() -> Result<GpuRenderer> + Send + 'static,
        failed: impl FnOnce(&anyhow::Error) + Send + 'static,
    ) {
        if self.draw.is_some() || self.gpu_start.is_some() {
            return;
        }
        self.gpu_start = Some(thread::spawn(move || {
            let gpu = start();
            if let Err(error) = &gpu {
                failed(error);
            }
            gpu
        }));
    }

    /// A sequence (sequence.rs) written into `out`: `start` starts its engine half for `args` (a standby
    /// VM's or a fresh one, on a thread of its own) and returns its frames; when the first frame's mount
    /// reports cloud fonts that are not cached yet, they are fetched, `fonts_changed` is called and the
    /// sequence starts again in a fresh engine (as a render runs again: text is laid out with the real
    /// faces). Returns the result cli/r-interface.mjs makes summary.json from.
    pub fn sequence(
        &mut self,
        args: &Args,
        out: &Path,
        options: &crate::sequence::SequenceOutput,
        start: &mut dyn FnMut(&Args) -> Result<std::sync::mpsc::Receiver<crate::engine::cli::SequenceMessage>, String>,
        mut fonts_changed: impl FnMut(),
    ) -> Result<Value> {
        use crate::engine::cli::SequenceMessage;
        let started = Instant::now();
        std::fs::create_dir_all(out).with_context(|| format!("Creating {}", out.display()))?;
        self.resolver.set_offline(options.offline);
        // A process of its own starts its GPU device while the story mounts (the service's is warm, or starting)
        self.start_gpu(headless_gpu, |_| {});
        let first = |frames: &std::sync::mpsc::Receiver<SequenceMessage>| match frames.recv() {
            Ok(SequenceMessage::Frame(frame)) => Ok(frame),
            Ok(SequenceMessage::End(Err(error))) => Err(anyhow!("runtime failed: {error}")),
            Ok(SequenceMessage::End(Ok(_))) | Err(_) => Err(anyhow!("runtime failed: the sequence ended before its first frame")),
        };
        let mut frames = start(args).map_err(|error| anyhow!("runtime failed: {error}"))?;
        let mut frame = first(&frames)?;
        for _ in 0..3 {
            let diagnostics = &frame.reply["diagnostics"];
            if options.offline || diagnostics["missingFontAssets"].as_array().is_none_or(|fonts| fonts.is_empty()) {
                break;
            }
            if !self.resolver.fetch_fonts(diagnostics).unwrap_or(false) {
                break;
            }
            fonts_changed();
            // (the engine stops at its next frame once nobody takes them)
            drop(frames);
            frames = start(args).map_err(|error| anyhow!("runtime failed: {error}"))?;
            frame = first(&frames)?;
        }
        self.draw()?;
        let Self { draw, resolver, .. } = self;
        let draw = draw.as_mut().expect("the GPU device was started above");
        let run_mode = args.mode.as_deref().unwrap_or("edit");
        crate::sequence::draw_frames(&mut draw.gpu, &mut draw.preparer, &mut draw.assets, resolver, frame, &frames, out, options, run_mode, started)
    }

    fn draw(&mut self) -> Result<&mut Draw> {
        if self.draw.is_none() {
            let gpu = match self.gpu_start.take() {
                Some(start) => start.join().map_err(|_| anyhow!("GPU start panicked"))??,
                None => headless_gpu()?,
            };
            self.draw = Some(Draw { gpu, preparer: self.new_preparer(), assets: self.new_assets() });
        }
        Ok(self.draw.as_mut().unwrap())
    }

    /// Runs `args` (the first run through `first`, e.g. a preloaded VM; runs again after cloud fonts
    /// arrived in a VM of its own) and writes the output directory `out`. `fonts_changed` is called
    /// when new fonts were downloaded (preloaded VMs are then stale). Returns the result the CLI's
    /// summary is made from: `{phases: {runtime, glyphs, images, png}, renderErrors, status, nodes}`.
    pub fn render(
        &mut self,
        args: &Args,
        out: &Path,
        options: RenderOptions,
        first: impl FnOnce(&Args) -> Result<SceneOutput, String>,
        fonts_changed: impl FnMut(),
    ) -> Result<(Value, Option<Pixels>)> {
        self.placeholders = options.placeholders;
        let write_files = !(options.pixels && options.no_files && !options.placeholders);
        let (mut result, scene, images, _) = self.write_outputs(args, out, options.offline, true, write_files, first, fonts_changed)?;
        let mut pixels = None;
        if options.pixels {
            result["summary"] = pixels_summary(&scene, &images);
            pixels = self.png_into(&mut result, &scene, out, false, options.texture);
        } else if options.png {
            self.png_into(&mut result, &scene, out, true, false);
        }
        // (a render that drew nothing keeps no atlas for a draw that will not come)
        self.written = None;
        Ok((result, pixels))
    }

    /// Everything but render.png: the run, scene.json, dependencies.json, the glyph atlas, the
    /// images and manifest.json. Returns the result and the scene. `runs`: false for a saved scene
    /// (`first` returns it; nothing runs again and there is no dependencies.json). `write_files`:
    /// false skips all output-directory writes and hands the in-memory atlas and resolved source
    /// image paths straight to `draw_png` (`pixels: "rgba"`, `files: false`).
    #[allow(clippy::too_many_arguments)]
    fn write_outputs(
        &mut self,
        args: &Args,
        out: &Path,
        offline: bool,
        runs: bool,
        write_files: bool,
        first: impl FnOnce(&Args) -> Result<SceneOutput, String>,
        mut fonts_changed: impl FnMut(),
    ) -> Result<Outputs> {
        if write_files {
            std::fs::create_dir_all(out).with_context(|| format!("Creating {}", out.display()))?;
        }
        self.written = None;
        self.resolver.set_offline(offline);
        let mut args = args.clone();
        args.offline |= offline;
        if write_files {
            args.dump_scene = Some(out.join("scene.json").to_string_lossy().into_owned());
            if runs {
                args.dependencies = Some(out.join("dependencies.json").to_string_lossy().into_owned());
                let _ = std::fs::remove_file(out.join("scene.json"));
            }
        } else {
            args.dump_scene = None;
            args.dependencies = None;
        }
        let mut phases = Map::new();
        let mut clock = Instant::now();
        let mut phase = |name: &str, phases: &mut Map<String, Value>| {
            phases.insert(name.into(), seconds(clock));
            clock = Instant::now();
        };

        let mut output = first(&args).map_err(|error| anyhow!("runtime failed: {error}"))?;
        // Cloud fonts the UI uses that are not cached yet: fetched, then the run repeats with them
        // (a family's JSON first, then its faces), as the text is laid out with the real faces
        for _ in 0..3 {
            if offline || !runs {
                break;
            }
            let diagnostics = &output.scene["diagnostics"];
            if diagnostics["missingFontAssets"].as_array().is_none_or(|fonts| fonts.is_empty()) {
                break;
            }
            if !self.resolver.fetch_fonts(diagnostics).unwrap_or(false) {
                break;
            }
            fonts_changed();
            output = crate::engine::cli::run_once(&args).map_err(|error| anyhow!("runtime failed: {error}"))?;
        }
        if write_files {
            output.save(&args).map_err(|error| anyhow!(error))?;
        }
        phase("runtime", &mut phases);

        // Glyph atlas: every glyph variant the scene draws (glyphs.rs)
        if self.glyphs.is_none() {
            self.glyphs = Some(crate::glyphs::Rasterizer::new()?);
        }
        let entries = crate::glyphs::atlas_entries(&output.scene);
        let page = if entries.is_empty() { None } else { Some(self.glyphs.as_mut().unwrap().build_atlas(&entries)?) };
        phase("glyphs", &mut phases);
        let (atlas_value, images) = if write_files {
            // (glyphs.png and glyphs.json are written while the images are resolved)
            let (atlas, images) = thread::scope(|scope| -> Result<(Value, Map<String, Value>)> {
                let writing = page.as_ref().map(|page| scope.spawn(|| crate::glyphs::write_atlas(page, &out.join("glyphs.png"), &out.join("glyphs.json"))));
                let images = self.link_images(&output.scene, out);
                let atlas = match writing {
                    Some(writing) => writing.join().map_err(|_| anyhow!("writing the glyph atlas panicked"))??,
                    None => Value::Null,
                };
                Ok((atlas, images?))
            })?;
            let mut images = images;
            self.sky_failure(&output.scene, &mut images);
            let manifest = json!({"images": images, "atlas": atlas, "reference": null});
            std::fs::write(out.join("manifest.json"), pretty(&manifest))?;
            let Value::Object(mut manifest) = manifest else { unreachable!() };
            let images = match manifest.remove("images") {
                Some(Value::Object(images)) => images,
                _ => Map::new(),
            };
            (manifest.remove("atlas"), images)
        } else {
            let mut images = self.resolve_images(&output.scene);
            self.sky_failure(&output.scene, &mut images);
            let atlas = page.as_ref().map(crate::glyphs::Atlas::manifest);
            (atlas, images)
        };
        phase("images", &mut phases);
        let result = json!({"status": output.status, "nodes": output.nodes, "phases": phases, "renderErrors": []});
        let atlas = page.and_then(|page| Some((atlas_value?, page)));
        self.written = Some((out.to_path_buf(), crate::assets::SavedManifest { images: images.clone(), atlas }));
        Ok((result, output.scene, images, (output.frames, output.seconds, output.fps)))
    }

    /// A Sky backdrop (`--background sky`, crate::backdrop) drawn for the frame before it is drawn; one that
    /// could not be is reported with the images, as missingImages' `r-interface-sky://<digest>: <why>`
    fn sky_failure(&self, scene: &Value, images: &mut Map<String, Value>) {
        let Some(sky) = scene.get("sky").filter(|sky| sky.is_object()) else { return };
        let (width, height) = crate::scene::Viewport::of(scene.get("viewport")).device_size();
        if let crate::backdrop::Sky::Failed(error) = crate::backdrop::wait(sky, width, height, &self.repo, crate::render::BACKDROP_WAIT) {
            images.insert(crate::backdrop::uri(sky), json!({"error": error}));
        }
    }

    /// Resolves the scene's images without writing or linking files into `out`, returning absolute
    /// file paths for `AssetStore::load_saved_manifest` when `files: false`.
    fn resolve_images(&mut self, scene: &Value) -> Map<String, Value> {
        let uris: Vec<String> = scene["images"].as_array().into_iter().flatten().filter_map(|uri| uri.as_str().map(str::to_string)).collect();
        let mut images = Map::new();
        if !uris.is_empty() {
            for (uri, resolution) in self.resolver.resolve_scene(scene, &uris) {
                let entry = match resolution {
                    Ok(file) => {
                        let absolute = std::path::absolute(&file).unwrap_or(file);
                        json!({"src": absolute.to_string_lossy()})
                    }
                    Err(error) => json!({"error": error}),
                };
                images.insert(uri, entry);
            }
        }
        images
    }

    /// The scene's images resolved and linked into `out`/assets (link_or_copy; a stale entry, e.g. a refetched asset
    /// under the same name, is replaced): manifest.json's `images`. render.png is drawn from those saved files
    /// themselves (assets.rs decode_texture reads the file the manifest names, and reuses pixels only by content)
    fn link_images(&mut self, scene: &Value, out: &Path) -> Result<Map<String, Value>> {
        let uris: Vec<String> = scene["images"].as_array().into_iter().flatten().filter_map(|uri| uri.as_str().map(str::to_string)).collect();
        let mut images = Map::new();
        if !uris.is_empty() {
            let assets = out.join("assets");
            std::fs::create_dir_all(&assets)?;
            for (uri, resolution) in self.resolver.resolve_scene(scene, &uris) {
                let entry = match resolution {
                    Ok(file) => {
                        let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                        let target = assets.join(&name);
                        if copy_stale(&file, &target) {
                            link_or_copy(&file, &target)?;
                        }
                        json!({"src": format!("assets/{name}")})
                    }
                    // --placeholders: drawn with a labelled stand-in, and still reported missing (its error)
                    Err(error) => match self.placeholders.then(|| crate::placeholder::write(&assets, &uri)) {
                        Some(Ok(name)) => json!({"src": format!("assets/{name}"), "error": error, "placeholder": true}),
                        _ => json!({"error": error}),
                    },
                };
                images.insert(uri, entry);
            }
        }
        Ok(images)
    }

    /// render.png of a written directory (`encode`), else its pixels (on the GPU: `texture`); its time and any error in
    /// `result`
    fn png_into(&mut self, result: &mut Value, scene: &Value, out: &Path, encode: bool, texture: bool) -> Option<Pixels> {
        let clock = Instant::now();
        let pixels = match self.draw_png(scene, out, encode, texture) {
            Ok((steps, pixels)) => {
                result["pngSteps"] = steps;
                pixels
            }
            Err(error) => {
                // No picture: the render failed (crate::summary::drawing_failure), and a render.png an earlier
                // render left there is not taken for this one's
                if encode {
                    let _ = std::fs::remove_file(out.join("render.png"));
                }
                result["renderErrors"].as_array_mut().unwrap().push(json!(format!("{error:#}")));
                result["status"] = json!("error");
                if let Some(summary) = result.get_mut("summary").filter(|summary| summary.is_object()) {
                    summary["status"] = json!("error");
                }
                None
            }
        };
        result["phases"]["png"] = seconds(clock);
        pixels
    }

    /// Draws the written directory's scene with its manifest (as `r-interface --headless --scene`)
    /// into render.png (`encode`), else returns the pixels render.png would hold: left on the GPU with `texture`, a copy
    /// of the frame target queued after the draw (no wait for it).
    fn draw_png(&mut self, scene_value: &Value, out: &Path, encode: bool, texture: bool) -> Result<(Value, Option<Pixels>)> {
        let mut steps = Map::new();
        let mut clock = Instant::now();
        let mut step = |name: &str| {
            steps.insert(name.into(), json!((clock.elapsed().as_secs_f64() * 10000.0).round() / 10.0));
            clock = Instant::now();
        };
        // (what write_outputs wrote into this directory, when it was the last thing written)
        let written = self.written.take().filter(|(directory, _)| directory == out).map(|(_, saved)| saved);
        let draw = self.draw()?;
        step("device");
        let mut scene = SceneStore::default();
        scene.apply(scene_value).map_err(|error| anyhow!(error))?;
        // The draw caches carry over from render to render: they are keyed by what shapes the pixels
        // (node records by the live node, layers by content, textures by their decoded allocation, glyph
        // pages by the asset revision), as between the frames of a story in the desktop app
        step("scene");
        match written {
            Some(saved) => draw.assets.load_saved_manifest(&scene, out.join("scene.json"), saved),
            None => draw.assets.load_manifest(&scene, out.join("scene.json")),
        };
        wait_assets(&mut draw.assets)?;
        draw.assets.request_missing(&scene);
        wait_assets(&mut draw.assets)?;
        step("assets");
        let mut presentation = ScrollPresentation::default();
        presentation.update(&scene, None);
        presentation.advance(&scene, 0.0);
        let presented = presentation.project(&scene);
        let packet = draw.preparer.prepare(&presented, &draw.assets)?;
        step("prepare");
        let stats = serde_json::to_value(draw.preparer.last_stats()).unwrap_or_default();
        let frame = draw.gpu.render(&packet)?;
        if texture && !encode {
            let texture = draw.gpu.copy_frame_target()?;
            step("copy");
            steps.insert("draw".into(), stats);
            return Ok((Value::Object(steps), Some(Pixels { width: frame.width, height: frame.height, rgba: Vec::new(), texture: Some(texture) })));
        }
        draw.gpu.wait_idle()?;
        step("gpu");
        let rgba = draw.gpu.readback_png_rgba()?;
        step("readback");
        steps.insert("draw".into(), stats);
        if !encode {
            return Ok((Value::Object(steps), Some(Pixels { width: frame.width, height: frame.height, rgba, texture: None })));
        }
        write_png(&out.join("render.png"), &rgba, frame.width, frame.height)?;
        steps.insert("encode".into(), json!((clock.elapsed().as_secs_f64() * 10000.0).round() / 10.0));
        Ok((Value::Object(steps), None))
    }
}

/// A headless GPU device with the renderer's pipelines (what [`StoryRenderer::start_gpu`] starts)
pub fn headless_gpu() -> Result<GpuRenderer> {
    pollster::block_on(GpuRenderer::headless())
}

/// What cli/r-interface.mjs's summary reports of a render, for a client that takes its pixels and reads no
/// file: the scene's status, whether it has a background, the images that failed (manifest.json's
/// `images` entries with an error, as `uri: error`), the missing fonts (cloud fonts not downloaded, then the families
/// with no face to draw with: crate::summary::missing_fonts) and the script errors
fn pixels_summary(scene: &Value, images: &Map<String, Value>) -> Value {
    let missing_images: Vec<String> = images
        .iter()
        .filter_map(|(uri, entry)| {
            let error = entry.get("error")?;
            // JavaScript's truthiness, as cli/r-interface.mjs filters the entries
            let truthy = match error {
                Value::Null => false,
                Value::Bool(flag) => *flag,
                Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
                Value::String(text) => !text.is_empty(),
                _ => true,
            };
            truthy.then(|| format!("{uri}: {}", error.as_str().map(str::to_string).unwrap_or_else(|| error.to_string())))
        })
        .collect();
    let diagnostics = &scene["diagnostics"];
    let script_errors = diagnostics["output"].as_array().into_iter().flatten().filter(|entry| entry["kind"] == "error").count();
    let mut missing_fonts = diagnostics["missingFontAssets"].as_array().cloned().unwrap_or_default();
    for family in diagnostics["unavailableFonts"].as_array().into_iter().flatten() {
        if !missing_fonts.contains(family) {
            missing_fonts.push(family.clone());
        }
    }
    let mut summary = json!({
        "status": scene["status"],
        "transparent": scene.get("background").is_some_and(Value::is_null),
        "glyphScale": scene["viewport"]["glyphScale"],
        "roblox": scene["layers"].as_array().is_some_and(|layers| layers.iter().any(|layer| layer["roblox"] == true)),
        "missingImages": missing_images,
        "missingFonts": missing_fonts,
        "scriptErrors": script_errors,
    });
    // The layers drawn as a world GUI's content (engine/world.rs), when there are any: a caller that sent some learns
    // this r-interface draws them so
    let world = scene["layers"].as_array().map_or(0, |layers| layers.iter().filter(|layer| layer["world"].is_string()).count());
    if world > 0 {
        summary["worldGuis"] = json!(world);
        // (and how far past its canvas each marked one draws, by its DisplayOrder)
        let reaches: Vec<Value> = scene["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|layer| layer["reach"].is_array())
            .map(|layer| json!({ "displayOrder": layer["displayOrder"], "reach": layer["reach"] }))
            .collect();
        if !reaches.is_empty() {
            summary["worldReach"] = Value::Array(reaches);
        }
    }
    summary
}

fn wait_assets(assets: &mut AssetStore) -> Result<()> {
    let deadline = Instant::now() + ASSET_TIMEOUT;
    assets.poll();
    loop {
        if assets.pending_count() == 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("Timed out preparing native assets");
        }
        // (returns as soon as a job reports)
        assets.poll_within(Duration::from_millis(50));
    }
}

/// The PNG row filter of `write_png`: R_INTERFACE_PNG_FILTER names another (none, sub, up, avg, paeth, adaptive) for the
/// encode measurements
fn png_filter() -> image::codecs::png::FilterType {
    use image::codecs::png::FilterType;
    static FILTER: std::sync::OnceLock<FilterType> = std::sync::OnceLock::new();
    *FILTER.get_or_init(|| match std::env::var("R_INTERFACE_PNG_FILTER").as_deref() {
        Ok("none") => FilterType::NoFilter,
        Ok("sub") => FilterType::Sub,
        Ok("up") => FilterType::Up,
        Ok("avg") => FilterType::Avg,
        Ok("paeth") => FilterType::Paeth,
        _ => FilterType::Adaptive,
    })
}

/// An RGBA PNG, fast compression (the pixels are what matter; `render.png` was never byte-stable)
pub fn write_png(path: &Path, rgba: &[u8], width: u32, height: u32) -> Result<()> {
    use image::ImageEncoder;
    let file = std::io::BufWriter::new(std::fs::File::create(path).with_context(|| format!("Writing {}", path.display()))?);
    image::codecs::png::PngEncoder::new_with_quality(file, image::codecs::png::CompressionType::Fast, png_filter())
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .with_context(|| format!("Writing {}", path.display()))
}

/// A saved scene as a run's output
fn saved_scene(file: &Path) -> Result<SceneOutput, String> {
    let text = std::fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let scene: Value = serde_json::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(SceneOutput {
        status: scene["status"].as_str().unwrap_or("ok").to_string(),
        nodes: scene["nodes"].as_array().map_or(0, Vec::len),
        lines: scene["diagnostics"]["output"].as_array().map_or(0, Vec::len),
        dependencies: Vec::new(),
        scene,
        text,
        frames: 0,
        seconds: 0.0,
        fps: 0.0,
    })
}

fn seconds(since: Instant) -> Value {
    json!((since.elapsed().as_secs_f64() * 1000.0).round() / 1000.0)
}

/// cli/r-interface.mjs assetCopyStale: missing, a different size, or older than the cache file
fn copy_stale(source: &Path, target: &Path) -> bool {
    let (Ok(from), Ok(to)) = (std::fs::metadata(source), std::fs::metadata(target)) else {
        return true;
    };
    from.len() != to.len() || matches!((from.modified(), to.modified()), (Ok(a), Ok(b)) if a > b)
}

/// `target` as a hard link to `source` (no bytes written: an output directory costs nothing per image),
/// a copy where links fail (another volume, a file system without them). An existing `target` is
/// removed first: writing into it could write through a link into the cache file. Cache files are
/// replaced by rename, never rewritten in place (cli/assets.mjs writeAtomic), so a link keeps the
/// content it was made with.
pub fn link_or_copy(source: &Path, target: &Path) -> Result<()> {
    match std::fs::remove_file(target) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(error).with_context(|| format!("Removing {}", target.display()));
        }
        _ => {}
    }
    if std::fs::hard_link(source, target).is_err() {
        std::fs::copy(source, target).with_context(|| format!("Copying {}", source.display()))?;
    }
    Ok(())
}

/// The emulator's profiling suite on a render or a sequence (its docs/cli.md "Profiles and caches"): `--profile <kinds>
/// [--profile-out <dir>] [--profile-top <n>] [--profile-phase <a,b|all>] [--profile-alloc-step <bytes>]`, taken out of
/// `argv` (the rest is returned: the engine's arguments), or `R_ENGINE_PROFILE=<kinds>`. The profile directory defaults to
/// `<out>/profile`; `--profile boundary` alone is the boundary profiler, its report in that directory.
fn profile_options(argv: &[String], out: &Path) -> Result<(Option<profiler::Config>, Vec<String>), String> {
    crate::paths::validate_arguments(argv)?;
    let (mut profile, mut rest) = (Vec::new(), Vec::new());
    let mut index = 0;
    while index < argv.len() {
        let count = match argv[index].as_str() {
            "--profile" => profiler::profile_arguments(argv, index),
            "--profile-out" | "--profile-top" | "--profile-phase" | "--profile-alloc-step" => 2,
            _ => {
                rest.push(argv[index].clone());
                index += 1;
                continue;
            }
        };
        profile.extend(argv[index..(index + count).min(argv.len())].iter().cloned());
        index += count;
    }
    let default = || out.join("profile");
    let config = match profiler::profile_value(&profile).as_deref() {
        Some("boundary") => {
            let dir = profile.iter().position(|arg| arg == "--profile-out").and_then(|at| profile.get(at + 1)).map(PathBuf::from).unwrap_or_else(default);
            Some(profiler::Config::new(profiler::Kinds::BOUNDARY, dir))
        }
        None if profile.iter().any(|arg| arg == "--profile") => {
            let kinds: Vec<&str> = profiler::Kinds::NAMES.iter().map(|(name, _, _)| *name).collect();
            return Err(format!("--profile takes the kinds to profile: {}, all", kinds.join(", ")));
        }
        _ => profiler::Config::from_args(&profile, default)?,
    };
    Ok((config.map(|mut config| {
        config.out = std::path::absolute(&config.out).unwrap_or(config.out);
        config
    }), rest))
}

/// Starts a profile on this thread, the layer's own caches listed with the engine's when it counts caches
pub(crate) fn begin_profile(config: profiler::Config) -> profiler::Session {
    if config.kinds.has(profiler::Kinds::CACHES) {
        crate::engine::cache_counts::register();
    }
    profiler::Session::begin(config)
}

/// Replaces a render's active profile session before a cloud-font retry: the prior session must drop
/// before the new one begins so its Drop cannot clear the replacement's thread-local profiler state.
fn restart_profile(session: &mut Option<profiler::Session>, config: Option<&profiler::Config>) {
    if let Some(config) = config {
        *session = None;
        *session = Some(begin_profile(config.clone()));
    }
}

/// The story, module, model or fixture a run of `args` shows (a profile's run names it)
pub(crate) fn source_file(args: &Args) -> Option<String> {
    args.story.clone().or_else(|| args.module.clone()).or_else(|| args.model.clone()).or_else(|| args.fixture.clone())
}

/// JSON.stringify(value, null, 1)
fn pretty(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::with_indent(b" "));
    serde::Serialize::serialize(value, &mut serializer).expect("JSON");
    out
}

/// `r-interface sequence --dir <out> [--from s] [--to s | --frames n | --duration s] [--fps n]
/// [--crop node|x,y,w,h] [--pad px] [--no-png] [--scenes] [--no-video] [--cost] [--cursor] [--offline]
/// [--profile <kinds> [--profile-out <dir>]] <engine arguments>`: one sequence (sequence.rs) in this process, the
/// engine half in a fresh VM (profiled on its thread: [`crate::sequence::start_fresh_profiled`]). Prints the result as
/// one JSON line on stdout; returns the exit code.
pub fn sequence_cli(argv: &[String]) -> i32 {
    let argv = match crate::engine::cli::with_rojo_project(argv) {
        Ok(argv) => argv,
        Err(error) => {
            eprintln!("r-interface sequence: {error}");
            return 2;
        }
    };
    let mut out = None;
    let mut options = serde_json::Map::new();
    let mut offline = false;
    let mut engine_args = Vec::new();
    let mut index = 0;
    while index < argv.len() {
        let key = argv[index].as_str();
        let value = argv.get(index + 1).cloned();
        match key {
            "--dir" => out = value,
            "--from" | "--to" | "--frames" | "--duration" | "--fps" | "--crop" | "--pad" => {
                options.insert(key[2..].to_string(), value.map(Value::String).unwrap_or(Value::Null));
            }
            "--no-png" | "--no-video" | "--scenes" | "--cost" | "--cursor" | "--offline" => {
                match key {
                    "--no-png" => options.insert("png".into(), Value::Bool(false)),
                    "--no-video" => options.insert("video".into(), Value::Bool(false)),
                    "--scenes" => options.insert("scenes".into(), Value::Bool(true)),
                    "--cost" => options.insert("cost".into(), Value::Bool(true)),
                    "--cursor" => options.insert("cursor".into(), Value::Bool(true)),
                    _ => {
                        offline = true;
                        None
                    }
                };
                index += 1;
                continue;
            }
            other => {
                engine_args.push(other.to_string());
                index += 1;
                continue;
            }
        }
        index += 2;
    }
    let Some(out) = out else {
        eprintln!("r-interface sequence: --dir <output directory> is required");
        return 2;
    };
    let out = std::path::absolute(&out).unwrap_or_else(|_| PathBuf::from(&out));
    let parsed = profile_options(&engine_args, &out).and_then(|(profile, engine_args)| {
        let args = crate::engine::cli::parse_command(&engine_args)?;
        crate::sequence::parse_options(&Value::Object(options), offline).map(|(spec, output)| (profile, args, spec, output))
    });
    let (profile, args, spec, output) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("r-interface sequence: {error}");
            return 2;
        }
    };
    let repo = args.repo.as_ref().map(PathBuf::from).unwrap_or_else(crate::engine::default_repo);
    let mut renderer = StoryRenderer::new(repo);
    let started = Instant::now();
    if let Some(config) = &profile {
        // (a profile of an earlier sequence there is not this one's)
        let _ = std::fs::remove_file(config.out.join("summary.txt"));
    }
    // (with a profile, the engine half profiles its own thread and writes the profile before its last message: it is
    // there once the sequence is)
    let result = renderer.sequence(&args, &out, &output, &mut |args| crate::sequence::start_fresh_profiled(args, &spec, profile.clone()), || {});
    let result = result.map(|mut result| {
        if let Some(config) = profile.as_ref().filter(|config| config.out.join("summary.txt").is_file()) {
            result["profile"] = json!(config.out);
        }
        result
    });
    let code = match result {
        Ok(result) => {
            crate::term::note(&format!("sequence {}; {} frames; {:.3}s -> {}", crate::term::status(result["status"].as_str().unwrap_or("?")), result["frames"], started.elapsed().as_secs_f64(), out.display()));
            if let Some(note) = result.get("costNote").and_then(Value::as_str) {
                crate::term::note(&format!("sequence --cost: {note}"));
            }
            print_result(&result);
            0
        }
        Err(error) => {
            eprintln!("r-interface sequence: {error:#}");
            1
        }
    };
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code)
}

/// The result's JSON line on stdout for a program reading it (a pipe or a file); a terminal gets the summary on stderr
fn print_result(result: &Value) {
    use std::io::IsTerminal;
    if !std::io::stdout().is_terminal() {
        println!("{result}");
    }
}

/// What to print for a scene whose story failed or still waits: the failure (an error), or where the mount waits (a
/// warning), and the hint (crate::hints) unless one of the `printed` lines already said it
fn problem_lines(scene: &Value, printed: &[String], story: Option<&Path>) -> Vec<ProblemLine> {
    let mut lines: Vec<ProblemLine> = Vec::new();
    let output = scene.pointer("/diagnostics/output").and_then(Value::as_array).cloned().unwrap_or_default();
    let script_errors: Vec<&str> = output.iter().filter(|entry| entry["kind"] == "error").filter_map(|entry| entry["message"].as_str()).collect();
    if let Some(failure) = scene["failure"].as_str() {
        // (the cause a failed require logged, not the wrapper it raised)
        lines.push((crate::term::error, crate::hints::failure_cause(failure, &scene["diagnostics"]["output"]).to_string()));
    } else if let Some(first) = scene["status"].as_str().filter(|status| *status == "ok").and(script_errors.first()) {
        // A mount that went well with script errors after it (React catches a tree's render errors): the first one
        // (React's message: the scheduler's positions, then the error after its "Error caught by React" line)
        let caught = first.split("------ Error caught by React ------").nth(1).and_then(|rest| rest.lines().map(str::trim).find(|line| !line.is_empty()));
        let line = caught.unwrap_or_else(|| first.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or(first));
        let more = if script_errors.len() > 1 { format!(" (and {} more script errors in scene.json)", script_errors.len() - 1) } else { String::new() };
        lines.push((crate::term::warning, format!("the story mounted, then a script error: {line}{more}")));
    } else if scene["status"] == "yielded" {
        // (engine/story.rs settle: the warning for a mount that still yields, with its traceback)
        let waiting = scene.pointer("/diagnostics/output").and_then(Value::as_array).into_iter().flatten().find(|entry| {
            entry["kind"] == "warn" && entry["message"].as_str().is_some_and(|message| message.starts_with("story mount is still yielding"))
        });
        let at = waiting
            .and_then(|entry| entry["trace"].as_str())
            .and_then(|trace| trace.lines().map(str::trim).find(|frame| !frame.is_empty() && !frame.starts_with("r-interface.")))
            .map_or_else(|| "the story's require".to_string(), |frame| crate::hints::story_frame(frame, story));
        lines.push((crate::term::warning, format!("the story's mount is still waiting, at {at}")));
    }
    if let Some(hint) = scene.pointer("/diagnostics/hint").and_then(Value::as_str)
        && !printed.iter().any(|line| line.strip_prefix("r-interface: ") == Some(hint))
    {
        lines.push((crate::term::hint, hint.to_string()));
    }
    lines
}

/// What starts the line a render worker answers a job with on stdout ([`worker`]), and the line it ends the job's
/// stderr with
pub const WORKER_REPLY: &str = "@r-interface-render-worker ";
pub const WORKER_STDERR_END: &str = "@r-interface-render-worker-end";

/// `r-interface render --worker`: renders one after another in this process, for the sweep (story_args.rs
/// RenderWorker). Each line on stdin is a job, `{"id", "argv": [...]}` with the words that follow `render` in a render's
/// own command line (checked as that command line is at startup); the job is rendered as `r-interface render <argv>`
/// renders it, by one [`StoryRenderer`] that keeps its GPU device, glyph rasterizer, decoded images and draw caches from
/// job to job. What a render prints on stderr it prints; then a line there of [`WORKER_STDERR_END`] and the job's id,
/// and on stdout one line, [`WORKER_REPLY`] followed by `{"id", "code", "result", "retire"}`: the job's id (so neither
/// line is taken for another job's, or for one a story printed), the exit code the render would have ended with, the
/// result line it would have printed, and whether this process should be replaced (the render could not be drawn, or
/// failed outright: the next one starts from a fresh device). `{"refused": true}` is a job this process cannot take
/// (a release build's `--repo` that is not the one this process started with): it needs a process of its own.
/// Ends when stdin does.
fn worker() -> i32 {
    use std::io::{BufRead, Write};
    // (the same file decoded once for all the stories that show it, as the render service keeps it)
    crate::assets::reuse_decoded_images(256 << 20);
    let mut renderer: Option<StoryRenderer> = None;
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let job = serde_json::from_str::<Value>(&line).ok();
        // (an id is one line's word: nothing in it can end a line or start another)
        let id: String = job.as_ref().and_then(|job| job["id"].as_str()).unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let argv: Option<Vec<String>> =
            job.and_then(|job| job["argv"].as_array().map(|words| words.iter().map(|word| word.as_str().unwrap_or_default().to_string()).collect()));
        let mut reply = match argv {
            None => {
                eprintln!("r-interface render: a worker job is a JSON line with the render's argv");
                json!({"code": 2, "result": null, "retire": false})
            }
            Some(argv) => {
                let mut command_line = vec!["r-interface".to_string(), "render".to_string()];
                command_line.extend(argv.iter().cloned());
                if let Err(error) = crate::paths::validate_arguments(&command_line) {
                    eprintln!("r-interface render: {error}");
                    json!({"code": 2, "result": null, "retire": false})
                } else if crate::paths::is_standalone() && !crate::paths::batch_repo_matches(&command_line) {
                    json!({"refused": true})
                } else {
                    let (code, result, retire) = worker_render(&mut renderer, &argv);
                    json!({"code": code, "result": result, "retire": retire})
                }
            }
        };
        let _ = std::io::stdout().flush();
        reply["id"] = json!(id);
        eprintln!("\n{WORKER_STDERR_END} {id}");
        let _ = std::io::stderr().flush();
        println!("{WORKER_REPLY}{reply}");
        let _ = std::io::stdout().flush();
    }
    0
}

/// One job of [`worker`]: `r-interface render <argv>` with `renderer` (replaced when the job's repo is another).
/// Returns the exit code, the result, and whether the renderer should not draw another (see [`worker`]).
fn worker_render(renderer: &mut Option<StoryRenderer>, argv: &[String]) -> (i32, Option<Value>, bool) {
    let usage = |error: String| {
        eprintln!("r-interface render: {error}");
        (2, None, false)
    };
    let (argv, printed) = match crate::engine::cli::with_rojo_project_noted(argv) {
        Ok(resolved) => resolved,
        Err(error) => return usage(error),
    };
    let mut out = None;
    let mut saved = None;
    let mut options = RenderOptions { png: true, ..Default::default() };
    let mut engine_args = Vec::new();
    let mut words = argv.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--dir" => out = words.next().cloned(),
            "--scene" => saved = words.next().cloned(),
            "--no-png" => options.png = false,
            "--offline" => options.offline = true,
            "--placeholders" => options.placeholders = true,
            // (a profile is one run's, in a process of its own)
            "--profile" => return usage("a render worker does not profile: --profile needs `r-interface render` on its own".into()),
            other => engine_args.push(other.to_string()),
        }
    }
    let Some(out) = out else { return usage("--dir <output directory> is required".into()) };
    let out = std::path::absolute(&out).unwrap_or_else(|_| PathBuf::from(&out));
    let args = match crate::engine::cli::parse_command(&engine_args) {
        Ok(args) => args,
        Err(error) => return usage(error),
    };
    let repo = args.repo.as_ref().map(PathBuf::from).unwrap_or_else(crate::engine::default_repo);
    if renderer.as_ref().is_none_or(|renderer| renderer.repo != repo) {
        *renderer = Some(StoryRenderer::new(repo));
    }
    let renderer = renderer.as_mut().expect("made above");
    renderer.placeholders = options.placeholders;
    if options.png {
        // The GPU device starts while the first story runs
        renderer.start_gpu(headless_gpu, |_| {});
    }
    let started = Instant::now();
    let result = match &saved {
        Some(file) => saved_scene(Path::new(file)).map_err(|error| anyhow!(error)).and_then(|output| renderer.write_outputs(&args, &out, options.offline, false, true, move |_| Ok(output), || {})),
        None => renderer.write_outputs(&args, &out, options.offline, true, true, crate::engine::cli::run_once, || {}),
    };
    let result = result.map(|(mut result, scene, _, _)| {
        for (print, text) in problem_lines(&scene, &printed, source_file(&args).as_deref().map(Path::new)) {
            print(&text);
        }
        if options.png {
            renderer.png_into(&mut result, &scene, &out, true, false);
        }
        result
    });
    renderer.written = None;
    match result {
        Ok(result) => {
            crate::term::summary(result["status"].as_str().unwrap_or("?"), &format!("{} nodes; {:.3}s -> {}", result["nodes"], started.elapsed().as_secs_f64(), out.display()));
            let undrawn = result["renderErrors"].as_array().is_some_and(|errors| !errors.is_empty());
            (0, Some(result), undrawn)
        }
        Err(error) => {
            eprintln!("r-interface render: {error:#}");
            (1, None, true)
        }
    }
}

/// `r-interface render --dir <out> [--no-png] [--offline] [--placeholders] [--profile <kinds> [--profile-out <dir>]] <engine arguments>`:
/// one render in this process. Prints the result as one JSON line on stdout when stdout is not a terminal (with
/// `profile`, the profile's directory, default `<out>/profile`, whose summary goes to stderr: [`profile_options`]);
/// returns the exit code. `r-interface render --worker` renders the jobs it reads from stdin instead ([`worker`]).
pub fn cli(argv: &[String]) -> i32 {
    if argv.first().is_some_and(|word| word == "--worker") {
        return worker();
    }
    let (argv, printed) = match crate::engine::cli::with_rojo_project_noted(argv) {
        Ok(resolved) => resolved,
        Err(error) => {
            eprintln!("r-interface render: {error}");
            return 2;
        }
    };
    let mut out = None;
    let mut saved = None;
    let mut options = RenderOptions { png: true, ..Default::default() };
    let mut engine_args = Vec::new();
    let mut index = 0;
    while index < argv.len() {
        match argv[index].as_str() {
            "--dir" => {
                out = argv.get(index + 1).cloned();
                index += 2;
                continue;
            }
            "--scene" => {
                saved = argv.get(index + 1).cloned();
                index += 2;
                continue;
            }
            "--no-png" => options.png = false,
            "--offline" => options.offline = true,
            "--placeholders" => options.placeholders = true,
            other => engine_args.push(other.to_string()),
        }
        index += 1;
    }
    let Some(out) = out else {
        eprintln!("r-interface render: --dir <output directory> is required");
        return 2;
    };
    let out = std::path::absolute(&out).unwrap_or_else(|_| PathBuf::from(&out));
    let parsed = profile_options(&engine_args, &out).and_then(|(profile, engine_args)| Ok((profile, crate::engine::cli::parse_command(&engine_args)?)));
    let (profile, args) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("r-interface render: {error}");
            return 2;
        }
    };
    if profile.is_some() && saved.is_some() {
        eprintln!("r-interface render: --profile profiles a run, and --scene draws a saved scene without one");
        return 2;
    }
    let repo = args.repo.as_ref().map(PathBuf::from).unwrap_or_else(crate::engine::default_repo);
    let mut renderer = StoryRenderer::new(repo);
    renderer.placeholders = options.placeholders;
    // The GPU device starts while the story runs
    let gpu = options.png.then(|| thread::spawn(|| pollster::block_on(GpuRenderer::headless())));
    let started = Instant::now();
    // A profile of the run (the emulator's profiler): it starts before the engine does and run_once reads the VM after the
    // last frame; a run repeated with the cloud fonts it lacked starts it again, so it is the last run's
    let mut session = profile.clone().map(begin_profile);
    let mut clock = (0, 0.0, 0.0);
    let result = match &saved {
        // --scene <scene.json>: draw a saved (possibly hand-edited) scene, nothing runs
        Some(file) => saved_scene(Path::new(file)).map_err(|error| anyhow!(error)).and_then(|output| renderer.write_outputs(&args, &out, options.offline, false, true, move |_| Ok(output), || {})),
        None => renderer.write_outputs(
            &args,
            &out,
            options.offline,
            true,
            true,
            crate::engine::cli::run_once,
            || restart_profile(&mut session, profile.as_ref()),
        ),
    };
    let result = result.and_then(|(mut result, scene, _, final_clock)| {
        clock = final_clock;
        for (print, text) in problem_lines(&scene, &printed, source_file(&args).as_deref().map(Path::new)) {
            print(&text);
        }
        if let Some(gpu) = gpu {
            let gpu = gpu.join().map_err(|_| anyhow!("GPU start panicked"))??;
            renderer.draw = Some(Draw { gpu, preparer: DrawPreparer::new(), assets: AssetStore::new(renderer.repo.clone(), true) });
            renderer.png_into(&mut result, &scene, &out, true, false);
        }
        Ok(result)
    });
    // The profile's files and its summary (on stderr), once the render is written
    let result = match session {
        Some(session) => {
            let status = match &result {
                Ok(result) => result["status"].as_str().unwrap_or("?").to_string(),
                Err(_) => "failed".into(),
            };
            let (frames, seconds, fps) = clock;
            // (r-interface's VMs have no script timeout: nothing installs the emulator's watchdog on them, so a run has none)
            let run = profiler::Run { command: "render".into(), status, harness: source_file(&args), frames, seconds, fps, script_timeouts: 0, host_backstop_timeouts: 0 };
            match session.finish(run) {
                Ok(summary) => {
                    eprint!("{summary}");
                    result.map(|mut result| {
                        result["profile"] = json!(profile.as_ref().map(|config| &config.out));
                        result
                    })
                }
                Err(error) => {
                    eprintln!("r-interface render: profile: {error}");
                    result
                }
            }
        }
        None => result,
    };
    let code = match result {
        Ok(result) => {
            crate::term::summary(result["status"].as_str().unwrap_or("?"), &format!("{} nodes; {:.3}s -> {}", result["nodes"], started.elapsed().as_secs_f64(), out.display()));
            print_result(&result);
            0
        }
        Err(error) => {
            eprintln!("r-interface render: {error:#}");
            1
        }
    };
    // Everything is written: the process ends here, without tearing down the GPU device, the asset
    // workers and the VM one by one (the asset helper sees its stdin close and exits on its own)
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    /// `--profile <kinds>` and its options come out of a render's or a sequence's arguments, the rest are the engine's;
    /// the profile directory defaults to `<out>/profile`, `--profile boundary` alone is the boundary profiler, and a
    /// `--profile` without kinds is refused
    #[test]
    fn profile_options_are_taken_out_of_the_engine_arguments() {
        let out = std::path::absolute("out-dir").unwrap();
        let (config, rest) = profile_options(&strings(&["--story", "a.luau", "--profile", "heap,work", "--time", "1"]), &out).unwrap();
        let config = config.unwrap();
        assert!(config.kinds.has(profiler::Kinds::HEAP) && config.kinds.has(profiler::Kinds::WORK) && !config.kinds.has(profiler::Kinds::TIME));
        assert_eq!(config.out, out.join("profile"));
        assert_eq!(rest, strings(&["--story", "a.luau", "--time", "1"]));
        let (config, rest) = profile_options(&strings(&["--profile", "all", "--profile-out", "elsewhere", "--profile-top", "5", "--story", "a.luau"]), &out).unwrap();
        let config = config.unwrap();
        assert_eq!((config.out, config.top), (std::path::absolute("elsewhere").unwrap(), 5));
        assert_eq!(rest, strings(&["--story", "a.luau"]));
        let (config, rest) = profile_options(&strings(&["--profile", "boundary", "--story", "a.luau"]), &out).unwrap();
        assert_eq!(config.unwrap().kinds, profiler::Kinds::BOUNDARY);
        assert_eq!(rest, strings(&["--story", "a.luau"]));
        assert!(profile_options(&strings(&["--profile", "--story", "a.luau"]), &out).unwrap_err().contains("--profile takes the kinds"));
        if std::env::var_os("R_ENGINE_PROFILE").is_none() {
            let (config, rest) = profile_options(&strings(&["--story", "a.luau"]), &out).unwrap();
            assert!(config.is_none() && rest == strings(&["--story", "a.luau"]));
        }
    }

    #[test]
    fn problem_lines_surfaces_logged_module_error_behind_require_wrapper() {
        let scene = json!({
            "status": "error",
            "failure": "Requested module experienced an error while loading",
            "diagnostics": {
                "output": [
                    { "kind": "error", "message": "Packages is not a valid member of ReplicatedStorage \"ReplicatedStorage\"" },
                    { "kind": "error", "message": "Requested module experienced an error while loading" }
                ],
                "hint": "default.project.json maps ReplicatedStorage.Packages"
            }
        });
        let lines = problem_lines(&scene, &[], None);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].1, "Packages is not a valid member of ReplicatedStorage \"ReplicatedStorage\"");
        assert_eq!(lines[1].1, "default.project.json maps ReplicatedStorage.Packages");
    }

    /// A cold render that downloads missing cloud fonts restarts its profile before the retry run.
    /// Dropping the first session before starting the replacement keeps the replacement active so
    /// the retry is profiled and finishes cleanly instead of failing with "no profile ran".
    #[test]
    fn restarting_a_profile_for_a_font_retry_keeps_the_replacement_session_active() {
        let dir = crate::test_dirs::unique("r-interface-profile-retry");
        let config = profiler::Config::new(profiler::Kinds::parse("work,caches").unwrap(), dir.clone());
        let mut session = Some(begin_profile(config.clone()));
        // Simulate the cloud-font retry closure restarting the profile on the same thread.
        restart_profile(&mut session, Some(&config));
        assert!(profiler::active(), "replacement profile must stay active after dropping the prior one");
        let run = profiler::Run { command: "render".into(), status: "ok".into(), frames: 1, seconds: 1.0 / 60.0, fps: 60.0, ..Default::default() };
        let summary = session.take().unwrap().finish(run).expect("replacement profile should finish cleanly");
        assert!(!summary.is_empty());
        assert!(dir.join("summary.txt").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
