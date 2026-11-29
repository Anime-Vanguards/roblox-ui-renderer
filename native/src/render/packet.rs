//! Device-independent draw packets: RGBA32F records laid out as shaders/uber.frag.glsl reads them (layout
//! above each record kind there).

pub const DATA_WIDTH: u32 = 2048;
pub const IMAGE_SLOTS: usize = 8;
/// The widest and tallest texture a packet may upload: the native device's limit (gpu.rs asks for
/// wgpu::Limits::default()). A layer for an element larger than this holds only the part of it that shows.
pub const MAX_TEXTURE_SIDE: u32 = 8192;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextureId(pub u64);

/// Reserved final offscreen color target. Asset and intermediate IDs must be nonzero.
pub const FRAME_TARGET: TextureId = TextureId(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureFormat {
    #[default]
    Rgba8,
    Rgba32Float,
    R32Float,
}

#[derive(Clone, Debug)]
pub struct TextureLevel {
    pub width: u32,
    pub height: u32,
    /// Tightly packed rows, top down. Float formats use little-endian f32 bytes. Shared with the cache
    /// that keeps the same pixels (a layer, a mip level) rather than copied for the upload.
    pub bytes: LevelBytes,
}

/// A texture level's bytes: the upload's own, or an allocation a cache keeps too
#[derive(Clone, Debug)]
pub enum LevelBytes {
    Owned(Vec<u8>),
    Shared(std::sync::Arc<[u8]>),
}

impl std::ops::Deref for LevelBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            LevelBytes::Owned(bytes) => bytes,
            LevelBytes::Shared(bytes) => bytes,
        }
    }
}

impl From<Vec<u8>> for LevelBytes {
    fn from(bytes: Vec<u8>) -> Self {
        LevelBytes::Owned(bytes)
    }
}

impl From<std::sync::Arc<[u8]>> for LevelBytes {
    fn from(bytes: std::sync::Arc<[u8]>) -> Self {
        LevelBytes::Shared(bytes)
    }
}

/// What an upload's pixels are, for the upload accounting (scene_draw.rs DrawStats::upload_bytes_by_class)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureClass {
    #[default]
    Other,
    /// A composited text layer
    Text,
    /// A stroke (UIStroke, a path) painted on the CPU
    Stroke,
    /// A fill painted on the CPU (rounded, gradient), premultiplied
    Fill,
    /// The same as straight bytes (blended like an image)
    FillStraight,
    Shadow,
    /// Any other layer kept in the image cache
    Layer,
    /// An image composited on the CPU (prepare_image, a CanvasGroup's image)
    ImageLayer,
    /// A source image with its mip levels
    Source,
    /// Corner coverage of a rounded image
    Mask,
    /// A CanvasGroup field (tap tables, masks, gradients)
    Field,
}

impl TextureClass {
    pub const COUNT: usize = 11;
    pub const NAMES: [&'static str; Self::COUNT] =
        ["other", "text", "stroke", "fill", "fillStraight", "shadow", "layer", "imageLayer", "source", "mask", "field"];

    /// The class of an image-cache layer by its key ("stroke:...", "fill-local:...")
    pub fn of_key(key: &str) -> TextureClass {
        match key.split(':').next().unwrap_or("") {
            "stroke" | "stroke-local" | "path2d" | "gradborder-straight" | "gradborder-local" => TextureClass::Stroke,
            "fill" | "fill-local" => TextureClass::Fill,
            "fill-straight" | "fill-straight-local" => TextureClass::FillStraight,
            "texture" => TextureClass::ImageLayer,
            kind if kind.contains("shadow") => TextureClass::Shadow,
            _ => TextureClass::Layer,
        }
    }
}

/// A layer uploaded as its distinct 16 x 16 tiles and a table of them (tiles.rs): the whole layer is `width` x
/// `height`. Its layer records carry that size (uber.frag.glsl kindLayer reads the table, then the tile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tiled {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default)]
pub struct TextureUpload {
    pub id: TextureId,
    pub revision: u64,
    pub format: TextureFormat,
    pub levels: Vec<TextureLevel>,
    pub class: TextureClass,
    /// The one level is the tiled layer's (RGBA8)
    pub tiled: Option<Tiled>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendMode {
    #[default]
    Premultiplied,
    /// Straight image RGB into a CanvasGroup; alpha remains source-over.
    Image,
}

#[derive(Clone, Debug, Default)]
pub struct DrawBatch {
    pub record_offsets: Vec<u32>,
    pub image_slots: [Option<TextureId>; IMAGE_SLOTS],
    pub glyphs: Option<TextureId>,
    pub layer: Option<TextureId>,
    pub lut: Option<TextureId>,
    pub blend: BlendMode,
    pub scissor: Option<[u32; 4]>,
}

#[derive(Clone, Debug)]
pub struct TextureCopy {
    pub source: TextureId,
    pub destination: TextureId,
    pub source_origin: [u32; 2],
    pub destination_origin: [u32; 2],
    pub extent: [u32; 2],
}

#[derive(Clone, Debug)]
pub struct RenderPass {
    pub target: TextureId,
    pub width: u32,
    pub height: u32,
    /// None preserves target contents; values are already premultiplied bytes.
    pub clear: Option<[u8; 4]>,
    pub batches: Vec<DrawBatch>,
    pub copies_after: Vec<TextureCopy>,
}

#[derive(Clone, Debug, Default)]
pub struct RenderPacket {
    pub width: u32,
    pub height: u32,
    /// Texels 0..64 hold the exact float32 byte/255 lookup table.
    pub texels: Vec<[f32; 4]>,
    /// Dependency order: intermediate CanvasGroups precede their consumers.
    pub passes: Vec<RenderPass>,
    pub textures: Vec<TextureUpload>,
    /// Uploaded resources evicted by the owning CPU cache since the previous packet.
    pub retire_textures: Vec<TextureId>,
    /// The scene is unchanged since the previous packet (DrawPreparer's identity check): this packet
    /// carries no records, and the renderer keeps the frame it drew last. A renderer that did not
    /// draw that frame reports an error (the caller then resets its caches).
    pub unchanged: bool,
}

pub fn byte_float_texels() -> Vec<[f32; 4]> {
    (0..64)
        .map(|i| std::array::from_fn(|j| (i * 4 + j) as f32 / 255.0))
        .collect()
}

/// What [`RenderPacket::pool_targets`] did: the intermediate targets the packet named and their bytes (RGBA8),
/// before and after
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct PooledTargets {
    pub targets: usize,
    pub pooled: usize,
    pub bytes: u64,
    pub pooled_bytes: u64,
}

impl RenderPacket {
    /// Intermediate targets of one size share a texture when one's last reader is drawn before the other is first
    /// drawn into: a CanvasGroup's scratch is free once its texture pass has read it, a nested group's texture once
    /// the outer group's pass has. Passes are drawn in order and a pass that clears its target draws the same into
    /// any texture of that size, so the later target takes the earlier one's id (in its pass, and in every batch
    /// that reads it). A target read before the packet draws into it, first drawn into without a clear, or named
    /// by a copy keeps its own texture.
    pub fn pool_targets(&mut self) -> PooledTargets {
        struct Life {
            id: TextureId,
            size: [u32; 2],
            first: usize,
            last: usize,
            pinned: bool,
        }
        let mut lives: Vec<Life> = Vec::new();
        let mut index: rustc_hash::FxHashMap<TextureId, usize> = Default::default();
        let targets: rustc_hash::FxHashSet<TextureId> = self.passes.iter().map(|pass| pass.target).filter(|id| *id != FRAME_TARGET).collect();
        if targets.len() < 2 {
            let bytes = self.passes.iter().filter(|pass| targets.contains(&pass.target)).map(|pass| u64::from(pass.width) * u64::from(pass.height) * 4).max().unwrap_or(0);
            return PooledTargets { targets: targets.len(), pooled: targets.len(), bytes, pooled_bytes: bytes };
        }
        let mut pinned: rustc_hash::FxHashSet<TextureId> = Default::default();
        for (at, pass) in self.passes.iter().enumerate() {
            for id in pass.batches.iter().flat_map(|batch| batch.image_slots.iter().copied().chain([batch.glyphs, batch.layer, batch.lut]).flatten()) {
                if !targets.contains(&id) {
                    continue;
                }
                match index.get(&id) {
                    Some(&life) => lives[life].last = at,
                    // (read before it is drawn into: its pixels are an earlier packet's)
                    None => {
                        pinned.insert(id);
                    }
                }
            }
            if pass.target != FRAME_TARGET {
                match index.get(&pass.target) {
                    Some(&life) => {
                        lives[life].last = at;
                        lives[life].pinned |= lives[life].size != [pass.width, pass.height];
                    }
                    None => {
                        index.insert(pass.target, lives.len());
                        lives.push(Life { id: pass.target, size: [pass.width, pass.height], first: at, last: at, pinned: pass.clear.is_none() });
                    }
                }
            }
            for copy in &pass.copies_after {
                pinned.extend([copy.source, copy.destination]);
            }
        }
        for life in &mut lives {
            life.pinned |= pinned.contains(&life.id);
        }
        // In the order they are first drawn into: each takes the texture of the same size that was free the longest
        let mut free: Vec<(TextureId, [u32; 2], usize)> = Vec::new();
        let mut renamed: rustc_hash::FxHashMap<TextureId, TextureId> = Default::default();
        let mut stats = PooledTargets { targets: lives.len(), ..Default::default() };
        for life in &lives {
            let bytes = u64::from(life.size[0]) * u64::from(life.size[1]) * 4;
            stats.bytes += bytes;
            if life.pinned {
                stats.pooled += 1;
                stats.pooled_bytes += bytes;
                continue;
            }
            match free.iter_mut().find(|(_, size, last)| *size == life.size && *last < life.first) {
                Some((texture, _, last)) => {
                    renamed.insert(life.id, *texture);
                    *last = life.last;
                }
                None => {
                    free.push((life.id, life.size, life.last));
                    stats.pooled += 1;
                    stats.pooled_bytes += bytes;
                }
            }
        }
        if renamed.is_empty() {
            return stats;
        }
        let rename = |id: &mut TextureId| {
            if let Some(texture) = renamed.get(id) {
                *id = *texture;
            }
        };
        for pass in &mut self.passes {
            rename(&mut pass.target);
            for batch in &mut pass.batches {
                batch.image_slots.iter_mut().flatten().for_each(rename);
                [&mut batch.glyphs, &mut batch.layer, &mut batch.lut].into_iter().flatten().for_each(rename);
            }
        }
        stats
    }
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    fn pass(target: u64, size: [u32; 2], reads: &[u64]) -> RenderPass {
        let batches = reads
            .iter()
            .map(|&id| {
                let mut batch = DrawBatch::default();
                batch.image_slots[0] = Some(TextureId(id));
                batch
            })
            .collect();
        RenderPass { target: TextureId(target), width: size[0], height: size[1], clear: Some([0; 4]), batches, copies_after: vec![] }
    }

    fn shape(packet: &RenderPacket) -> Vec<(u64, Vec<u64>)> {
        packet.passes.iter().map(|pass| (pass.target.0, pass.batches.iter().filter_map(|batch| batch.image_slots[0]).map(|id| id.0).collect())).collect()
    }

    /// A pass reads what the passes before it drew for it, whatever textures the targets share: each pass's
    /// reads, followed back to the pass that last drew into that texture, are the reads of the packet as given
    fn sources(packet: &RenderPacket) -> Vec<Vec<usize>> {
        let mut writer: rustc_hash::FxHashMap<TextureId, usize> = Default::default();
        let mut out = Vec::new();
        for (at, pass) in packet.passes.iter().enumerate() {
            out.push(pass.batches.iter().filter_map(|batch| batch.image_slots[0]).filter_map(|id| writer.get(&id).copied()).collect());
            assert!(pass.batches.iter().all(|batch| batch.image_slots[0] != Some(pass.target)), "pass {at} reads its own target");
            writer.insert(pass.target, at);
        }
        out
    }

    #[test]
    fn targets_share_a_texture_once_their_readers_are_drawn() {
        // Two groups, each a scratch (2) read by its texture pass (3), both textures read by the frame; a third
        // group of another size
        let mut packet = RenderPacket {
            passes: vec![
                pass(2, [64, 32], &[]),
                pass(3, [64, 32], &[2]),
                pass(4, [64, 32], &[]),
                pass(5, [64, 32], &[4]),
                pass(6, [10, 10], &[]),
                pass(7, [64, 32], &[6]),
                pass(0, [200, 100], &[3, 5, 7]),
            ],
            ..Default::default()
        };
        let before = sources(&packet);
        let stats = packet.pool_targets();
        // The second scratch takes the first's texture (free once pass 3 has drawn), and so does the third group's
        // texture once pass 5 has read it; the first two textures are read by the frame and stay apart; the
        // 10 x 10 scratch shares with nothing
        assert_eq!(shape(&packet), [(2, vec![]), (3, vec![2]), (2, vec![]), (5, vec![2]), (6, vec![]), (2, vec![6]), (0, vec![3, 5, 2])]);
        assert_eq!(sources(&packet), before);
        assert_eq!(stats, PooledTargets { targets: 6, pooled: 4, bytes: 5 * 64 * 32 * 4 + 400, pooled_bytes: 3 * 64 * 32 * 4 + 400 });
    }

    #[test]
    fn a_target_still_to_be_read_keeps_its_texture() {
        // A nested group: the inner texture (2) is read by the outer scratch pass (3), which the outer texture (4)
        // reads: 4 takes 2's texture (3 has read it) and keeps it to the frame; the next group's scratch (5) takes
        // 3's, and its texture (6), drawn while 5 is read, none
        let mut packet = RenderPacket {
            passes: vec![pass(2, [8, 8], &[]), pass(3, [8, 8], &[2]), pass(4, [8, 8], &[3]), pass(5, [8, 8], &[]), pass(6, [8, 8], &[5]), pass(0, [50, 50], &[4, 6])],
            ..Default::default()
        };
        let before = sources(&packet);
        packet.pool_targets();
        assert_eq!(shape(&packet), [(2, vec![]), (3, vec![2]), (2, vec![3]), (3, vec![]), (6, vec![3]), (0, vec![2, 6])]);
        assert_eq!(sources(&packet), before);

        // Read before it is drawn into (an earlier packet's pixels), drawn into without a clear, or copied: not shared
        let mut kept = RenderPacket { passes: vec![pass(2, [8, 8], &[]), pass(3, [8, 8], &[2, 9]), pass(9, [8, 8], &[]), pass(0, [50, 50], &[3, 9])], ..Default::default() };
        kept.pool_targets();
        assert_eq!(shape(&kept), [(2, vec![]), (3, vec![2, 9]), (9, vec![]), (0, vec![3, 9])]);
        let mut unclear = RenderPacket { passes: vec![pass(2, [8, 8], &[]), pass(3, [8, 8], &[2]), pass(4, [8, 8], &[]), pass(0, [50, 50], &[3, 4])], ..Default::default() };
        unclear.passes[2].clear = None;
        unclear.pool_targets();
        assert_eq!(shape(&unclear)[2].0, 4);
        let mut copied = RenderPacket { passes: vec![pass(2, [8, 8], &[]), pass(3, [8, 8], &[2]), pass(4, [8, 8], &[]), pass(0, [50, 50], &[3, 4])], ..Default::default() };
        copied.passes[1].copies_after.push(TextureCopy { source: TextureId(2), destination: TextureId(40), source_origin: [0; 2], destination_origin: [0; 2], extent: [8, 8] });
        copied.pool_targets();
        assert_eq!(shape(&copied)[2].0, 4);
    }

    #[test]
    fn random_packets_read_what_they_read_before() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut shared = 0;
        for _ in 0..500 {
            // Each pass draws into a new target of one of three sizes and reads some earlier targets (each read
            // once or more, by any later pass); the frame reads a few
            let count = 2 + (next() % 14) as usize;
            let mut passes = Vec::new();
            for at in 0..count {
                let reads: Vec<u64> = (0..at).filter(|_| next() % 4 == 0).map(|earlier| earlier as u64 + 2).collect();
                passes.push(pass(at as u64 + 2, [[8, 8], [16, 8], [8, 16]][(next() % 3) as usize], &reads));
            }
            let frame: Vec<u64> = (0..count).filter(|_| next() % 3 == 0).map(|at| at as u64 + 2).collect();
            passes.push(pass(0, [100, 100], &frame));
            let mut packet = RenderPacket { passes, ..Default::default() };
            let before = sources(&packet);
            let stats = packet.pool_targets();
            assert_eq!(sources(&packet), before);
            let textures: rustc_hash::FxHashSet<TextureId> = packet.passes.iter().map(|pass| pass.target).filter(|id| *id != FRAME_TARGET).collect();
            assert_eq!((stats.targets, stats.pooled), (count, textures.len()));
            shared += count - textures.len();
        }
        assert!(shared > 500, "{shared} targets shared a texture");
    }
}
