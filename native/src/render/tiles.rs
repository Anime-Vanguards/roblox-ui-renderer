//! Tiled layers: a layer painted on the CPU is mostly tiles it has many times over (the empty inside of a stroke,
//! the one colour of a fill between its corners, the bands of a gradient along its other axis), so it is uploaded
//! as its distinct 16 x 16 tiles and a table naming each tile's place. The layer record carries the layer's size
//! (scene_draw.rs tile_layers) and the shader reads the table, then the tile (uber.frag.glsl kindLayer): every
//! pixel takes the bytes it took from the whole layer.
//!
//! The texture: the table in its first `ceil(height / 16)` rows, one texel (column, row, 0, 255) of the tile sheet
//! per tile of the layer, row by row; the sheet below it, `columns` tiles wide. A tile at the layer's right or
//! bottom edge is filled out with zeros (never read).

use super::packet::Tiled;

pub const TILE: usize = 16;
const TILE_BYTES: usize = TILE * TILE * 4;

/// A layer is tiled when that leaves out at least this many bytes and at least a quarter of it
const LEAST_BYTES: usize = 1024;

/// The tiled texture of a `width` x `height` RGBA8 layer: (texture width, texture height, bytes), when worth it
pub fn tile(width: u32, height: u32, rgba: &[u8]) -> Option<(Tiled, u32, u32, Vec<u8>)> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() != w * h * 4 || rgba.len() < LEAST_BYTES * 2 {
        return None;
    }
    let (gw, gh) = (w.div_ceil(TILE), h.div_ceil(TILE));
    // The most the texture may hold: three quarters of the layer, and the bytes saved at least LEAST_BYTES
    let budget = (rgba.len() - rgba.len() / 4).min(rgba.len() - LEAST_BYTES);
    let table_bytes = gw * gh * 4;
    if table_bytes + TILE_BYTES > budget {
        return None;
    }
    let most = (budget - table_bytes) / TILE_BYTES;
    // Distinct tiles in the order they are met; `places` finds one by its hash (and a counter where two tiles
    // share a hash: the bytes are compared, never the hash alone)
    let mut unique: Vec<u8> = Vec::new();
    let mut places: rustc_hash::FxHashMap<(u64, u32), u32> = Default::default();
    let mut table: Vec<u32> = Vec::with_capacity(gw * gh);
    let mut scratch = [0u8; TILE_BYTES];
    for gy in 0..gh {
        let rows = (h - gy * TILE).min(TILE);
        for gx in 0..gw {
            let columns = (w - gx * TILE).min(TILE);
            if rows < TILE || columns < TILE {
                scratch = [0u8; TILE_BYTES];
            }
            for y in 0..rows {
                let from = ((gy * TILE + y) * w + gx * TILE) * 4;
                scratch[y * TILE * 4..y * TILE * 4 + columns * 4].copy_from_slice(&rgba[from..from + columns * 4]);
            }
            let hash = tile_hash(&scratch);
            let mut again = 0;
            let index = loop {
                match places.get(&(hash, again)) {
                    Some(&index) if unique[index as usize * TILE_BYTES..(index as usize + 1) * TILE_BYTES] == scratch => break index,
                    Some(_) => again += 1,
                    None => {
                        let index = (unique.len() / TILE_BYTES) as u32;
                        if index as usize >= most {
                            return None;
                        }
                        unique.extend_from_slice(&scratch);
                        places.insert((hash, again), index);
                        break index;
                    }
                }
            };
            table.push(index);
        }
    }
    let count = unique.len() / TILE_BYTES;
    // The sheet: about square, at least as wide as the table, at most 256 tiles each way (a table texel's bytes)
    let columns = ((count as f64).sqrt().ceil() as usize).max(gw.div_ceil(TILE)).clamp(1, 256);
    let sheet_rows = count.div_ceil(columns);
    if sheet_rows > 256 {
        return None;
    }
    let (tw, th) = (columns * TILE, gh + sheet_rows * TILE);
    if tw * th * 4 > budget {
        return None;
    }
    let mut out = vec![0u8; tw * th * 4];
    for (k, &index) in table.iter().enumerate() {
        let at = ((k / gw) * tw + k % gw) * 4;
        out[at..at + 4].copy_from_slice(&[(index as usize % columns) as u8, (index as usize / columns) as u8, 0, 255]);
    }
    for index in 0..count {
        let (cx, cy) = (index % columns, index / columns);
        for y in 0..TILE {
            let at = ((gh + cy * TILE + y) * tw + cx * TILE) * 4;
            out[at..at + TILE * 4].copy_from_slice(&unique[index * TILE_BYTES + y * TILE * 4..index * TILE_BYTES + (y + 1) * TILE * 4]);
        }
    }
    Some((Tiled { width, height }, tw as u32, th as u32, out))
}

fn tile_hash(tile: &[u8; TILE_BYTES]) -> u64 {
    use std::hash::Hasher;
    let mut hasher = rustc_hash::FxHasher::default();
    for word in tile.chunks_exact(8) {
        hasher.write_u64(u64::from_le_bytes(word.try_into().unwrap()));
    }
    hasher.finish()
}

/// Diagnostics (R_INTERFACE_DEBUG_TILES=1): of the layer's tiles, how many there are, how many are one colour, and how
/// many distinct ones are not
pub fn census(width: u32, height: u32, rgba: &[u8]) -> [u32; 3] {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return [0; 3];
    }
    let mut seen: std::collections::HashSet<Vec<u8>> = Default::default();
    let (mut count, mut uniform) = (0, 0);
    for ty in (0..h).step_by(TILE) {
        for tx in (0..w).step_by(TILE) {
            count += 1;
            let first = &rgba[(ty * w + tx) * 4..(ty * w + tx) * 4 + 4];
            let mut tile = Vec::with_capacity(TILE_BYTES);
            let mut same = true;
            for y in ty..(ty + TILE).min(h) {
                let row = &rgba[(y * w + tx) * 4..(y * w + (tx + TILE).min(w)) * 4];
                same &= row.chunks_exact(4).all(|pixel| pixel == first);
                tile.extend_from_slice(row);
            }
            if same {
                uniform += 1;
            } else {
                seen.insert(tile);
            }
        }
    }
    [count, uniform, seen.len() as u32]
}

/// Tests: an upload's layer as painted (width, height, bytes), read out of its tiles as the shader reads them
#[cfg(test)]
pub(crate) fn whole(upload: &super::packet::TextureUpload) -> (u32, u32, Vec<u8>) {
    let level = &upload.levels[0];
    let Some(tiled) = upload.tiled else {
        return (level.width, level.height, level.bytes.to_vec());
    };
    let mut out = Vec::with_capacity((tiled.width * tiled.height * 4) as usize);
    for y in 0..tiled.height {
        for x in 0..tiled.width {
            let [tx, ty] = tiled_texel(&tiled, level.width, &level.bytes, [x, y]);
            let at = ((ty * level.width + tx) * 4) as usize;
            out.extend_from_slice(&level.bytes[at..at + 4]);
        }
    }
    (tiled.width, tiled.height, out)
}

/// The texel of the tiled texture that holds texel `at` of the whole layer (the shader's arithmetic)
#[cfg(test)]
fn tiled_texel(tiled: &Tiled, texture_width: u32, texture: &[u8], at: [u32; 2]) -> [u32; 2] {
    let entry = (((at[1] >> 4) * texture_width + (at[0] >> 4)) * 4) as usize;
    let table_rows = (tiled.height + 15) >> 4;
    [u32::from(texture[entry]) * 16 + (at[0] & 15), table_rows + u32::from(texture[entry + 1]) * 16 + (at[1] & 15)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| pixel(x, y)).collect()
    }

    /// Every texel of the whole layer is in the tiled texture where the shader reads it
    fn same_texels(width: u32, height: u32, rgba: &[u8]) -> Option<(u32, u32)> {
        let (tiled, tw, th, texture) = tile(width, height, rgba)?;
        assert_eq!((tiled.width, tiled.height), (width, height));
        assert_eq!(texture.len(), (tw * th * 4) as usize);
        assert!(texture.len() <= rgba.len() - rgba.len() / 4, "{width}x{height} -> {tw}x{th}");
        for y in 0..height {
            for x in 0..width {
                let [fx, fy] = tiled_texel(&tiled, tw, &texture, [x, y]);
                assert!(fx < tw && fy < th);
                let (whole, kept) = (((y * width + x) * 4) as usize, ((fy * tw + fx) * 4) as usize);
                assert_eq!(rgba[whole..whole + 4], texture[kept..kept + 4], "texel {x},{y} of {width}x{height}");
            }
        }
        Some((tw, th))
    }

    #[test]
    fn a_stroke_ring_keeps_its_edge_tiles() {
        // A 3 px ring with a colour that changes along both axes (a turned gradient), empty inside
        let (w, h) = (700u32, 500u32);
        let rgba = layer(w, h, |x, y| {
            let edge = x.min(w - 1 - x).min(y.min(h - 1 - y));
            if edge < 3 { [(x * 255 / w) as u8, (y * 255 / h) as u8, ((x + y) % 251) as u8, 255] } else { [0; 4] }
        });
        let (tw, th) = same_texels(w, h, &rgba).expect("tiled");
        // 44 x 32 tiles: 148 on the edge and the empty one, of 1408
        assert_eq!((tw, th), (13 * 16, 32 + 12 * 16));
    }

    #[test]
    fn a_gradient_along_one_axis_keeps_one_band_of_tiles() {
        let rgba = layer(640, 480, |_, y| [(y / 2) as u8, 7, 9, 255]);
        let (tw, th) = same_texels(640, 480, &rgba).expect("tiled");
        // 30 distinct tiles (one per tile row), the table 40 x 30
        assert_eq!((tw, th), (96, 30 + 5 * 16));
    }

    #[test]
    fn noise_and_small_layers_are_kept_whole() {
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let noise: Vec<u8> = (0..96 * 64 * 4).map(|_| next() as u8).collect();
        assert!(tile(96, 64, &noise).is_none());
        assert!(tile(16, 16, &vec![7; 16 * 16 * 4]).is_none());
        // (half the tiles distinct: more than three quarters with the table)
        let half = layer(256, 256, |x, y| if x < 208 { [(x * 7 + y * 13) as u8, (x ^ y) as u8, (x * y) as u8, 255] } else { [0; 4] });
        assert!(tile(256, 256, &half).is_none());
    }

    #[test]
    fn random_layers_tile_to_the_same_texels() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut tiled = 0;
        for _ in 0..200 {
            // Sizes that are and are not multiples of the tile; blocks of a few values with noise in some
            let (w, h) = (40 + (next() % 200) as u32, 40 + (next() % 200) as u32);
            let block = 8 + (next() % 40) as u32;
            let noisy = next() % 4;
            let values: Vec<u8> = (0..64).map(|_| (next() % 3) as u8 * 40).collect();
            let noise: Vec<u8> = (0..(w * h) as usize).map(|_| next() as u8).collect();
            let rgba = layer(w, h, |x, y| {
                let cell = ((x / block) + (y / block) * 7) as usize % 64;
                if (cell as u64) % 4 < noisy && cell % 5 == 0 {
                    [noise[(y * w + x) as usize], 1, 2, 255]
                } else {
                    [values[cell], values[(cell + 1) % 64], 0, 255]
                }
            });
            tiled += usize::from(same_texels(w, h, &rgba).is_some());
        }
        assert!(tiled > 20, "{tiled} of 200 layers tiled");
    }
}
