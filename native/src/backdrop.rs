//! The Sky backdrop (`--background sky`): the sky a Roblox client shows behind its GUI, drawn by r-object
//! (r-object, linked in) from the scene header's `sky` descriptor (engine::sky).
//!
//! One picture per descriptor and frame size, drawn on a thread of its own and kept for every renderer
//! in the process. The renderer lays it under the GUI texel for pixel (scene_draw), so the storybook's
//! preview and a render, which ask for the same descriptor at the same size, draw the same bytes.
//! A frame without a `sky` field never comes here: the Grey backdrop costs nothing new.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Pictures kept (a resize or a Lighting change asks for another; the least recently asked for goes)
const KEPT: usize = 3;

/// A sky picture: RGBA8, sRGB-encoded, opaque, the frame's size
#[derive(Clone, Debug)]
pub enum Sky {
    Ready(Arc<[u8]>),
    /// Being drawn (asked for and queued, or on the worker now)
    Pending,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key {
    digest: [u8; 32],
    width: u32,
    height: u32,
}

struct Entry {
    key: Key,
    descriptor: Arc<Value>,
    /// Where r-object keeps its caches (the asking renderer's repo)
    repo: PathBuf,
    state: Sky,
    /// On the worker now (never dropped then)
    drawing: bool,
    /// The cache clock when it was last asked for
    used: u64,
}

#[derive(Default)]
struct Cache {
    entries: Vec<Entry>,
    clock: u64,
    worker: bool,
}

struct Shared {
    cache: Mutex<Cache>,
    /// Signalled when a picture is queued (the worker waits on it) and when one is done (waiters)
    changed: Condvar,
    revision: AtomicU64,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| Shared { cache: Mutex::new(Cache::default()), changed: Condvar::new(), revision: AtomicU64::new(0) })
}

fn digest(descriptor: &Value) -> [u8; 32] {
    Sha256::digest(serde_json::to_vec(descriptor).unwrap_or_default()).into()
}

/// The name a sky is reported under where images are (a render's manifest `images`, missingImages)
pub fn uri(descriptor: &Value) -> String {
    let digest = digest(descriptor);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("r-interface-sky://{hex}")
}

/// Bumped each time a picture is drawn or fails: a frame drawn while its sky was pending is drawn again
pub fn revision() -> u64 {
    shared().revision.load(Ordering::Acquire)
}

/// The picture of `descriptor` at `width` x `height` device pixels: drawn, being drawn (queued here the
/// first time it is asked for), or failed. r-object's caches sit beside r-interface's, in `repo`'s state dir
/// (engine::state_dir); the descriptor says whether r-object may download (the run's `--offline`).
pub fn sky(descriptor: &Value, width: u32, height: u32, repo: &Path) -> Sky {
    let key = Key { digest: digest(descriptor), width, height };
    let shared = shared();
    let mut cache = shared.cache.lock().unwrap_or_else(|e| e.into_inner());
    lookup(&mut cache, key, descriptor, repo, &shared.changed)
}

/// [`sky`], waiting up to `timeout` for the picture (a render's frame; the preview never waits)
pub fn wait(descriptor: &Value, width: u32, height: u32, repo: &Path, timeout: Duration) -> Sky {
    let key = Key { digest: digest(descriptor), width, height };
    let shared = shared();
    let deadline = Instant::now() + timeout;
    let mut cache = shared.cache.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let found = lookup(&mut cache, key, descriptor, repo, &shared.changed);
        let left = deadline.saturating_duration_since(Instant::now());
        match found {
            Sky::Pending if !left.is_zero() => {
                cache = shared.changed.wait_timeout(cache, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            Sky::Pending => return Sky::Failed(format!("the sky was not drawn within {} s", timeout.as_secs())),
            done => return done,
        }
    }
}

fn lookup(cache: &mut Cache, key: Key, descriptor: &Value, repo: &Path, changed: &Condvar) -> Sky {
    cache.clock += 1;
    let clock = cache.clock;
    if let Some(entry) = cache.entries.iter_mut().find(|entry| entry.key == key) {
        entry.used = clock;
        return entry.state.clone();
    }
    cache.entries.push(Entry {
        key,
        descriptor: Arc::new(descriptor.clone()),
        repo: repo.to_path_buf(),
        state: Sky::Pending,
        drawing: false,
        used: clock,
    });
    while cache.entries.len() > KEPT {
        let Some(oldest) = cache.entries.iter().enumerate().filter(|(_, entry)| !entry.drawing).min_by_key(|(_, entry)| entry.used).map(|(i, _)| i) else { break };
        cache.entries.remove(oldest);
    }
    if !cache.worker {
        cache.worker = std::thread::Builder::new().name("r-interface-sky".into()).spawn(worker).is_ok();
        if !cache.worker {
            let entry = cache.entries.iter_mut().find(|entry| entry.key == key).expect("just added");
            entry.state = Sky::Failed("could not start the sky's thread".into());
            return entry.state.clone();
        }
    }
    changed.notify_all();
    Sky::Pending
}

/// Draws the queued pictures, the most recently asked for first (a window being resized asks for one
/// size after another: the last is the one still wanted)
fn worker() {
    let shared = shared();
    let mut drawer = draw::Drawer::default();
    loop {
        let (key, descriptor, repo) = {
            let mut cache = shared.cache.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let next = cache.entries.iter_mut().filter(|entry| matches!(entry.state, Sky::Pending)).max_by_key(|entry| entry.used);
                if let Some(entry) = next {
                    entry.drawing = true;
                    break (entry.key, entry.descriptor.clone(), entry.repo.clone());
                }
                cache = shared.changed.wait(cache).unwrap_or_else(|e| e.into_inner());
            }
        };
        let offline = descriptor["offline"].as_bool().unwrap_or(false);
        // (a panic in r-object fails this picture, not every later one: the renderer is made again)
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drawer.draw(&descriptor, key.width, key.height, &repo, offline)))
            .unwrap_or_else(|_| {
                drawer = draw::Drawer::default();
                Err("r-object panicked drawing the sky".into())
            });
        let mut cache = shared.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.entries.iter_mut().find(|entry| entry.key == key) {
            entry.drawing = false;
            entry.state = match drawn {
                Ok(rgba) => Sky::Ready(rgba),
                Err(error) => Sky::Failed(error),
            };
        }
        shared.revision.fetch_add(1, Ordering::AcqRel);
        shared.changed.notify_all();
    }
}

#[cfg(feature = "desktop")]
mod draw {
    use rbx_dom_weak::{InstanceBuilder, WeakDom, types::Variant};
    use serde_json::Value;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    /// r-object's renderer, made for the first picture and kept (made again for another repo or offline mode)
    #[derive(Default)]
    pub(super) struct Drawer {
        renderer: Option<(r_object::render::Renderer, PathBuf, bool)>,
    }

    impl Drawer {
        pub(super) fn draw(&mut self, descriptor: &Value, width: u32, height: u32, repo: &Path, offline: bool) -> Result<Arc<[u8]>, String> {
            if !self.renderer.as_ref().is_some_and(|(_, made_for, was_offline)| made_for == repo && *was_offline == offline) {
                self.renderer = None;
                self.renderer = Some((renderer(repo, offline).map_err(|error| format!("r-object could not start: {error:#}"))?, repo.to_path_buf(), offline));
            }
            let (renderer, _, _) = self.renderer.as_ref().expect("made above");
            draw(renderer, descriptor, width, height)
        }
    }

    fn renderer(repo: &Path, offline: bool) -> anyhow::Result<r_object::render::Renderer> {
        // r-object's caches beside r-interface's (as `r-interface play`'s): the content store every build shares holds the assets
        if std::env::var_os("R_OBJECT_STATE_DIR").is_none() {
            r_object::output::set_state_dir(crate::engine::state_dir(repo).join("r-object"));
        }
        let state_dir = r_object::output::state_dir();
        let mut config = r_object::output::asset_config(state_dir.clone(), offline);
        // Roblox's built-in content (the default sky's textures, the sun and the moon) from the install
        // r-interface reads Studio's fonts from; none when r-interface finds none (r-object would otherwise look further)
        config.studio_content = Some(crate::engine::text::fonts::discover_content_root().map(PathBuf::from).unwrap_or_else(|| state_dir.join("no-studio")));
        let gpu = Arc::new(r_object::render::gpu::Gpu::new()?);
        r_object::render::Renderer::new(gpu, r_object::r_object_assets::Assets::new(config))
    }

    /// The descriptor's instances (`parent` another's `id`, or 0 for the place) as a place
    fn place(instances: &[r_object::viewport::Instance]) -> Result<WeakDom, String> {
        let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
        let mut refs = HashMap::new();
        for instance in instances {
            let parent = if instance.parent == 0 { dom.root_ref() } else { *refs.get(&instance.parent).ok_or_else(|| format!("sky instance {} comes before its parent", instance.id))? };
            let builder = InstanceBuilder::new(instance.class.as_str())
                .with_name(&instance.name)
                .with_properties(instance.properties.iter().map(|(name, value): (&String, &Variant)| (name.as_str(), value.clone())));
            refs.insert(instance.id, dom.insert(parent, builder));
        }
        Ok(dom)
    }

    pub(super) fn draw(renderer: &r_object::render::Renderer, descriptor: &Value, width: u32, height: u32) -> Result<Arc<[u8]>, String> {
        let version = descriptor["version"].as_u64().unwrap_or(0);
        if version != u64::from(crate::engine::sky::VERSION) {
            return Err(format!("sky descriptor version {version} (this build reads {})", crate::engine::sky::VERSION));
        }
        let instances: Vec<r_object::viewport::Instance> = serde_json::from_value(descriptor["instances"].clone()).map_err(|error| format!("reading the sky's instances: {error}"))?;
        let camera: r_object::render::camera::CameraSpec = serde_json::from_value(descriptor["camera"].clone()).map_err(|error| format!("reading the sky's camera: {error}"))?;
        let document = r_object::scene::load::Document::new(place(&instances)?);
        let environment = r_object::scene::extract::environment(&document).ok_or("the sky's place has no Lighting")?;
        let scene = r_object::scene::Scene { environment, ..Default::default() };
        let view = r_object::render::ViewRequest { width, height, camera, ..Default::default() };
        renderer.assets.warm(&r_object::render::downloads(&scene), &r_object::render::transcode_packs);
        let (images, stats) = renderer.render(&scene, std::slice::from_ref(&view)).map_err(|error| format!("r-object could not draw the sky: {error:#}"))?;
        if !stats.missing.is_empty() {
            return Err(format!("the sky's textures are unavailable: {}", stats.missing.join("; ")));
        }
        let mut rgba = images.into_iter().next().ok_or("r-object drew no sky")?.rgba;
        // (the sky covers the frame: an edge pixel's coverage is the GUI's to blend over, never a hole)
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Ok(rgba.into())
    }
}

#[cfg(not(feature = "desktop"))]
mod draw {
    use serde_json::Value;
    use std::path::Path;
    use std::sync::Arc;

    #[derive(Default)]
    pub(super) struct Drawer;

    impl Drawer {
        pub(super) fn draw(&mut self, _descriptor: &Value, _width: u32, _height: u32, _repo: &Path, _offline: bool) -> Result<Arc<[u8]>, String> {
            Err("this build draws no sky: r-object comes with r-interface's desktop feature".into())
        }
    }
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use serde_json::json;

    /// A place with only a Lighting: Roblox's default sky, from a new Camera
    fn default_sky() -> Value {
        json!({"version": crate::engine::sky::VERSION, "camera": crate::engine::sky::default_camera(), "offline": true,
            "instances": [{"id": 1, "parent": 0, "class": "Lighting", "name": "Lighting", "properties": {}, "references": {}}]})
    }

    /// r-object draws Roblox's default sky from the Studio install r-interface reads its fonts from: an opaque, blue picture of the
    /// frame's size, kept for the next frame that asks. Without the install's sky textures it fails and says why.
    #[test]
    fn the_default_sky_is_drawn_from_studio_s_content() {
        let repo = crate::engine::default_repo();
        // (where r-object looks for them: the install's PlatformContent/pc, then its content)
        let textures = crate::engine::text::fonts::discover_content_root().is_some_and(|content| {
            let content = Path::new(&content);
            let platform = content.parent().unwrap_or(content).join("PlatformContent/pc");
            [platform, content.to_path_buf()].iter().any(|root| root.join("textures/sky/sky512_bk.tex").is_file())
        });
        let sky = wait(&default_sky(), 64, 40, &repo, Duration::from_secs(300));
        match sky {
            Sky::Ready(rgba) if textures => {
                assert_eq!(rgba.len(), 64 * 40 * 4);
                assert!(rgba.chunks_exact(4).all(|pixel| pixel[3] == 255));
                let (red, blue) = rgba.chunks_exact(4).fold((0u64, 0u64), |(r, b), pixel| (r + u64::from(pixel[0]), b + u64::from(pixel[2])));
                assert!(blue > red, "a day sky is blue");
                // (the same picture for the next frame, not drawn again)
                let revision = revision();
                assert!(matches!(super::sky(&default_sky(), 64, 40, &repo), Sky::Ready(again) if Arc::ptr_eq(&again, &rgba)));
                assert_eq!(revision, super::revision());
            }
            Sky::Failed(why) if !textures => eprintln!("no Studio sky textures here: {why}"),
            other => panic!("with Studio's sky textures {textures}: {other:?}"),
        }
        assert!(uri(&default_sky()).starts_with("r-interface-sky://"));
    }
}
