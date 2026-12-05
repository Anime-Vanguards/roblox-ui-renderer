//! ror's world GUIs drawn by rur in this process (ror's `render::rur::InProcess`): the SurfaceGuis, BillboardGuis and name
//! tags of the world, laid out and drawn as rur's render service draws ror's atlases, on a thread of their own with a
//! [`StoryRenderer`] kept warm on the play run's GPU device.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::story_render::{Pixels, RenderOptions, StoryRenderer};

/// One atlas to draw: the engine arguments, the output directory, offline, left on the GPU; and where the answer goes.
type Job = (Vec<String>, PathBuf, bool, bool, mpsc::Sender<Result<(Value, Pixels)>>);

/// The drawer ror calls ([`install`]).
struct Drawer {
    jobs: Mutex<mpsc::Sender<Job>>,
    repo: PathBuf,
    revision: String,
}

/// What ror files this build's GUI images under (its cache is shared by every process and kept between runs): the
/// running executable by its size and the time it was written, so a rebuilt rur draws them afresh; else ror's
/// `unbuilt`, under which nothing is kept.
fn build_revision() -> String {
    let written = std::env::current_exe().and_then(std::fs::metadata).and_then(|metadata| Ok((metadata.len(), metadata.modified()?)));
    match written.ok().and_then(|(size, modified)| Some((size, modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos()))) {
        Some((size, nanos)) => format!("play-{}-{size:x}-{nanos:x}", env!("CARGO_PKG_VERSION")),
        None => "unbuilt".into(),
    }
}

impl ror::render::rur::InProcess for Drawer {
    fn name(&self) -> String {
        "rur play (in process)".into()
    }

    fn revision(&self) -> String {
        self.revision.clone()
    }

    fn render(&self, argv: &[String], out: &Path, offline: bool) -> Result<(Value, Vec<u8>)> {
        self.draw(argv, out, offline, false).map(|(result, pixels)| (result, pixels.rgba))
    }

    fn render_texture(&self, argv: &[String], out: &Path, offline: bool) -> Option<Result<(Value, wgpu::Texture)>> {
        Some(self.draw(argv, out, offline, true).and_then(|(result, pixels)| Ok((result, pixels.texture.ok_or_else(|| anyhow!("rur drew no texture"))?))))
    }
}

impl Drawer {
    /// One atlas drawn on the drawer's thread ([`render`]).
    fn draw(&self, argv: &[String], out: &Path, offline: bool, texture: bool) -> Result<(Value, Pixels)> {
        // (ror names its checkout of rur as the repo: here it is this build's)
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
        let (answer, answered) = mpsc::channel();
        self.jobs.lock().map_err(|_| anyhow!("the GUI drawer stopped"))?.send((args, out.to_path_buf(), offline, texture, answer)).map_err(|_| anyhow!("the GUI drawer stopped"))?;
        answered.recv().map_err(|_| anyhow!("the GUI drawer stopped"))?
    }
}

/// Has ror draw its GUIs through rur in this process, on `gpu`'s device (once a process).
pub fn install(repo: &Path, gpu: Arc<ror::render::gpu::Gpu>) {
    let (jobs, taken) = mpsc::channel::<Job>();
    let drawer = Arc::new(Drawer { jobs: Mutex::new(jobs), repo: repo.to_path_buf(), revision: build_revision() });
    if !ror::render::rur::draw_in_process(drawer) {
        return;
    }
    // (a new engine for each atlas: its fonts read and parsed once, not for every atlas)
    crate::engine::text::fonts::keep_between_engines();
    let repo = repo.to_path_buf();
    let spawned = thread::Builder::new().name("rur-play-guis".into()).spawn(move || {
        let mut renderer = StoryRenderer::new(repo);
        let (device, queue) = (Arc::new(gpu.device.clone()), Arc::new(gpu.queue.clone()));
        renderer.start_gpu(move || crate::render::gpu::GpuRenderer::new(device, queue), |_| {});
        for (argv, out, offline, texture, answer) in taken {
            let _ = answer.send(render(&mut renderer, &argv, &out, offline, texture));
        }
    });
    if let Err(error) = spawned {
        eprintln!("rur play: the GUI drawer did not start: {error}");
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
    let pixels = pixels.ok_or_else(|| anyhow!("rur drew no pixels"))?;
    result["width"] = json!(pixels.width);
    result["height"] = json!(pixels.height);
    Ok((result, pixels))
}
