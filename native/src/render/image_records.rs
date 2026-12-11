//! Canonical IMAGE / IMAGE_ROTATED packets sample retained source mip textures on the GPU.
use super::{
    geometry::*,
    images::{dims, image_quads, quad_corner_mask_region},
    packet::*,
    sampling::{asset_levels, mip_levels, pixelated_level},
    scene_draw::{BuildContext, DrawPreparer, over_texture_limit, visible_part},
};
use crate::assets::{AssetId, TextureAsset};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

const BUDGET: usize = 96 * 1024 * 1024;
const MASK_BUDGET: usize = 16 * 1024 * 1024;
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct MaskKey {
    width: u32,
    height: u32,
    /// The quad's unsnapped size (quad_corner_mask's span)
    span: [u64; 2],
    radii: [u64; 4],
    /// The target position's parity: quad_corner_mask's coarse derivative quads
    parity: [u8; 2],
    /// The part of the quad the mask holds (x, y, width, height): all of it, unless the quad is wider or taller
    /// than a texture can be
    region: [u32; 4],
}
struct MaskTexture {
    id: TextureId,
    bytes: usize,
    last: u64,
}
struct SourceTexture {
    id: TextureId,
    source: Arc<[u8]>,
    width: u32,
    height: u32,
    levels: usize,
    bytes: usize,
    last: u64,
}
#[derive(Default)]
pub(crate) struct GpuImageCache {
    entries: HashMap<AssetId, SourceTexture>,
    ids: rustc_hash::FxHashMap<TextureId, AssetId>,
    bytes: usize,
    masks: rustc_hash::FxHashMap<MaskKey, MaskTexture>,
    mask_ids: rustc_hash::FxHashMap<TextureId, MaskKey>,
    mask_bytes: usize,
}
impl GpuImageCache {
    /// Whether `id` is one of this cache's resident textures
    pub(crate) fn contains(&self, id: TextureId) -> bool {
        self.ids.contains_key(&id) || self.mask_ids.contains_key(&id)
    }
    /// Whether evict() would release anything (it keeps the textures touched this frame)
    pub(crate) fn over_budget(&self) -> bool {
        self.bytes > BUDGET || self.mask_bytes > MASK_BUDGET || self.masks.len() > 512
    }
    pub(crate) fn clear(&mut self) -> Vec<TextureId> {
        let ids = self
            .ids
            .keys()
            .chain(self.mask_ids.keys())
            .copied()
            .collect();
        self.entries.clear();
        self.ids.clear();
        self.bytes = 0;
        self.masks.clear();
        self.mask_ids.clear();
        self.mask_bytes = 0;
        ids
    }
    pub(crate) fn bytes(&self) -> usize {
        self.bytes + self.mask_bytes
    }
    pub(crate) fn touch(&mut self, id: TextureId, frame: u64) -> bool {
        if let Some(key) = self.mask_ids.get(&id) {
            if let Some(entry) = self.masks.get_mut(key) {
                entry.last = frame;
                return true;
            }
        }
        let Some(key) = self.ids.get(&id) else {
            return false;
        };
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        entry.last = frame;
        true
    }
    pub(crate) fn evict(&mut self, frame: u64) -> Vec<TextureId> {
        let mut retired = Vec::new();
        while self.bytes > BUDGET {
            let key = self
                .entries
                .iter()
                .filter(|(_, e)| e.last < frame)
                .min_by_key(|(_, e)| e.last)
                .map(|(k, _)| k.clone());
            let Some(key) = key else { break };
            let e = self.entries.remove(&key).unwrap();
            self.ids.remove(&e.id);
            self.bytes -= e.bytes;
            retired.push(e.id);
        }
        while self.mask_bytes > MASK_BUDGET || self.masks.len() > 512 {
            let oldest = self
                .masks
                .iter()
                .filter(|(_, e)| e.last < frame)
                .min_by_key(|(_, e)| e.last)
                .map(|(key, _)| *key);
            let Some(key) = oldest else { break };
            let entry = self.masks.remove(&key).unwrap();
            self.mask_ids.remove(&entry.id);
            self.mask_bytes -= entry.bytes;
            retired.push(entry.id);
        }
        retired
    }
}
impl DrawPreparer {
    /// The corner mask of a `width` x `height` quad whose top left pixel is at target (ox, oy), its `region`
    /// alone (x, y, width, height in the quad; the shader reads it at the quad pixel less the region's corner)
    fn image_mask_texture(
        &mut self,
        width: u32,
        height: u32,
        span: [f64; 2],
        radii: [f64; 4],
        ox: f64,
        oy: f64,
        region: [u32; 4],
    ) -> TextureId {
        let parity = [ox, oy].map(|v| (v.round() as i64).rem_euclid(2) as u8);
        let key = MaskKey {
            width,
            height,
            span: span.map(f64::to_bits),
            radii: radii.map(f64::to_bits),
            parity,
            region,
        };
        if let Some(entry) = self.gpu_image_cache.masks.get_mut(&key) {
            entry.last = self.frame;
            self.stats.upload_cache_hits += 1;
            return entry.id;
        }
        let coverage = quad_corner_mask_region(
            width as usize,
            height as usize,
            span,
            radii,
            parity[0] as i64,
            parity[1] as i64,
            region.map(|v| v as usize),
        );
        let bytes = bytemuck::cast_slice(&coverage).to_vec();
        let size = bytes.len();
        let id = self.texture_id();
        self.packet.textures.push(TextureUpload {
            id,
            revision: 1,
            format: TextureFormat::R32Float,
            class: TextureClass::Mask,
            tiled: None,
            levels: vec![TextureLevel {
                width: region[2],
                height: region[3],
                bytes: bytes.into(),
            }],
        });
        self.stats.pixel_bytes_processed += size as u64;
        self.gpu_image_cache.masks.insert(
            key,
            MaskTexture {
                id,
                bytes: size,
                last: self.frame,
            },
        );
        self.gpu_image_cache.mask_ids.insert(id, key);
        self.gpu_image_cache.mask_bytes += size;
        id
    }

    fn image_source_texture(&mut self, asset: &TextureAsset) -> Option<(TextureId, usize)> {
        if let Some(entry) = self.gpu_image_cache.entries.get_mut(&asset.id) {
            if entry.width == asset.width
                && entry.height == asset.height
                && Arc::ptr_eq(&entry.source, &asset.rgba)
            {
                entry.last = self.frame;
                self.stats.upload_cache_hits += 1;
                return Some((entry.id, entry.levels));
            }
        }
        let levels = asset_levels(asset);
        if levels.is_empty() {
            return None;
        }
        let bytes = levels.iter().map(|l| l.data.len()).sum();
        let count = levels.len();
        let id = self.texture_id();
        self.packet.textures.push(TextureUpload {
            id,
            revision: 1,
            format: TextureFormat::Rgba8,
            class: TextureClass::Source,
            tiled: None,
            levels: levels
                .into_iter()
                .map(|l| TextureLevel {
                    width: l.width as u32,
                    height: l.height as u32,
                    bytes: l.data.clone().into(),
                })
                .collect(),
        });
        self.stats.pixel_bytes_processed += bytes as u64;
        if let Some(old) = self.gpu_image_cache.entries.insert(
            asset.id.clone(),
            SourceTexture {
                id,
                source: asset.rgba.clone(),
                width: asset.width,
                height: asset.height,
                levels: count,
                bytes,
                last: self.frame,
            },
        ) {
            self.gpu_image_cache.bytes -= old.bytes;
            self.gpu_image_cache.ids.remove(&old.id);
            self.retired.push(old.id);
        }
        self.gpu_image_cache.ids.insert(id, asset.id.clone());
        self.gpu_image_cache.bytes += bytes;
        Some((id, count))
    }
    pub(crate) fn snapped_image_records(
        &mut self,
        ctx: &mut BuildContext,
        node: &Value,
        asset: &TextureAsset,
        p: PhysicalRect,
        radii: [f64; 4],
    ) -> anyhow::Result<()> {
        let image = &node["image"];
        let fade = alpha8(1. - number(&image["transparency"], 0.)) as f64 / 255.;
        if fade <= 0. || p.rect.w <= 0. || p.rect.h <= 0. {
            return Ok(());
        }
        anyhow::ensure!(
            dims(p.rect.w, p.rect.h).is_some(),
            "snapped image dimensions {}x{} exceed image allocation limits (32768 per axis, 64 Mi pixels)",
            p.rect.w,
            p.rect.h
        );
        let quads = image_quads(
            image,
            [asset.width, asset.height],
            [p.raw.x, p.raw.y, p.raw.w, p.raw.h],
            self.scale,
            {
                let scale = number(&node["scale"], 1.);
                if scale == 0. { 1. } else { scale }
            },
        );
        if quads.is_empty() {
            return Ok(());
        }
        // Full-quad taps and masks are allocated even when the draw is clipped.
        // Preflight every quad before uploading sources or mutating cached records.
        for q in &quads {
            let width = snap_device(q.x1, self.scale) - snap_device(q.x0, self.scale);
            let height = snap_device(q.y1, self.scale) - snap_device(q.y0, self.scale);
            if width <= 0. || height <= 0. {
                continue;
            }
            anyhow::ensure!(
                dims(width, height).is_some(),
                "snapped image quad dimensions {width}x{height} exceed image allocation limits (32768 per axis, 64 Mi pixels)"
            );
        }
        let Some((texture, levels)) = self.image_source_texture(asset) else {
            return Ok(());
        };
        let m = node_transform(node, ctx.origin, self.scale);
        let [tx, ty] = [m[4], m[5]];
        let clip = clip_rect(node, ctx.origin, self.scale);
        let pixelated = image["resample"] == "Pixelated";
        let rounded = radii.iter().any(|r| *r > 0.);
        let tint = color(&image["color"], [1.; 3]).map(|v| quantize(v) as f64 / 255.);
        let s = self.scale;
        // What the image may cover: its rect, and a sliced image's far corner drawn out past it at a negative
        // SliceScale (images.rs image_quads)
        let mut area = [p.rect.x, p.rect.y, p.rect.x + p.rect.w, p.rect.y + p.rect.h];
        if image["scaleType"] == "Slice" && number(&image["sliceScale"], 1.) < 0. {
            for q in &quads {
                let [x0, y0, x1, y1] = [q.x0, q.y0, q.x1, q.y1].map(|v| snap_device(v, s));
                if x1 > x0 && y1 > y0 {
                    area = [area[0].min(x0), area[1].min(y0), area[2].max(x1), area[3].max(y1)];
                }
            }
        }
        for q in quads {
            let [x0, y0, x1, y1] = [q.x0, q.y0, q.x1, q.y1].map(|v| snap_device(v, s));
            // 9-slice parts without texels on an axis stay square (ImageQuad::unrounded)
            let rounded = rounded && !q.unrounded;
            let [width, height] = [x1 - x0, y1 - y0];
            if width <= 0. || height <= 0. {
                continue;
            }
            let visible = [x0.max(area[0]), y0.max(area[1]), x1.min(area[2]), y1.min(area[3])];
            if visible[2] <= visible[0] || visible[3] <= visible[1] {
                continue;
            }
            let lod = (asset.width as f64 * (q.u1 - q.u0).abs() / width)
                .max(asset.height as f64 * (q.v1 - q.v0).abs() / height)
                .log2();
            let (l0, fraction) = if pixelated {
                (pixelated_level(levels, lod), 0)
            } else {
                mip_levels(levels, lod)
            };
            // A rounded quad wider or taller than a texture can be keeps a mask of the part that shows
            let region = if rounded && over_texture_limit(Rect::new(x0, y0, width, height)) {
                let shown = Rect::new(visible[0], visible[1], visible[2] - visible[0], visible[3] - visible[1]);
                let shown = visible_part(ctx, shown, [tx, ty], clip);
                if shown.w <= 0. || shown.h <= 0. {
                    continue;
                }
                [shown.x - x0, shown.y - y0, shown.w, shown.h].map(|v| v as u32)
            } else {
                [0, 0, width as u32, height as u32]
            };
            // The mask's rounded rect over the snapped quad (ImageQuad::mask_span)
            let span = q.mask_span([width, height]);
            let mask = rounded.then(|| self.image_mask_texture(width as u32, height as u32, span, radii, x0 + tx, y0 + ty, region));
            let start = self.begin(
                ctx,
                [
                    visible[0] + tx,
                    visible[1] + ty,
                    visible[2] + tx,
                    visible[3] + ty,
                ],
                clip,
                6,
            );
            self.push([x0 + tx, y0 + ty, width, height]);
            self.push([area[0] + tx, area[1] + ty, area[2] + tx, area[3] + ty]);
            self.push([
                0.,
                l0 as f64,
                fraction as f64,
                (pixelated as u8 | ((rounded as u8) << 2)) as f64,
            ]);
            self.push([0.; 4]);
            self.push([tint[0], tint[1], tint[2], fade]);
            self.push([if rounded { 1. } else { 0. }, region[0] as f64, region[1] as f64, 0.]);
            self.push([0.; 4]);
            // The draw may be clipped, but sampling still spans the original full quad.
            let mut tap_offsets = [0.; 4];
            for (index, level, horizontal) in [
                (0, l0, true),
                (1, l0, false),
                (2, l0 + 1, true),
                (3, l0 + 1, false),
            ] {
                if index >= 2 && fraction == 0 {
                    break;
                }
                let (count, from, to, size) = if horizontal {
                    (
                        width as usize,
                        q.u0,
                        q.u1,
                        (asset.width >> level).max(1) as usize,
                    )
                } else {
                    (
                        height as usize,
                        q.v0,
                        q.v1,
                        (asset.height >> level).max(1) as usize,
                    )
                };
                let taps = self.image_cache.taps.get(
                    pixelated,
                    count,
                    from,
                    to,
                    size,
                    q.wrap,
                    0.5,
                    count as f64,
                );
                tap_offsets[index] = (self.packet.texels.len() - start) as f32;
                self.packet.texels.extend_from_slice(&taps);
            }
            self.packet.texels[start + 6] = tap_offsets;
            // A Pixelated quad is drawn on its own vertices, corners in the strip's order, with the texture
            // coordinate interpolated by the rasterizer and the texel picked by the sampler (uber.vert.glsl
            // vUv): a pixel centre on a texel boundary falls as the hardware rounds it, which no formula of the
            // quad's numbers reproduced (fixtures/image-probe-pixgroup.luau, image-tile, image-probe-mag,
            // image-slice). Under a UICorner Studio's texels are not the interpolated ones: the taps stay.
            if pixelated {
                self.packet.texels[start + 2][1] =
                    (self.packet.texels.len() - start) as f32 + if rounded { 0.5 } else { 0. };
                self.packet.texels[start + 2][2] = q.wrap as u8 as f32;
                self.push([q.u0, q.v0, q.u1, q.v1]);
                self.push([x0 + tx, y0 + ty, x1 + tx, y1 + ty]);
            }
            // Straight colour and alpha, blended like Studio: round((c A + D (255 - A)) / 255), one rounding
            let mut batch = DrawBatch {
                blend: BlendMode::Image,
                ..DrawBatch::default()
            };
            batch.image_slots[0] = Some(texture);
            batch.image_slots[1] = mask;
            self.emit(ctx, start, batch);
        }
        Ok(())
    }
    pub(crate) fn rotated_image_record(
        &mut self,
        ctx: &mut BuildContext,
        node: &Value,
        asset: &TextureAsset,
        p: PhysicalRect,
        radii: [f64; 4],
    ) {
        let image = &node["image"];
        let fade = alpha8(1. - number(&image["transparency"], 0.)) as f64 / 255.;
        if fade <= 0. {
            return;
        }
        let raw = [p.raw.x, p.raw.y, p.raw.w, p.raw.h];
        let quads = image_quads(image, [asset.width, asset.height], raw, self.scale, {
            let scale = number(&node["scale"], 1.);
            if scale == 0. { 1. } else { scale }
        });
        let tint = color(&image["color"], [1.; 3]).map(|v| quantize(v) as f64 / 255.);
        let pixelated = image["resample"] == "Pixelated";
        // Under a UIGradient a turned image's edges are not anti-aliased, as a turned Frame's and a turned
        // CanvasGroup's are not (fixtures/image-probe-rotfit.luau Shine1 to Shine3: no pixel outside the quad)
        let hard = node["gradient"].is_object();
        self.turned_quads_record(ctx, node, TurnedSource::Asset(asset), quads, tint, fade, pixelated, hard, p, radii);
    }
    /// A turned quad of texture (IMAGE_ROTATED): an image's quads, or a CanvasGroup's texture over its rect
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn turned_quads_record(
        &mut self,
        ctx: &mut BuildContext,
        node: &Value,
        source: TurnedSource,
        quads: Vec<super::images::ImageQuad>,
        tint: [f64; 3],
        fade: f64,
        pixelated: bool,
        hard: bool,
        p: PhysicalRect,
        radii: [f64; 4],
    ) {
        if quads.is_empty() {
            return;
        }
        let m = node_transform(node, ctx.origin, self.scale);
        let quarter = !self.group_cache.fringe
            && ((m[1].abs() < 1e-6 && m[2].abs() < 1e-6) || (m[0].abs() < 1e-6 && m[3].abs() < 1e-6));
        let inv = invert(m);
        let clip = clip_rect(node, ctx.origin, self.scale);
        let c = clip.unwrap_or(NO_CLIP);
        let rounded = radii.iter().any(|v| *v > 0.);
        let premultiplied = matches!(source, TurnedSource::Layer(..));
        let flags = pixelated as u8
            | ((quarter as u8) << 1)
            | ((rounded as u8) << 2)
            | ((premultiplied as u8) << 3)
            | ((hard as u8) << 4);
        let gradient_node = node.get("gradient").filter(|v| v.is_object());
        let origin_grid = (hard && !quarter && !rounded).then(|| ctx.origin.map(|v| (v * 256.).round() as i64));
        // Which strip owns a pixel centre on a corner's mitre line (uber.frag.glsl ownedLocal): the left or right
        // edge's when it lies to the right of the line on the screen, or straight below it. From the line that
        // strip lies towards (ox, -oy) in local space, (ox, oy) the corner's outward directions
        let corner_bits = (!quarter && !rounded && !hard).then(|| {
            let side = |ox: f64, oy: f64| {
                let v = [m[0] * ox - m[2] * oy, m[1] * ox - m[3] * oy];
                v[0] > 1e-9 || (v[0].abs() <= 1e-9 && v[1] > 0.)
            };
            ((side(-1., -1.) as u32) << 4
                | (side(1., -1.) as u32) << 5
                | (side(1., 1.) as u32) << 6
                | (side(-1., 1.) as u32) << 7) as f32
        });
        let clamped_radii = radii.map(|r| r.max(0.));
        let mut resolved = None;
        // A client draws each part of a turned image (a 9-slice's nine) as a turned quad of its own, with its own
        // corners on the 1/256 px grid and its own anti-aliasing strip, in row order: the strips overlap the parts
        // beside them and stick out past the image's edge at every seam (fixtures/image-probe-turnslice.luau: the
        // gamepad highlight turned 20 degrees, 931 -> 0 px at 1.5x; the parts drawn last to first leave 40). A
        // quarter turn has no strip
        let chunk_size = if !quarter && quads.len() > 1 { 1 } else { quads.len() };
        for group in quads.chunks(chunk_size) {
            let mut bounds = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for q in group {
                bounds[0] = bounds[0].min(q.x0);
                bounds[1] = bounds[1].min(q.y0);
                bounds[2] = bounds[2].max(q.x1);
                bounds[3] = bounds[3].max(q.y1);
            }
            if bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
                continue;
            }
            let rect = Rect::new(
                bounds[0],
                bounds[1],
                bounds[2] - bounds[0],
                bounds[3] - bounds[1],
            );
            let screen = transformed_extent(m, rect);
            let raster = transformed_bounds(m, rect, 2.);
            // Reject only disjoint record bounds; edge coverage has the canonical two-pixel pad.
            if raster[2] <= c[0].max(0.)
                || raster[0] >= c[2].min(ctx.width as f64)
                || raster[3] <= c[1].max(0.)
                || raster[1] >= c[3].min(ctx.height as f64)
            {
                continue;
            }
            // (image slot, the batch's layer, texels, levels)
            let (slot, texture, layer, size, levels) = match resolved {
                Some(r) => r,
                None => {
                    let r = match source {
                        TurnedSource::Asset(asset) => {
                            let Some((texture, levels)) = self.image_source_texture(asset) else {
                                return;
                            };
                            (0., Some(texture), None, [asset.width as f64, asset.height as f64], levels)
                        }
                        TurnedSource::Layer(layer, size) => (8., None, Some(layer), size.map(f64::from), 1),
                    };
                    resolved = Some(r);
                    r
                }
            };
            let (maps, diagonal) = if quarter {
                ([inv, inv], [0., 0., 1.])
            } else {
                snapped_quad_maps(m, bounds, ctx.origin, [raster[0], raster[1]])
            };
            let start = self.begin(ctx, raster, clip, 7);
            for v in local_texels(maps[0], [raster[0], raster[1]], [0., 0.]) {
                self.push(v)
            }
            self.push(bounds);
            self.push(screen);
            self.push([slot, group.len() as f64, flags as f64, levels as f64]);
            self.push([tint[0], tint[1], tint[2], fade]);
            self.push(clamped_radii);
            // A CanvasGroup's UIGradient is the gradient's field at each pixel's own place in the group's axes
            // (gradients.rs GradientMesh::at), a texture over the record's pixels in image slot 1: flag 32
            let field = gradient_node.map(|g| {
                let (w, h) = ((raster[2] - raster[0]).max(1.) as u32, (raster[3] - raster[1]).max(1.) as u32);
                let mesh = super::gradients::gradient_mesh(g, [p.raw.x, p.raw.y, p.raw.w, p.raw.h], [255.; 3], 255., bounds);
                let key = format!(
                    "gradient-turned:{w}:{h}:{:?}:{:?}:{:?}",
                    inv.map(f64::to_bits),
                    [raster[0].to_bits(), raster[1].to_bits()],
                    mesh.bits()
                );
                self.group_texture(key, w, h, super::packet::TextureFormat::Rgba32Float, || {
                    let mut bytes = Vec::with_capacity(w as usize * h as usize * 16);
                    for j in 0..h {
                        for i in 0..w {
                            let local = apply(inv, raster[0] + i as f64 + 0.5, raster[1] + j as f64 + 0.5);
                            for v in mesh.at(local) {
                                bytes.extend_from_slice(&((v / 255.) as f32).to_le_bytes());
                            }
                        }
                    }
                    bytes
                })
            });
            let gradient = gradient_node.filter(|_| field.is_none());
            if field.is_some() {
                self.packet.texels[start + 7][2] += 32.;
            }
            self.push([gradient.is_some() as u8 as f64, 0., 0., 0.]);
            // The second triangle's map and the diagonal between the two (geometry.rs snapped_quad_maps); a
            // quarter turn keeps the one exact map
            for v in local_texels(maps[1], [raster[0], raster[1]], [0., 0.]) {
                self.push(v)
            }
            self.push([diagonal[0], diagonal[1], diagonal[2], 0.]);
            debug_assert_eq!(self.packet.texels.len() - start, 14);
            // A hard quad (flag 16) is the pixels whose centres are in it by the edge functions on its grid corners
            // (geometry.rs grid_quad), in texels 6 and 9 (which only a quarter turn and a UICorner read), in 1/256 px
            // of the target, as the fragment stage's pixel coordinate counts
            if let Some(o) = origin_grid {
                let q = grid_quad(m, Rect::new(bounds[0], bounds[1], bounds[2] - bounds[0], bounds[3] - bounds[1]), ctx.origin);
                let rel = q.map(|c| [(c[0] - o[0]) as f32, (c[1] - o[1]) as f32]);
                self.packet.texels[start + 6] = [rel[0][0], rel[0][1], rel[1][0], rel[1][1]];
                self.packet.texels[start + 9] = [rel[2][0], rel[2][1], rel[3][0], rel[3][1]];
            }
            // The strips' levels, quantized: (top, right) then (bottom, left), each edge's first and second triangle
            // (images.rs strip_lod; uber.frag.glsl fringeLod picks one), from the first quad's texels (a record with a strip
            // holds one quad)
            let density = [
                size[0] * (group[0].u1 - group[0].u0).abs() / (group[0].x1 - group[0].x0),
                size[1] * (group[0].v1 - group[0].v0).abs() / (group[0].y1 - group[0].y0),
            ];
            let strip = |edge: usize, first: bool| {
                super::sampling::quantized_lod(super::images::strip_lod(edge, first, bounds, density, inv))
            };
            let strips = [
                [strip(0, true), strip(0, false), strip(1, true), strip(1, false)],
                [strip(2, true), strip(2, false), strip(3, true), strip(3, false)],
            ];
            let count = group.len();
            for q in group {
                let su = size[0] * (q.u1 - q.u0) / (q.x1 - q.x0);
                let sv = size[1] * (q.v1 - q.v0) / (q.y1 - q.y0);
                let rho = super::sampling::turned_footprint_length(
                    [inv[0] * su, inv[1] * sv],
                    [inv[2] * su, inv[3] * sv],
                );
                self.push([q.x0, q.y0, q.x1, q.y1]);
                self.push([q.u0, q.v0, q.u1, q.v1]);
                self.push([super::sampling::quantized_lod(rho.log2()), q.wrap as u8 as f64, q.unrounded as u8 as f64, 0.]);
            }
            debug_assert_eq!(self.packet.texels.len() - start, 14 + 3 * count);
            self.push(strips[0]);
            self.push(strips[1]);
            if let Some(bits) = corner_bits {
                self.packet.texels[start + 13][3] = bits;
            }
            if let Some(g) = gradient {
                // UIGradient multipliers: the raw keypoint values, not 8-bit stops, and t over the unsnapped
                // rect; t = 0 everywhere on a zero-width or zero-height box (its first keypoint)
                let mapping = if p.raw.w > 0. && p.raw.h > 0. {
                    super::paint::gradient_mapping(super::paint::gradient_line(g, p.raw), IDENTITY)
                } else {
                    [0.; 3]
                };
                self.packet.texels[start + 10][1] = (self.packet.texels.len() - start) as f32;
                self.push([mapping[0], mapping[1], mapping[2], 0.]);
                let colors = array(&g["color"]);
                let fades = array(&g["transparency"]);
                self.push([colors.len() as f64, fades.len() as f64, 0., 0.]);
                for k in colors {
                    self.push(std::array::from_fn(|i| component(k, i, 0.)))
                }
                for k in fades {
                    self.push([component(k, 0, 0.), component(k, 1, 0.), 0., 0.]);
                }
            }
            let mut batch = DrawBatch {
                blend: BlendMode::Image,
                layer,
                ..DrawBatch::default()
            };
            batch.image_slots[0] = texture;
            batch.image_slots[1] = field;
            self.emit(ctx, start, batch);
        }
    }
}

/// The texture of a turned quad: an image asset, or a CanvasGroup's render target and its size in texels
#[derive(Clone, Copy)]
pub(crate) enum TurnedSource<'a> {
    Asset(&'a TextureAsset),
    Layer(TextureId, [u32; 2]),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_clipped_images_fail_before_allocating_records_or_textures() {
        let asset = TextureAsset {
            id: AssetId("oversized-fixture".into()),
            width: 1,
            height: 1,
            rgba: vec![255; 4].into(),
            coverage: false,
        };
        for (rect, raw) in [
            (Rect::new(0., 0., 1e9, 100.), Rect::new(0., 0., 1e9, 100.)),
            (
                Rect::new(0., 0., 8193., 8193.),
                Rect::new(0., 0., 8193., 8193.),
            ),
            (Rect::new(0., 0., 64., 64.), Rect::new(0., 0., 1e9, 100.)),
        ] {
            for radii in [[0.; 4], [4.; 4]] {
                let mut draw = DrawPreparer::new();
                draw.packet.texels = byte_float_texels();
                let mut ctx = BuildContext::new(FRAME_TARGET, 64, 64, [0.; 2]);
                let node = serde_json::json!({
                    "image": {"scaleType": "Stretch", "color": [1,1,1]},
                    "clip": [0,0,64,64]
                });
                let error = draw
                    .snapped_image_records(
                        &mut ctx,
                        &node,
                        &asset,
                        PhysicalRect {
                            rect,
                            raw,
                            snapped: true,
                        },
                        radii,
                    )
                    .unwrap_err();
                assert!(error.to_string().contains("image allocation limits"));
                assert_eq!(draw.packet.texels.len(), 64);
                assert!(draw.packet.textures.is_empty());
                assert!(ctx.batches.is_empty());
                assert_eq!(draw.gpu_image_cache.bytes(), 0);
                assert_eq!(draw.image_cache.bytes(), 0);
            }
        }
    }

    fn snapped_fixture(c: &Value, source: &Value) -> (DrawPreparer, BuildContext) {
        let src = &source["cases"][c["sourceCase"].as_u64().unwrap() as usize];
        let asset = TextureAsset {
            id: AssetId("snapped-fixture".into()),
            width: src["width"].as_u64().unwrap() as u32,
            height: src["height"].as_u64().unwrap() as u32,
            rgba: src["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as u8)
                .collect::<Vec<_>>()
                .into(),
            coverage: false,
        };
        let mut draw = DrawPreparer::new();
        draw.scale = c["scale"].as_f64().unwrap();
        draw.frame = 1;
        // Golden records include ones their clip hides
        draw.cull_records = false;
        draw.packet.width = 64;
        draw.packet.height = 64;
        draw.packet.texels = byte_float_texels();
        let m = values::<6>(&c["matrix"]);
        let mut ctx = BuildContext::new(FRAME_TARGET, 64, 64, [-m[4], -m[5]]);
        let mut node = c["node"].clone();
        if c["clip"].is_array() {
            let clip = values::<4>(&c["clip"]);
            node["clip"] = serde_json::json!([
                (clip[0] - m[4]) / draw.scale,
                (clip[1] - m[5]) / draw.scale,
                (clip[2] - clip[0]) / draw.scale,
                (clip[3] - clip[1]) / draw.scale,
            ]);
        }
        let r = &c["rect"];
        let raw = values::<4>(&r["raw"]);
        draw.snapped_image_records(
            &mut ctx,
            &node,
            &asset,
            PhysicalRect {
                rect: Rect::new(
                    r["x"].as_f64().unwrap(),
                    r["y"].as_f64().unwrap(),
                    r["w"].as_f64().unwrap(),
                    r["h"].as_f64().unwrap(),
                ),
                raw: Rect::new(raw[0], raw[1], raw[2], raw[3]),
                snapped: true,
            },
            values(&c["radius"]),
        )
        .unwrap();
        (draw, ctx)
    }

    #[test]
    fn exact_browser_snapped_image_records_and_masks() {
        let source: Value =
            serde_json::from_str(include_str!("../../tests/goldens/image-math.json")).unwrap();
        let gold: Value = serde_json::from_str(include_str!(
            "../../tests/goldens/snapped-image-records.json"
        ))
        .unwrap();
        for (index, c) in gold["cases"].as_array().unwrap().iter().enumerate() {
            let (draw, ctx) = snapped_fixture(c, &source);
            let expected: Vec<[u32; 4]> = c["texelBits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| std::array::from_fn(|k| v[k].as_u64().unwrap() as u32))
                .collect();
            let actual: Vec<_> = draw.packet.texels[64..]
                .iter()
                .map(|v| v.map(f32::to_bits))
                .collect();
            // R_INTERFACE_RECORD_GOLDEN_FIELDS, as for the turned records below
            if let Some(out) = std::env::var_os("R_INTERFACE_RECORD_GOLDEN_FIELDS") {
                use std::io::Write;
                let mut file =
                    std::fs::OpenOptions::new().create(true).append(true).open(out).expect("the list");
                writeln!(file, "s{index} {}", serde_json::to_string(&actual).unwrap()).unwrap();
                let starts: Vec<u32> = ctx
                    .batches
                    .iter()
                    .flat_map(|b| b.record_offsets.iter().map(|offset| *offset as u32 - 64))
                    .collect();
                writeln!(file, "i{index} {}", serde_json::to_string(&starts).unwrap()).unwrap();
                // and each record's corner mask as it is now ("k<case>/<mask> bits")
                let records = ctx.batches.iter().flat_map(|b| b.record_offsets.iter().map(move |_| b));
                for (batch, expected) in records.zip(c["instances"].as_array().unwrap()) {
                    let Some(mask) = expected["images"].as_array().unwrap().get(1) else { continue };
                    let upload = draw.packet.textures.iter().find(|u| Some(u.id) == batch.image_slots[1]).unwrap();
                    let bits: Vec<u32> = upload.levels[0]
                        .bytes
                        .chunks_exact(4)
                        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                        .collect();
                    let at = mask["texture"].as_u64().unwrap();
                    writeln!(file, "k{index}/{at} {}", serde_json::to_string(&bits).unwrap()).unwrap();
                }
                continue;
            }
            assert_eq!(actual, expected, "snapped record case {index}");
            let instances: Vec<_> = ctx
                .batches
                .iter()
                .flat_map(|b| b.record_offsets.iter().map(move |offset| (offset, b)))
                .collect();
            assert_eq!(instances.len(), c["instances"].as_array().unwrap().len());
            for ((offset, batch), expected) in
                instances.iter().zip(c["instances"].as_array().unwrap())
            {
                assert_eq!(**offset as u64 - 64, expected["start"].as_u64().unwrap());
                assert_eq!(batch.blend, BlendMode::Image);
                if let Some(mask_index) = expected["images"].as_array().unwrap().get(1) {
                    let mask = &c["masks"][mask_index["texture"].as_u64().unwrap() as usize];
                    let upload = draw
                        .packet
                        .textures
                        .iter()
                        .find(|u| Some(u.id) == batch.image_slots[1])
                        .unwrap();
                    assert_eq!(upload.format, TextureFormat::R32Float);
                    let level = &upload.levels[0];
                    assert_eq!(
                        [level.width, level.height],
                        [
                            mask["width"].as_u64().unwrap() as u32,
                            mask["height"].as_u64().unwrap() as u32
                        ]
                    );
                    let actual: Vec<u32> = level
                        .bytes
                        .chunks_exact(4)
                        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                        .collect();
                    let expected: Vec<u32> = mask["bits"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|b| b.as_u64().unwrap() as u32)
                        .collect();
                    assert_eq!(actual, expected, "mask case {index}");
                }
            }
        }
    }

    #[test]
    fn native_snapped_image_pixels_match_canonical_canvas() -> anyhow::Result<()> {
        let source: Value =
            serde_json::from_str(include_str!("../../tests/goldens/image-math.json"))?;
        let gold: Value = serde_json::from_str(include_str!(
            "../../tests/goldens/snapped-image-records.json"
        ))?;
        let mut gpu = pollster::block_on(super::super::gpu::GpuRenderer::headless())?;
        // Local only: the hashes hold this machine's answers at texel-boundary ties, which another GPU or a
        // software rasterizer may round the other way (hardware_sampled_quads_submit_the_measured_geometry checks
        // the rest everywhere)
        let hardware = gpu.adapter_info().is_some_and(|info| {
            matches!(info.device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu)
        });
        if !hardware && std::env::var_os("R_INTERFACE_RECORD_GOLDEN_FIELDS").is_none() {
            eprintln!("skipped: the snapped-image pixel hashes need a hardware GPU (they record its rasterizer's ties)");
            return Ok(());
        }
        for (index, c) in gold["cases"].as_array().unwrap().iter().enumerate() {
            // Each fixture is a fresh CPU owner; reset GPU IDs so revisions cannot alias.
            gpu.reset_scene_resources();
            let (mut draw, ctx) = snapped_fixture(c, &source);
            draw.finish_pass(ctx);
            gpu.render(&draw.packet)?;
            // Eleven Pixelated cases have a pixel centre on a texel boundary, where the rasterizer picks the
            // texel: their hashes are this GPU's (notes/gpu.md, "The one hardware-sampled path")
            let pixels = hash(&gpu.readback_rgba()?);
            if let Some(out) = std::env::var_os("R_INTERFACE_RECORD_GOLDEN_FIELDS") {
                use std::io::Write;
                let mut file =
                    std::fs::OpenOptions::new().create(true).append(true).open(out).expect("the list");
                writeln!(file, "p{index} \"{pixels}\"").unwrap();
                continue;
            }
            assert_eq!(pixels, c["pixelHash"].as_str().unwrap(), "snapped GPU pixels {index}");
        }
        Ok(())
    }

    /// The vertex stage of a hardware-sampled Pixelated quad (uber.vert.glsl, the corners buffer in gpu.rs) on the
    /// CPU: the strip's four vertices as (screen position, texture coordinate), in the strip's order. A rounded
    /// image's corners are turned a quarter, which moves the shared diagonal to top left - bottom right.
    fn hardware_strip(texels: &[[f32; 4]], start: usize) -> Option<[([f64; 2], [f64; 2]); 4]> {
        let head = texels[start + 2];
        if head[0] != 6. || head[1] <= 0. {
            return None;
        }
        let at = start + head[1] as usize;
        let (uv, quad) = (texels[at].map(f64::from), texels[at + 1].map(f64::from));
        Some([[0., 0.], [0., 1.], [1., 0.], [1., 1.]].map(|a: [f64; 2]| {
            let c = if head[1].fract() > 0.25 { [1. - a[1], a[0]] } else { a };
            (
                [if c[0] > 0.5 { quad[2] } else { quad[0] }, if c[1] > 0.5 { quad[3] } else { quad[1] }],
                [if c[0] > 0.5 { uv[2] } else { uv[0] }, if c[1] > 0.5 { uv[3] } else { uv[1] }],
            )
        }))
    }

    /// Checkable without a GPU: what a hardware-sampled Pixelated quad submits. The vertex stage source still
    /// turns a rounded quad's corners as hardware_strip does; the strip's triangles share the measured diagonal;
    /// the sampler is nearest with repeat addressing; and at every pixel centre that is not within 1/1000 texel
    /// of a texel boundary the interpolated coordinate picks the texel of the record's tap tables. Only the ties
    /// are the rasterizer's (native_snapped_image_pixels_match_canonical_canvas checks those on a hardware GPU).
    #[test]
    fn hardware_sampled_quads_submit_the_measured_geometry() {
        let vert = include_str!("shaders/uber.vert.glsl");
        assert!(vert.contains("corner = vec2(1.0 - aCorner.y, aCorner.x);"));
        let sampler = super::super::gpu::image_point_sampler();
        assert_eq!([sampler.address_mode_u, sampler.address_mode_v], [wgpu::AddressMode::Repeat; 2]);
        assert_eq!([sampler.mag_filter, sampler.min_filter], [wgpu::FilterMode::Nearest; 2]);
        let source: Value =
            serde_json::from_str(include_str!("../../tests/goldens/image-math.json")).unwrap();
        let gold: Value = serde_json::from_str(include_str!(
            "../../tests/goldens/snapped-image-records.json"
        ))
        .unwrap();
        let (mut quads, mut checked, mut ties) = (0, 0, 0);
        for (index, c) in gold["cases"].as_array().unwrap().iter().enumerate() {
            let (draw, ctx) = snapped_fixture(c, &source);
            let texels = &draw.packet.texels;
            let size = {
                let src = &source["cases"][c["sourceCase"].as_u64().unwrap() as usize];
                [src["width"].as_f64().unwrap(), src["height"].as_f64().unwrap()]
            };
            for batch in &ctx.batches {
                for &offset in &batch.record_offsets {
                    let start = offset as usize;
                    let Some(strip) = hardware_strip(texels, start) else { continue };
                    quads += 1;
                    let rounded = texels[start + 2][1].fract() > 0.25;
                    let (x0, y0) = (strip[0].0[0].min(strip[3].0[0]), strip[0].0[1].min(strip[3].0[1]));
                    let (x1, y1) = (strip[0].0[0].max(strip[3].0[0]), strip[0].0[1].max(strip[3].0[1]));
                    // The diagonal the two triangles (0, 1, 2) and (1, 2, 3) share
                    let shared = (strip[1].0, strip[2].0);
                    let expected = if rounded { ([x0, y0], [x1, y1]) } else { ([x0, y1], [x1, y0]) };
                    assert_eq!(shared, expected, "case {index}");
                    let level = texels[start + 5][1] as i64;
                    let tex = [((size[0] as i64) >> level).max(1) as f64, ((size[1] as i64) >> level).max(1) as f64];
                    let taps = texels[start + 6];
                    let quad = texels[start + 3];
                    for py in (y0.floor() as i64)..(y1.ceil() as i64) {
                        for px in (x0.floor() as i64)..(x1.ceil() as i64) {
                            let p = [px as f64 + 0.5, py as f64 + 0.5];
                            if p[0] < x0 || p[0] >= x1 || p[1] < y0 || p[1] >= y1 {
                                continue;
                            }
                            // Interpolate over the triangle that holds the centre, as the rasterizer does
                            let bary = |t: [usize; 3]| {
                                let [v0, v1, v2] = t.map(|i| strip[i].0);
                                let d = (v1[0] - v0[0]) * (v2[1] - v0[1]) - (v2[0] - v0[0]) * (v1[1] - v0[1]);
                                let l1 = ((p[0] - v0[0]) * (v2[1] - v0[1]) - (v2[0] - v0[0]) * (p[1] - v0[1])) / d;
                                let l2 = ((v1[0] - v0[0]) * (p[1] - v0[1]) - (p[0] - v0[0]) * (v1[1] - v0[1])) / d;
                                (1. - l1 - l2, l1, l2, t)
                            };
                            let (w0, w1, w2, t) = [bary([0, 1, 2]), bary([1, 2, 3])]
                                .into_iter()
                                .find(|b| b.0 >= -1e-9 && b.1 >= -1e-9 && b.2 >= -1e-9)
                                .unwrap();
                            let uv: [f64; 2] =
                                std::array::from_fn(|k| w0 * strip[t[0]].1[k] + w1 * strip[t[1]].1[k] + w2 * strip[t[2]].1[k]);
                            let at = [uv[0] * tex[0], uv[1] * tex[1]];
                            if at.iter().any(|v| (v - v.round()).abs() < 1e-3) {
                                ties += 1;
                                continue;
                            }
                            let ij = [(px - quad[0] as i64) as usize, (py - quad[1] as i64) as usize];
                            let tx = texels[start + taps[0] as usize + ij[0]][0] as i64;
                            let ty = texels[start + taps[1] as usize + ij[1]][0] as i64;
                            // A tile wraps; any other quad clamps to its texture (the shader's clamp before the sampler)
                            let wrap = texels[start + 2][2] > 0.5;
                            let pick = |v: f64, n: f64| if wrap { v.floor().rem_euclid(n) as i64 } else { v.floor().clamp(0., n - 1.) as i64 };
                            let picked = [pick(at[0], tex[0]), pick(at[1], tex[1])];
                            assert_eq!(picked, [tx, ty], "case {index} pixel ({px}, {py})");
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(quads > 50 && checked > 1000 && ties > 0, "{quads} quads, {checked} pixels, {ties} ties");
    }

    #[test]
    fn mask_cache_lifetime_is_validated_for_retained_records() {
        let mut draw = DrawPreparer::new();
        draw.frame = 1;
        let first = draw.image_mask_texture(4, 5, [4., 5.], [2.; 4], 0., 0., [0, 0, 4, 5]);
        assert_eq!(first, draw.image_mask_texture(4, 5, [4., 5.], [2.; 4], 0., 0., [0, 0, 4, 5]));
        assert_eq!(draw.packet.textures.len(), 1);
        assert!(draw.gpu_image_cache.touch(first, 2));
        let mut masks = Vec::new();
        for index in 0..512 {
            masks.push(draw.image_mask_texture(4, 5, [4., 5.], [index as f64 / 1000.; 4], 0., 0., [0, 0, 4, 5]));
        }
        assert_eq!(draw.gpu_image_cache.mask_bytes, 513 * 4 * 5 * 4);
        // Eviction preserves a retained node's current-frame reference.
        let evicted = draw.gpu_image_cache.evict(2);
        assert_eq!(evicted.len(), 1);
        assert_ne!(evicted[0], first);
        assert!(!draw.gpu_image_cache.touch(evicted[0], 3));
        assert_eq!(draw.gpu_image_cache.mask_bytes, 512 * 4 * 5 * 4);
        draw.frame = 3;
        let index = masks.iter().position(|id| *id == evicted[0]).unwrap();
        let second = draw.image_mask_texture(4, 5, [4., 5.], [index as f64 / 1000.; 4], 0., 0., [0, 0, 4, 5]);
        assert_ne!(evicted[0], second);
        draw.reset_resources();
        assert!(draw.retired.contains(&first));
        assert!(draw.retired.contains(&second));
        assert!(!draw.gpu_image_cache.touch(second, 4));
    }
    /// The corner mask of a rounded image (the R32Float upload of one record): a Fit image's mask is its unsnapped
    /// quad's rounded rect stretched over the snapped quad, a Stretch image's its snapped quad's. Measured on a
    /// client (fixtures/image-corner.luau FitRound, 1.5x: a 541 x 261 texture fitted to 225 x 108.55 px, snapped to
    /// 225 x 109, radius 36 px): the arc pixels' coverage read from the capture, against 0.58 / 0.49 from the
    /// snapped rect
    #[test]
    fn a_fit_images_corner_mask_is_its_unsnapped_quads() {
        let mask = |scale_type: &str, rect: [f64; 4], texture: [u32; 2], radius: f64| {
            let asset = TextureAsset {
                id: AssetId("white".into()),
                width: texture[0],
                height: texture[1],
                rgba: vec![255; (texture[0] * texture[1] * 4) as usize].into(),
                coverage: false,
            };
            let mut draw = DrawPreparer::new();
            draw.scale = 1.5;
            draw.frame = 1;
            let mut ctx = BuildContext::new(FRAME_TARGET, 1600, 1000, [0., 0.]);
            let node = serde_json::json!({"id":1,"rect":rect,"image":{"uri":"white","scaleType":scale_type}});
            draw.snapped_image_records(&mut ctx, &node, &asset, physical_rect(&node, 1.5), [radius; 4]).unwrap();
            let upload = draw.packet.textures.iter().find(|t| t.format == TextureFormat::R32Float).expect("a mask");
            let level = &upload.levels[0];
            let values: Vec<f32> = bytemuck::cast_slice(&level.bytes).to_vec();
            (level.width as usize, values)
        };
        let (width, fit) = mask("Fit", [10., 280., 150., 150.], [541, 261], 36.);
        assert_eq!(width, 225);
        // (quad x, quad y, the client's coverage)
        for (i, j, client) in [(6, 93, 0.543), (218, 93, 0.538), (3, 88, 0.443), (221, 88, 0.451), (6, 15, 0.535), (218, 15, 0.544)] {
            let value = fit[j * width + i] as f64;
            assert!((value - client).abs() < 0.012, "Fit ({i}, {j}): {value} for the client's {client}");
        }
        // A Stretch image of 181.5 x 181.5 px (snapped 182 x 181) keeps its snapped quad's mask
        let (width, stretch) = mask("Stretch", [830., 11., 121., 121.], [8, 8], 90.75);
        assert_eq!(width, 182);
        let snapped = super::super::images::quad_corner_mask(182, 181, [182., 181.], [90.75; 4], 1245, 17);
        assert_eq!(stretch, snapped);
    }
    /// A rounded image quad wider than a texture can be (a 9255 x 5 px bar under a UICorner) keeps the corner mask
    /// of the part that shows, which the record reads at its offset; one that fits keeps the whole quad's
    #[test]
    fn a_rounded_image_wider_than_a_texture_keeps_the_mask_of_the_part_that_shows() {
        let asset = TextureAsset { id: AssetId("bar".into()), width: 2, height: 2, rgba: vec![255; 16].into(), coverage: false };
        let record = |w: u32| {
            let mut draw = DrawPreparer::new();
            draw.scale = 1.;
            draw.frame = 1;
            let mut ctx = BuildContext::new(FRAME_TARGET, 400, 200, [0., 0.]);
            let node = serde_json::json!({"id":1,"rect":[-200,100,w,5],"image":{"uri":"bar","scaleType":"Stretch"}});
            draw.snapped_image_records(&mut ctx, &node, &asset, physical_rect(&node, 1.), [2.5; 4]).unwrap();
            let masks: Vec<(u32, u32)> = draw
                .packet
                .textures
                .iter()
                .filter(|t| t.format == TextureFormat::R32Float)
                .map(|t| (t.levels[0].width, t.levels[0].height))
                .collect();
            // The record's corner texel: (mask slot, the mask's x and y in the quad, 0)
            let start = draw.packet.texels.iter().position(|t| *t == [6., 0., 0., 0.]).expect("an IMAGE record") - 2;
            (masks, draw.packet.texels[start + 8])
        };
        assert_eq!(record(9255), (vec![(400, 5)], [1., 200., 0., 0.]));
        assert_eq!(record(8000), (vec![(8000, 5)], [1., 0., 0., 0.]));
    }
    /// quad_corner_mask_region's pixels are the whole mask's there, at either parity
    #[test]
    fn a_mask_region_is_that_part_of_the_whole_mask() {
        for (ox, oy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let whole = super::super::images::quad_corner_mask(13, 7, [12.6, 7.3], [3.5, 2., 0., 4.], ox, oy);
            let part = quad_corner_mask_region(13, 7, [12.6, 7.3], [3.5, 2., 0., 4.], ox, oy, [3, 2, 9, 4]);
            let expected: Vec<f32> = (0..4).flat_map(|j| whole[(2 + j) * 13 + 3..(2 + j) * 13 + 12].to_vec()).collect();
            assert_eq!(part, expected, "parity {ox}, {oy}");
        }
    }
    #[test]
    fn source_mips_reuse_replace_and_retire_without_aliasing() {
        let asset = TextureAsset {
            id: AssetId("source".into()),
            width: 2,
            height: 2,
            rgba: vec![255; 16].into(),
            coverage: false,
        };
        let mut draw = DrawPreparer::new();
        draw.frame = 1;
        let (first, count) = draw.image_source_texture(&asset).unwrap();
        assert_eq!(count, 2);
        assert_eq!(draw.packet.textures.len(), 1);
        assert_eq!(draw.image_source_texture(&asset), Some((first, count)));
        assert_eq!(draw.packet.textures.len(), 1);
        assert!(draw.gpu_image_cache.touch(first, 2));
        let changed = TextureAsset {
            rgba: vec![127; 16].into(),
            ..asset
        };
        let (second, _) = draw.image_source_texture(&changed).unwrap();
        assert_ne!(first, second);
        assert!(draw.retired.contains(&first));
        assert!(!draw.gpu_image_cache.touch(first, 3));
        assert!(draw.gpu_image_cache.touch(second, 3));
        draw.reset_resources();
        assert!(draw.retired.contains(&second));
        let (third, _) = draw.image_source_texture(&changed).unwrap();
        assert_ne!(second, third);
    }
    fn values<const N: usize>(v: &Value) -> [f64; N] {
        std::array::from_fn(|i| v[i].as_f64().unwrap())
    }
    fn hash(bytes: &[u8]) -> String {
        let mut n = 0xcbf29ce484222325u64;
        for b in bytes {
            n = (n ^ u64::from(*b)).wrapping_mul(0x100000001b3);
        }
        format!("{n:016x}")
    }
    #[test]
    fn exact_browser_rotated_image_records() {
        let source: Value =
            serde_json::from_str(include_str!("../../tests/goldens/image-math.json")).unwrap();
        let gold: Value = serde_json::from_str(include_str!(
            "../../tests/goldens/rotated-image-records.json"
        ))
        .unwrap();
        for (i, c) in gold["cases"].as_array().unwrap().iter().enumerate() {
            let src = &source["cases"][c["sourceCase"].as_u64().unwrap() as usize];
            let asset = TextureAsset {
                id: AssetId(format!("case:{i}")),
                width: src["width"].as_u64().unwrap() as u32,
                height: src["height"].as_u64().unwrap() as u32,
                rgba: src["data"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_u64().unwrap() as u8)
                    .collect::<Vec<_>>()
                    .into(),
                coverage: false,
            };
            let mut draw = DrawPreparer::new();
            draw.scale = c["scale"].as_f64().unwrap();
            draw.frame = 1;
            draw.packet.texels = byte_float_texels();
            let mut ctx = BuildContext::new(
                FRAME_TARGET,
                c["targetSize"][0].as_u64().unwrap() as u32,
                c["targetSize"][1].as_u64().unwrap() as u32,
                values(&c["origin"]),
            );
            let r = &c["rect"];
            let raw = values::<4>(&r["raw"]);
            let rect = Rect::new(
                r["x"].as_f64().unwrap(),
                r["y"].as_f64().unwrap(),
                r["w"].as_f64().unwrap(),
                r["h"].as_f64().unwrap(),
            );
            draw.rotated_image_record(
                &mut ctx,
                &c["node"],
                &asset,
                PhysicalRect {
                    rect,
                    raw: Rect::new(raw[0], raw[1], raw[2], raw[3]),
                    snapped: false,
                },
                values(&c["radius"]),
            );
            let expected: Vec<[u32; 4]> = c["texelBits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| std::array::from_fn(|k| v[k].as_u64().unwrap() as u32))
                .collect();
            let actual: Vec<_> = draw.packet.texels[64..]
                .iter()
                .map(|v| v.map(f32::to_bits))
                .collect();
            // R_INTERFACE_RECORD_GOLDEN_FIELDS=<file> lists the records as they are now (case, then its texels' bits)
            // instead of comparing: for re-recording them after the record's layout or its mip level changed
            if let Some(out) = std::env::var_os("R_INTERFACE_RECORD_GOLDEN_FIELDS") {
                use std::io::Write;
                let mut file =
                    std::fs::OpenOptions::new().create(true).append(true).open(out).expect("the list");
                writeln!(file, "{i} {}", serde_json::to_string(&actual).unwrap()).unwrap();
                let mips: Vec<String> = draw.packet.textures[0].levels.iter().map(|l| hash(&l.bytes)).collect();
                writeln!(file, "h{i} {}", serde_json::to_string(&mips).unwrap()).unwrap();
                continue;
            }
            assert_eq!(actual, expected, "record case {i}");
            for (level, expected) in draw.packet.textures[0]
                .levels
                .iter()
                .zip(c["mipHashes"].as_array().unwrap())
            {
                assert_eq!(
                    hash(&level.bytes),
                    expected.as_str().unwrap(),
                    "mip case {i}"
                );
            }
        }
    }

    /// A turned image whose parts the drawn texture shows: a 16 x 16 asset and an image node turned `turn` degrees
    /// about (cx, cy), drawn into a fresh preparer at device scale 1
    fn turned_image(node: Value, texels: Vec<u8>, turn: f64, rect: [f64; 4]) -> (DrawPreparer, BuildContext) {
        let asset = TextureAsset {
            id: AssetId("turned".into()),
            width: 16,
            height: 16,
            rgba: texels.into(),
            coverage: false,
        };
        let (s, c) = turn.to_radians().sin_cos();
        let (cx, cy) = (rect[0] + rect[2] / 2., rect[1] + rect[3] / 2.);
        let mut node = node;
        node["matrix"] = serde_json::json!([c, s, -s, c, cx - c * cx + s * cy, cy - s * cx - c * cy]);
        let mut draw = DrawPreparer::new();
        draw.scale = 1.;
        draw.frame = 1;
        draw.packet.width = 120;
        draw.packet.height = 100;
        draw.packet.texels = byte_float_texels();
        let mut ctx = BuildContext::new(FRAME_TARGET, 120, 100, [0.; 2]);
        let raw = Rect::new(rect[0], rect[1], rect[2], rect[3]);
        draw.rotated_image_record(&mut ctx, &node, &asset, PhysicalRect { rect: raw, raw, snapped: false }, [0.; 4]);
        (draw, ctx)
    }

    /// fixtures/image-probe-turnslice.luau: a client draws each part of a turned 9-slice as a turned quad of its own
    /// with its own anti-aliasing strip, in row order; a quarter turn (no strip) stays one record of nine quads
    #[test]
    fn a_turned_slice_is_a_turned_quad_per_part() {
        let node = serde_json::json!({"image": {"scaleType": "Slice", "sliceCenter": [2, 2, 14, 14], "color": [1, 1, 1]}});
        // Each IMAGE_ROTATED record: its kind in texel 2, its bounds in texel 5, its quad count in texel 7, then 14
        // texels, 3 a quad and the strips' 2
        let records = |draw: &DrawPreparer| -> Vec<([f32; 4], usize)> {
            let t = &draw.packet.texels;
            let mut at = 64;
            let mut out = Vec::new();
            while at < t.len() {
                assert_eq!(t[at + 2][0], 7.);
                let count = t[at + 7][1] as usize;
                out.push((t[at + 5], count));
                at += 16 + 3 * count;
            }
            out
        };
        let (draw, _) = turned_image(node.clone(), vec![255; 1024], 20., [20., 30., 60., 40.]);
        let (xs, ys) = ([20f32, 22., 78., 80.], [30f32, 32., 68., 70.]);
        let parts: Vec<([f32; 4], usize)> =
            (0..9).map(|k| ([xs[k % 3], ys[k / 3], xs[k % 3 + 1], ys[k / 3 + 1]], 1)).collect();
        assert_eq!(records(&draw), parts);
        let (draw, _) = turned_image(node, vec![255; 1024], 90., [20., 30., 60., 40.]);
        assert_eq!(records(&draw), vec![([20., 30., 80., 70.], 9)]);
    }

    /// fixtures/image-probe-turnslice3.luau (PixRect2): a turned Pixelated image's anti-aliasing strip carries its
    /// edge's own texture coordinate, and on a texel boundary (an ImageRect crop's edge) a client's point sampler
    /// takes the texel above it: outside the right and bottom edges the texel past the crop, outside the left and
    /// top ones the crop's own. Columns 1 and 14 and rows 5 and 12 are white, the crop (2, 6) to (14, 12) black
    #[test]
    fn a_turned_pixelated_strip_on_a_texel_boundary_takes_the_texel_above() -> anyhow::Result<()> {
        let mut gpu = match pollster::block_on(super::super::gpu::GpuRenderer::headless()) {
            Ok(gpu) => gpu,
            Err(error) => {
                eprintln!("skipped: no GPU adapter ({error})");
                return Ok(());
            }
        };
        let texels: Vec<u8> = (0..256)
            .flat_map(|i| {
                let lit = matches!(i % 16, 1 | 14) || matches!(i / 16, 5 | 12);
                [if lit { 255 } else { 0 }, 0, 0, 255]
            })
            .collect();
        let node = serde_json::json!({"image": {"scaleType": "Stretch", "color": [1, 1, 1], "resample": "Pixelated", "rectOffset": [2, 6], "rectSize": [12, 6]}});
        let (x, y, w, h, turn) = (10., 20., 100., 60., -35f64);
        let (mut draw, ctx) = turned_image(node, texels, turn, [x, y, w, h]);
        draw.finish_pass(ctx);
        gpu.render(&draw.packet)?;
        let pixels = gpu.readback_rgba()?;
        let (s, c) = turn.to_radians().sin_cos();
        let (cx, cy) = (x + w / 2., y + h / 2.);
        // [top, right, bottom, left]: strip pixels lit, and all of them
        let mut lit = [[0; 2]; 4];
        for j in 0..100 {
            for i in 0..120 {
                let (dx, dy) = (i as f64 + 0.5 - cx, j as f64 + 0.5 - cy);
                let (lx, ly) = (c * dx + s * dy + w / 2., -s * dx + c * dy + h / 2.);
                // Half a pixel or less outside one edge, away from the corners' mitres
                let edge = if (2.0..h - 2.).contains(&ly) && (w + 0.05..w + 0.5).contains(&lx) {
                    1
                } else if (2.0..h - 2.).contains(&ly) && (-0.5..-0.05).contains(&lx) {
                    3
                } else if (2.0..w - 2.).contains(&lx) && (-0.5..-0.05).contains(&ly) {
                    0
                } else if (2.0..w - 2.).contains(&lx) && (h + 0.05..h + 0.5).contains(&ly) {
                    2
                } else {
                    continue;
                };
                lit[edge][0] += (pixels[(j * 120 + i) * 4] > 60) as usize;
                lit[edge][1] += 1;
            }
        }
        assert!(lit.iter().all(|[_, n]| *n > 10), "{lit:?}");
        assert_eq!(lit.map(|[on, n]| on == n || on == 0).to_vec(), vec![true; 4], "{lit:?}");
        assert_eq!(lit.map(|[on, _]| on > 0), [false, true, true, false], "{lit:?}");
        Ok(())
    }
}
