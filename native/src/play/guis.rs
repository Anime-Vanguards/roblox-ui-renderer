//! r-object's world GUIs drawn by r-interface in this process (r-object's `render::r_interface::InProcess`): the SurfaceGuis, BillboardGuis and name
//! tags of the world, laid out and drawn as r-interface's render service draws r-object's atlases, on a thread of their own with a
//! [`StoryRenderer`] kept warm on the play run's GPU device.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::story_render::{Pixels, RenderOptions, StoryRenderer};

/// Where an atlas's answer goes; a model held in memory's is None when it needs the engine's full run (a file then).
type Answer = mpsc::Sender<Result<(Value, Pixels)>>;
type ModelAnswer = mpsc::Sender<Option<Result<(Value, Pixels)>>>;

/// One atlas to draw.
enum Job {
    /// A model file named on the command line: the engine arguments, the output directory, offline, left on the GPU
    File(Vec<String>, PathBuf, bool, bool, Answer),
    /// A model held in memory, left on the GPU: its bytes, the engine arguments but the model, offline
    Model(Vec<u8>, Vec<String>, bool, ModelAnswer),
}

/// What an atlas held in memory is called in its scene's `source` and its load notes (no file has it).
const IN_MEMORY: &str = "r-interface-play-world-guis.rbxm";
/// The bytes of decoded images the world GUIs' drawer keeps between atlases
const DECODED_BUDGET: usize = 64 << 20;
/// The bytes its image cache (rasterized layers, mip chains, samples) holds at most: atlases whose GUIs change size every
/// frame (a BillboardGui scaled by distance) would otherwise fill the screen drawer's budgets, hundreds of MB
const IMAGE_CACHE_LIMIT: usize = 32 << 20;

/// The drawer r-object calls ([`install`]).
struct Drawer {
    jobs: Mutex<mpsc::Sender<Job>>,
    repo: PathBuf,
    revision: String,
}

/// What r-object files this build's GUI images under (its cache is shared by every process and kept between runs): the
/// running executable by its size and the time it was written, so a rebuilt r-interface draws them afresh; else r-object's
/// `unbuilt`, under which nothing is kept.
fn build_revision() -> String {
    let written = std::env::current_exe().and_then(std::fs::metadata).and_then(|metadata| Ok((metadata.len(), metadata.modified()?)));
    match written.ok().and_then(|(size, modified)| Some((size, modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos()))) {
        Some((size, nanos)) => format!("play-{}-{size:x}-{nanos:x}", env!("CARGO_PKG_VERSION")),
        None => "unbuilt".into(),
    }
}

impl r_object::render::r_interface::InProcess for Drawer {
    fn name(&self) -> String {
        "r-interface play (in process)".into()
    }

    fn revision(&self) -> String {
        self.revision.clone()
    }

    fn render(&self, argv: &[String], out: &Path, offline: bool) -> Result<(Value, Vec<u8>)> {
        self.draw(argv, out, offline, false).map(|(result, pixels)| (result, pixels.rgba))
    }

    fn render_texture(&self, argv: &[String], out: &Path, offline: bool) -> Option<Result<(Value, wgpu::Texture)>> {
        Some(self.draw(argv, out, offline, true).and_then(|(result, pixels)| Ok((result, pixels.texture.ok_or_else(|| anyhow!("r-interface drew no texture"))?))))
    }

    fn render_model_texture(&self, model: &[u8], args: &[String], offline: bool) -> Option<Result<(Value, wgpu::Texture)>> {
        let args = self.with_repo(args);
        let drawn = match self.ask(|answer| Job::Model(model.to_vec(), args, offline, answer)) {
            Ok(drawn) => drawn?,
            Err(error) => Err(error),
        };
        Some(drawn.and_then(|(result, pixels)| Ok((result, pixels.texture.ok_or_else(|| anyhow!("r-interface drew no texture"))?))))
    }
}

impl Drawer {
    /// One atlas drawn on the drawer's thread ([`render`]).
    fn draw(&self, argv: &[String], out: &Path, offline: bool, texture: bool) -> Result<(Value, Pixels)> {
        let args = self.with_repo(argv);
        self.ask(|answer| Job::File(args, out.to_path_buf(), offline, texture, answer))?
    }

    /// `argv` with this build as the repo (r-object names its checkout of r-interface as the repo).
    fn with_repo(&self, argv: &[String]) -> Vec<String> {
        let mut args = Vec::with_capacity(argv.len() + 2);
        let mut words = argv.iter();
        while let Some(word) = words.next() {
            if word == "--repo" {
                words.next();
                continue;
            }
            args.push(word.clone());
        }
        args.extend(["--repo".to_string(), self.repo.to_string_lossy().into_owned()]);
        args
    }

    /// The job `job` makes of its answer's sender drawn on the drawer's thread, and its answer.
    fn ask<T>(&self, job: impl FnOnce(mpsc::Sender<T>) -> Job) -> Result<T> {
        let (answer, answered) = mpsc::channel();
        self.jobs.lock().map_err(|_| anyhow!("the GUI drawer stopped"))?.send(job(answer)).map_err(|_| anyhow!("the GUI drawer stopped"))?;
        answered.recv().map_err(|_| anyhow!("the GUI drawer stopped"))
    }
}

/// Has r-object draw its GUIs through r-interface in this process, on `gpu`'s device (once a process).
pub fn install(repo: &Path, gpu: Arc<r_object::render::gpu::Gpu>) {
    let (jobs, taken) = mpsc::channel::<Job>();
    let drawer = Arc::new(Drawer { jobs: Mutex::new(jobs), repo: repo.to_path_buf(), revision: build_revision() });
    if !r_object::render::r_interface::draw_in_process(drawer) {
        return;
    }
    // (a new engine for each atlas: its fonts read and parsed once, not for every atlas)
    crate::engine::text::fonts::keep_between_engines();
    let repo = repo.to_path_buf();
    let spawned = thread::Builder::new().name("r-interface-play-guis".into()).spawn(move || {
        let mut renderer = StoryRenderer::new(repo);
        // (every atlas a scene of its own, showing the same images again: decoded once, their pixels kept in one
        // allocation, which the draw caches key on; not under R_INTERFACE_PLAY_GUI_DECODED=0)
        if std::env::var("R_INTERFACE_PLAY_GUI_DECODED").ok().as_deref() != Some("0") {
            renderer.keep_decoded_images(DECODED_BUDGET);
        }
        // (the screen drawer's budgets alone under R_INTERFACE_PLAY_GUI_IMAGE_LIMIT=0)
        if std::env::var("R_INTERFACE_PLAY_GUI_IMAGE_LIMIT").ok().as_deref() != Some("0") {
            renderer.limit_image_cache(IMAGE_CACHE_LIMIT);
        }
        let (device, queue, cache, gpu_note) = (Arc::new(gpu.device.clone()), Arc::new(gpu.queue.clone()), gpu.pipeline_cache.clone(), gpu.clone());
        renderer.start_gpu(
            move || {
                let made = crate::render::gpu::GpuRenderer::new_with_cache(device, queue, cache.as_ref());
                if made.is_ok() && cache.is_some() {
                    gpu_note.note_pipeline_made();
                }
                made
            },
            |_| {},
        );
        for job in taken {
            match job {
                Job::File(argv, out, offline, texture, answer) => {
                    let _ = answer.send(render(&mut renderer, &argv, &out, offline, texture));
                }
                Job::Model(model, args, offline, answer) => {
                    let _ = answer.send(render_model(&mut renderer, &model, &args, offline));
                }
            }
        }
    });
    if let Err(error) = spawned {
        eprintln!("r-interface play: the GUI drawer did not start: {error}");
    }
}

/// One atlas, as the render service draws a `/render` with `"pixels": "rgba"` and `"files": false` (serve.rs); left on the
/// GPU with `texture`.
fn render(renderer: &mut StoryRenderer, argv: &[String], out: &Path, offline: bool, texture: bool) -> Result<(Value, Pixels)> {
    let mut args = crate::engine::cli::parse(argv).map_err(anyhow::Error::msg)?;
    args.offline |= offline;
    let options = RenderOptions { png: true, offline, pixels: true, no_files: true, texture, ..Default::default() };
    let output = match crate::engine::cli::try_run_static_model(&args, false) {
        Ok(Some(output)) => Ok(output),
        Ok(None) => crate::engine::cli::run_once(&args),
        Err(error) => Err(error),
    };
    let (mut result, pixels) = renderer.render(&args, out, options, move |_| output, || {})?;
    let pixels = pixels.ok_or_else(|| anyhow!("r-interface drew no pixels"))?;
    result["width"] = json!(pixels.width);
    result["height"] = json!(pixels.height);
    Ok((result, pixels))
}

/// One atlas held in memory ([`Job::Model`]), as [`render`] draws its file with `texture`: nothing read or written on disk
/// for it (no output directory: the scene, glyphs and images stay in memory). None when the model needs the engine's full
/// run (`try_run_static_model` declines it: a profile, a dump), which reads it from a file.
fn render_model(renderer: &mut StoryRenderer, model: &[u8], args: &[String], offline: bool) -> Option<Result<(Value, Pixels)>> {
    let argv: Vec<String> = ["--model".to_string(), IN_MEMORY.to_string()].into_iter().chain(args.iter().cloned()).collect();
    let mut args = match crate::engine::cli::parse(&argv) {
        Ok(args) => args,
        Err(error) => return Some(Err(anyhow::Error::msg(error))),
    };
    args.offline |= offline;
    let output = match crate::engine::cli::try_run_static_model_bytes(&args, model, false) {
        Ok(Some(output)) => Ok(output),
        Ok(None) => return None,
        Err(error) => Err(error),
    };
    let options = RenderOptions { png: true, offline, pixels: true, no_files: true, texture: true, ..Default::default() };
    Some(renderer.render(&args, Path::new(""), options, move |_| output, || {}).and_then(|(mut result, pixels)| {
        let pixels = pixels.ok_or_else(|| anyhow!("r-interface drew no pixels"))?;
        result["width"] = json!(pixels.width);
        result["height"] = json!(pixels.height);
        Ok((result, pixels))
    }))
}
