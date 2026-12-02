//! Studio's measured image sampling (notes/images.md "Measured rules" and "The GPU's filter arithmetic"): 8-bit
//! texel weights split level by level ([`level_weights`]), a 16-bit result ([`filtered`]), trilinear with the LOD's
//! fraction truncated to 8 bits and the footprint length of [`footprint_length`], 2:1 mips horizontal pass first,
//! Pixelated = nearest mip round(LOD) and nearest texel (an exact boundary picks the lower texel).
pub use super::geometry::{alpha8, gpu8, premultiply as premultiply_bytes, quantize, snap_device};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug)]
pub struct MipLevel {
    pub width: usize,
    pub height: usize,
    /// Straight RGBA8, including RGB in transparent texels.
    pub data: Arc<[u8]>,
}

/// A texture's levels as Studio samples it: an EditableImage's content has no mip chain (asset_levels)
pub fn asset_levels(asset: &crate::assets::TextureAsset) -> Vec<MipLevel> {
    let mut levels = texture_levels(asset.width as usize, asset.height as usize, asset.rgba.clone());
    if editable_image(&asset.id.0) {
        levels.truncate(1);
    }
    levels
}
/// Whether an image URI names an EditableImage's pixels (the engine writes them to
/// <state dir>/editable-images/<process>-<n>.png). Studio 0.747 draws such content from its one level:
/// minified, turned or not, it aliases where an asset's texture blends its mips (64 x 64 texels over 48 px:
/// 2,482 px over 2 levels with a mip chain, 0 without; fixtures/image-probe-editable.luau)
pub fn editable_image(uri: &str) -> bool {
    uri.rsplit_once('/')
        .is_some_and(|(dir, file)| dir.ends_with("/editable-images") && file.ends_with(".png"))
}
pub fn texture_levels(width: usize, height: usize, data: Arc<[u8]>) -> Vec<MipLevel> {
    if width == 0
        || height == 0
        || width.checked_mul(height).and_then(|n| n.checked_mul(4)) != Some(data.len())
    {
        return Vec::new();
    }
    let mut levels = vec![MipLevel {
        width,
        height,
        data,
    }];
    while levels.last().is_some_and(|l| l.width > 1 || l.height > 1) {
        // Measured: a level with both sides even averages texel pairs rounding half up ((a + b + 1) >> 1:
        // 1000 x 1000 / 1024 x 1024 icons bit-exact), the horizontal pass first; a level with an odd side takes
        // the floored 2-tap path on both axes, the vertical pass first, whose even axis rounds down
        // ((a + b) >> 1: an item grid's 442 x 677 icon 236 -> 2 px > 2). Every texel of every level of three
        // semi-transparent textures with odd levels and an even one read back from a 0.747 client
        // (notes/images.md "Tenth round")
        let last = levels.last().unwrap();
        let even = last.width % 2 == 0 && last.height % 2 == 0;
        let next = if even {
            halve(&halve(last, true, 1), false, 1)
        } else {
            halve(&halve(last, false, 0), true, 0)
        };
        levels.push(next);
    }
    levels
}

/// Where an odd side's 2-tap reduction samples output texel `k` (n source texels into m = n / 2): the
/// source texel below and the 8-bit weight of the next one. The client steps n / m in 16.16 fixed point,
/// truncated, from the first output texel's centre: (k + 1/2) step - 1/2 (the exact n / m put 1,119 of a
/// 473 x 287 level's 33,748 texels a level off; the fixed step none)
fn odd_tap(k: usize, n: usize, m: usize) -> (usize, u32) {
    let step = ((n as u64) << 16) / m as u64;
    let p = k as u64 * step + step / 2 - (1 << 15);
    ((p >> 16) as usize, ((p & 0xFFFF) >> 8) as u32)
}

fn halve(level: &MipLevel, horizontal: bool, round_up: u16) -> MipLevel {
    let (w, h) = (level.width, level.height);
    let n = if horizontal { w } else { h };
    if n <= 1 {
        return level.clone();
    }
    let m = n / 2;
    let even = n == m * 2;
    let (nw, nh) = if horizontal { (m, h) } else { (w, m) };
    let mut out = vec![0; nw * nh * 4];
    for k in 0..m {
        let (a0, a1, weight) = if even {
            (2 * k, 2 * k + 1, 0)
        } else {
            let (i, weight) = odd_tap(k, n, m);
            (i, (i + 1).min(n - 1), weight)
        };
        for line in 0..if horizontal { h } else { w } {
            let a = (if horizontal {
                line * w + a0
            } else {
                a0 * w + line
            }) * 4;
            let b = (if horizontal {
                line * w + a1
            } else {
                a1 * w + line
            }) * 4;
            let o = (if horizontal {
                line * nw + k
            } else {
                k * nw + line
            }) * 4;
            for c in 0..4 {
                out[o + c] = if even {
                    ((level.data[a + c] as u16 + level.data[b + c] as u16 + round_up) / 2) as u8
                } else {
                    // The 2-tap weight has 8 bits, floored, and the blend is floored (measured on minified
                    // 473 x 287 and 1920 x 1080 textures: tools/studio/corner-probe-texture.luau 16 -> 14 px,
                    // fixtures/image-probe-snap 29 -> 6, image-probe-fit 4 -> 0; rounding the weight or the blend
                    // is worse)
                    let (x, y) = (level.data[a + c] as u32, level.data[b + c] as u32);
                    ((x * (256 - weight) + y * weight) >> 8) as u8
                };
            }
        }
    }
    MipLevel {
        width: nw,
        height: nh,
        data: out.into(),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SamplingGrid {
    pub off_x: f64,
    pub off_y: f64,
    pub span_x: f64,
    pub span_y: f64,
}
impl SamplingGrid {
    pub fn pixels(width: usize, height: usize) -> Self {
        Self {
            off_x: 0.5,
            off_y: 0.5,
            span_x: width as f64,
            span_y: height as f64,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SampleQuad {
    pub u0: f64,
    pub v0: f64,
    pub u1: f64,
    pub v1: f64,
    pub lod: f64,
    pub wrap: bool,
    pub pixelated: bool,
}

fn fix_index(i: f64, size: usize, wrap: bool) -> usize {
    if wrap {
        ((i % size as f64 + size as f64) % size as f64) as usize
    } else {
        i.max(0.0).min(size.saturating_sub(1) as f64) as usize
    }
}

fn bilinear_tap_at(scaled: f64, size: usize, wrap: bool) -> [f32; 4] {
    let s = scaled - 0.5;
    let mut base = s.floor();
    let mut weight = ((s - base) * 256.0 + 0.5).floor();
    if weight == 256.0 {
        base += 1.0;
        weight = 0.0;
    }
    [
        fix_index(base, size, wrap) as f32,
        fix_index(base + 1.0, size, wrap) as f32,
        weight as f32,
        0.0,
    ]
}

/// Packed GPU-compatible [first index, second index, weight/256 numerator, 0].
pub fn taps(
    pixelated: bool,
    count: usize,
    t0: f64,
    t1: f64,
    size: usize,
    wrap: bool,
    off: f64,
    span: f64,
) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0; 4]; count];
    if size == 0 || span == 0.0 {
        return out;
    }
    for (i, tap) in out.iter_mut().enumerate() {
        let s = (t0 + (i as f64 + off) / span * (t1 - t0)) * size as f64;
        if pixelated {
            tap[0] = fix_index(s.ceil() - 1.0, size, wrap) as f32;
        } else {
            *tap = bilinear_tap_at(s, size, wrap);
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TapKey {
    pixelated: bool,
    count: usize,
    size: usize,
    wrap: bool,
    values: [u64; 4],
}
struct TapBlock {
    data: Arc<[[f32; 4]]>,
    used: u64,
    bytes: usize,
}
pub struct TapCache {
    blocks: HashMap<TapKey, TapBlock>,
    bytes: usize,
    clock: u64,
}
impl Default for TapCache {
    fn default() -> Self {
        Self {
            blocks: HashMap::new(),
            bytes: 0,
            clock: 0,
        }
    }
}
impl TapCache {
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.bytes = 0;
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn get(
        &mut self,
        pixelated: bool,
        count: usize,
        t0: f64,
        t1: f64,
        size: usize,
        wrap: bool,
        off: f64,
        span: f64,
    ) -> Arc<[[f32; 4]]> {
        self.clock = self.clock.wrapping_add(1);
        let key = TapKey {
            pixelated,
            count,
            size,
            wrap,
            values: [t0.to_bits(), t1.to_bits(), off.to_bits(), span.to_bits()],
        };
        if let Some(block) = self.blocks.get_mut(&key) {
            block.used = self.clock;
            return block.data.clone();
        }
        let data: Arc<[[f32; 4]]> = taps(pixelated, count, t0, t1, size, wrap, off, span).into();
        let bytes = data.len() * 16 + 192;
        const BUDGET: usize = 8 * 1024 * 1024;
        if bytes <= BUDGET {
            while self.bytes + bytes > BUDGET || self.blocks.len() >= 1024 {
                let oldest = *self.blocks.iter().min_by_key(|(_, b)| b.used).unwrap().0;
                self.bytes -= self.blocks.remove(&oldest).unwrap().bytes;
            }
            self.bytes += bytes;
            self.blocks.insert(
                key,
                TapBlock {
                    data: data.clone(),
                    used: self.clock,
                    bytes,
                },
            );
        }
        data
    }
}

/// The GPU's fraction of a mip level (of 256) by the top 8 bits of the footprint length's float32 mantissa: its
/// log2 is this table, not a formula (round(256 log2(1 + (i + 1/2) / 256)) misses 13 of the 256). Read back from this
/// GPU's sampler, the client's, with explicit gradients over 60,000 footprints from 1 to 64 texels a pixel, square and
/// long: each top-8-bit step of the mantissa reads one value, the same for every exponent and shape
/// (notes/images.md "The GPU's filter arithmetic")
const LOD_FRACTION: [u8; 256] = [
    0, 2, 4, 5, 6, 8, 9, 11, 12, 13, 15, 16, 18, 19, 20, 22,
    23, 24, 26, 27, 28, 30, 31, 32, 34, 35, 36, 38, 39, 40, 42, 43,
    44, 45, 47, 48, 49, 50, 52, 53, 54, 55, 57, 58, 59, 60, 62, 63,
    64, 65, 66, 68, 69, 70, 71, 72, 74, 75, 76, 77, 78, 79, 81, 82,
    83, 84, 85, 86, 88, 89, 90, 91, 92, 93, 94, 95, 97, 98, 99, 100,
    101, 102, 103, 104, 105, 106, 107, 109, 110, 111, 112, 113, 114, 115, 116, 117,
    118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133,
    135, 136, 137, 137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149,
    150, 151, 152, 153, 154, 155, 156, 157, 158, 159, 160, 161, 162, 162, 163, 164,
    165, 166, 167, 168, 169, 170, 171, 172, 173, 173, 174, 175, 176, 177, 178, 179,
    180, 181, 181, 182, 183, 184, 185, 186, 187, 188, 188, 189, 190, 191, 192, 193,
    194, 195, 195, 196, 197, 198, 199, 200, 200, 201, 202, 203, 204, 205, 205, 206,
    207, 208, 209, 210, 210, 211, 212, 213, 214, 214, 215, 216, 217, 218, 218, 219,
    220, 221, 222, 222, 223, 224, 225, 226, 226, 227, 228, 229, 229, 230, 231, 232,
    233, 233, 234, 235, 236, 236, 237, 238, 239, 239, 240, 241, 242, 242, 243, 244,
    245, 245, 246, 247, 248, 248, 249, 250, 251, 251, 252, 253, 253, 254, 255, 255,
];
/// The level below a footprint of 2^`lod` texels a pixel and the 8-bit fraction of the next one the GPU blends in:
/// the footprint's float32 exponent and [`LOD_FRACTION`] of its mantissa (an explicit level, which only tests and
/// tools give, would be truncated to 8 bits instead). The level is clamped to the chain
pub fn mip_levels(count: usize, lod: f64) -> (usize, u16) {
    let last = count.saturating_sub(1);
    if lod.is_nan() || lod <= 0.0 || last == 0 {
        return (0, 0);
    }
    let bits = (lod.exp2() as f32).to_bits();
    let l0 = ((bits >> 23) as i32 - 127).max(0) as usize;
    let f = LOD_FRACTION[((bits >> 15) & 255) as usize] as u16;
    if l0 >= last { (last, 0) } else { (l0, f) }
}
/// A level as the record of a turned image carries it to the shader: the level below and its fraction exactly
/// (uber.frag.glsl sampleAt reads them back), the footprint being 2^`lod` texels a pixel
pub fn quantized_lod(lod: f64) -> f64 {
    let (l0, f) = mip_levels(usize::MAX, lod);
    l0 as f64 + f as f64 / 256.0
}
pub fn pixelated_level(count: usize, lod: f64) -> usize {
    ((lod.max(0.0) + 0.5).floor() as usize).min(count.saturating_sub(1))
}
/// The GPU's length of a texture coordinate's change (a, b) over a pixel: the longer side plus 11/32 of the
/// shorter (footprint_length)
pub fn derivative_length(a: f64, b: f64) -> f64 {
    a.abs().max(b.abs()) + 0.34375 * a.abs().min(b.abs())
}
/// 11/16, the weight of the two diagonals in footprint_length
pub const FOOTPRINT_DIAGONAL: f64 = 0.6875;
/// Texels a pixel spans along the longer axis of its footprint, whose log2 is the mip level: `x` and `y` are
/// the texture coordinates' changes (in texels) over one pixel across and down. The GPU takes the longest of
/// four directions: across, down, and the two diagonals x + y and x - y at 11/16 (for 1 / sqrt 2), each by
/// derivative_length. Measured on Studio 0.747 with a 16 x 16 texture of one opaque row over clear ones, whose
/// first half texel reads the level directly (fixtures/image-probe-rotlod.luau: 151 readings at 14 angles and
/// 14 shapes from square to 1:19, within 0.016 of a level, the eighth bit of the level's fraction being
/// 0.004). The first model, the longer of across and down at 3/8, agreed on square images to 0.02 and read
/// 0.42 of a level low on a thin image turned 45 degrees. An unturned image is unchanged: across and down are
/// its two axes and no diagonal is longer.
pub fn footprint_length(x: [f64; 2], y: [f64; 2]) -> f64 {
    derivative_length(x[0], x[1])
        .max(derivative_length(y[0], y[1]))
        .max(FOOTPRINT_DIAGONAL * derivative_length(x[0] + y[0], x[1] + y[1]))
        .max(FOOTPRINT_DIAGONAL * derivative_length(x[0] - y[0], x[1] - y[1]))
}
/// [`footprint_length`] of a turned quad as the GPU takes it: each change a float32 with 9 fraction bits, truncated
/// (explicit gradients turned at random: 97 % of 60,000 levels exact against 77 % unrounded; image-rotation's pixels
/// unlike a client's 5,513 -> 1,255 at 1x; notes/images.md "The GPU's filter arithmetic"). A fringe strip's own level
/// (images.rs rotated_fringe_lod) keeps the exact changes: truncated, image-probe-rotfringe read further from a client
pub fn turned_footprint_length(x: [f64; 2], y: [f64; 2]) -> f64 {
    let nine = |v: f64| f32::from_bits((v as f32).to_bits() & !((1 << 14) - 1)) as f64;
    footprint_length(x.map(nine), y.map(nine))
}
/// The weights, of 256 in all over a sample's texels, of the four texels of one mip level whose share is `g` (256
/// for one level; 256 - f and f for the two of a trilinear sample), from the 8-bit weights `wx` and `wy` of its right
/// column and bottom row: [top left, top right, bottom left, bottom right]. The GPU splits the share by column, then
/// each column by row, rounding one part of each split (halves up) and giving the other the rest: the right column
/// takes round(g wx / 256), the left column's top texel round(left (256 - wy) / 256), the right column's bottom
/// texel round(right wy / 256). Read back from this GPU's sampler, the client's: 200,000 random 2D samples and
/// 100,000 trilinear ones match bit for bit, where exact products (the former model) matched 4 % and 1 %
/// (notes/images.md "The GPU's filter arithmetic")
#[inline(always)]
pub fn level_weights(g: i32, wx: i32, wy: i32) -> [i32; 4] {
    let right = (g * wx + 128) >> 8;
    let left = g - right;
    let top_left = (left * (256 - wy) + 128) >> 8;
    let bottom_right = (right * wy + 128) >> 8;
    [top_left, right - bottom_right, left - top_left, bottom_right]
}
const INV_65535: f64 = 1.0 / 65535.0;

const BYTE_F32: [f32; 256] = {
    let mut table = [0.0f32; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = (i as f64 / 255.0) as f32;
        i += 1;
    }
    table
};

/// The filtered value of a sample whose texels weigh `sum` (bytes times [`level_weights`], 256 in all): the GPU's
/// filter returns a 16-bit unorm, round(257 sum / 256) / 65535 (a texel centre is exactly its byte / 255)
#[inline(always)]
pub fn filtered(sum: i32) -> f32 {
    ((((sum as u32) * 257 + 128) >> 8) as f64 * INV_65535) as f32
}

fn level_sum(level: &MipLevel, x: [f32; 4], y: [f32; 4], g: i32, channel: usize) -> i32 {
    let (xa, xb, ya, yb) = (x[0] as usize, x[1] as usize, y[0] as usize, y[1] as usize);
    let w = level_weights(g, x[2] as i32, y[2] as i32);
    let at = |x: usize, y: usize| level.data[(y * level.width + x) * 4 + channel] as i32;
    at(xa, ya) * w[0] + at(xb, ya) * w[1] + at(xa, yb) * w[2] + at(xb, yb) * w[3]
}

/// Pixel regions at least this large are sampled on the shared worker pool.
pub(crate) const PARALLEL_PIXELS: usize = 8192;
/// Pixels of one queued layer's job (on the raster pool already) past which its rows run in parallel
/// too: the frame's layers are rasterized in parallel, but a frame with a few large ones (a full-screen
/// gradient resized every frame) otherwise waits on the largest alone
pub(crate) const NESTED_PARALLEL_PIXELS: usize = 16 * PARALLEL_PIXELS;
/// Whether work over `pixels` independent pixels splits into parallel rows here
pub(crate) fn parallel_rows(pixels: usize) -> bool {
    pixels >= if rayon::current_thread_index().is_none() { PARALLEL_PIXELS } else { NESTED_PARALLEL_PIXELS }
}

/// Sampling preserves float32 write boundaries and 12-bit texture truncation.
pub fn sample_quad(
    levels: &[MipLevel],
    width: usize,
    height: usize,
    quad: SampleQuad,
    grid: SamplingGrid,
    cache: &mut TapCache,
) -> Vec<f32> {
    sample_quad_region(
        levels,
        width,
        height,
        quad,
        grid,
        cache,
        [0, 0, width, height],
    )
}

/// Region uses original quad pixel indices. Full tap arrays preserve the exact floating
/// point evaluation and mip selection of sample_quad; only unused pixels are skipped.
pub fn sample_quad_region(
    levels: &[MipLevel],
    width: usize,
    height: usize,
    quad: SampleQuad,
    grid: SamplingGrid,
    cache: &mut TapCache,
    region: [usize; 4],
) -> Vec<f32> {
    let [x0, y0, x1, y1] = region;
    assert!(x0 <= x1 && x1 <= width && y0 <= y1 && y1 <= height);
    let stride = x1 - x0;
    let mut out = vec![0.0; stride * (y1 - y0) * 4];
    if out.is_empty() {
        return out;
    }
    if levels.is_empty() {
        return out;
    }
    let (l0, fraction) = if quad.pixelated {
        (pixelated_level(levels.len(), quad.lod), 0)
    } else {
        mip_levels(levels.len(), quad.lod)
    };
    let level = &levels[l0];
    let xs = cache.get(
        quad.pixelated,
        width,
        quad.u0,
        quad.u1,
        level.width,
        quad.wrap,
        grid.off_x,
        grid.span_x,
    );
    let ys = cache.get(
        quad.pixelated,
        height,
        quad.v0,
        quad.v1,
        level.height,
        quad.wrap,
        grid.off_y,
        grid.span_y,
    );
    let second = if fraction > 0 {
        let l = &levels[l0 + 1];
        Some((
            l,
            cache.get(
                false,
                width,
                quad.u0,
                quad.u1,
                l.width,
                quad.wrap,
                grid.off_x,
                grid.span_x,
            ),
            cache.get(
                false,
                height,
                quad.v0,
                quad.v1,
                l.height,
                quad.wrap,
                grid.off_y,
                grid.span_y,
            ),
        ))
    } else {
        None
    };
    if quad.pixelated {
        let col_x: Vec<usize> = (x0..x1).map(|i| xs[i][0] as usize * 4).collect();
        let row_stride = level.width * 4;
        let data: &[u8] = &level.data;
        let fill_row = |j: usize, row: &mut [f32]| {
            let row_base = ys[j][0] as usize * row_stride;
            let row_data = &data[row_base..row_base + row_stride];
            for (&cx, out) in col_x.iter().zip(row.chunks_exact_mut(4)) {
                let p = &row_data[cx..cx + 4];
                out[0] = BYTE_F32[p[0] as usize];
                out[1] = BYTE_F32[p[1] as usize];
                out[2] = BYTE_F32[p[2] as usize];
                out[3] = BYTE_F32[p[3] as usize];
            }
        };
        if rayon::current_thread_index().is_none() && stride * (y1 - y0) >= PARALLEL_PIXELS {
            use rayon::prelude::*;
            out.par_chunks_mut(stride * 4)
                .enumerate()
                .for_each(|(row, values)| fill_row(y0 + row, values));
        } else {
            for (row, values) in out.chunks_mut(stride * 4).enumerate() {
                fill_row(y0 + row, values);
            }
        }
        return out;
    }
    // Tap tables as byte offsets and hoisted horizontal level weights (column split of level_weights done once
    // per column instead of per pixel); each pixel's texels are weighed by level_weights and converted via filtered.
    struct Col {
        a: usize,
        b: usize,
        left: i32,
        right: i32,
    }
    struct Row {
        a: usize,
        b: usize,
        w: i32,
    }
    let columns = |taps: &[[f32; 4]], g: i32| -> Vec<Col> {
        (x0..x1)
            .map(|i| {
                let right = (g * taps[i][2] as i32 + 128) >> 8;
                Col {
                    a: taps[i][0] as usize * 4,
                    b: taps[i][1] as usize * 4,
                    left: g - right,
                    right,
                }
            })
            .collect()
    };
    let rows_of = |taps: &[[f32; 4]], width: usize| -> Vec<Row> {
        let row_stride = width * 4;
        (y0..y1)
            .map(|j| Row {
                a: taps[j][0] as usize * row_stride,
                b: taps[j][1] as usize * row_stride,
                w: taps[j][2] as i32,
            })
            .collect()
    };
    let f = fraction as i32;
    let (cols0, rows0) = (columns(&xs, 256 - f), rows_of(&ys, level.width));
    let row_stride0 = level.width * 4;
    let tables1 = second
        .as_ref()
        .map(|(l, xx, yy)| (columns(xx, f), rows_of(yy, l.width), &l.data, l.width * 4));
    #[inline(always)]
    fn weigh2(row_a: &[u8], col: &Col) -> [i32; 4] {
        let (pa, pb) = (&row_a[col.a..col.a + 4], &row_a[col.b..col.b + 4]);
        [
            pa[0] as i32 * col.left + pb[0] as i32 * col.right,
            pa[1] as i32 * col.left + pb[1] as i32 * col.right,
            pa[2] as i32 * col.left + pb[2] as i32 * col.right,
            pa[3] as i32 * col.left + pb[3] as i32 * col.right,
        ]
    }
    #[inline(always)]
    fn weigh4(row_a: &[u8], row_b: &[u8], wy: i32, inv_wy: i32, col: &Col) -> [i32; 4] {
        let (pa, pb) = (&row_a[col.a..col.a + 4], &row_a[col.b..col.b + 4]);
        let (pc, pd) = (&row_b[col.a..col.a + 4], &row_b[col.b..col.b + 4]);
        let top_left = (col.left * inv_wy + 128) >> 8;
        let bottom_right = (col.right * wy + 128) >> 8;
        let w0 = top_left;
        let w1 = col.right - bottom_right;
        let w2 = col.left - top_left;
        let w3 = bottom_right;
        [
            pa[0] as i32 * w0 + pb[0] as i32 * w1 + pc[0] as i32 * w2 + pd[0] as i32 * w3,
            pa[1] as i32 * w0 + pb[1] as i32 * w1 + pc[1] as i32 * w2 + pd[1] as i32 * w3,
            pa[2] as i32 * w0 + pb[2] as i32 * w1 + pc[2] as i32 * w2 + pd[2] as i32 * w3,
            pa[3] as i32 * w0 + pb[3] as i32 * w1 + pc[3] as i32 * w2 + pd[3] as i32 * w3,
        ]
    }
    let fill_row = |j: usize, row: &mut [f32]| {
        let r0 = &rows0[j - y0];
        let data0: &[u8] = &level.data;
        let row0_a = &data0[r0.a..r0.a + row_stride0];
        match &tables1 {
            Some((cols1, rows1, data1, row_stride1)) => {
                let r1 = &rows1[j - y0];
                let data1: &[u8] = data1;
                let row0_b = &data0[r0.b..r0.b + row_stride0];
                let row1_a = &data1[r1.a..r1.a + row_stride1];
                let row1_b = &data1[r1.b..r1.b + row_stride1];
                let (wy0, inv_wy0) = (r0.w, 256 - r0.w);
                let (wy1, inv_wy1) = (r1.w, 256 - r1.w);
                for (k, out) in row.chunks_exact_mut(4).enumerate() {
                    let p0 = if wy0 == 0 { weigh2(row0_a, &cols0[k]) } else { weigh4(row0_a, row0_b, wy0, inv_wy0, &cols0[k]) };
                    let p1 = if wy1 == 0 { weigh2(row1_a, &cols1[k]) } else { weigh4(row1_a, row1_b, wy1, inv_wy1, &cols1[k]) };
                    out[0] = filtered(p0[0] + p1[0]);
                    out[1] = filtered(p0[1] + p1[1]);
                    out[2] = filtered(p0[2] + p1[2]);
                    out[3] = filtered(p0[3] + p1[3]);
                }
            }
            None if r0.w == 0 => {
                for (col, out) in cols0.iter().zip(row.chunks_exact_mut(4)) {
                    let p0 = weigh2(row0_a, col);
                    out[0] = filtered(p0[0]);
                    out[1] = filtered(p0[1]);
                    out[2] = filtered(p0[2]);
                    out[3] = filtered(p0[3]);
                }
            }
            None => {
                let row0_b = &data0[r0.b..r0.b + row_stride0];
                let (wy0, inv_wy0) = (r0.w, 256 - r0.w);
                for (col, out) in cols0.iter().zip(row.chunks_exact_mut(4)) {
                    let p0 = weigh4(row0_a, row0_b, wy0, inv_wy0, col);
                    out[0] = filtered(p0[0]);
                    out[1] = filtered(p0[1]);
                    out[2] = filtered(p0[2]);
                    out[3] = filtered(p0[3]);
                }
            }
        }
    };
    // Rows are independent and evaluated with the same arithmetic in either order.
    // Within a worker (a queued layer's job) rows stay on that thread
    if rayon::current_thread_index().is_none() && stride * (y1 - y0) >= PARALLEL_PIXELS {
        use rayon::prelude::*;
        out.par_chunks_mut(stride * 4)
            .enumerate()
            .for_each(|(row, values)| fill_row(y0 + row, values));
    } else {
        for (row, values) in out.chunks_mut(stride * 4).enumerate() {
            fill_row(y0 + row, values);
        }
    }
    out
}

pub fn sample_at(
    levels: &[MipLevel],
    u: f64,
    v: f64,
    lod: f64,
    wrap: bool,
    pixelated: bool,
) -> [f32; 4] {
    if levels.is_empty() {
        return [0.0; 4];
    }
    let (l0, f) = if pixelated {
        (pixelated_level(levels.len(), lod), 0)
    } else {
        mip_levels(levels.len(), lod)
    };
    if pixelated {
        let level = &levels[l0];
        let x = fix_index((u * level.width as f64).ceil() - 1.0, level.width, wrap);
        let y = fix_index((v * level.height as f64).ceil() - 1.0, level.height, wrap);
        let base = (y * level.width + x) * 4;
        return std::array::from_fn(|c| BYTE_F32[level.data[base + c] as usize]);
    }
    let weighed = |level: &MipLevel, g: i32, c: usize| {
        let x = bilinear_tap_at(u * level.width as f64, level.width, wrap);
        let y = bilinear_tap_at(v * level.height as f64, level.height, wrap);
        level_sum(level, x, y, g, c)
    };
    std::array::from_fn(|c| {
        let f = f as i32;
        let near = weighed(&levels[l0], 256 - f, c);
        filtered(if f > 0 { near + weighed(&levels[l0 + 1], f, c) } else { near })
    })
}

#[cfg(test)]
mod mip_chain_tests {
    use super::*;

    /// notes/images.md "Tenth round": a client reduces an odd side with a 2-tap sample whose place steps n / m in
    /// 16.16 fixed point, truncated. Over 147 texels (an odd level of a 2,352 px sprite sheet) the exact place of
    /// output texel 36 is source texel 73 itself; the fixed step puts it 1/65536 below, 255/256 of the way from
    /// texel 72, which a client read back as a level one darker there
    #[test]
    fn an_odd_side_steps_in_sixteen_bit_fixed_point() {
        assert_eq!(odd_tap(36, 147, 73), (72, 255));
        assert_eq!(odd_tap(38, 147, 73), (77, 6));
        assert_eq!(odd_tap(0, 147, 73), (0, 129));
        let mut row = vec![0u8; 147 * 4];
        for (i, texel) in row.chunks_exact_mut(4).enumerate() {
            texel.copy_from_slice(&[if i >= 73 { 255 } else { 0 }, 0, 0, 255]);
        }
        let levels = texture_levels(147, 1, row.into());
        assert_eq!(levels[1].width, 73);
        // (0 x 1 + 255 x 255) >> 8, where the exact place gave texel 73's 255
        assert_eq!(levels[1].data[36 * 4], 254);
    }

    /// A level with an odd side is reduced vertically first, then across (every texel of four textures' chains read
    /// back from a client: notes/images.md "Tenth round"); in one with an even side and an odd one the even axis
    /// takes the same floored 2-tap path
    #[test]
    fn a_level_with_an_odd_side_is_reduced_down_first() {
        for (w, h) in [(5usize, 5usize), (13, 11), (10, 7), (8, 11)] {
            let data: Vec<u8> = (0..w * h * 4).map(|i| ((i * 97 + i / 4 * 31) % 251) as u8).collect();
            let levels = texture_levels(w, h, data.clone().into());
            let level = MipLevel { width: w, height: h, data: data.into() };
            let down_first = halve(&halve(&level, false, 0), true, 0);
            let across_first = halve(&halve(&level, true, 0), false, 0);
            assert_ne!(down_first.data, across_first.data, "the {w} x {h} texture must tell the orders apart");
            assert_eq!(levels[1].data, down_first.data, "{w} x {h}");
        }
    }
}

#[cfg(test)]
mod footprint_tests {
    use super::*;
    /// The level of an image of su x sv texels a pixel along its own axes, turned by `degrees`
    fn level(su: f64, sv: f64, degrees: f64) -> f64 {
        let (c, s) = (degrees.to_radians().cos(), degrees.to_radians().sin());
        footprint_length([su * c, -sv * s], [su * s, sv * c]).log2()
    }
    #[test]
    fn mip_levels_of_turned_images_follow_studio() {
        // fixtures/image-probe-rotlod.luau, Studio 0.747: (texels a px across, down, degrees, level read)
        for (su, sv, degrees, read) in [
            (1.3333, 1.3333, 20., 0.492),
            (1.3333, 1.3333, 45., 0.367),
            (0.0711, 1.3333, 5., 0.406),
            (0.0711, 1.3333, 30., 0.329),
            (0.0711, 1.3333, 45., 0.367),
            (0.6667, 1.3333, 30., 0.392),
            (0.3333, 1.3333, 25., 0.329),
            (1.3333, 0.6667, 60., 0.392),
        ] {
            let rule = level(su, sv, degrees);
            assert!((rule - read).abs() < 0.02, "{su} x {sv} at {degrees}: {rule} for {read}");
        }
        // The longer of across and down alone reads a thin image at 45 degrees 0.4 of a level low
        let (c, s) = (45f64.to_radians().cos(), 45f64.to_radians().sin());
        let old = derivative_length(0.0711 * c, 1.3333 * s).max(derivative_length(0.0711 * s, 1.3333 * c)).log2();
        assert!(old < -0.03);
        // An unturned image keeps the texels a pixel along its longer axis
        assert_eq!(footprint_length([2.5, 0.], [0., 1.25]), 2.5);
        assert_eq!(footprint_length([1.5, 0.], [0., 1.5]), 1.5);
    }
    #[test]
    fn editable_images_have_one_level() {
        assert!(editable_image("file://C:/state/editable-images/52596-4.png"));
        assert!(!editable_image("rbxasset://textures/ui/Motor.png"));
        assert!(!editable_image("file://C:/art/editable-images.png"));
        let asset = |uri: &str| crate::assets::TextureAsset {
            id: crate::assets::AssetId(uri.into()),
            width: 4,
            height: 4,
            rgba: vec![255u8; 64].into(),
            coverage: false,
        };
        assert_eq!(asset_levels(&asset("file://C:/state/editable-images/1-0.png")).len(), 1);
        assert_eq!(asset_levels(&asset("rbxasset://textures/ui/Motor.png")).len(), 3);
    }
}

#[cfg(test)]
mod region_tests {
    use super::*;
    #[test]
    fn clipped_regions_match_full_quad_bits() {
        let levels = texture_levels(
            17,
            11,
            (0..17 * 11 * 4)
                .map(|i| ((i * 73 + i / 7) % 256) as u8)
                .collect::<Vec<_>>()
                .into(),
        );
        let mut cache = TapCache::default();
        for pixelated in [false, true] {
            for wrap in [false, true] {
                for flip in [false, true] {
                    for lod in [-1.0, 0.0, 0.49, 1.375, 2.75, 8.0] {
                        for offset in [-19.75, -0.125, 0.5, 13.875] {
                            let quad = SampleQuad {
                                u0: if flip { 1.4 } else { -0.3 },
                                u1: if flip { -0.3 } else { 1.4 },
                                v0: if flip { 1.2 } else { -0.2 },
                                v1: if flip { -0.2 } else { 1.2 },
                                lod,
                                wrap,
                                pixelated,
                            };
                            let grid = SamplingGrid {
                                off_x: offset,
                                off_y: offset * 0.7,
                                span_x: 23.375,
                                span_y: 17.625,
                            };
                            let full = sample_quad(&levels, 23, 19, quad, grid, &mut cache);
                            for region in [
                                [0, 0, 23, 19],
                                [0, 0, 1, 1],
                                [22, 18, 23, 19],
                                [3, 4, 17, 12],
                                [7, 0, 7, 19],
                                [0, 9, 23, 9],
                            ] {
                                let cropped = sample_quad_region(
                                    &levels, 23, 19, quad, grid, &mut cache, region,
                                );
                                let [x0, y0, x1, y1] = region;
                                let expected: Vec<_> = (y0..y1)
                                    .flat_map(|y| {
                                        full[(y * 23 + x0) * 4..(y * 23 + x1) * 4]
                                            .iter()
                                            .map(|v| v.to_bits())
                                    })
                                    .collect();
                                assert_eq!(
                                    cropped.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                                    expected,
                                    "{pixelated} {wrap} {flip} {lod} {offset} {region:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod integer_sampling_tests {
    use super::*;

    /// sample_quad_region's pixels evaluated one by one (level_sum per channel and level, then filtered), for
    /// comparison with its tables
    fn reference(levels: &[MipLevel], w: usize, h: usize, quad: SampleQuad, grid: SamplingGrid) -> Vec<f32> {
        let (l0, fraction) = mip_levels(levels.len(), quad.lod);
        let level = &levels[l0];
        let tx = |l: &MipLevel| taps(false, w, quad.u0, quad.u1, l.width, quad.wrap, grid.off_x, grid.span_x);
        let ty = |l: &MipLevel| taps(false, h, quad.v0, quad.v1, l.height, quad.wrap, grid.off_y, grid.span_y);
        let (xs, ys) = (tx(level), ty(level));
        let second = (fraction > 0).then(|| (&levels[l0 + 1], tx(&levels[l0 + 1]), ty(&levels[l0 + 1])));
        let f = fraction as i32;
        let mut out = vec![0.0; w * h * 4];
        for j in 0..h {
            for i in 0..w {
                for c in 0..4 {
                    let mut sum = level_sum(level, xs[i], ys[j], 256 - f, c);
                    if let Some((l, xx, yy)) = &second {
                        sum += level_sum(l, xx[i], yy[j], f, c);
                    }
                    out[(j * w + i) * 4 + c] = filtered(sum);
                }
            }
        }
        out
    }

    /// The GPU's own answers (this PC's, the client's: notes/images.md "The GPU's filter arithmetic"), one channel:
    /// (level 0's texels top left, top right, bottom left, bottom right, its weights across and down; level 1's the
    /// same; the LOD fraction; the 16-bit value read back). The first two are 2D samples whose weight products sit on
    /// a half (wx wy / 256 = k + 1/2), where the GPU rounds the top left and bottom right weights up; the others are
    /// trilinear. The former model (exact products, 12-bit truncation) read 29,264, 34,191, 40,143, 14,928 and 49,279 (as 16-bit values)
    #[test]
    fn samples_are_weighed_as_the_gpu_weighs_them() {
        type Level = ([i32; 4], i32, i32);
        let cases: [(Level, Level, i32, u32); 5] = [
            (([22, 227, 108, 114], 128, 201), ([0; 4], 0, 0), 0, 29173),
            (([172, 83, 162, 121], 176, 248), ([0; 4], 0, 0), 0, 34229),
            (([96, 219, 250, 225], 108, 16), ([214, 187, 122, 122], 118, 72), 26, 40112),
            (([46, 88, 9, 240], 106, 194), ([88, 36, 255, 162], 245, 33), 234, 14907),
            (([131, 175, 193, 192], 58, 174), ([248, 202, 107, 251], 221, 23), 117, 49318),
        ];
        for ((t0, x0, y0), (t1, x1, y1), f, read) in cases {
            let weigh = |t: [i32; 4], wx, wy, g| -> i32 {
                let w = level_weights(g, wx, wy);
                (0..4).map(|k| t[k] * w[k]).sum()
            };
            let sum = weigh(t0, x0, y0, 256 - f) + weigh(t1, x1, y1, f);
            assert_eq!(filtered(sum), (read as f64 / 65535.0) as f32, "{t0:?} {f}");
        }
        // 2D weights tied on a half: [top left, top right, bottom left, bottom right]
        assert_eq!(level_weights(256, 128, 201), [28, 27, 100, 101]);
        // A texel centre is the byte itself
        assert_eq!(filtered(77 * 256), (77.0f64 / 255.0) as f32);
        // A level's fraction is the GPU's table of the footprint's mantissa: 4 (1 + 61.5 / 256) texels a pixel is level 2
        // and 79 / 256 of level 3, where 256 log2 of the mantissa is 79.6; below a texel a pixel, level 0 alone
        assert_eq!(mip_levels(8, (4.0f64 * (1.0 + 61.5 / 256.0)).log2()), (2, 79));
        assert_eq!(mip_levels(8, 0.5f64.log2()), (0, 0));
    }

    #[test]
    fn integer_sampling_matches_the_f64_formula() {
        let mut seed = 0x2545f4914f6cdd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for case in 0..60 {
            let (tw, th) = (1 + (next() % 97) as usize, 1 + (next() % 61) as usize);
            let data: Vec<u8> = (0..tw * th * 4).map(|_| next() as u8).collect();
            let levels = texture_levels(tw, th, data.into());
            let (w, h) = (1 + (next() % 40) as usize, 1 + (next() % 30) as usize);
            let u0 = (next() % 100) as f64 / 250.0;
            let v0 = (next() % 100) as f64 / 250.0;
            let quad = SampleQuad {
                u0,
                v0,
                u1: u0 + 0.2 + (next() % 100) as f64 / 120.0,
                v1: v0 + 0.2 + (next() % 100) as f64 / 120.0,
                lod: if case % 3 == 0 { 0.0 } else { (next() % 400) as f64 / 100.0 - 0.5 },
                wrap: case % 4 == 1,
                pixelated: false,
            };
            let grid = SamplingGrid {
                off_x: 0.5 + (next() % 7) as f64 / 8.0,
                off_y: 0.5,
                span_x: w as f64 * (0.75 + (next() % 5) as f64 / 8.0),
                span_y: h as f64,
            };
            let expected = reference(&levels, w, h, quad, grid);
            let actual = sample_quad(&levels, w, h, quad, grid, &mut TapCache::default());
            assert_eq!(
                expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                actual.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "case {case}"
            );
        }
    }

    #[test]
    fn filtered_and_glsl_unorm16_match_exact_f64_division() {
        for sum in 0..=255 * 256 {
            let k = ((sum as u32) * 257 + 128) >> 8;
            let expected = (k as f64 / 65535.0) as f32;
            assert_eq!(filtered(sum).to_bits(), expected.to_bits(), "sum={sum}");
        }
        for k in 0u32..=65535 {
            let expected = (k as f64 / 65535.0) as f32;
            assert_eq!((k as f64 * INV_65535) as f32, expected, "k={k}");
            // Pure-bitwise uvec4 formula in uber.frag.glsl::filtered (no bvec4/mix, no branches)
            let hi = (k >> 9).min(1);
            let mid = (k >> 8).min(1) - hi;
            let n = (k * 65537 + (k & mid)) | hi;
            let glsl = (n as f32) * (1.0f32 / 4294967296.0);
            assert_eq!(glsl.to_bits(), expected.to_bits(), "glsl k={k}");
        }
        for b in 0..256usize {
            assert_eq!(BYTE_F32[b].to_bits(), ((b as f64 / 255.0) as f32).to_bits(), "byte={b}");
        }
    }
}
