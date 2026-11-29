//! Port of runtime/text/hinted.luau: hinted advances of the truncation glyph (U+2026, else ".") per
//! font file and pixel size. Generated in process with the FreeType compiled into the crate
//! (crate::glyphs::truncation_advances, the port of tools/glyphs/metrics.py; identical advances) and
//! cached as JSON under `<cache>/hinted/<key>.json`, so an engine start reads them instead of loading
//! the glyph 2048 times. The key covers the FreeType version, [`GENERATOR_VERSION`],
//! FREETYPE_PROPERTIES, the size range and the font bytes; it does not depend on Python or the
//! environment otherwise. Fonts are resolved lazily: a font missing from the cache is generated alone.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::fonts::SingleFlight;
use super::opentype::Font;

/// What the process keeps a font's metrics under: the font (see [`Hinted::shared_key`]), the cache directory, the
/// size range and the generator's fingerprint
type HintedCacheKey = (String, String, u64, String);
/// The stamp of the file the metrics were read from, for a font known only by its path (None for one known by
/// its bytes)
type HintedStamp = Option<roblox_engine_emulator::files::Stamp>;
type HintedCacheEntry = (HintedStamp, Option<Arc<HintedData>>);

fn hinted_cache() -> &'static RwLock<HashMap<HintedCacheKey, HintedCacheEntry>> {
    static CACHE: OnceLock<RwLock<HashMap<HintedCacheKey, HintedCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| roblox_engine_emulator::alloc::long_lived(|| RwLock::new(HashMap::new())))
}

fn hinted_flight() -> &'static SingleFlight<(HintedCacheKey, HintedStamp), Result<Option<Arc<HintedData>>, String>> {
    static FLIGHT: OnceLock<SingleFlight<(HintedCacheKey, HintedStamp), Result<Option<Arc<HintedData>>, String>>> = OnceLock::new();
    FLIGHT.get_or_init(|| roblox_engine_emulator::alloc::long_lived(SingleFlight::new))
}

#[derive(Deserialize)]
struct HintedCacheRead<'a> {
    version: f64,
    key: &'a str,
    #[serde(rename = "maxSize")]
    max_size: f64,
    glyph: f64,
    advances: Vec<f64>,
}

#[derive(Serialize)]
struct HintedCacheWrite<'a> {
    version: i64,
    key: &'a str,
    #[serde(rename = "maxSize")]
    max_size: i64,
    glyph: u32,
    advances: &'a [f64],
    freetype: &'a str,
    generator: u32,
}

/// Bump when the generation (size request, load flags, glyph choice) changes
pub const GENERATOR_VERSION: u32 = 4;
/// The cache file format (version 1 was metrics.py's, keyed by the Python environment)
const CACHE_VERSION: f64 = 2.0;

pub struct HintedData {
    pub glyph: u32,
    pub advances: Vec<f64>,
}

pub struct Hinted {
    cache: String,
    maximum: f64,
    fingerprint: String,
    metrics: HashMap<String, Option<Arc<HintedData>>>,
    failures: HashMap<String, String>,
    by_key: HashMap<String, Option<Arc<HintedData>>>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Luau `tostring` of an integral number (the only kind the key formats).
fn luau_integer(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value:e}").replace('e', "e+")
    }
}

/// Replaces `destination` with `source`; Windows readers can briefly deny the replacement.
fn replace_file(source: &str, destination: &str) -> std::io::Result<()> {
    let mut attempt = 0;
    loop {
        match std::fs::rename(source, destination) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < 7 && error.kind() == std::io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(10 << attempt.min(3)));
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

impl Hinted {
    /// `root` (the checkout) is no longer needed: generation runs in process.
    pub fn new(_root: &str, cache: &str) -> Hinted {
        let requested = env("RUR_HINTED_MAX_SIZE").and_then(|value| super::num::tonumber(value.as_bytes()));
        let maximum = match requested {
            Some(value) if value >= 1.0 && value < f64::INFINITY => value.floor(),
            _ => 2048.0,
        };
        // FREETYPE_PROPERTIES changes FreeType's defaults (FT_Init_FreeType reads it)
        let parts = serde_json::json!([
            "rur-hinted",
            GENERATOR_VERSION,
            crate::glyphs::freetype_version(),
            env("FREETYPE_PROPERTIES").unwrap_or_default(),
        ]);
        Hinted {
            cache: cache.to_string(),
            maximum,
            fingerprint: sha256_hex(parts.to_string().as_bytes()),
            metrics: HashMap::new(),
            failures: HashMap::new(),
            by_key: HashMap::new(),
        }
    }

    fn load(&self, path: &str, key: &str) -> Option<Arc<HintedData>> {
        let bytes = std::fs::read(path).ok()?;
        let data: HintedCacheRead<'_> = serde_json::from_slice(&bytes).ok()?;
        if data.version != CACHE_VERSION || data.key != key || data.max_size != self.maximum {
            return None;
        }
        if data.glyph < 0.0 || data.glyph.fract() != 0.0 || data.glyph > f64::from(u32::MAX) {
            return None;
        }
        if data.advances.len() as f64 != self.maximum {
            return None;
        }
        if !data.advances.iter().all(|value| value.is_finite()) {
            return None;
        }
        Some(Arc::new(HintedData { glyph: data.glyph as u32, advances: data.advances }))
    }

    /// Writes a cache file atomically (a temporary file in the same directory, then a rename).
    fn store(&self, path: &str, key: &str, data: &HintedData) -> Result<(), String> {
        let directory = format!("{}/hinted", self.cache);
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let body = HintedCacheWrite {
            version: CACHE_VERSION as i64,
            key,
            max_size: self.maximum as i64,
            glyph: data.glyph,
            advances: &data.advances,
            freetype: crate::glyphs::freetype_version(),
            generator: GENERATOR_VERSION,
        };
        static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let write = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let token = sha256_hex(format!("{:?}:{}:{write}:{path}", std::time::SystemTime::now(), std::process::id()).as_bytes());
        let temporary = format!("{path}.{}.tmp", &token[..16]);
        let encoded = serde_json::to_vec(&body).map_err(|error| error.to_string())?;
        std::fs::write(&temporary, encoded).map_err(|error| error.to_string())?;
        replace_file(&temporary, path).map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            error.to_string()
        })
    }

    fn prepare(&mut self, path: &str, font: Option<&Font>) {
        if self.metrics.contains_key(path) {
            return;
        }
        let result = self.prepare_inner(path, font);
        match result {
            Ok(data) => {
                self.metrics.insert(path.to_string(), data);
            }
            Err(message) => {
                self.metrics.insert(path.to_string(), None);
                self.failures.insert(path.to_string(), message);
            }
        }
    }

    fn prepare_inner(&mut self, path: &str, font: Option<&Font>) -> Result<Option<Arc<HintedData>>, String> {
        if roblox_engine_emulator::lua::modules::keeping_between_runs() {
            if let Some((key, stamp)) = self.shared_key(path, font) {
                return self.prepare_shared(key, stamp, path, font);
            }
        }
        self.prepare_uncached(path, font)
    }

    /// What a process that keeps its fonts' metrics between runs keeps this font's under. A font that was given
    /// is known by the hash of its own bytes, the bytes the metrics are made from: the file at its path may have
    /// been replaced since it was parsed, and a stamp taken of that file now would be another font's. A font that
    /// was not given is read from `path`, and is known by the path and the file's stamp (None: no such file).
    fn shared_key(&self, path: &str, font: Option<&Font>) -> Option<(HintedCacheKey, HintedStamp)> {
        let (source, stamp) = match font {
            Some(font) => (format!("sha256:{}", font.sha256()), None),
            None => (format!("path:{path}"), Some(roblox_engine_emulator::files::stamp(Path::new(path))?)),
        };
        Some(((source, self.cache.clone(), self.maximum.to_bits(), self.fingerprint.clone()), stamp))
    }

    /// The font's metrics as the process keeps them under `key` (for a file with `stamp`), made and kept when it
    /// has none
    fn prepare_shared(&mut self, key: HintedCacheKey, stamp: HintedStamp, path: &str, font: Option<&Font>) -> Result<Option<Arc<HintedData>>, String> {
        let kept = |key: &HintedCacheKey| {
            let cache = hinted_cache().read().unwrap();
            cache.get(key).filter(|(cached_stamp, _)| *cached_stamp == stamp).map(|(_, data)| data.clone())
        };
        if let Some(data) = kept(&key) {
            return Ok(data);
        }
        hinted_flight().run((key.clone(), stamp), || {
            if let Some(data) = kept(&key) {
                return Ok(data);
            }
            let result = self.prepare_uncached(path, font)?;
            roblox_engine_emulator::alloc::long_lived(|| {
                hinted_cache().write().unwrap().insert(key, (stamp, result.clone()));
            });
            Ok(result)
        })
    }

    fn prepare_uncached(&mut self, path: &str, font: Option<&Font>) -> Result<Option<Arc<HintedData>>, String> {
        let owned_bytes;
        let (bytes, font_hash): (&[u8], String) = match font {
            Some(font) => (&font.data, font.sha256().to_string()),
            None => {
                let Ok(read) = std::fs::read(path) else {
                    return Ok(None);
                };
                owned_bytes = read;
                let hash = sha256_hex(&owned_bytes);
                (&owned_bytes, hash)
            }
        };
        let magic = bytes.get(0..4).unwrap_or(&[]);
        if magic != b"\0\x01\0\0" && magic != b"OTTO" && magic != b"ttcf" && magic != b"true" {
            return Ok(None);
        }
        let key = sha256_hex(format!("2:{}:{}:{font_hash}", self.fingerprint, luau_integer(self.maximum)).as_bytes());
        if let Some(found) = self.by_key.get(&key) {
            if found.is_some() {
                return Ok(found.clone());
            }
        }
        let cache = format!("{}/hinted/{key}.json", self.cache);
        let keep = roblox_engine_emulator::lua::modules::keeping_between_runs();
        let loaded = if keep {
            roblox_engine_emulator::alloc::long_lived(|| self.load(&cache, &key))
        } else {
            self.load(&cache, &key)
        };
        if let Some(data) = loaded {
            self.by_key.insert(key, Some(data.clone()));
            return Ok(Some(data));
        }
        let (glyph, advances) = if keep {
            roblox_engine_emulator::alloc::long_lived(|| crate::glyphs::truncation_advances(bytes, self.maximum as u32))
        } else {
            crate::glyphs::truncation_advances(bytes, self.maximum as u32)
        }
        .map_err(|error| format!("hinted metric generation failed: {error:#}"))?;
        let data = if keep {
            roblox_engine_emulator::alloc::long_lived(|| Arc::new(HintedData { glyph, advances }))
        } else {
            Arc::new(HintedData { glyph, advances })
        };
        // A cache that cannot be written only costs the next start a regeneration
        let _ = self.store(&cache, &key, &data);
        self.by_key.insert(key, Some(data.clone()));
        Ok(Some(data))
    }

    /// `Hinted.Advance`: the hinted advance of `glyph` at physical `size`, or why there is none.
    pub fn advance(&mut self, path: &str, size: f64, glyph: u32) -> Result<f64, String> {
        self.advance_with_font(path, None, size, glyph)
    }

    /// Like [`Self::advance`], sharing already-loaded font bytes & hash to avoid a second disk read.
    pub fn advance_with_font(&mut self, path: &str, font: Option<&Font>, size: f64, glyph: u32) -> Result<f64, String> {
        self.prepare(path, font);
        let data = match self.metrics.get(path) {
            Some(Some(data)) => data.clone(),
            _ => {
                return Err(self.failures.get(path).cloned().unwrap_or_else(|| "hinted metrics unavailable for this font".into()));
            }
        };
        if size < 1.0 || size > self.maximum || size.fract() != 0.0 {
            return Err(format!(
                "physical text size {} is outside hinted metric range 1..{} (RUR_HINTED_MAX_SIZE)",
                super::layout::luau_number(size),
                luau_integer(self.maximum)
            ));
        }
        if glyph != data.glyph {
            return Err("glyph is not the preloaded truncation glyph".into());
        }
        Ok(data.advances[size as usize - 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The metrics a process keeps for a font it was given go by that font's bytes: a font parsed from other
    /// bytes at the same path (the file replaced since, or not yet) never gets them, and the same bytes under
    /// another path do.
    #[test]
    fn kept_metrics_go_by_the_bytes_of_the_font_given() {
        // (a TrueType font of the machine, as the glyph tests take one; none skips this)
        let fonts = [std::env::var("RUR_TEST_FONT").ok(), Some("C:/Windows/Fonts/arial.ttf".into()), Some("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into()), Some("/System/Library/Fonts/Supplemental/Arial.ttf".into())];
        let Some(file) = fonts.into_iter().flatten().find(|file: &String| Path::new(file).is_file()) else { return };
        let directory = std::env::temp_dir().join(format!("rur-hinted-key-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&directory).unwrap();
        let cache = directory.display().to_string().replace('\\', "/");
        let bytes = std::fs::read(&file).unwrap();
        // (the same font with a byte after its tables: other bytes, and so another font, at the same path)
        let mut other_bytes = bytes.clone();
        other_bytes.push(0);
        let font = Font::parse(bytes.clone(), &file).unwrap();
        let other = Font::parse(other_bytes, &file).unwrap();
        assert_ne!(font.sha256(), other.sha256());
        let mut hinted = Hinted::new("", &cache);
        hinted.maximum = 4.0;
        let (key, stamp) = hinted.shared_key(&file, Some(&font)).unwrap();
        let (other_key, other_stamp) = hinted.shared_key(&file, Some(&other)).unwrap();
        assert!(key != other_key && stamp.is_none() && other_stamp.is_none());
        assert_eq!(hinted.shared_key("another/path.ttf", Some(&Font::parse(bytes, "another/path.ttf").unwrap())).unwrap().0, key);
        // A font that was not given goes by its file, as it is now; no file, nothing kept
        let (path_key, path_stamp) = hinted.shared_key(&file, None).unwrap();
        assert!(path_key != key && path_key != other_key && path_stamp.is_some());
        assert!(hinted.shared_key(&format!("{cache}/none.ttf"), None).is_none());
        // What is kept for the one font is not the other's, though the path (and its file's stamp) is the same
        let marked = Arc::new(HintedData { glyph: 7, advances: vec![1.0, 2.0, 3.0, 4.0] });
        hinted_cache().write().unwrap().insert(key.clone(), (None, Some(marked.clone())));
        let first = hinted.prepare_shared(key.clone(), None, &file, Some(&font)).unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &marked));
        let second = hinted.prepare_shared(other_key.clone(), None, &file, Some(&other)).unwrap().unwrap();
        assert!(!Arc::ptr_eq(&second, &marked));
        assert_eq!(second.advances.len(), 4);
        assert!(second.glyph != 7 || second.advances != marked.advances, "the other font's metrics are its own");
        // (and what was made for it is kept under its own bytes)
        assert!(Arc::ptr_eq(&hinted.prepare_shared(other_key.clone(), None, &file, Some(&other)).unwrap().unwrap(), &second));
        let mut cache_map = hinted_cache().write().unwrap();
        cache_map.remove(&key);
        cache_map.remove(&other_key);
        drop(cache_map);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
