//! Exported, FreeType-shaped text. No native font substitution or reshaping occurs here.
//! Arithmetic and draw order follow Studio's measured text pipeline (notes/text.md).
use crate::assets::{AssetStore, GlyphKey};
use serde_json::Value;
use std::{fmt, sync::Arc};

#[derive(Clone, Debug)]
pub struct TextQuad {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
    /// Applied after filtering, as Canvas globalAlpha.
    pub opacity: f64,
    /// Editing backgrounds/caret use axis-aligned target rectangles.
    pub translation_only: bool,
    /// 0 = unrestricted, 1 = outside all rects, 2 = inside any rect.
    pub selection_mode: u8,
    /// Device-local [left, top, right, bottom]; add node translation only, like buildTextEditing.
    pub selection_rects: Vec<[f64; 4]>,
    /// A synthetic italic glyph under a rotation, [skew, pivot]: the image's local (x, y) is drawn at
    /// (x + skew x (pivot - y), y) before the node's transform, so the glyph is resampled once (`rotated`)
    pub shear: Option<[f64; 2]>,
    /// `rgba` holds straight colour (an unrotated text layer, composite_pixels), blended as Studio blends text:
    /// round((c A + D (255 - A)) / 255); else premultiplied bytes
    pub straight: bool,
}

#[derive(Debug)]
pub struct TextError(pub String);
impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for TextError {}

#[derive(Clone)]
struct Placement {
    font: u32,
    glyph: u32,
    ppem: f64,
    run: Option<usize>,
    bold: u32,
    /// Synthetic italic: italic requested on a face without an italic file (its quads skew, Quad::skew).
    italic: bool,
    scale: f64,
    /// Rotated text: scaled quad corners stay unrounded (fixtures/text-probe-fracsize.luau)
    unsnapped: bool,
    /// Drawn: false for glyphs MaxVisibleGraphemes hides (the line's `shown` / `ellipsis`); they still
    /// place the baseline and are still atlas requirements
    shown: bool,
    /// The pen's quarter-pixel phase (a text with `subpixel`: 4), None for whole-pixel text
    quarter: Option<u8>,
    /// Rasterized unhinted (a text with `soft`: a BillboardGui's TextScaled text, export.rs world_text_lines)
    soft: bool,
    x: f64,
    /// Quarter-pixel text under a text glow: the glyph's exact pen (the line's `pens`, export.rs), which its glow
    /// follows (`field_glow`)
    exact: Option<f64>,
    /// The legacy TextStroke copies left and right of a tied pen that round another way than the glyph
    /// (the line's `copies`, export.rs `tie_step`): the glyph at their x and quarter-pixel phase
    copies: Option<Box<[Placement; 2]>>,
    baseline: f64,
}
struct Line {
    ox: f64,
    baseline: f64,
    runs: Vec<Value>,
    main: Placement,
    placements: Vec<Placement>,
}
#[derive(Clone)]
struct Quad {
    x: f64,
    y: f64,
    w: usize,
    h: usize,
    coverage: Arc<[u8]>,
    bounds: [f64; 4],
    scaled: bool,
    /// Synthetic italic (TEXT_ITALIC_SKEW): the quad's top slides right by skew x its height,
    /// pivoting on its bottom edge
    skew: f64,
    /// How far below the quad's bottom edge the skew pivots: 0, except on a scaled quad, whose skew pivots on
    /// the bottom edge it had before its corners were rounded to whole px (`placed_quad`)
    pivot: f64,
    color: [f64; 3],
    alpha: f64,
    shade: Option<Shade>,
    /// How far the snapped corners of a scaled quad were from a snapping boundary (snap_device's floor
    /// argument's distance to the nearest integer; infinite when nothing was snapped): a quad moved by
    /// whole px snaps to the moved corners when this is not tiny (TextLayerCache node entries)
    margin: f64,
}
/// Synthetic italic slope, applied to a face without an italic file (fixtures/text-probe-synth.luau
/// FaceItalic18 / 36 and Rich72: 0 px > 2 levels for 0.2197..0.2199, least absolute error at 0.21985).
/// Studio 0.747 shears about the baseline in whole pixels: the quad, still pivoting on its bottom edge,
/// starts round(skew x the px its bottom edge is below the baseline) further left (`italic_lean`). A glyph
/// standing on the baseline is 2 px below it with its padding and stays; "g" at 23 px ppem (7 px) moves 2 px,
/// at 45 px ppem (12 px) 3 px, a 3 px deep "x" 1 px, and a stroke band its radius deeper more
/// (fixtures/text-probe-synth.luau FaceItalic18 217 -> 0 px, FaceItalic36 538 -> 0, RichPermanentMarker
/// 249 -> 0, RichStrokeBold 819 -> 0).
const TEXT_ITALIC_SKEW: f64 = 0.21985;
/// Whole px a synthetic italic quad whose bottom edge is `depth` px below the baseline starts further left.
fn italic_lean(skew: f64, depth: f64) -> f64 {
    (skew * depth + 0.5).floor()
}
impl Quad {
    /// The coverage box: the quad's box, widened on the right by ceil(skew x height)
    fn cover(&self) -> [f64; 4] {
        let [l, t, r, b] = self.bounds;
        [l, t, r + (self.skew * (b - t + self.pivot)).ceil().max(0.0), b]
    }
    fn resampled(&self) -> bool {
        self.scaled || self.skew != 0.0
    }
}
type Shade = super::gradients::GradientMesh;
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn num(v: &Value, default: f64) -> f64 {
    v.as_f64().filter(|n| n.is_finite()).unwrap_or(default)
}
fn n(v: &Value, key: &str, default: f64) -> f64 {
    num(&v[key], default)
}
fn snap(v: f64) -> f64 {
    (v + 0.5).floor()
}
fn byte(v: f64) -> f64 {
    (v * 256.0).floor().clamp(0.0, 255.0)
}
fn gpu8(v: f64) -> f64 {
    (((v * 4096.0).floor() * 255.0 + 2047.0) / 4096.0)
        .floor()
        .clamp(0.0, 255.0)
}
fn alpha(v: &Value) -> f64 {
    byte(1.0 - n(v, "transparency", 0.0))
}
fn color(v: &Value, fallback: [f64; 3]) -> [f64; 3] {
    if v.is_array() {
        std::array::from_fn(|i| byte(num(&v[i], 0.0)))
    } else {
        fallback
    }
}
fn premul(c: f64, a: f64) -> u8 {
    ((c * a + 127.0) / 255.0).floor().clamp(0.0, 255.0) as u8
}
/// The font units a glyph's ppem spreads over S + 1 px: the scene font's `sizeUnits` (a face with a line
/// gap, sized with the gap: engine/text/layout.rs height_units), else ascender - descender (every other
/// face, and scenes saved before faces with a line gap were sized with it).
pub(crate) fn size_units(font: &Value) -> f64 {
    n(font, "sizeUnits", n(font, "ascender", 0.0) - n(font, "descender", 0.0))
}
/// The pixel size S of a glyph's ppem.
fn font_size(font: &Value, ppem: f64) -> f64 {
    snap(ppem * size_units(font) / n(font, "unitsPerEm", 1.0)) - 1.0
}
/// The baseline below the line top: the ascender's share of the S + 1 px line, line gap included
/// (text-baseline).
fn ascent(font: &Value, ppem: f64) -> f64 {
    let span = n(font, "ascender", 0.0) - n(font, "descender", 0.0);
    snap(
        n(font, "ascender", 0.0) * ppem / n(font, "unitsPerEm", 1.0) * size_units(font)
            / (span + n(font, "lineGap", 0.0)),
    )
}

/// The face whose metrics place a glyph's line, and the glyph's ppem in it: the label's own face (`text.face`),
/// a rich run's (`metrics`), whichever face the glyph itself falls back to (export.rs `face_metrics`); the
/// glyph's own in scenes saved before those fields.
fn line_face<'a>(text: &'a Value, run: Option<usize>, font: &'a Value, ppem: f64) -> (&'a Value, f64) {
    let metrics = match run {
        Some(run) => &text["runs"][run]["metrics"],
        None => &text["face"],
    };
    if !metrics.is_object() || size_units(metrics) <= 0.0 {
        return (font, ppem);
    }
    let own = n(metrics, "unitsPerEm", 0.0) == n(font, "unitsPerEm", 1.0)
        && n(metrics, "ascender", 0.0) == n(font, "ascender", 0.0)
        && n(metrics, "descender", 0.0) == n(font, "descender", 0.0)
        && size_units(metrics) == size_units(font);
    if own {
        return (font, ppem);
    }
    let size = font_size(font, ppem);
    let scaled = (size + 1.0) * n(metrics, "unitsPerEm", 1.0) / size_units(metrics);
    (metrics, (scaled * 1e5).round() / 1e5)
}
fn placements(text: &Value, fonts: &Value, rotated: bool, device_scale: f64) -> (Vec<Placement>, Vec<Line>) {
    let mut out = Vec::new();
    let mut lines = Vec::new();
    let soft = crate::glyphs::text_soft(text);
    for line in arr(&text["lines"]) {
        let px = n(line, "px", snap(n(line, "x", 0.0)));
        let ox = if rotated { n(line, "ux", px) } else { px };
        // An unrotated line's top lands on a whole device pixel as an alignment anchor does (`line_top`: up from 0.001
        // GUI px below k + 0.5)
        let top = if rotated { n(line, "top", 0.0) } else { line_top(n(line, "top", 0.0), device_scale) };
        let mut local = Vec::new();
        let mut largest = f64::NEG_INFINITY;
        let mut asc = 0.0;
        let mut main = None;
        // A rich line's tallest whitespace taller than its glyphs (export.rs tallest_space) places its baseline
        let space = line["space"].as_array().filter(|space| space.len() >= 3).and_then(|space| {
            let font = &fonts[num(&space[0], 0.0) as usize];
            (!font.is_null()).then(|| (font, num(&space[1], 0.0), space[2].as_u64().map(|v| v as usize)))
        });
        let glyphs = arr(&line["glyphs"]);
        // MaxVisibleGraphemes (export.rs reveal_line): the first `shown` entries and the last `ellipsis` are drawn
        let shown = line["shown"].as_u64().map_or(glyphs.len(), |v| v as usize);
        let tail = glyphs.len() - line["ellipsis"].as_u64().map_or(0, |v| v as usize).min(glyphs.len());
        for (index, glyph) in glyphs.iter().enumerate() {
            let fi = num(&glyph[0], 0.0) as usize;
            let font = &fonts[fi];
            if font.is_null() {
                continue;
            }
            let ppem = num(&glyph[3], 0.0);
            let run = glyph.get(4).and_then(Value::as_u64).map(|v| v as usize);
            let info = run.map(|i| &text["runs"][i]);
            let requested = info
                .map(|r| {
                    n(
                        r,
                        "weight",
                        if r["bold"].as_bool() == Some(true) {
                            700.0
                        } else {
                            400.0
                        },
                    )
                })
                .unwrap_or(n(text, "weight", 0.0));
            let face = info
                .map(|r| n(&r["face"], "weight", n(font, "weight", 400.0)))
                .unwrap_or(n(font, "weight", 400.0));
            // cli/r-interface.mjs textSyntheticItalic
            let italic_requested =
                info.is_some_and(|r| r["italic"] == true) || text["style"] == "italic";
            let face_italic = info
                .and_then(|r| r["face"]["italic"].as_bool())
                .unwrap_or(font["style"] == "italic");
            let size = font_size(font, ppem);
            let base = n(text, "quadScale", 1.0);
            let base = if base > 0.0 { base } else { 1.0 };
            let scale = info
                .map(|r| n(r, "quadScale", base))
                .filter(|r| *r > 0.0)
                .unwrap_or(base);
            // A glyph larger than the client rasterizes is drawn from its raster at that size, its quad scaled up
            // (glyphs.rs raster_ppem); its line keeps the glyph's own size
            let (raster_ppem, factor) = crate::glyphs::raster_ppem(font, ppem, device_scale);
            let (raster_size, scale) = (font_size(font, raster_ppem), scale * factor);
            let p = Placement {
                font: fi as u32,
                glyph: num(&glyph[1], 0.0) as u32,
                ppem: raster_ppem,
                run,
                bold: if requested >= 600.0 && face < 600.0 && raster_size > 0.0 {
                    (2.0 * raster_size) as u32
                } else {
                    0
                },
                italic: italic_requested && !face_italic,
                scale,
                unsnapped: rotated,
                shown: index < shown || index >= tail,
                quarter: crate::glyphs::text_quarter(text, glyph.get(2), rotated),
                soft,
                // Quarter-pixel text: the whole pixel under the pen (its bitmap carries the quarter); rotated,
                // the exact pen (the unshifted bitmap, resampled)
                x: ox + match (text["subpixel"] == 4, rotated) {
                    (true, true) => num(&glyph[2], 0.0),
                    (true, false) => (num(&glyph[2], 0.0) + 0.125).floor(),
                    (false, _) => snap(num(&glyph[2], 0.0)),
                },
                exact: if rotated { None } else { line["pens"].get(index).and_then(Value::as_f64).map(|pen| ox + pen) },
                copies: None,
                baseline: 0.0,
            };
            let mut p = p;
            if let Some(copy) = arr(&line["copies"]).iter().find(|copy| copy[0].as_u64() == Some(index as u64)) {
                let side = |side: usize| Placement {
                    x: ox + (num(&copy[side], 0.0) + 0.125).floor(),
                    quarter: crate::glyphs::text_quarter(text, copy.get(side), false),
                    ..p.clone()
                };
                p.copies = Some(Box::new([side(1), side(2)]));
            }
            if size > largest {
                largest = size;
                let (face, face_ppem) = line_face(text, run, font, ppem);
                asc = ascent(face, face_ppem);
                main = Some(p.clone());
            }
            local.push(p);
        }
        if let Some((font, ppem, run)) = space {
            if font_size(font, ppem) > largest {
                let (face, face_ppem) = line_face(text, run, font, ppem);
                asc = ascent(face, face_ppem);
            }
        }
        for p in &mut local {
            p.baseline = top + asc;
            for copy in p.copies.iter_mut().flat_map(|copies| copies.iter_mut()) {
                copy.baseline = top + asc;
            }
        }
        if let Some(main) = main {
            if !arr(&line["runs"]).is_empty() {
                lines.push(Line {
                    ox,
                    baseline: top + asc,
                    runs: arr(&line["runs"]).to_vec(),
                    main,
                    placements: local.clone(),
                });
            }
        }
        out.extend(local);
    }
    (out, lines)
}

/// The text's UIGradient over the node's rect: the fill's gradient (gradients::GradientMesh), multiplying the
/// text's colour and opacity
fn triangles(gradient: &Value, rect: [f64; 4], bounds: [f64; 4], color: [f64; 3], alpha: f64) -> Shade {
    super::gradients::gradient_mesh(gradient, rect, color, alpha, bounds)
}
fn shading(q: &Quad, x: f64, y: f64, coverage: f64) -> [f64; 4] {
    if let Some(shade) = &q.shade {
        // The gradient at the place the texel is drawn, dithered by that place's pixel
        let c = shade.at([x, y]);
        return [c[0], c[1], c[2], gpu8(coverage / 255.0 * (c[3] / 255.0))];
    }
    [
        q.color[0],
        q.color[1],
        q.color[2],
        gpu8(coverage / 255.0 * (q.alpha / 255.0)),
    ]
}

/// UIStroke radius: tenths of a device px as floor(f32(thickness x f32(DPI x 10))), then truncated to 1/64:
/// thickness 1.8 at 1.5x is 2.7 px, not the 2.6 of f32(f32(thickness x DPI) x 10) (a "Play" button
/// 224 -> 0 px > 2, notes/text.md).
fn stroke_radius(stroke: &Value, scale: f64) -> f64 {
    crate::glyphs::text_stroke_radius(n(stroke, "thickness", 0.0), scale)
}
fn glyph_keys(p: &Placement, stroke: f64, join: Option<&str>) -> Vec<GlyphKey> {
    let mut style = join.unwrap_or("").to_string();
    if p.bold > 0 {
        if !style.is_empty() {
            style.push('+');
        }
        style.push_str(&format!("b{}", p.bold));
    }
    let quarter = p.quarter.map(|quarter| format!("q{quarter}"));
    let with_quarter = |style: &str| {
        let style = match &quarter {
            Some(quarter) if style.is_empty() => quarter.clone(),
            Some(quarter) => format!("{style}+{quarter}"),
            None => style.to_string(),
        };
        // (soft text: unhinted, the token last as glyphs.rs atlas_entries writes it)
        if p.soft { crate::glyphs::unhinted_style(Some(&style)) } else { style }
    };
    let style = with_quarter(&style);
    let mut keys = vec![GlyphKey::new(
        p.font,
        p.ppem,
        p.glyph,
        stroke,
        if style.is_empty() { None } else { Some(&style) },
    )];
    if p.bold > 0 {
        let plain = with_quarter(join.unwrap_or(""));
        keys.push(GlyphKey::new(p.font, p.ppem, p.glyph, stroke, if plain.is_empty() { None } else { Some(&plain) }));
    }
    if p.italic {
        // Atlases built when italic was an atlas variant ("…+i", already slanted: drawn without the skew)
        let legacy = if style.is_empty() { "i".to_string() } else { format!("{style}+i") };
        keys.push(GlyphKey::new(p.font, p.ppem, p.glyph, stroke, Some(&legacy)));
    }
    keys
}
/// Whether `key` is the legacy slanted italic variant of glyph_keys
fn legacy_italic(key: &GlyphKey) -> bool {
    key.0.ends_with("|i") || key.0.ends_with("+i")
}

struct GlyphDraw<'a> {
    placement: &'a Placement,
    stroke: f64,
    join: Option<&'static str>,
    offset: [f64; 2],
    color: [f64; 3],
    alpha: f64,
    gradient: &'a Value,
}

/// Shared draw planning keeps manifest readiness and actual glyph lookup in lockstep.
fn glyph_draws<'a>(
    node: &'a Value,
    placements: &'a [Placement],
    scale: f64,
    intrinsic: bool,
) -> Vec<GlyphDraw<'a>> {
    let text = &node["text"];
    let gradient = &node["gradient"];
    let mut draws = Vec::new();
    // Glyphs MaxVisibleGraphemes hides draw nothing (fill, strokes, legacy stroke), but stay requirements
    let placements: Vec<&'a Placement> = placements.iter().filter(|p| intrinsic || p.shown).collect();
    let tag = |p: &Placement| {
        p.run
            .map(|i| &text["runs"][i]["stroke"])
            .filter(|v| v.is_object())
    };
    let join = |s: &Value| match s["joins"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "miter" => Some("miter"),
        "bevel" => Some("bevel"),
        _ => None,
    };
    for stroke in arr(&node["strokes"])
        .iter()
        .filter(|s| s["mode"].as_str() == Some("Contextual"))
    {
        let radius = stroke_radius(stroke, scale);
        if radius <= 0.0 || (!intrinsic && alpha(stroke) <= 0.0) {
            continue;
        }
        let grad = if stroke["gradient"].is_object() {
            &stroke["gradient"]
        } else {
            gradient
        };
        for &p in &placements {
            if tag(p).is_some() {
                continue;
            }
            draws.push(GlyphDraw {
                placement: p,
                stroke: radius,
                join: join(stroke),
                offset: [0.0; 2],
                color: color(&stroke["color"], [0.0; 3]),
                alpha: alpha(stroke),
                gradient: grad,
            });
        }
    }
    for &p in &placements {
        if let Some(stroke) = tag(p) {
            let radius = stroke_radius(stroke, scale);
            if radius > 0.0 && (intrinsic || alpha(stroke) > 0.0) {
                draws.push(GlyphDraw {
                    placement: p,
                    stroke: radius,
                    join: join(stroke),
                    offset: [0.0; 2],
                    color: color(&stroke["color"], [0.0; 3]),
                    alpha: alpha(stroke),
                    gradient,
                });
            }
        }
    }
    if text["stroke"].is_object() {
        let a = byte(
            (1.0 - n(&text["stroke"], "transparency", 0.0)) * (1.0 - n(text, "transparency", 0.0)),
        );
        if a > 0.0 && !intrinsic {
            for offset in [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]] {
                for &p in &placements {
                    let p: &Placement = match &p.copies {
                        Some(copies) => &copies[if offset[0] < 0.0 { 0 } else { 1 }],
                        None => p,
                    };
                    draws.push(GlyphDraw {
                        placement: p,
                        stroke: 0.0,
                        join: None,
                        offset,
                        color: color(&text["stroke"]["color"], [0.0; 3]),
                        alpha: a,
                        gradient,
                    });
                }
            }
        }
    }
    for &p in &placements {
        let (c, a) = run_paint(text, p.run.map(|i| &text["runs"][i]));
        if intrinsic || a > 0.0 {
            draws.push(GlyphDraw {
                placement: p,
                stroke: 0.0,
                join: None,
                offset: [0.0; 2],
                color: c,
                alpha: a,
                gradient,
            });
        }
    }
    draws
}

/// Each row is one required glyph variant, with acceptable atlas keys in lookup order.
/// The optional second key is precisely the renderer's pre-synthetic-bold atlas fallback.
/// This examines exported layout only; it never copies coverage or rasterizes a glyph.
/// As in cli/r-interface.mjs atlasEntries, intrinsic requirements ignore opacity and visibility.
pub fn glyph_requirements(node: &Value, fonts: &Value, scale: f64) -> Vec<Vec<GlyphKey>> {
    let (placements, _) = placements(&node["text"], fonts, node["matrix"].is_array(), scale);
    let mut seen = std::collections::HashSet::new();
    let mut requirements = Vec::new();
    for draw in glyph_draws(node, &placements, scale, true) {
        let keys = glyph_keys(draw.placement, draw.stroke, draw.join);
        if seen.insert(keys.clone()) {
            requirements.push(keys);
        }
    }
    if crate::glyphs::text_glow(node) {
        for p in &placements {
            let keys = unhinted_keys(p);
            if seen.insert(keys.clone()) {
                requirements.push(keys);
            }
        }
    }
    requirements
}
/// A glyph's atlas bitmap as glyph_quad uses it: coverage bytes (alpha of the atlas rows), size,
/// bearings and whether it came from the legacy slanted italic variant
#[derive(Clone)]
struct GlyphBitmap {
    coverage: Arc<[u8]>,
    w: u32,
    h: u32,
    left: i32,
    top: i32,
    slanted: bool,
    /// A colour glyph's layers (the atlas row's `layers`), bottom first; its own coverage is empty
    layers: Vec<GlyphLayer>,
}
/// A colour glyph's layer: a coverage bitmap and its palette colour (straight RGBA), or the text colour
#[derive(Clone)]
struct GlyphLayer {
    bitmap: GlyphBitmap,
    color: [u8; 4],
    foreground: bool,
}
/// The coverage (alpha) of a page's w x h texels at (x, y)
fn page_coverage(page: &crate::assets::TextureAsset, x: u32, y: u32, w: u32, h: u32) -> Result<Arc<[u8]>, TextError> {
    if x + w > page.width || y + h > page.height {
        return Err(TextError("glyph lies outside atlas page".into()));
    }
    let mut coverage = Vec::with_capacity((w * h) as usize);
    if page.coverage {
        // (a page rasterized here: its bytes are the coverage)
        for y in y..y + h {
            let start = (y * page.width + x) as usize;
            coverage.extend_from_slice(&page.rgba[start..start + w as usize]);
        }
        return Ok(coverage.into());
    }
    for y in y..y + h {
        for x in x..x + w {
            coverage.push(page.rgba[((y * page.width + x) * 4 + 3) as usize]);
        }
    }
    Ok(coverage.into())
}
/// Glyph bitmaps by their lookup inputs, valid while the glyph atlases are (TextLayerCache::begin_frame
/// clears it when the assets change): a glyph is looked up and copied out of its page once
type GlyphMemo = rustc_hash::FxHashMap<(u32, u64, u32, u64, u32, bool, u8, Option<u8>), Option<GlyphBitmap>>;
fn glyph_bitmap(
    p: &Placement,
    stroke: f64,
    join: Option<&str>,
    assets: &AssetStore,
) -> Result<Option<GlyphBitmap>, TextError> {
    glyph_bitmap_of(&glyph_keys(p, stroke, join), assets)
}
/// The unhinted variant of each of a fill glyph's keys (glyphs.rs UNHINTED)
fn unhinted_keys(p: &Placement) -> Vec<GlyphKey> {
    glyph_keys(p, 0.0, None)
        .into_iter()
        .map(|key| {
            let style = key.0.splitn(5, '|').nth(4).map(str::to_string);
            let base: Vec<&str> = key.0.splitn(5, '|').take(4).collect();
            GlyphKey(format!("{}|{}", base.join("|"), crate::glyphs::unhinted_style(style.as_deref())))
        })
        .collect()
}
fn glyph_bitmap_of(keys: &[GlyphKey], assets: &AssetStore) -> Result<Option<GlyphBitmap>, TextError> {
    let found = keys.iter().find_map(|key| assets.glyph(key).map(|entry| (entry, legacy_italic(key))));
    let (entry, slanted) = found.ok_or_else(|| TextError(format!("missing shaped glyph {}", keys[0].0)))?;
    let drawn = |w: u32, h: u32| w > 0 && h > 0;
    if !drawn(entry.w, entry.h) && !entry.layers.iter().any(|layer| drawn(layer.w, layer.h)) {
        return Ok(None);
    }
    let page = assets
        .texture(&entry.page)
        .ok_or_else(|| TextError(format!("missing glyph atlas page {:?}", entry.page)))?;
    let mut layers = Vec::with_capacity(entry.layers.len());
    for layer in entry.layers.iter().filter(|layer| drawn(layer.w, layer.h)) {
        layers.push(GlyphLayer {
            bitmap: GlyphBitmap {
                coverage: page_coverage(page, layer.x, layer.y, layer.w, layer.h)?,
                w: layer.w,
                h: layer.h,
                left: layer.left,
                top: layer.top,
                slanted,
                layers: Vec::new(),
            },
            color: layer.color,
            foreground: layer.foreground,
        });
    }
    Ok(Some(GlyphBitmap {
        coverage: page_coverage(page, entry.x, entry.y, entry.w, entry.h)?,
        w: entry.w,
        h: entry.h,
        left: entry.left,
        top: entry.top,
        slanted,
        layers,
    }))
}
fn glyph_quad(
    p: &Placement,
    stroke: f64,
    join: Option<&str>,
    offset: [f64; 2],
    color: [f64; 3],
    alpha: f64,
    gradient: &Value,
    rect: [f64; 4],
    assets: &AssetStore,
    dpi: f64,
    memo: Option<&mut GlyphMemo>,
    out: &mut Vec<Quad>,
) -> Result<(), TextError> {
    let bitmap = match memo {
        Some(memo) => {
            let join_code = match join {
                None => 0,
                Some("miter") => 1,
                Some("bevel") => 2,
                Some(_) => 3,
            };
            let key = (p.font, p.ppem.to_bits(), p.glyph, stroke.to_bits(), p.bold, p.italic, join_code, p.quarter);
            match memo.get(&key) {
                Some(bitmap) if join_code != 3 => bitmap.clone(),
                _ => {
                    let bitmap = glyph_bitmap(p, stroke, join, assets)?;
                    if join_code != 3 {
                        memo.insert(key, bitmap.clone());
                    }
                    bitmap
                }
            }
        }
        None => glyph_bitmap(p, stroke, join, assets)?,
    };
    let Some(bitmap) = bitmap else {
        return Ok(());
    };
    if bitmap.layers.is_empty() {
        out.push(placed_quad(p, bitmap, offset, color, alpha, gradient, rect, dpi));
        return Ok(());
    }
    // A colour glyph (emoji): each COLR layer is a glyph quad of its own in its palette colour, blended on
    // its own (as Studio draws them: the "Half" eye at TextTransparency 0.5). TextColor3 and a rich-text
    // colour tint only `foreground` layers; transparency (label, run) and the UIGradient apply to every
    // layer; the legacy TextStroke's offset copies are not drawn around it. Measured:
    // fixtures/text-probe-emoji.luau (Red, Black, Rich, Legacy, Gradient, GradientFade, Half),
    // notes/text.md "Colour emoji".
    if offset != [0.0; 2] || stroke != 0.0 {
        return Ok(());
    }
    for layer in bitmap.layers {
        let (layer_color, layer_alpha) = if layer.foreground {
            (color, alpha)
        } else {
            (
                [layer.color[0] as f64, layer.color[1] as f64, layer.color[2] as f64],
                alpha * layer.color[3] as f64 / 255.0,
            )
        };
        out.push(placed_quad(p, layer.bitmap, offset, layer_color, layer_alpha, gradient, rect, dpi));
    }
    Ok(())
}
/// A glyph bitmap's quad at the placement's pen
fn placed_quad(
    p: &Placement,
    bitmap: GlyphBitmap,
    offset: [f64; 2],
    color: [f64; 3],
    alpha: f64,
    gradient: &Value,
    rect: [f64; 4],
    dpi: f64,
) -> Quad {
    let GlyphBitmap { coverage, w, h, left, top, slanted, .. } = bitmap;
    let x = p.x + left as f64 + offset[0];
    let y = p.baseline - top as f64 + offset[1];
    let w = w as usize;
    let h = h as usize;
    let s = p.scale;
    // Scaled quads (text.quadScale): corners rounded to whole px, except under a rotation, where Studio keeps
    // them unrounded (fixtures/text-probe-fracsize.luau RotPlain51 / RotFPlain37: 0 px > 2 unrounded, 1461-1676
    // rounded; a rotated "Mythic" label 2218 -> 0 px in the glyph quads). Rounded like frame edges (snap_device: up to
    // 1/960 logical px below k + 0.5 still lands on k + 1; button "Review & craft" "v" right edge 796.4994 ->
    // 797 at 1.5x, fixtures/text-probe-quadties.luau, notes/text.md Round 8)
    let mut margin = f64::INFINITY;
    let mut corner = |v: f64| {
        if p.unsnapped {
            return v;
        }
        let t = v * 256. + dpi * 4. / 15.;
        margin = margin.min(t - t.floor()).min(t.floor() + 1. - t);
        crate::render::geometry::snap_device(v, dpi)
    };
    let skew = if p.italic && !slanted { TEXT_ITALIC_SKEW } else { 0.0 };
    let bounds = if s == 1.0 {
        [x - 1.0, y - 1.0, x + w as f64 + 1.0, y + h as f64 + 1.0]
    } else {
        [
            corner(p.x + offset[0] + (left as f64 - 1.0) * s),
            corner(p.baseline + offset[1] - (top as f64 + 1.0) * s),
            corner(p.x + offset[0] + (left as f64 + w as f64 + 1.0) * s),
            corner(p.baseline + offset[1] + (h as f64 - top as f64 + 1.0) * s),
        ]
    };
    // Synthetic italic: the quad starts whole pixels further left the deeper it reaches below the baseline.
    // A scaled quad is skewed about the baseline before its corners are rounded: its left and right edges are
    // the rounded places of the skewed bottom corners, and the skew still pivots on the unrounded bottom edge
    // (fixtures/text-probe-synthscaled.luau, whole-pixel text: 16,808 -> 0 px; with whole lean on the rounded
    // box the descenders were up to 1 px narrower or wider and 0.02 px off).
    let mut pivot = 0.0;
    let (x, bounds) = if s != 1.0 && skew != 0.0 {
        let depth = (h as f64 - top as f64 + 1.0) * s;
        let lean = skew * depth;
        pivot = p.baseline + offset[1] + depth - bounds[3];
        let l = corner(p.x + offset[0] + (left as f64 - 1.0) * s - lean);
        let r = corner(p.x + offset[0] + (left as f64 + w as f64 + 1.0) * s - lean);
        (l, [l, bounds[1], r, bounds[3]])
    } else {
        // Rotated text leans by the exact skew (fixtures/text-probe-synth-rotated.luau, whole-pixel TextSize 36 and 30 at
        // -13 to 45 degrees: every glyph's centroid within 0.05 px of the client's, where the whole lean put them 0.2 to
        // 0.5 px off by their depth)
        let depth = bounds[3] - (p.baseline + offset[1]);
        let lean = if p.unsnapped { skew * depth } else { italic_lean(skew, depth) };
        (x - lean, [bounds[0] - lean, bounds[1], bounds[2] - lean, bounds[3]])
    };
    Quad {
        x,
        y,
        w,
        h,
        coverage,
        bounds,
        scaled: s != 1.0,
        skew,
        pivot,
        color,
        alpha,
        shade: if gradient.is_object() {
            Some(triangles(gradient, rect, bounds, color, alpha))
        } else {
            None
        },
        margin,
    }
}
fn rect_quad(
    bounds: [f64; 4],
    color: [f64; 3],
    alpha: f64,
    gradient: &Value,
    rect: [f64; 4],
) -> Quad {
    let w = (bounds[2] - bounds[0]).max(0.0) as usize;
    let h = (bounds[3] - bounds[1]).max(0.0) as usize;
    Quad {
        x: bounds[0],
        y: bounds[1],
        w,
        h,
        coverage: vec![255; w * h].into(),
        bounds,
        scaled: false,
        skew: 0.0,
        pivot: 0.0,
        color,
        alpha,
        shade: if gradient.is_object() {
            Some(triangles(gradient, rect, bounds, color, alpha))
        } else {
            None
        },
        margin: f64::INFINITY,
    }
}
fn run_paint(text: &Value, run: Option<&Value>) -> ([f64; 3], f64) {
    let c = color(&text["color"], [255.0; 3]);
    let a = alpha(text);
    if let Some(r) = run {
        (
            color(&r["color"], c),
            if r["transparency"].is_number() {
                byte((1.0 - n(r, "transparency", 0.0)) * (1.0 - n(text, "transparency", 0.0)))
            } else {
                a
            },
        )
    } else {
        (c, a)
    }
}
/// A rich text run's mark (highlight), underline or strikethrough
#[derive(Clone, Copy, PartialEq, Debug)]
enum Decoration {
    Mark,
    Underline,
    Strike,
}
/// A decoration's rect (device px, in the text's own space), the same with the line's exact thickness (a text
/// shadow's glow surrounds that one), its run and the device px a glyph-field texel of its run's text size spans
/// (field_glow's k)
struct DecorationRect {
    kind: Decoration,
    rect: [f64; 4],
    exact: [f64; 4],
    run: usize,
    k: f64,
}
/// Every line's rich-text marks, underlines and strikethroughs, run by run (a mark before the run's lines):
/// quads_memo draws them (marks under the glyphs, the lines over them), field_glow glows around them
fn decorations(text: &Value, fonts: &Value, lines: &[Line], scale: f64) -> Vec<DecorationRect> {
    let mut out = Vec::new();
    for line in lines {
        for segment in &line.runs {
            let ri = num(&segment[0], 0.0) as usize;
            let run = &text["runs"][ri];
            let rx0 = num(&segment[1], 0.0);
            let rx1 = num(&segment[2], 0.0);
            if rx1 <= rx0 || run.is_null() {
                continue;
            }
            let p = line
                .placements
                .iter()
                .find(|p| p.run == Some(ri))
                .unwrap_or(&line.main);
            let font = &fonts[p.font as usize];
            let size = font_size(font, p.ppem);
            let (face, face_ppem) = line_face(text, Some(ri), font, p.ppem);
            let top = line.baseline - ascent(face, face_ppem);
            let t = (size / scale / 20.0 - 1e-9).ceil() * scale;
            let l = line.ox + rx0;
            let r = line.ox + rx1;
            let k = size * p.scale / 56.0;
            let mut push = |kind, rect, exact| out.push(DecorationRect { kind, rect, exact, run: ri, k });
            if run["mark"].is_object() && alpha(&run["mark"]) > 0.0 {
                push(Decoration::Mark, [l, top, r, top + size], [l, top, r, top + size]);
            }
            if run["underline"].as_bool() == Some(true) {
                push(Decoration::Underline, [l, top + size - t.floor().max(1.0), r, top + size], [l, top + size - t, r, top + size]);
            }
            if run["strike"].as_bool() == Some(true) {
                let y = top + (size / 2.0).ceil() + 1.0;
                push(Decoration::Strike, [l, y, r, y + t.ceil().max(1.0)], [l, y, r, y + t]);
            }
        }
    }
    out
}
fn quads(
    node: &Value,
    fonts: &Value,
    assets: &AssetStore,
    scale: f64,
) -> Result<Vec<Quad>, TextError> {
    quads_memo(node, fonts, assets, scale, None)
}
fn quads_memo(
    node: &Value,
    fonts: &Value,
    assets: &AssetStore,
    scale: f64,
    mut memo: Option<&mut GlyphMemo>,
) -> Result<Vec<Quad>, TextError> {
    let text = &node["text"];
    let (placements, lines) = placements(text, fonts, node["matrix"].is_array(), scale);
    let gradient = &node["gradient"];
    let rect =
        std::array::from_fn(|i| ((num(&node["rect"][i], 0.0) as f32) * (scale as f32)) as f64);
    let mut marks = Vec::new();
    let mut decor = Vec::new();
    for d in decorations(text, fonts, &lines, scale) {
        let run = &text["runs"][d.run];
        if d.kind == Decoration::Mark {
            marks.push(rect_quad(d.rect, color(&run["mark"]["color"], [0.0; 3]), alpha(&run["mark"]), gradient, rect));
            continue;
        }
        let (c, a) = run_paint(text, Some(run));
        if a > 0.0 {
            decor.push(rect_quad(d.rect, c, a, gradient, rect));
        }
    }
    let mut out = marks;
    for draw in glyph_draws(node, &placements, scale, false) {
        glyph_quad(
            draw.placement,
            draw.stroke,
            draw.join,
            draw.offset,
            draw.color,
            draw.alpha,
            draw.gradient,
            rect,
            assets,
            scale,
            memo.as_deref_mut(),
            &mut out,
        )?;
    }
    out.extend(decor);
    Ok(out)
}

/// A quad's coverage at pixel (i, j) of its cover box: the bitmap itself, or (scaled / skewed) the padded
/// bitmap resampled over the box of `width` x `height` (bilinear, 8-bit weights; text-probe-uiscale Rich885 99.2%)
fn coverage_at(q: &Quad, i: usize, j: usize, width: usize, height: usize) -> f64 {
    if !q.resampled() {
        return q.coverage[j * q.w + i] as f64;
    }
    let texel = |x: i64, y: i64| {
        if x < 1 || y < 1 || x > q.w as i64 || y > q.h as i64 {
            0.0
        } else {
            q.coverage[(y as usize - 1) * q.w + x as usize - 1] as f64
        }
    };
    let shift = q.skew * (height as f64 - (j as f64 + 0.5) + q.pivot);
    let u = (i as f64 + 0.5 - shift) * ((q.w + 2) as f64 / width as f64) - 0.5;
    let v = (j as f64 + 0.5) * ((q.h + 2) as f64 / height as f64) - 0.5;
    let x = u.floor() as i64;
    let y = v.floor() as i64;
    let a = snap((u - x as f64) * 256.0) / 256.0;
    let b = snap((v - y as f64) * 256.0) / 256.0;
    (texel(x, y) * (1.0 - a) + texel(x + 1, y) * a) * (1.0 - b)
        + (texel(x, y + 1) * (1.0 - a) + texel(x + 1, y + 1) * a) * b
}
fn image(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    opacity: f64,
) -> TextQuad {
    TextQuad {
        x,
        y,
        w,
        h,
        width: width as u32,
        height: height as u32,
        rgba: rgba.into(),
        opacity,
        translation_only: false,
        selection_mode: 0,
        selection_rects: Vec::new(),
        shear: None,
        straight: false,
    }
}
fn composite(quads: &[Quad]) -> Result<Vec<TextQuad>, TextError> {
    let Some(layout) = composite_layout(quads)? else {
        return Ok(Vec::new());
    };
    Ok(vec![layer_quad(layout, composite_pixels(quads, layout).into())])
}
/// composite()'s layer box: the quads' covers' union; None when empty
fn composite_layout(quads: &[Quad]) -> Result<Option<TextLayout>, TextError> {
    if quads.is_empty() {
        return Ok(None);
    }
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for q in quads {
        let cover = q.cover();
        bounds[0] = bounds[0].min(cover[0]);
        bounds[1] = bounds[1].min(cover[1]);
        bounds[2] = bounds[2].max(cover[2]);
        bounds[3] = bounds[3].max(cover[3]);
    }
    let [x, y, r, b] = bounds;
    let w = (r - x) as usize;
    let h = (b - y) as usize;
    if w == 0 || h == 0 {
        return Ok(None);
    }
    if w.checked_mul(h)
        .filter(|p| *p <= 64 * 1024 * 1024)
        .is_none()
    {
        return Err(TextError("text layer exceeds allocation limit".into()));
    }
    Ok(Some(TextLayout {
        x,
        y,
        w: r - x,
        h: b - y,
        width: w as u32,
        height: h as u32,
    }))
}
/// composite()'s straight pixels over `layout` (composite_layout).
/// The quads blend in order into a double-precision layer, straight alpha per quad (colour c A / 255 +
/// layer (1 - A / 255), alpha A + layer alpha (1 - A / 255)); the layer is stored straight, alpha round(La) and
/// colour round(Lc x 255 / La), and drawn with Studio's text blend, round((c A + D (255 - A)) / 255)
/// (TextQuad::straight): a glyph's pixel then holds its colour and its A exactly, as the client draws it. Measured
/// (sim client 0.747, 1.5x, u08 italic probes: synthetic italic, upright, 245 on (28, 30, 44) and (90, 200, 130) on
/// (180, 60, 40), A from the same glyphs white on black): that blend fits 100 % of single-glyph pixels, a
/// premultiplied layer 38 to 58 %. Where glyphs overlap the client blends them one after the other in 8 bits; one
/// layer stays within a level of that (285 of 285 overlap pixels).
fn composite_pixels(quads: &[Quad], layout: TextLayout) -> Vec<u8> {
    let layer = composite_layer(quads, layout);
    let mut rgba = vec![0; layer.len()];
    for k in (0..rgba.len()).step_by(4) {
        let a = snap(layer[k + 3]).clamp(0.0, 255.0);
        rgba[k + 3] = a as u8;
        if a > 0.0 {
            for c in 0..3 {
                rgba[k + c] = snap(layer[k + c] * 255.0 / layer[k + 3]).clamp(0.0, 255.0) as u8;
            }
        }
    }
    rgba
}
/// composite_pixels()'s double-precision layer over `layout`: premultiplied colour and alpha (0..255) per pixel
fn composite_layer(quads: &[Quad], layout: TextLayout) -> Vec<f64> {
    let (x, y) = (layout.x, layout.y);
    let (w, h) = (layout.width as usize, layout.height as usize);
    let mut layer = vec![0.0; w * h * 4];
    for q in quads {
        let box_w = (q.bounds[2] - q.bounds[0]) as usize;
        let (qx, qy, qw, qh) = if q.resampled() {
            let cover = q.cover();
            (
                cover[0],
                cover[1],
                (cover[2] - cover[0]) as usize,
                (cover[3] - cover[1]) as usize,
            )
        } else {
            (q.x, q.y, q.w, q.h)
        };
        for j in 0..qh {
            for i in 0..qw {
                let c = coverage_at(q, i, j, box_w, qh);
                if c <= 0.0 {
                    continue;
                }
                let sx = (qx + i as f64 - x) as usize;
                let sy = (qy + j as f64 - y) as usize;
                if sx >= w || sy >= h {
                    continue;
                }
                let p = shading(q, qx + i as f64 + 0.5, qy + j as f64 + 0.5, c);
                let k = (sy * w + sx) * 4;
                let a = p[3] / 255.0;
                for channel in 0..3 {
                    layer[k + channel] = p[channel] * a + layer[k + channel] * (1.0 - a);
                }
                layer[k + 3] = p[3] + layer[k + 3] * (1.0 - a);
            }
        }
    }
    layer
}
/// A gradient quad under the node's rotation `m` (device <- node-local device px),
/// shaded per device pixel: the padded bitmap sampled bilinearly (8-bit weights) where the pixel centre maps into the
/// quad, and the vertex colour and alpha interpolated there. Baking the colour per texel and resampling the image
/// mixed neighbouring texels' colours by their coverage (a rotated "Mythic" label: 39 px off by 3-4 levels, notes/text.md
/// Round 8). A translation-only layer: x, y are device px minus m's translation.
fn rotated_shaded(q: &Quad, m: [f64; 6]) -> Option<TextQuad> {
    let [bl, bt, br, bb] = q.bounds;
    let (bw, bh) = (br - bl, bb - bt);
    if q.shade.is_none() || !(bw > 0.0 && bh > 0.0) {
        return None;
    }
    let cover = q.cover();
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for [px, py] in [[cover[0], cover[1]], [cover[2], cover[1]], [cover[0], cover[3]], [cover[2], cover[3]]] {
        let dx = m[0] * px + m[2] * py + m[4];
        let dy = m[1] * px + m[3] * py + m[5];
        x0 = x0.min(dx);
        y0 = y0.min(dy);
        x1 = x1.max(dx);
        y1 = y1.max(dy);
    }
    let (x0, y0) = (x0.floor(), y0.floor());
    let (w, h) = (x1.ceil() - x0, y1.ceil() - y0);
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 {
        return None;
    }
    let (ia, ib, ic, id) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    let ie = -(ia * m[4] + ic * m[5]);
    let jf = -(ib * m[4] + id * m[5]);
    let texel = |x: i64, y: i64| {
        if x < 1 || y < 1 || x > q.w as i64 || y > q.h as i64 {
            0.0
        } else {
            q.coverage[(y as usize - 1) * q.w + x as usize - 1] as f64
        }
    };
    let su = (q.w + 2) as f64 / bw;
    let sv = (q.h + 2) as f64 / bh;
    let (width, height) = (w as usize, h as usize);
    let mut rgba = vec![0u8; width * height * 4];
    let mut any = false;
    for j in 0..height {
        for i in 0..width {
            let px = x0 + i as f64 + 0.5;
            let py = y0 + j as f64 + 0.5;
            let x = ia * px + ic * py + ie;
            let y = ib * px + id * py + jf;
            let by = y - bt;
            let bx = x - bl - q.skew * (bh - by + q.pivot);
            if by < 0.0 || by >= bh || bx < 0.0 || bx >= bw {
                continue;
            }
            let u = bx * su - 0.5;
            let v = by * sv - 0.5;
            let (tx, ty) = (u.floor(), v.floor());
            let wa = snap((u - tx) * 256.0) / 256.0;
            let wb = snap((v - ty) * 256.0) / 256.0;
            let (tx, ty) = (tx as i64, ty as i64);
            let c = (texel(tx, ty) * (1.0 - wa) + texel(tx + 1, ty) * wa) * (1.0 - wb)
                + (texel(tx, ty + 1) * (1.0 - wa) + texel(tx + 1, ty + 1) * wa) * wb;
            if c <= 0.0 {
                continue;
            }
            let p = shading(q, x, y, c);
            if p[3] <= 0.0 {
                continue;
            }
            let k = (j * width + i) * 4;
            rgba[k + 3] = p[3] as u8;
            for e in 0..3 {
                rgba[k + e] = premul(p[e], p[3]);
            }
            any = true;
        }
    }
    if !any {
        return None;
    }
    let mut out = image(x0 - m[4], y0 - m[5], w, h, width, height, rgba, 1.0);
    out.translation_only = true;
    Some(out)
}
/// Rotated text's quads as images drawn under the node's transform; with the node's device matrix, gradient
/// quads become device-space layers shaded per pixel (rotated_shaded).
fn rotated(quads: &[Quad], matrix: Option<[f64; 6]>) -> Vec<TextQuad> {
    quads
        .iter()
        .filter(|q| q.w > 0 && q.h > 0)
        .filter_map(|q| {
            if let (Some(m), true) = (matrix, q.shade.is_some()) {
                return rotated_shaded(q, m);
            }
            if q.skew != 0.0 && matrix.is_none() {
                // Synthetic italic without a matrix to skew: the skewed coverage resampled over its cover box
                let cover = q.cover();
                let width = (cover[2] - cover[0]) as usize;
                let height = (cover[3] - cover[1]) as usize;
                let box_w = (q.bounds[2] - q.bounds[0]) as usize;
                let mut rgba = vec![0; width * height * 4];
                for j in 0..height {
                    for i in 0..width {
                        let coverage = coverage_at(q, i, j, box_w, height);
                        if coverage <= 0.0 {
                            continue;
                        }
                        let p = if q.shade.is_some() {
                            shading(q, cover[0] + i as f64 + 0.5, cover[1] + j as f64 + 0.5, coverage)
                        } else {
                            [q.color[0], q.color[1], q.color[2], coverage]
                        };
                        let k = (j * width + i) * 4;
                        let a = snap(p[3]).clamp(0.0, 255.0);
                        rgba[k + 3] = a as u8;
                        for c in 0..3 {
                            rgba[k + c] = premul(p[c], a);
                        }
                    }
                }
                return Some(image(
                    cover[0],
                    cover[1],
                    cover[2] - cover[0],
                    cover[3] - cover[1],
                    width,
                    height,
                    rgba,
                    if q.shade.is_some() { 1.0 } else { q.alpha / 255.0 },
                ));
            }
            let width = q.w + 2;
            let height = q.h + 2;
            // Where texel (i, j) lands: on a scaled quad its centre stretched over the box, so the
            // gradient is evaluated where the texel is drawn
            let (sx, sy) = if q.scaled {
                (
                    (q.bounds[2] - q.bounds[0]) / width as f64,
                    (q.bounds[3] - q.bounds[1]) / height as f64,
                )
            } else {
                (1.0, 1.0)
            };
            let (ox, oy) = if q.scaled { (q.bounds[0], q.bounds[1]) } else { (q.x - 1.0, q.y - 1.0) };
            let mut rgba = vec![0; width * height * 4];
            for j in 0..q.h {
                for i in 0..q.w {
                    let coverage = q.coverage[j * q.w + i] as f64;
                    let p = if q.shade.is_some() {
                        shading(q, ox + (i as f64 + 1.5) * sx, oy + (j as f64 + 1.5) * sy, coverage)
                    } else {
                        [q.color[0], q.color[1], q.color[2], coverage]
                    };
                    let k = ((j + 1) * width + i + 1) * 4;
                    rgba[k + 3] = p[3] as u8;
                    for c in 0..3 {
                        rgba[k + c] = premul(p[c], p[3]);
                    }
                }
            }
            let [x, y, r, b] = if q.scaled {
                q.bounds
            } else {
                [
                    q.x - 1.0,
                    q.y - 1.0,
                    q.x + q.w as f64 + 1.0,
                    q.y + q.h as f64 + 1.0,
                ]
            };
            let mut quad = image(
                x,
                y,
                r - x,
                b - y,
                width,
                height,
                rgba,
                if q.shade.is_some() {
                    1.0
                } else {
                    q.alpha / 255.0
                },
            );
            // Synthetic italic under a rotation: the upright bitmap drawn under the skew and the rotation, resampled
            // once. Measured (sim client 0.747, 1.5x, fixtures/text-probe-synth-rotated.luau at -13 to 45 degrees):
            // the client's stems lean as the skew says (an "I" at -13 degrees within 0.3 degrees of upright on the
            // screen) and stay as sharp as a rotated upright glyph, where resampling the skewed coverage again
            // widened every glyph until neighbours touched (49,594 px)
            if q.skew != 0.0 {
                quad.shear = Some([q.skew, q.bounds[3] + q.pivot]);
            }
            Some(quad)
        })
        .collect()
}
/// A text quad's layer in a resampled CanvasGroup texture: straight RGBA over texels [x, x + w) x [y, y + h).
pub struct TextureTextLayer {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// An unrotated text node's glyph quads (or a turned group's child under the identity, at the rotated rule's pens)
/// drawn straight into a resampled CanvasGroup
/// texture (`l`, `t`: the group's device origin, `n`: texture size, `s`: texels per device px), one layer per quad
/// in draw order: the quad's screen box scaled into the texture covers the texels whose centre is inside, and the
/// padded glyph bitmap is sampled once, bilinearly with 8-bit weights, at the texel centre mapped back over the box
/// (the gradient evaluated there). Measured: a list's hint "Select an emote to play..." (16 px glyphs at quad
/// scale 1.03125 in a 244 -> 245 texel group) 174 -> 0 px > 2, fixtures/text-probe-grouptext.luau (notes/text.md
/// Round 8). `clip`: the node's text clip in device px. None: the node needs the screen path (selection, caret,
/// border strokes).
pub fn texture_text_layers(
    node: &Value,
    fonts: &Value,
    assets: &AssetStore,
    scale: f64,
    origin: [f64; 2],
    n: [u32; 2],
    s: [f64; 2],
    clip: Option<[f64; 4]>,
) -> Result<Option<Vec<TextureTextLayer>>, TextError> {
    let turned = node["matrix"]
        .as_array()
        .is_some_and(|m| m.iter().zip([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]).any(|(v, i)| v.as_f64() != Some(i)));
    if turned
        || node["selection"].is_object()
        || node["caret"].is_object()
        || arr(&node["strokes"]).iter().any(|st| st["mode"].as_str() != Some("Contextual"))
    {
        return Ok(None);
    }
    let [l, t] = origin;
    let [sx, sy] = s;
    let [cx0, cy0, cx1, cy1] = clip.unwrap_or([f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY]);
    let texel_x = |e: f64| ((e - l) * sx - 0.5).ceil();
    let texel_y = |e: f64| ((e - t) * sy - 0.5).ceil();
    let mut out = Vec::new();
    for q in quads(node, fonts, assets, scale)? {
        let [bl, bt, br, bb] = q.bounds;
        let (bw, bh) = (br - bl, bb - bt);
        if !(bw > 0.0 && bh > 0.0) || q.w == 0 || q.h == 0 {
            continue;
        }
        let cover = q.cover();
        let x0 = texel_x(cover[0].max(cx0)).max(0.0);
        let x1 = texel_x(cover[2].min(cx1)).min(n[0] as f64);
        let y0 = texel_y(cover[1].max(cy0)).max(0.0);
        let y1 = texel_y(cover[3].min(cy1)).min(n[1] as f64);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        // Decoration rects fill their box; glyph bitmaps carry a transparent 1 px border
        let pad: i64 = if !q.scaled && q.bounds[0] == q.x && q.bounds[1] == q.y { 0 } else { 1 };
        let texel = |x: i64, y: i64| {
            if x < pad || y < pad || x >= q.w as i64 + pad || y >= q.h as i64 + pad {
                0.0
            } else {
                q.coverage[(y - pad) as usize * q.w + (x - pad) as usize] as f64
            }
        };
        let su = (q.w as f64 + 2.0 * pad as f64) / bw;
        let sv = (q.h as f64 + 2.0 * pad as f64) / bh;
        let mut rgba = vec![0u8; w * h * 4];
        let mut any = false;
        for j in 0..h {
            let y = t + (y0 + j as f64 + 0.5) / sy;
            let by = y - bt;
            let v = by * sv - 0.5;
            let ty = v.floor();
            let wb = snap((v - ty) * 256.0) / 256.0;
            let shift = q.skew * (bh - by + q.pivot);
            for i in 0..w {
                let x = l + (x0 + i as f64 + 0.5) / sx;
                let bx = x - bl - shift;
                if by < 0.0 || by >= bh || bx < 0.0 || bx >= bw {
                    continue;
                }
                let u = bx * su - 0.5;
                let tx = u.floor();
                let wa = snap((u - tx) * 256.0) / 256.0;
                let (tx, tyi) = (tx as i64, ty as i64);
                let c = (texel(tx, tyi) * (1.0 - wa) + texel(tx + 1, tyi) * wa) * (1.0 - wb)
                    + (texel(tx, tyi + 1) * (1.0 - wa) + texel(tx + 1, tyi + 1) * wa) * wb;
                if c <= 0.0 {
                    continue;
                }
                let p = shading(&q, x, y, c);
                if p[3] <= 0.0 {
                    continue;
                }
                let k = (j * w + i) * 4;
                rgba[k] = p[0] as u8;
                rgba[k + 1] = p[1] as u8;
                rgba[k + 2] = p[2] as u8;
                rgba[k + 3] = p[3] as u8;
                any = true;
            }
        }
        if any {
            out.push(TextureTextLayer { x: x0 as u32, y: y0 as u32, w: w as u32, h: h as u32, rgba });
        }
    }
    Ok(Some(out))
}

fn solid(bounds: [f64; 4], c: [u8; 4]) -> Option<TextQuad> {
    let [x, y, r, b] = bounds;
    let w = (r - x).max(0.0) as usize;
    let h = (b - y).max(0.0) as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let rgba = c.repeat(w * h);
    let mut quad = image(x, y, r - x, b - y, w, h, rgba, 1.0);
    quad.translation_only = true;
    Some(quad)
}
fn snapped_rect(v: &Value) -> [f64; 4] {
    let x = num(&v[0], 0.0);
    let y = num(&v[1], 0.0);
    [
        snap(x),
        snap(y),
        snap(x + num(&v[2], 0.0)),
        snap(y + num(&v[3], 0.0)),
    ]
}

/// Composited text layers kept for reuse, on two levels:
/// - by the exact description of their quads (what composite() reads), so a text node prepared again
///   (re-exported, or equal to another) reuses its layer instead of blending it again. Quads whose
///   positions and boxes are all whole device px and that have no gradient blend the same wherever they
///   are (composite() reads only integer offsets from the layer origin, and shading() then ignores the
///   position): those are keyed relative to the layer origin. Any other layer is keyed absolutely.
/// - by the node's text itself with its line pens relative to the first line's (node_key), for text
///   laid out on whole px without gradients, whose quads then only translate with the pens (scaled
///   quads' corners too, unless one sat on a snapping boundary): a moved label (a scrolled row) skips
///   building its quads too. A node entry made while its layer was not drawn (clipped out) keeps the
///   quads, and is composited when it is drawn.
/// Keys are compared in full, never by hash only. Layers missing from both are composited with the
/// frame's other deferred rasters (TextPlan::Composite) and stored once done (store()). Glyph bitmaps
/// are looked up once per atlas state (GlyphMemo).
#[derive(Default)]
pub struct TextLayerCache {
    layers: rustc_hash::FxHashMap<u64, Vec<LayerEntry>>,
    nodes: rustc_hash::FxHashMap<u64, Vec<NodeEntry>>,
    glyphs: GlyphMemo,
    /// The device scale node entries were made at
    node_scale: u64,
    bytes: usize,
    clock: u64,
    serial: u64,
    pub hits: u64,
    pub node_hits: u64,
    pub misses: u64,
}
/// A composited layer's placement: device box (x, y, w, h) and pixel size
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLayout {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub width: u32,
    pub height: u32,
}
struct LayerEntry {
    key: Vec<u64>,
    /// The layout relative to the quads' least cover corner (absolute for absolute keys)
    layout: TextLayout,
    rgba: Arc<[u8]>,
    used: u64,
}
enum NodeLayer {
    /// The text draws nothing
    Empty,
    Pixels(TextLayout, Arc<[u8]>),
    /// Not composited yet
    Quads(TextLayout, TextPixels),
}
struct NodeEntry {
    serial: u64,
    scale_bits: u64,
    text: Value,
    strokes: Value,
    /// The first line's pen (x, top) the entry was made at
    anchor: [f64; 2],
    /// Layouts relative to the anchor
    layer: NodeLayer,
    used: u64,
}
struct PendingNode {
    hash: u64,
    scale_bits: u64,
    anchor: [f64; 2],
    text: Value,
    strokes: Value,
}
/// A layer's quads and the layout they composite over (as placed where they were built: composite()
/// reads positions relative to the layout only)
#[derive(Clone)]
pub struct TextPixels {
    quads: Arc<Vec<Quad>>,
    layout: TextLayout,
}
impl TextPixels {
    /// composite()'s pixels, for the deferred raster queue
    pub fn job(&self) -> Box<dyn FnOnce() -> Vec<u8> + Send> {
        let (quads, layout) = (self.quads.clone(), self.layout);
        Box::new(move || composite_pixels(&quads, layout))
    }
}
/// Where a deferred composite's pixels go once rasterized (store()) or when it is not drawn (defer())
pub struct TextStore {
    /// Layer key: hash, key, least cover corner (computed from the quads when first needed)
    layer: Option<(u64, Vec<u64>, [f64; 2])>,
    /// A node entry to make: hash, scale, anchor, text, strokes
    node: Option<PendingNode>,
    /// A node entry to complete: hash, serial
    existing: Option<(u64, u64)>,
    /// The layer's layout where it is drawn this time
    layout: TextLayout,
}
pub enum TextPlan {
    /// Ready layers (cache hits, or text drawn as prep_text draws it)
    Layers(Vec<TextQuad>),
    /// One layer to composite: its placement now, its pixels from `pixels`
    Composite {
        layout: TextLayout,
        pixels: TextPixels,
        store: TextStore,
    },
}
const TEXT_CACHE_BYTES: usize = 64 << 20;
/// A composite text layer (composite_pixels: straight bytes) over `layout`
pub(crate) fn layer_quad(layout: TextLayout, rgba: Arc<[u8]>) -> TextQuad {
    TextQuad {
        x: layout.x,
        y: layout.y,
        w: layout.w,
        h: layout.h,
        width: layout.width,
        height: layout.height,
        rgba,
        opacity: 1.0,
        translation_only: false,
        selection_mode: 0,
        selection_rects: Vec::new(),
        shear: None,
        straight: true,
    }
}
fn moved(layout: TextLayout, by: [f64; 2]) -> TextLayout {
    TextLayout {
        x: layout.x + by[0],
        y: layout.y + by[1],
        ..layout
    }
}

/// A line's pen as placements() computes it for unrotated text: x = px (or snap(x)), top snapped by `line_top`
fn line_pen(line: &Value, scale: f64) -> [f64; 2] {
    [n(line, "px", snap(n(line, "x", 0.0))), line_top(n(line, "top", 0.0), scale)]
}

/// The whole device pixel an unrotated line's top (device px at device scale `scale`) lands on: rounded as an alignment
/// anchor is (engine/text/layout.rs `snap_anchor`), up from 0.001 GUI px below k + 0.5, the sum and its scaling in float32.
/// Measured (sim client 0.747, U09's line-top probe: 480 labels whose top lies 0.00090 .. 0.00113 GUI px below a half
/// device px at 1x, 1.5x, 2x and 3x, Top / Center / Bottom; every label): a frame edge's margin (render/geometry.rs
/// snap_device, 4/15/256 = 0.00104 GUI px) moved the tops 0.00102 .. 0.00104 GUI px below up, where the client keeps them.
pub(crate) fn line_top(top: f64, scale: f64) -> f64 {
    crate::engine::text::layout::snap_anchor(top, scale)
}
fn hash_value(value: &Value, hasher: &mut rustc_hash::FxHasher) {
    use std::hash::{Hash, Hasher};
    match value {
        Value::Null => hasher.write_u8(0),
        Value::Bool(b) => {
            hasher.write_u8(1);
            b.hash(hasher);
        }
        Value::Number(number) => {
            hasher.write_u8(2);
            hasher.write_u64(number.as_f64().map_or(0, f64::to_bits));
        }
        Value::String(s) => {
            hasher.write_u8(3);
            s.hash(hasher);
        }
        Value::Array(items) => {
            hasher.write_u8(4);
            hasher.write_usize(items.len());
            for item in items {
                hash_value(item, hasher);
            }
        }
        Value::Object(map) => {
            hasher.write_u8(5);
            hasher.write_usize(map.len());
            for (key, item) in map {
                key.hash(hasher);
                hash_value(item, hasher);
            }
        }
    }
}
/// Keys of a text object / line whose values move with the text (compared as relative pens instead)
fn moving_text_key(key: &str) -> bool {
    key == "content" || key == "lines"
}
fn moving_line_key(key: &str) -> bool {
    matches!(key, "x" | "px" | "ux" | "top")
}
/// The node-level key: hash and first pen, for text whose quads only translate with its pens (unrotated,
/// no gradient on the node or its strokes, no selection or caret, whole px pens; entries are only made
/// when the quads also came out on whole px, away from snapping boundaries); None otherwise
fn node_key(node: &Value, scale: f64) -> Option<(u64, [f64; 2])> {
    use std::hash::Hasher;
    let text = &node["text"];
    if node["matrix"].is_array()
        || node["gradient"].is_object()
        || !arr(&node["selection"]["rects"]).is_empty()
        || node["caret"]["visible"].as_bool() == Some(true)
        || arr(&node["strokes"]).iter().any(|s| s["gradient"].is_object())
        || !text.is_object()
    {
        return None;
    }
    let lines = arr(&text["lines"]);
    let anchor = line_pen(lines.first()?, scale);
    let whole = |v: f64| v.fract() == 0.0 && v.abs() < 1e9;
    let mut hasher = rustc_hash::FxHasher::default();
    hasher.write_u64(scale.to_bits());
    hash_value(&node["strokes"], &mut hasher);
    for (key, value) in text.as_object()? {
        if !moving_text_key(key) {
            std::hash::Hash::hash(key, &mut hasher);
            hash_value(value, &mut hasher);
        }
    }
    hasher.write_usize(lines.len());
    for line in lines {
        let pen = line_pen(line, scale);
        if !pen.iter().all(|v| whole(*v)) {
            return None;
        }
        hasher.write_u64((pen[0] - anchor[0]).to_bits());
        hasher.write_u64((pen[1] - anchor[1]).to_bits());
        for (key, value) in line.as_object()? {
            if !moving_line_key(key) {
                std::hash::Hash::hash(key, &mut hasher);
                hash_value(value, &mut hasher);
            }
        }
    }
    Some((hasher.finish(), anchor))
}
/// Whether two objects are equal apart from their `moving` keys
fn same_fixed(a: &Value, b: &Value, moving: fn(&str) -> bool) -> bool {
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else {
        return false;
    };
    let mut a = a.iter().filter(|(key, _)| !moving(key));
    let mut b = b.iter().filter(|(key, _)| !moving(key));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some((ka, va)), Some((kb, vb))) if ka == kb && va == vb => {}
            _ => return false,
        }
    }
}
/// Whether two texts lay out the same quads up to the translation between their anchors
fn same_text(a: &Value, a_anchor: [f64; 2], b: &Value, b_anchor: [f64; 2], scale: f64) -> bool {
    if !same_fixed(a, b, moving_text_key) {
        return false;
    }
    let (a_lines, b_lines) = (arr(&a["lines"]), arr(&b["lines"]));
    a_lines.len() == b_lines.len()
        && a_lines.iter().zip(b_lines).all(|(x, y)| {
            let (px, py) = (line_pen(x, scale), line_pen(y, scale));
            px[0] - a_anchor[0] == py[0] - b_anchor[0]
                && px[1] - a_anchor[1] == py[1] - b_anchor[1]
                && same_fixed(x, y, moving_line_key)
        })
}
/// The quads' description for the layer key, relative to their least cover corner when they blend the
/// same anywhere; with that corner and whether the key is relative
fn quads_key(quads: &[Quad]) -> (u64, Vec<u64>, [f64; 2], bool) {
    use std::hash::Hasher;
    let mut origin = [f64::INFINITY; 2];
    for q in quads {
        let cover = q.cover();
        origin[0] = origin[0].min(cover[0]);
        origin[1] = origin[1].min(cover[1]);
    }
    let whole = |v: f64| v.fract() == 0.0 && v.abs() < 1e9;
    let relative = quads.iter().all(|q| {
        q.shade.is_none() && whole(q.x) && whole(q.y) && q.bounds.iter().all(|v| whole(*v))
    }) && origin.iter().all(|v| whole(*v));
    let [ox, oy] = if relative { origin } else { [0.0; 2] };
    let mut key: Vec<u64> = Vec::with_capacity(quads.len() * 24);
    key.push(relative as u64);
    for q in quads {
        key.extend([
            (q.x - ox).to_bits(),
            (q.y - oy).to_bits(),
            q.w as u64,
            q.h as u64,
            (q.bounds[0] - ox).to_bits(),
            (q.bounds[1] - oy).to_bits(),
            (q.bounds[2] - ox).to_bits(),
            (q.bounds[3] - oy).to_bits(),
            q.scaled as u64,
            q.skew.to_bits(),
            q.pivot.to_bits(),
            q.color[0].to_bits(),
            q.color[1].to_bits(),
            q.color[2].to_bits(),
            q.alpha.to_bits(),
        ]);
        match &q.shade {
            None => key.push(u64::MAX),
            Some(shade) => {
                let bits = shade.bits();
                key.push(bits.len() as u64);
                key.extend(bits);
            }
        }
        key.push(q.coverage.len() as u64);
        key.extend(q.coverage.chunks(8).map(|c| {
            let mut word = [0u8; 8];
            word[..c.len()].copy_from_slice(c);
            u64::from_le_bytes(word)
        }));
    }
    let mut hasher = rustc_hash::FxHasher::default();
    for word in &key {
        hasher.write_u64(*word);
    }
    (hasher.finish(), key, [ox, oy], relative)
}
/// Keeps text node entries across differing device scales (off with `R_INTERFACE_TEXT_NODE_MULTI_SCALE=0`).
fn multi_scale_nodes() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("R_INTERFACE_TEXT_NODE_MULTI_SCALE").as_deref() != Ok("0"))
}

impl TextLayerCache {
    pub fn clear(&mut self) {
        self.layers.clear();
        self.nodes.clear();
        self.glyphs.clear();
        self.bytes = 0;
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    fn drop_nodes(&mut self) {
        let dropped: usize = self.nodes.values().flatten().map(Self::node_bytes).sum();
        self.bytes -= dropped;
        self.nodes.clear();
    }
    /// Node entries and glyph bitmaps describe pixels only under the fonts and glyph atlases they were
    /// made with
    pub fn begin_frame(&mut self, assets_changed: bool) {
        if assets_changed {
            self.drop_nodes();
            self.glyphs.clear();
        }
    }
    fn node_bytes(entry: &NodeEntry) -> usize {
        512 + match &entry.layer {
            NodeLayer::Empty => 0,
            NodeLayer::Pixels(_, rgba) => rgba.len(),
            NodeLayer::Quads(_, pixels) => pixels.quads.iter().map(|q| q.coverage.len() + 128).sum(),
        }
    }
    fn layer_bytes(entry: &LayerEntry) -> usize {
        entry.rgba.len() + entry.key.len() * 8 + 128
    }
    /// Drops the least recently used entries until `extra` more bytes fit
    fn make_room(&mut self, extra: usize) {
        if self.bytes + extra <= TEXT_CACHE_BYTES {
            return;
        }
        let mut order: Vec<(u64, bool, u64)> = self
            .layers
            .iter()
            .flat_map(|(h, list)| list.iter().map(move |e| (e.used, true, *h)))
            .chain(
                self.nodes
                    .iter()
                    .flat_map(|(h, list)| list.iter().map(move |e| (e.used, false, *h))),
            )
            .collect();
        order.sort_unstable();
        for (used, layer, hash) in order {
            if self.bytes + extra <= TEXT_CACHE_BYTES / 8 * 7 {
                break;
            }
            if layer {
                let list = self.layers.get_mut(&hash).unwrap();
                if let Some(i) = list.iter().position(|e| e.used == used) {
                    let removed = list.swap_remove(i);
                    self.bytes -= Self::layer_bytes(&removed);
                }
                if list.is_empty() {
                    self.layers.remove(&hash);
                }
            } else {
                let list = self.nodes.get_mut(&hash).unwrap();
                if let Some(i) = list.iter().position(|e| e.used == used) {
                    let removed = list.swap_remove(i);
                    self.bytes -= Self::node_bytes(&removed);
                }
                if list.is_empty() {
                    self.nodes.remove(&hash);
                }
            }
        }
    }
    /// Makes a node entry (`layer` at this node's placement) or completes an existing one
    fn store_node(&mut self, store: &mut TextStore, layer: NodeLayer) {
        self.clock += 1;
        let used = self.clock;
        let relative = |layer: NodeLayer, anchor: [f64; 2]| {
            let by = [-anchor[0], -anchor[1]];
            match layer {
                NodeLayer::Empty => NodeLayer::Empty,
                NodeLayer::Pixels(layout, rgba) => NodeLayer::Pixels(moved(layout, by), rgba),
                NodeLayer::Quads(layout, pixels) => NodeLayer::Quads(moved(layout, by), pixels),
            }
        };
        if let Some((hash, serial)) = store.existing.take() {
            // A deferred entry composited now: its pixels replace its quads (its layout stays)
            let Some(entry) = self
                .nodes
                .get_mut(&hash)
                .and_then(|list| list.iter_mut().find(|e| e.serial == serial))
            else {
                return;
            };
            if let (NodeLayer::Quads(layout, _), NodeLayer::Pixels(_, rgba)) = (&entry.layer, layer) {
                let before = Self::node_bytes(entry);
                entry.layer = NodeLayer::Pixels(*layout, rgba);
                entry.used = used;
                let after = Self::node_bytes(entry);
                self.bytes = self.bytes + after - before;
            }
            return;
        }
        let Some(pending) = store.node.take() else {
            return;
        };
        self.serial += 1;
        let entry = NodeEntry {
            serial: self.serial,
            scale_bits: pending.scale_bits,
            text: pending.text,
            strokes: pending.strokes,
            anchor: pending.anchor,
            layer: relative(layer, pending.anchor),
            used,
        };
        let bytes = Self::node_bytes(&entry);
        self.make_room(bytes);
        self.bytes += bytes;
        self.nodes.entry(pending.hash).or_default().push(entry);
    }
    /// Plans an unrotated text node's layers (the others as prep_text draws them)
    pub fn plan(
        &mut self,
        node: &Value,
        fonts: &Value,
        assets: &AssetStore,
        scale: f64,
    ) -> Result<TextPlan, TextError> {
        self.plan_with_multi_scale(node, fonts, assets, scale, multi_scale_nodes())
    }
    fn plan_with_multi_scale(
        &mut self,
        node: &Value,
        fonts: &Value,
        assets: &AssetStore,
        scale: f64,
        keep_scales: bool,
    ) -> Result<TextPlan, TextError> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(TextError("invalid text device scale".into()));
        }
        if node["matrix"].is_array()
            || !arr(&node["selection"]["rects"]).is_empty()
            || node["caret"]["visible"].as_bool() == Some(true)
        {
            return Ok(TextPlan::Layers(prep_text(node, fonts, assets, scale)?));
        }
        let scale_bits = scale.to_bits();
        if !keep_scales && scale_bits != self.node_scale {
            self.drop_nodes();
            self.node_scale = scale_bits;
        }
        self.clock += 1;
        let clock = self.clock;
        let node_key = node_key(node, scale);
        if let Some((hash, anchor)) = node_key {
            let text = &node["text"];
            let strokes = &node["strokes"];
            if let Some(entry) = self.nodes.get_mut(&hash).and_then(|list| {
                list.iter_mut().find(|e| {
                    e.scale_bits == scale_bits
                        && e.strokes == *strokes
                        && same_text(&e.text, e.anchor, text, anchor, scale)
                })
            }) {
                entry.used = clock;
                self.node_hits += 1;
                return Ok(match &entry.layer {
                    NodeLayer::Empty => TextPlan::Layers(Vec::new()),
                    NodeLayer::Pixels(layout, rgba) => {
                        TextPlan::Layers(vec![layer_quad(moved(*layout, anchor), rgba.clone())])
                    }
                    NodeLayer::Quads(layout, pixels) => {
                        let layout = moved(*layout, anchor);
                        TextPlan::Composite {
                            layout,
                            pixels: pixels.clone(),
                            store: TextStore {
                                layer: None,
                                node: None,
                                existing: Some((hash, entry.serial)),
                                layout,
                            },
                        }
                    }
                });
            }
        }
        let quads = quads_memo(node, fonts, assets, scale, Some(&mut self.glyphs))?;
        // Scaled quads' corners snap the same moved by whole px unless one sat on a snapping boundary
        let settled = quads.iter().all(|q| q.margin > 1e-6);
        let node_entry = |relative: bool| {
            node_key.filter(|_| relative && settled).map(|(hash, anchor)| PendingNode {
                hash,
                scale_bits,
                anchor,
                text: node["text"].clone(),
                strokes: node["strokes"].clone(),
            })
        };
        let empty_layout = TextLayout { x: 0.0, y: 0.0, w: 0.0, h: 0.0, width: 0, height: 0 };
        if quads.is_empty() {
            let mut store = TextStore { layer: None, node: node_entry(true), existing: None, layout: empty_layout };
            self.store_node(&mut store, NodeLayer::Empty);
            return Ok(TextPlan::Layers(Vec::new()));
        }
        let (hash, key, origin, relative) = quads_key(&quads);
        if let Some(entry) = self
            .layers
            .get_mut(&hash)
            .and_then(|list| list.iter_mut().find(|e| e.key == key))
        {
            entry.used = clock;
            self.hits += 1;
            let layout = moved(entry.layout, origin);
            let rgba = entry.rgba.clone();
            let mut store = TextStore { layer: None, node: node_entry(relative), existing: None, layout };
            self.store_node(&mut store, NodeLayer::Pixels(layout, rgba.clone()));
            return Ok(TextPlan::Layers(vec![layer_quad(layout, rgba)]));
        }
        self.misses += 1;
        let Some(layout) = composite_layout(&quads)? else {
            let mut store = TextStore { layer: None, node: node_entry(relative), existing: None, layout: empty_layout };
            self.store_node(&mut store, NodeLayer::Empty);
            return Ok(TextPlan::Layers(Vec::new()));
        };
        Ok(TextPlan::Composite {
            layout,
            pixels: TextPixels {
                quads: Arc::new(quads),
                layout,
            },
            store: TextStore {
                layer: Some((hash, key, origin)),
                node: node_entry(relative),
                existing: None,
                layout,
            },
        })
    }
    /// A deferred composite's pixels are identified by its quads key (same key, same pixels)
    pub fn pending_key<'a>(store: &'a mut TextStore, pixels: &TextPixels) -> (u64, &'a [u64]) {
        let layer = store.layer.get_or_insert_with(|| {
            let (hash, key, origin, _) = quads_key(&pixels.quads);
            // Placed at the stored quads' corner: the key and layout below are relative to it
            (hash, key, origin)
        });
        (layer.0, &layer.1)
    }
    /// The layer key of a queued composite (pending_key computed it)
    pub fn queued_key(store: &TextStore) -> Option<(u64, &[u64])> {
        store.layer.as_ref().map(|layer| (layer.0, layer.1.as_slice()))
    }
    /// A composite that is not drawn this time (clipped out): its node entry keeps the quads
    pub fn defer(&mut self, mut store: TextStore, pixels: TextPixels) {
        if store.node.is_some() {
            let layout = store.layout;
            self.store_node(&mut store, NodeLayer::Quads(layout, pixels));
        }
    }
    /// Keeps a deferred composite's pixels (TextPlan::Composite) under its keys
    pub fn store(&mut self, mut store: TextStore, pixels: &TextPixels, rgba: Arc<[u8]>) {
        let layout = store.layout;
        self.store_node(&mut store, NodeLayer::Pixels(layout, rgba.clone()));
        let Some((hash, key, origin)) = store.layer.take() else {
            return;
        };
        if self.layers.get(&hash).is_some_and(|list| list.iter().any(|e| e.key == key)) {
            return;
        }
        self.clock += 1;
        // Relative to the quads' own corner, as the pixels were composited over pixels.layout
        let entry = LayerEntry {
            key,
            layout: moved(pixels.layout, [-origin[0], -origin[1]]),
            rgba,
            used: self.clock,
        };
        let bytes = Self::layer_bytes(&entry);
        if bytes > TEXT_CACHE_BYTES / 4 {
            return;
        }
        self.make_room(bytes);
        self.bytes += bytes;
        self.layers.entry(hash).or_default().push(entry);
    }
}

/// Prepare ordered premultiplied layers, already laid out in device coordinates.
/// Glyph atlas misses are explicit errors; callers can retry after loading the requested atlas.
/// The reach of a text shadow's distance field around a glyph, in text sizes (device px): a glow wider than
/// this keeps this width (fixtures/shadow-probe-text2.luau: 60.4 px at 150 ppem, 36.4 at 90, 8.5 at 21)
const TEXT_SHADOW_REACH: f64 = 0.405;
/// A text shadow's glow at signed distance `d` from the glyph's edge (device px, outside positive):
/// a smoothstep from the full shadow `width` px inside the edge to nothing `width` px outside
pub(crate) fn text_shadow_profile(d: f64, width: f64) -> f64 {
    let t = (0.5 - d / (2.0 * width)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// What a glow keeps of its strength when its width passes the field's reach (`over` = width / reach)
pub(crate) fn text_shadow_gain(over: f64) -> f64 {
    if over <= 0.0 {
        return 1.0;
    }
    // Measured on a solid block and on a word (shadow-probe-text2 B, shadow-probe-text A): 0.94 at 0.8,
    // 0.84 at 1.06, 0.72 at 1.32, 0.61 at 1.59, 0.50 at 1.88, 0.32 at 2.63
    (erf(1.05 / over) * (1.0 - 0.2 * (over - 1.3).max(0.0)).max(0.0)).min(1.0)
}
fn erf(x: f64) -> f64 {
    // Abramowitz and Stegun 7.1.26 (error below 1.5e-7)
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0
        - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592)
            * t
            * (-x * x).exp();
    if x < 0.0 { -y } else { y }
}
/// The largest half-width of a glow's window in the field's 0..1: 0.45 (22.5 texels, the 0.405 of a text size
/// that round 1 read as the field's reach). Measured on fixtures/shadow-probe-field-l2 to -l4 (an "L" at 16 px a
/// texel, w from 0.12 to 2.24): the window's ends fitted at 0.05 and 0.95 for every w past 0.45.
const GLOW_WINDOW_CAP: f64 = 0.45;
/// The glow's strength by w = 2 x BlurRadius / 50 texels (device px), measured on the same probes and on
/// shadow-probe-text4 (two glyph sizes and both device scales agree to 0.005 at a shared w); between the measured w it is
/// interpolated, past the last it falls as smoothstep(0.45 / w), which the last ones approach. Not derived: the
/// texture's clamping does not explain it (notes/images.md).
fn glow_strength(w: f64) -> f64 {
    // (the median of Studio / the renderer on each cell's bright pixels, times the strength it drew with, on
    // shadow-probe-text4 at 1.5x and 1x, two text sizes; the ends from shadow-probe-field-l2 to -l4)
    const MEASURED: [(f64, f64); 28] = [
        (0.124, 1.0000),
        (0.224, 0.9992),
        (0.249, 0.9883),
        (0.299, 0.9768),
        (0.336, 0.9543),
        (0.373, 0.9288),
        (0.411, 0.8948),
        (0.448, 0.8657),
        (0.485, 0.8269),
        (0.523, 0.7938),
        (0.560, 0.7518),
        (0.597, 0.7194),
        (0.616, 0.7036),
        (0.672, 0.6488),
        (0.728, 0.6010),
        (0.747, 0.5855),
        (0.784, 0.5557),
        (0.896, 0.4718),
        (1.008, 0.4034),
        (1.045, 0.3852),
        (1.120, 0.3445),
        (1.195, 0.3121),
        (1.344, 0.2583),
        (1.493, 0.2187),
        (1.568, 0.1991),
        (1.792, 0.1550),
        (2.240, 0.1051),
        (3.360, 0.0465),
    ];
    if w <= MEASURED[0].0 {
        return 1.0;
    }
    let (last_w, last) = MEASURED[MEASURED.len() - 1];
    if w >= last_w {
        // smoothstep(0.45 / w), carried on from the last measured point
        let tail = |w: f64| {
            let t = (GLOW_WINDOW_CAP / w).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        return last * tail(w) / tail(last_w);
    }
    let i = MEASURED.iter().position(|(x, _)| *x > w).unwrap_or(MEASURED.len() - 1);
    let ((x0, y0), (x1, y1)) = (MEASURED[i - 1], MEASURED[i]);
    y0 + (y1 - y0) * (w - x0) / (x1 - x0)
}
/// A glyph field's quad (device px, [x0, y0, x1, y1]): the field bitmap at pen `x` and `baseline`, `k` device px a
/// texel. Its corners are rounded to whole device pixels and the field is stretched over that quad
/// (fixtures/shadow-probe-glow-pens.luau, 1.5x: a stem's glow lies 0.43 px left of the exact place at TextSize 40,
/// 0.36 px right at 60 and exactly there at 56, and at 80 its baseline is 0.19 px lower and its top 0.09 px, the
/// quad growing by 0.29 px); a rotated label's stay exact (`exact`), as its glyphs' do (shadow-probe-text's
/// turned label).
fn field_quad(x: f64, baseline: f64, bitmap: &GlyphBitmap, k: f64, exact: bool) -> [f64; 4] {
    let (x0, y0) = (x + bitmap.left as f64 * k, baseline - bitmap.top as f64 * k);
    let quad = [x0, y0, x0 + bitmap.w as f64 * k, y0 + bitmap.h as f64 * k];
    if exact { quad } else { quad.map(snap) }
}
/// An underline's or a strikethrough's glow under a text shadow of half-width `width` (W, device px): a UIShadow of
/// the line's exact rect (coverage.rs shadow_mesh and shadow_alpha8, the profile texture), sigma = W / 2, vertex
/// alpha `va`, whatever the line's thinness. The alpha bytes over the rect grown by 3 sigma on whole pixels, as
/// (x, y, w, h, bytes). Measured on fixtures/shadow-probe-glow-marks.luau, 1.5x: a 3 px underline at BlurRadius 2
/// reads 197, 186, 133, 78, 36, 13, 3 from its middle, and a 1.5 px one (drawn 1 px thick) glows from 1.5 px.
fn decoration_glow(exact: [f64; 4], width: f64, va: u32, scale: f64) -> (i64, i64, usize, usize, Vec<u8>) {
    let [l, t, r, b] = exact;
    if r <= l || b <= t || va == 0 || width <= 0.0 {
        return (0, 0, 0, 0, Vec::new());
    }
    let sigma = width / 2.0;
    let reach = 3.0 * sigma;
    let corners = super::coverage::shadow_mesh(r - l, b - t, sigma, [0.0; 4], scale);
    let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
    let (x0, y0) = ((l - reach).floor() as i64, (t - reach).floor() as i64);
    let (w, h) = (((r + reach).ceil() as i64 - x0) as usize, ((b + reach).ceil() as i64 - y0) as usize);
    let mut bytes = Vec::with_capacity(w * h);
    for py in y0..y0 + h as i64 {
        for px in x0..x0 + w as i64 {
            let (u, v) = (px as f64 + 0.5 - cx, py as f64 + 0.5 - cy);
            // (quadrants split at the first pixel centre with a non-negative offset, as a frame's shadow's)
            let quadrant = match (u < 0.0, v < 0.0) {
                (true, true) => 0,
                (false, true) => 1,
                (false, false) => 2,
                (true, false) => 3,
            };
            bytes.push(super::coverage::shadow_alpha8(corners[quadrant].d(u.abs(), v.abs()), va));
        }
    }
    (x0, y0, w, h, bytes)
}
/// A text shadow's glow from each glyph's distance field (glyphs.rs glow_field), Studio 0.747: the field's
/// texture drawn as a quad at the glyph's pen, the text size / 56 device px a texel, sampled bilinearly
/// (8-bit weights). The texture's value f (0..1) stands for (f - 0.5) x 50 texels from the edge, inside
/// positive (the field is stored at 5 bytes a texel, so a glow is 2 % narrower than its W); alpha is
/// glow_strength(2 x BlurRadius / 50 texels) x the smoothstep of f over 0.5 -/+ min(w, GLOW_WINDOW_CAP), w = W / (50
/// texels in device px).
/// Each quad lies on whole device pixels (field_quad). Glyphs over each other blend. A colour glyph glows from a
/// field per layer, each in its layer's colour (the shadow's for a foreground layer), bottom first
/// (fixtures/shadow-probe-glow-marks.luau: 0 px on six emoji cells). Underlines and strikethroughs glow over the
/// glyphs' glows (decoration_glow). None when a glyph has no field in the atlas (the coverage glow of text_shadow
/// draws the label then).
fn field_glow(
    placed: &[Placement],
    text: &Value,
    fonts: &Value,
    assets: &AssetStore,
    rgb: [f64; 3],
    opacity: f64,
    width: f64,
    scale: f64,
    decor: &[DecorationRect],
    matrix: Option<[f64; 6]>,
) -> Result<Option<Vec<TextQuad>>, TextError> {
    struct Field {
        bitmap: GlyphBitmap,
        /// The quad's corners, on whole device pixels (exact under a rotation)
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        /// Device px a texel (the text size / 56)
        k: f64,
        /// The glow's colour and opacity (a colour glyph's layer: its palette colour)
        rgb: [f64; 3],
        alpha: f64,
    }
    let runs = arr(&text["runs"]);
    // The glow's strength goes by the label's text size for every glyph, a rich run's larger or smaller ones
    // included, while its window goes by the glyph's own (shadow-probe-text: a <font size="60"> glyph of a
    // TextSize 40 label glows 11 % weaker than at its own size at 1x, 2 % at 1.5x, within its own window)
    let label_k = text["size"].as_f64().filter(|size| *size > 0.0).map(|size| size * n(text, "quadScale", 1.0) / 56.0);
    let mut fields = Vec::new();
    for p in placed.iter().filter(|p| p.shown) {
        let font = &fonts[p.font as usize];
        let master = crate::glyphs::glow_field_ppem(font);
        let run = p.run.and_then(|index| runs.get(index)).filter(|run| run.is_object());
        let bold = crate::glyphs::text_bold_strength(text, run, font, master);
        let style = crate::glyphs::field_style(crate::glyphs::text_glyph_style(None, bold, None).as_deref());
        let Ok(bitmap) = glyph_bitmap_of(&[GlyphKey::new(p.font, master, p.glyph, 0.0, Some(&style))], assets) else {
            return Ok(None);
        };
        let Some(bitmap) = bitmap else { continue };
        let layers: Vec<(GlyphBitmap, [f64; 3], f64)> = if bitmap.layers.is_empty() {
            vec![(bitmap, rgb, 1.0)]
        } else {
            bitmap
                .layers
                .into_iter()
                .map(|layer| {
                    let [r, g, b, a] = layer.color.map(f64::from);
                    if layer.foreground { (layer.bitmap, rgb, 1.0) } else { (layer.bitmap, [r, g, b], a / 255.0) }
                })
                .collect()
        };
        // Device px a texel: the text size / 56
        let k = font_size(font, p.ppem) * p.scale / 56.0;
        // The pen: a quarter-pixel text's glow lies at the line's whole pixel plus the glyph's exact pen, not at its
        // quarter (shadow-probe-glow-pens with FFlagLegacyTextSubpixelRendering on); a scene without `pens` (saved
        // before them, or a line MaxVisibleGraphemes cuts) has the quarter, within 1/8 px of it
        let pen = p.exact.unwrap_or_else(|| p.x + p.quarter.map_or(0.0, |quarter| quarter as f64 / 4.0));
        for (bitmap, rgb, alpha) in layers {
            let [x0, y0, x1, y1] = field_quad(pen, p.baseline, &bitmap, k, p.unsnapped);
            fields.push(Field { x0, y0, x1, y1, k, rgb, alpha, bitmap });
        }
    }
    // Underlines and strikethroughs glow (decoration_glow); a mark (highlight) does not, and Studio draws it under
    // the glow (here it stays over it: notes/images.md)
    let decor: Vec<&DecorationRect> = decor.iter().filter(|d| d.kind != Decoration::Mark).collect();
    if fields.is_empty() && decor.is_empty() {
        return Ok(Some(Vec::new()));
    }
    // A turned label's glow (`matrix`: the node's device matrix) is made in device space: each glyph's field quad
    // under the turn, the pixels whose centres lie in it sampling the field once, as a client draws the quads; a glow
    // made unturned and resampled under the turn was 3 to 9 levels off over the glow (shadow-probe-text's turned
    // label, sim client 0.747: 14 px at 1.5x, 7 at 1x). Underlines and strikethroughs glow in the label's space, so
    // a turned label with lines keeps that path.
    let turned = matrix.filter(|m| decor.is_empty() && m[0] * m[3] - m[1] * m[2] != 0.0);
    let corners = |f: &Field| -> [[f64; 2]; 4] {
        let points = [[f.x0, f.y0], [f.x1, f.y0], [f.x0, f.y1], [f.x1, f.y1]];
        match turned {
            Some(m) => points.map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]),
            None => points,
        }
    };
    // (a line's glow reaches 3 sigma = 1.5 W past its rect)
    let reach = 1.5 * width;
    let bounds = fields.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, f| {
        corners(f).iter().fold(b, |b, [x, y]| [b[0].min(*x), b[1].min(*y), b[2].max(*x), b[3].max(*y)])
    });
    let bounds = decor.iter().fold(bounds, |b, d| {
        [b[0].min(d.exact[0] - reach), b[1].min(d.exact[1] - reach), b[2].max(d.exact[2] + reach), b[3].max(d.exact[3] + reach)]
    });
    let (lx, ly) = (bounds[0].floor(), bounds[1].floor());
    let (lw, lh) = ((bounds[2].ceil() - lx) as usize, (bounds[3].ceil() - ly) as usize);
    if lw == 0 || lh == 0 {
        return Ok(Some(Vec::new()));
    }
    if lw.checked_mul(lh).filter(|p| *p <= 64 * 1024 * 1024).is_none() {
        return Err(TextError("text shadow exceeds allocation limit".into()));
    }
    let mut layer = vec![0.0f64; lw * lh * 4];
    fn blend(layer: &mut [f64], lw: usize, lh: usize, x: i64, y: i64, rgb: [f64; 3], a: f64) {
        if a <= 0.0 || x < 0 || y < 0 || x >= lw as i64 || y >= lh as i64 {
            return;
        }
        let k = (y as usize * lw + x as usize) * 4;
        for c in 0..3 {
            layer[k + c] = rgb[c] * a + layer[k + c] * (1.0 - a);
        }
        layer[k + 3] = a + layer[k + 3] * (1.0 - a);
    }
    // (the vertex alpha: the glyphs' strength at the label's text size, faded by the shadow's Transparency)
    let line_glow = |layer: &mut [f64], d: &DecorationRect| {
        let strength = glow_strength(width * scale / 1.5 / (label_k.unwrap_or(d.k) * 50.0));
        let va = (255.0 * strength * opacity - 0.5).ceil().max(0.0) as u32;
        let (x0, y0, w, _, bytes) = decoration_glow(d.exact, width, va, scale);
        for (i, a) in bytes.iter().enumerate() {
            let (x, y) = (x0 + (i % w) as i64, y0 + (i / w) as i64);
            blend(layer, lw, lh, x - lx as i64, y - ly as i64, rgb, *a as f64 / 255.0);
        }
    };
    for f in &fields {
        // The window of field values the glow ramps over, in the texture's units (0..1 for -25..25 texels):
        // w = W / (50 texels) either side of the edge (0.5), at most GLOW_WINDOW_CAP; past that the glow keeps
        // its shape and weakens (glow_strength)
        let window = width / (f.k * 50.0);
        let half = window.min(GLOW_WINDOW_CAP);
        let low = 0.5 - half;
        // (the strength goes by 2 x BlurRadius device px, which is W only at 1.5x: at 1x the window is W =
        // 3 x BlurRadius wide and the strength that of 2 x BlurRadius, shadow-probe-field-l2 to -l4 at 1x)
        let strength = glow_strength(width * scale / 1.5 / (label_k.unwrap_or(f.k) * 50.0));
        let (w, h) = (f.bitmap.w as usize, f.bitmap.h as usize);
        let texel = |i: usize, j: usize| f.bitmap.coverage[j.min(h - 1) * w + i.min(w - 1)] as f64;
        // The texture stretched over the whole-pixel quad: device px a texel on each axis
        let (kx, ky) = ((f.x1 - f.x0) / w as f64, (f.y1 - f.y0) / h as f64);
        // The glow at a point (x, y) of the label's space
        let glow = |x: f64, y: f64| {
            let u = ((x - f.x0) / kx - 0.5).clamp(0.0, (w - 1) as f64);
            let v = ((y - f.y0) / ky - 0.5).clamp(0.0, (h - 1) as f64);
            let (i, j) = (u.floor() as usize, v.floor() as usize);
            // (a GPU's filter weights have 8 bits)
            let (su, sv) = (((u - i as f64) * 256.0 + 0.5).floor() / 256.0, ((v - j as f64) * 256.0 + 0.5).floor() / 256.0);
            let top = texel(i, j) + (texel(i + 1, j) - texel(i, j)) * su;
            let bottom = texel(i, j + 1) + (texel(i + 1, j + 1) - texel(i, j + 1)) * su;
            let t = ((top + (bottom - top) * sv) / 255.0 - low) / (2.0 * half);
            let t = t.clamp(0.0, 1.0);
            // (each glyph's glow is faded by the shadow's Transparency before they blend: overlaps of a
            // half transparent shadow are up to 11 levels brighter than the faded blend, shadow-probe-text)
            strength * t * t * (3.0 - 2.0 * t) * opacity * f.alpha
        };
        if let Some(m) = turned {
            turned_pixels([f.x0, f.y0, f.x1, f.y1], m, |px, py, x, y| {
                blend(&mut layer, lw, lh, px - lx as i64, py - ly as i64, f.rgb, glow(x, y));
            });
            continue;
        }
        // The quad's pixels: centres inside it
        let (first_x, last_x) = ((f.x0 - 0.5).ceil() as i64, (f.x1 - 0.5).ceil() as i64);
        let (first_y, last_y) = ((f.y0 - 0.5).ceil() as i64, (f.y1 - 0.5).ceil() as i64);
        for py in first_y..last_y {
            for px in first_x..last_x {
                blend(&mut layer, lw, lh, px - lx as i64, py - ly as i64, f.rgb, glow(px as f64 + 0.5, py as f64 + 0.5));
            }
        }
    }
    // (over the glyphs' glows, as quads_memo draws the lines over the glyphs)
    for d in decor.iter().copied() {
        line_glow(&mut layer, d);
    }
    let mut rgba = vec![0u8; lw * lh * 4];
    for k in (0..rgba.len()).step_by(4) {
        let a = snap(layer[k + 3] * 255.0).clamp(0.0, 255.0);
        if a > 0.0 {
            for c in 0..3 {
                rgba[k + c] = premul(snap(layer[k + c] / layer[k + 3]).min(255.0), a);
            }
            rgba[k + 3] = a as u8;
        }
    }
    if let Some(m) = turned {
        // (device px less the node's translation, drawn unturned: TextQuad::translation_only)
        let mut out = image(lx - m[4], ly - m[5], lw as f64, lh as f64, lw, lh, rgba, 1.0);
        out.translation_only = true;
        return Ok(Some(vec![out]));
    }
    Ok(Some(vec![image(lx, ly, lw as f64, lh as f64, lw, lh, rgba, 1.0)]))
}
/// The device pixels a quad [x0, y0, x1, y1] of a label's space covers under the label's device matrix `m` (an
/// invertible affine map): those whose centre maps into the quad, x0 <= x < x1 and y0 <= y < y1, as a rasterizer
/// draws a turned quad; `each(px, py, x, y)` gets the pixel and its centre in the label's space
fn turned_pixels(quad: [f64; 4], m: [f64; 6], mut each: impl FnMut(i64, i64, f64, f64)) {
    let det = m[0] * m[3] - m[1] * m[2];
    let (ia, ib, ic, id) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    let (ie, jf) = (-(ia * m[4] + ic * m[5]), -(ib * m[4] + id * m[5]));
    let [x0, y0, x1, y1] = quad;
    let corners = [[x0, y0], [x1, y0], [x0, y1], [x1, y1]].map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    let b = corners.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, [x, y]| {
        [b[0].min(*x), b[1].min(*y), b[2].max(*x), b[3].max(*y)]
    });
    for py in b[1].floor() as i64..b[3].ceil() as i64 {
        for px in b[0].floor() as i64..b[2].ceil() as i64 {
            let (cx, cy) = (px as f64 + 0.5, py as f64 + 0.5);
            let (x, y) = (ia * cx + ic * cy + ie, ib * cx + id * cy + jf);
            if x >= x0 && x < x1 && y >= y0 && y < y1 {
                each(px, py, x, y);
            }
        }
    }
}
/// Signed distances (px, outside positive) to the edge of a coverage bitmap (0..255, `w` x `h`), over
/// the bitmap padded by `pad` px on every side. An edge pixel's coverage places the edge within it.
fn coverage_distances(coverage: &[f64], w: usize, h: usize, pad: usize) -> Vec<f64> {
    let (gw, gh) = (w + 2 * pad, h + 2 * pad);
    let at = |x: i64, y: i64| -> f64 {
        let (x, y) = (x - pad as i64, y - pad as i64);
        if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
            0.0
        } else {
            coverage[y as usize * w + x as usize] / 255.0
        }
    };
    // Seeds: every pixel on the edge, with the edge's signed offset from its centre
    let mut offset = vec![f64::NAN; gw * gh];
    for y in 0..gh as i64 {
        for x in 0..gw as i64 {
            let c = at(x, y);
            let i = y as usize * gw + x as usize;
            if c > 0.0 && c < 1.0 {
                offset[i] = 0.5 - c;
            } else {
                // (a full pixel beside an empty one: the edge runs between them)
                let other = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                    let beside = at(x + dx, y + dy);
                    (beside <= 0.0 || beside >= 1.0) && (beside >= 0.5) != (c >= 0.5)
                });
                if other {
                    offset[i] = if c >= 0.5 { -0.5 } else { 0.5 };
                }
            }
        }
    }
    let mut out = vec![0.0; gw * gh];
    for inside in [false, true] {
        let sign = if inside { -1.0 } else { 1.0 };
        let mut seed: Vec<u32> = vec![u32::MAX; gw * gh];
        for (i, o) in offset.iter().enumerate() {
            if !o.is_nan() {
                seed[i] = i as u32;
            }
        }
        let cost = |x: usize, y: usize, s: u32| -> f64 {
            if s == u32::MAX {
                return f64::INFINITY;
            }
            let (sx, sy) = ((s as usize % gw) as f64, (s as usize / gw) as f64);
            (x as f64 - sx).hypot(y as f64 - sy) + sign * offset[s as usize]
        };
        for _ in 0..2 {
            for y in 0..gh {
                for x in 0..gw {
                    let i = y * gw + x;
                    let mut best = cost(x, y, seed[i]);
                    for (dx, dy) in [(-1i64, 0i64), (0, -1), (-1, -1), (1, -1)] {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if nx < 0 || ny < 0 || nx >= gw as i64 {
                            continue;
                        }
                        let s = seed[ny as usize * gw + nx as usize];
                        let c = cost(x, y, s);
                        if c < best {
                            best = c;
                            seed[i] = s;
                        }
                    }
                }
            }
            for y in (0..gh).rev() {
                for x in (0..gw).rev() {
                    let i = y * gw + x;
                    let mut best = cost(x, y, seed[i]);
                    for (dx, dy) in [(1i64, 0i64), (0, 1), (1, 1), (-1, 1)] {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if nx < 0 || nx >= gw as i64 || ny >= gh as i64 {
                            continue;
                        }
                        let s = seed[ny as usize * gw + nx as usize];
                        let c = cost(x, y, s);
                        if c < best {
                            best = c;
                            seed[i] = s;
                        }
                    }
                }
            }
        }
        for y in 0..gh {
            for x in 0..gw {
                let i = y * gw + x;
                let covered = at(x as i64, y as i64) >= 0.5;
                if covered == inside {
                    let c = cost(x, y, seed[i]);
                    out[i] = if c.is_finite() { sign * c } else { sign * 1e9 };
                }
            }
        }
    }
    out
}
/// A UIShadow with Mode = Text (Studio 0.747, fixtures/shadow-probe-text.luau and -text2): the label's
/// glyphs in the shadow's colour and transparency, whatever the text's own colour, transparency, gradient
/// and strokes. `width` 0 (BlurRadius 0) is the text's own raster; above 0 each glyph glows from its distance
/// field texture and each underline and strikethrough from its rect (field_glow), or, while a glyph's field is
/// not in the atlas, from the glyphs' coverage (text_shadow_profile, no wider than TEXT_SHADOW_REACH,
/// text_shadow_gain). The quads are placed like prep_text's; a glow is one unrotated layer.
pub fn text_shadow(
    node: &Value,
    fonts: &Value,
    assets: &AssetStore,
    scale: f64,
    rgb: [f64; 3],
    opacity: f64,
    width: f64,
) -> Result<Vec<TextQuad>, TextError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(TextError("invalid text device scale".into()));
    }
    let mut plain = node.clone();
    plain["gradient"] = Value::Null;
    plain["strokes"] = Value::Null;
    plain["selection"] = Value::Null;
    plain["caret"] = Value::Null;
    let straight: Vec<Value> = rgb.iter().map(|c| serde_json::json!(c / 255.0)).collect();
    if let Some(text) = plain["text"].as_object_mut() {
        text.insert("color".into(), Value::Array(straight));
        text.insert("transparency".into(), serde_json::json!(0.0));
        text.remove("stroke");
        if let Some(runs) = text.get_mut("runs").and_then(Value::as_array_mut) {
            for run in runs {
                if let Some(run) = run.as_object_mut() {
                    for key in ["color", "transparency", "stroke", "mark"] {
                        run.remove(key);
                    }
                }
            }
        }
    }
    let fade = |quads: Vec<TextQuad>| -> Vec<TextQuad> {
        if opacity >= 1.0 {
            return quads;
        }
        quads
            .into_iter()
            .map(|mut q| {
                // (a straight layer keeps its colour; premultiplied bytes fade with their alpha)
                let rgba: Vec<u8> = q
                    .rgba
                    .iter()
                    .enumerate()
                    .map(|(i, v)| if q.straight && i % 4 != 3 { *v } else { snap(*v as f64 * opacity) as u8 })
                    .collect();
                q.rgba = rgba.into();
                q
            })
            .collect()
    };
    if width <= 0.0 {
        return Ok(fade(prep_text(&plain, fonts, assets, scale)?));
    }
    // The glow's glyphs: the unhinted outlines at the text's pens (an atlas built before they were
    // wanted: the text's own bitmaps)
    let (placed, lines) = placements(&plain["text"], fonts, node["matrix"].is_array(), scale);
    // (the decorations from the label's own runs: the shadow's copy has no marks)
    let decor = decorations(&node["text"], fonts, &lines, scale);
    // (a turned label's device matrix, as prep_text draws its glyphs under)
    let matrix = node["matrix"].is_array().then(|| {
        let mut m: [f64; 6] = std::array::from_fn(|i| num(&node["matrix"][i], [1.0, 0.0, 0.0, 1.0, 0.0, 0.0][i]));
        m[4] *= scale;
        m[5] *= scale;
        m
    });
    if let Some(quads) = field_glow(&placed, &plain["text"], fonts, assets, rgb, opacity, width, scale, &decor, matrix)? {
        return Ok(quads);
    }
    let mut glyphs = Vec::new();
    for p in placed.iter().filter(|p| p.shown) {
        let bitmap = match glyph_bitmap_of(&unhinted_keys(p), assets) {
            Ok(bitmap) => bitmap,
            Err(_) => glyph_bitmap(p, 0.0, None, assets)?,
        };
        let Some(bitmap) = bitmap else { continue };
        if bitmap.layers.is_empty() {
            glyphs.push(placed_quad(p, bitmap, [0.0; 2], rgb, 255.0, &Value::Null, [0.0; 4], scale));
        } else {
            // A colour glyph glows in its own colours, layer by layer (shadow-probe-text: the emoji's
            // halo is yellow under a red shadow)
            for layer in bitmap.layers {
                let own = if layer.foreground { rgb } else { [layer.color[0] as f64, layer.color[1] as f64, layer.color[2] as f64] };
                glyphs.push(placed_quad(p, layer.bitmap, [0.0; 2], own, 255.0, &Value::Null, [0.0; 4], scale));
            }
        }
    }
    let Some(layout) = composite_layout(&glyphs)? else {
        return Ok(Vec::new());
    };
    let size = placed
        .iter()
        .map(|p| font_size(&fonts[p.font as usize], p.ppem) * p.scale)
        .fold(0.0, f64::max);
    let reach = TEXT_SHADOW_REACH * size;
    let (reach_width, gain) = if reach > 0.0 && width > reach {
        (reach, text_shadow_gain(width / reach))
    } else {
        (width, if reach > 0.0 { text_shadow_gain(width / reach) } else { 1.0 })
    };
    let pad = reach_width.ceil() as usize + 1;
    let (lw, lh) = (layout.width as usize + 2 * pad, layout.height as usize + 2 * pad);
    if lw.checked_mul(lh).filter(|p| *p <= 64 * 1024 * 1024).is_none() {
        return Err(TextError("text shadow exceeds allocation limit".into()));
    }
    let mut layer = vec![0.0f64; lw * lh * 4];
    for q in &glyphs {
        let box_w = (q.bounds[2] - q.bounds[0]) as usize;
        let (qx, qy, qw, qh) = if q.resampled() {
            let cover = q.cover();
            (cover[0], cover[1], (cover[2] - cover[0]) as usize, (cover[3] - cover[1]) as usize)
        } else {
            (q.x, q.y, q.w, q.h)
        };
        if qw == 0 || qh == 0 {
            continue;
        }
        let mut coverage = vec![0.0; qw * qh];
        for j in 0..qh {
            for i in 0..qw {
                coverage[j * qw + i] = coverage_at(q, i, j, box_w, qh);
            }
        }
        let field = coverage_distances(&coverage, qw, qh, pad);
        let gw = qw + 2 * pad;
        let (ox, oy) = ((qx - layout.x) as i64, (qy - layout.y) as i64);
        for j in 0..qh + 2 * pad {
            for i in 0..gw {
                let a = gain * text_shadow_profile(field[j * gw + i], reach_width);
                if a <= 0.0 {
                    continue;
                }
                let (x, y) = (ox + i as i64, oy + j as i64);
                if x < 0 || y < 0 || x >= lw as i64 || y >= lh as i64 {
                    continue;
                }
                let k = (y as usize * lw + x as usize) * 4;
                for c in 0..3 {
                    layer[k + c] = q.color[c] * a + layer[k + c] * (1.0 - a);
                }
                layer[k + 3] = a + layer[k + 3] * (1.0 - a);
            }
        }
    }
    let mut rgba = vec![0u8; lw * lh * 4];
    for k in (0..rgba.len()).step_by(4) {
        let a = snap(layer[k + 3] * opacity * 255.0).clamp(0.0, 255.0);
        if a > 0.0 {
            for c in 0..3 {
                rgba[k + c] = premul(snap(layer[k + c] / layer[k + 3]).min(255.0), a);
            }
            rgba[k + 3] = a as u8;
        }
    }
    Ok(vec![image(
        layout.x - pad as f64,
        layout.y - pad as f64,
        lw as f64,
        lh as f64,
        lw,
        lh,
        rgba,
        1.0,
    )])
}
pub fn prep_text(
    node: &Value,
    fonts: &Value,
    assets: &AssetStore,
    scale: f64,
) -> Result<Vec<TextQuad>, TextError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(TextError("invalid text device scale".into()));
    }
    let prepare = |node: &Value| -> Result<Vec<TextQuad>, TextError> {
        let q = quads(node, fonts, assets, scale)?;
        if node["matrix"].is_array() {
            let mut m: [f64; 6] = std::array::from_fn(|i| num(&node["matrix"][i], [1.0, 0.0, 0.0, 1.0, 0.0, 0.0][i]));
            m[4] *= scale;
            m[5] *= scale;
            Ok(rotated(&q, Some(m)))
        } else {
            composite(&q)
        }
    };
    let rects: Vec<_> = arr(&node["selection"]["rects"])
        .iter()
        .map(snapped_rect)
        .collect();
    let mut out = Vec::new();
    if !rects.is_empty() {
        let c = std::array::from_fn(|i| {
            if i == 3 {
                255
            } else {
                num(&node["selection"]["color"][i], 0.0).clamp(0.0, 255.0) as u8
            }
        });
        for r in &rects {
            if let Some(q) = solid(*r, c) {
                out.push(q);
            }
        }
        let mut normal = prepare(node)?;
        for q in &mut normal {
            q.selection_mode = 1;
            q.selection_rects = rects.clone();
        }
        out.extend(normal);
        let mut selected = node.clone();
        selected["gradient"] = Value::Null;
        selected["text"]["color"] = node["selection"]
            .get("textColor")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([1, 1, 1]));
        let mut highlighted = prepare(&selected)?;
        for q in &mut highlighted {
            q.selection_mode = 2;
            q.selection_rects = rects.clone();
        }
        out.extend(highlighted);
    } else {
        out.extend(prepare(node)?);
    }
    if node["caret"]["visible"].as_bool() == Some(true) {
        let caret = &node["caret"];
        let x = snap(n(caret, "x", 0.0));
        let y = snap(n(caret, "y", 0.0));
        let r = snap(n(caret, "x", 0.0) + n(caret, "w", 0.0)).max(x + 1.0);
        let b = snap(n(caret, "y", 0.0) + n(caret, "h", 0.0));
        let c = color(&caret["color"], [0.0; 3]);
        if let Some(q) = solid([x, y, r, b], [c[0] as u8, c[1] as u8, c[2] as u8, 255]) {
            out.push(q);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn synthetic_italic_leans_left_by_its_depth_below_the_baseline() {
        // A glyph on the baseline (its padded quad 2 px below it) stays; deeper ones start whole px left
        assert_eq!(super::italic_lean(super::TEXT_ITALIC_SKEW, 2.0), 0.0);
        assert_eq!(super::italic_lean(super::TEXT_ITALIC_SKEW, 3.0), 1.0);
        assert_eq!(super::italic_lean(super::TEXT_ITALIC_SKEW, 7.0), 2.0);
        assert_eq!(super::italic_lean(super::TEXT_ITALIC_SKEW, 12.0), 3.0);
        // a glyph that ends above the baseline (a quote, "^") leans right
        assert_eq!(super::italic_lean(super::TEXT_ITALIC_SKEW, -2.0), 0.0);
        assert_eq!(super::italic_lean(super::TEXT_ITALIC_SKEW, -20.0), -4.0);
        assert_eq!(super::italic_lean(0.0, 12.0), 0.0);
    }

    /// A scaled quad (whole-pixel text at a size that is not whole pixels) is skewed about the baseline before
    /// its corners are rounded (fixtures/text-probe-synthscaled.luau).
    #[test]
    fn a_scaled_synthetic_italic_quad_is_skewed_before_its_corners_are_rounded() {
        let placement = |x: f64, baseline: f64, scale: f64| super::Placement {
            font: 0,
            glyph: 0,
            ppem: 22.0,
            run: None,
            bold: 0,
            italic: true,
            scale,
            unsnapped: false,
            shown: true,
            quarter: None,
            soft: false,
            x,
            exact: None,
            copies: None,
            baseline,
        };
        let bitmap = |w: u32, h: u32, left: i32, top: i32| super::GlyphBitmap { coverage: vec![255; (w * h) as usize].into(), w, h, left, top, slanted: false, layers: Vec::new() };
        let quad = |p: &super::Placement, b: super::GlyphBitmap| super::placed_quad(p, b, [0.0, 0.0], [255.0; 3], 255.0, &serde_json::Value::Null, [0.0; 4], 1.5);
        // a descender: 9 padded px below the baseline, 9.2 px scaled, so 2.02 px left before rounding
        let q = quad(&placement(100.0, 50.0, 22.5 / 22.0), bitmap(10, 18, 1, 10));
        assert_eq!(q.bounds, [98.0, 39.0, 110.0, 59.0]);
        assert!((q.pivot - (9.0 * 22.5 / 22.0 - 9.0)).abs() < 1e-9, "{}", q.pivot);
        // LuckiestGuy "O" at 73.5 px ends 3 px above the baseline: its right edge 570.33 + 0.44 rounds to 571
        let q = quad(&placement(522.0, 754.0, 73.5 / 73.0), bitmap(47, 48, 0, 51));
        assert_eq!(q.bounds, [521.0, 702.0, 571.0, 752.0]);
        // unscaled: whole px, pivoting on the bottom edge
        let q = quad(&placement(100.0, 50.0, 1.0), bitmap(10, 18, 1, 10));
        assert_eq!((q.bounds, q.pivot), ([98.0, 39.0, 110.0, 59.0], 0.0));
    }

    /// A rotated synthetic italic glyph is its upright padded bitmap drawn under the skew and the rotation (resampled
    /// once, TextQuad::shear), leaning by the exact skew x its depth below the baseline; an unrotated one leans by whole
    /// px (fixtures/text-probe-synth-rotated.luau, text-probe-synth.luau)
    #[test]
    fn a_rotated_synthetic_italic_glyph_is_skewed_by_its_draw_transform() {
        let placement = |unsnapped: bool| super::Placement {
            font: 0,
            glyph: 0,
            ppem: 22.0,
            run: None,
            bold: 0,
            italic: true,
            scale: 1.0,
            unsnapped,
            shown: true,
            quarter: None,
            soft: false,
            x: 100.0,
            exact: None,
            copies: None,
            baseline: 50.0,
        };
        let bitmap = || super::GlyphBitmap { coverage: vec![255; 10 * 18].into(), w: 10, h: 18, left: 1, top: 10, slanted: false, layers: Vec::new() };
        let quad = |p: &super::Placement| super::placed_quad(p, bitmap(), [0.0, 0.0], [255.0; 3], 255.0, &serde_json::Value::Null, [0.0; 4], 1.5);
        // a descender 9 padded px below the baseline: 1.98 px of lean, 2 whole px unrotated
        let upright = quad(&placement(false));
        assert_eq!(upright.bounds, [98.0, 39.0, 110.0, 59.0]);
        let turned = quad(&placement(true));
        let lean = super::TEXT_ITALIC_SKEW * 9.0;
        assert!((turned.bounds[0] - (100.0 - lean)).abs() < 1e-9 && (turned.x - (101.0 - lean)).abs() < 1e-9, "{:?}", turned.bounds);
        let m = [0.9, 0.4, -0.4, 0.9, 3.0, 7.0];
        let images = super::rotated(&[turned.clone()], Some(m));
        assert_eq!((images[0].width, images[0].height), (12, 20), "the padded bitmap, not a skewed cover box");
        assert_eq!(images[0].shear, Some([super::TEXT_ITALIC_SKEW, turned.bounds[3]]));
        // without a matrix to skew, the skewed coverage resampled over its cover box (12 px + ceil(skew x 20))
        let images = super::rotated(&[turned], None);
        assert_eq!((images[0].width, images[0].height, images[0].shear), (17, 20, None));
    }

    /// An unrotated line's top lands on a whole device pixel as an alignment anchor does: up from 0.001 GUI px below
    /// k + 0.5, in float32 (fixtures/text-probe-toptie.luau, -toptie2.luau, text-probe-richscaled.luau at 3x)
    #[test]
    fn a_line_top_just_below_a_half_pixel_rounds_like_an_alignment_anchor() {
        let fonts = serde_json::json!([{"file":"Arimo-Regular.ttf","ascender":1854,"descender":-434,"lineGap":67,"sizeUnits":2355,"unitsPerEm":2048,"weight":400}]);
        let baseline = |top: f64, scale: f64| {
            let text = serde_json::json!({"size": 30, "lines": [{"x": 0, "px": 0, "top": top, "glyphs": [[0, 43, 0, 26.95074]]}]});
            super::placements(&text, &fonts, false, scale).0[0].baseline
        };
        let top_at = |top: f64, scale: f64| baseline(top, scale) - baseline(0.0, scale);
        assert_eq!(top_at(31.4975, 3.0), 32.0, "0.0025 px below at 3x");
        assert_eq!(top_at(31.4965, 3.0), 31.0, "0.0035 px below at 3x");
        assert_eq!(top_at(31.4986, 1.5), 32.0);
        assert_eq!(top_at(31.4983, 1.5), 31.0);
        assert_eq!(top_at(31.5, 1.0), 32.0);
        // a client keeps these down, where a frame edge's margin (0.00104 GUI px) goes up
        assert_eq!(top_at(31.49695, 3.0), 31.0, "0.00305 px below at 3x");
        assert_eq!(top_at(194.4989776611328, 1.0), 194.0, "0.00102 px below at 1x");
        assert_eq!(top_at(583.4969329833984, 3.0), 583.0, "the same label at 3x");
    }

    /// A rich line's tallest whitespace (`space`, export.rs tallest_space) places the line's baseline when it is taller
    /// than every glyph drawn on it, as a client places it by the tallest run (fixtures/text-probe-tabs.luau B*_richsize,
    /// text-probe-richspace.luau)
    #[test]
    fn a_rich_lines_tallest_whitespace_places_its_baseline() {
        let fonts = serde_json::json!([{"file":"Arimo-Regular.ttf","ascender":1854,"descender":-434,"lineGap":67,"sizeUnits":2355,"unitsPerEm":2048,"weight":400}]);
        let baseline = |space: serde_json::Value| {
            let text = serde_json::json!({"size": 24, "runs": [{}, {}], "lines": [{"x": 0, "px": 0, "top": 0, "glyphs": [[0, 43, 0, 21.56059, 0]], "space": space}]});
            super::placements(&text, &fonts, false, 1.0).0[0].baseline
        };
        let own = baseline(serde_json::Value::Null);
        assert_eq!(own, super::ascent(&fonts[0], 21.56059));
        assert_eq!(baseline(serde_json::json!([0, 35.93432, 1])), super::ascent(&fonts[0], 35.93432));
        assert!(baseline(serde_json::json!([0, 35.93432, 1])) > own);
        // whitespace no taller than the glyphs leaves the baseline
        assert_eq!(baseline(serde_json::json!([0, 10.78029, 1])), own);
    }

    #[test]
    fn a_line_stands_on_the_baseline_of_the_label_face() {
        let own = serde_json::json!({"unitsPerEm": 1000, "ascender": 974, "descender": -236, "lineGap": 0});
        let emoji = serde_json::json!({"unitsPerEm": 2048, "ascender": 1900, "descender": -500, "lineGap": 0});
        let text = serde_json::json!({"face": own, "runs": [{"metrics": emoji}, {}]});
        // A fallback glyph of a plain line: the label face's metrics at the glyph's pixel size
        let ppem = 49.0 * 2048.0 / 2400.0;
        let (face, face_ppem) = super::line_face(&text, None, &emoji, ppem);
        assert_eq!(face, &text["face"]);
        assert_eq!(super::font_size(face, face_ppem), super::font_size(&emoji, ppem));
        assert_eq!(super::ascent(face, face_ppem), 39.0);
        assert_eq!(super::ascent(&emoji, ppem), 39.0);
        let tall = serde_json::json!({"unitsPerEm": 1000, "ascender": 700, "descender": -500, "lineGap": 0});
        let text_tall = serde_json::json!({"face": tall});
        let (face, face_ppem) = super::line_face(&text_tall, None, &emoji, ppem);
        assert_eq!(super::ascent(face, face_ppem), 29.0);
        // The face's own glyphs keep their ppem; a rich run uses its `metrics`; old scenes the glyph's face
        assert_eq!(super::line_face(&text, None, &own, 40.0), (&own, 40.0));
        assert_eq!(super::line_face(&text, Some(0), &own, 40.0).0, &text["runs"][0]["metrics"]);
        assert_eq!(super::line_face(&text, Some(1), &own, 40.0), (&own, 40.0));
        assert_eq!(super::line_face(&serde_json::json!({}), None, &emoji, ppem), (&emoji, ppem));
    }

    use super::*;

    /// A glyph over 100 logical px is rasterized at 100 logical px and drawn on a quad scaled up to its size
    /// (glyphs.rs raster_ppem; LegacyArial, Arimo at 1.5 x the TextSize, at TextSize 68: 102 logical px), its line
    /// placed by its own size; the atlas asks for the same capped glyph. The cap is in logical px: 150 device px at
    /// 1.5x, 200 at 2x, 300 at 3x, 100 at 1x.
    #[test]
    fn large_glyphs_draw_from_a_capped_raster() {
        let fonts = serde_json::json!([{"file":"Arimo-Regular.ttf","ascender":1854,"descender":-434,"lineGap":67,"sizeUnits":2355,"unitsPerEm":2048,"weight":400}]);
        let ppem = |size: f64| ((size + 1.0) * 2048.0 / 2355.0 * 1e5).round() / 1e5;
        for scale in [1.0_f64, 1.5, 2.0, 3.0] {
            // TextSize 68 and 66 in LegacyArial: 102 and 99 logical px
            let (over, under) = ((102.0 * scale).round(), (99.0 * scale).round());
            let cap = 100.0 * scale;
            let text = serde_json::json!({"size":over,"lines":[{"x":0,"px":10,"top":0,"glyphs":[[0,43,0,ppem(over)],[0,44,100,ppem(under)]]}]});
            let (placed, _) = placements(&text, &fonts, false, scale);
            assert_eq!((placed[0].ppem, placed[0].scale), (ppem(cap), over / cap), "{scale}x");
            assert_eq!((placed[1].ppem, placed[1].scale), (ppem(under), 1.0), "{scale}x");
            let node = serde_json::json!({"text": text});
            let scene = serde_json::json!({"fonts": fonts, "nodes": [node], "viewport": {"scale": scale}});
            let wanted: Vec<f64> = crate::glyphs::atlas_entries(&scene).iter().map(|entry| entry.ppem).collect();
            assert_eq!(wanted, vec![ppem(cap), ppem(under)], "{scale}x");
        }
        // The 1.5x cap a471a83 took for every scale drew a phone's 200 and 300 px glyphs soft: they are their own
        let text = serde_json::json!({"size":300,"lines":[{"x":0,"px":10,"top":0,"glyphs":[[0,43,0,ppem(300.0)]]}]});
        assert_eq!(placements(&text, &fonts, false, 3.0).0[0].ppem, ppem(300.0));
    }

    /// A quarter-pixel glyph under a text glow takes its line's exact pen (`pens`, export.rs) for its glow, from the
    /// line's whole pixel; rotated text has none (it draws at its exact pens anyway).
    #[test]
    fn glows_follow_the_exact_pens_of_quarter_pixel_lines() {
        let fonts = serde_json::json!([{"file":"Arimo-Regular.ttf","ascender":1854,"descender":-434,"lineGap":67,"sizeUnits":2355,"unitsPerEm":2048,"weight":400}]);
        let ppem = |size: f64| ((size + 1.0) * 2048.0 / 2355.0 * 1e5).round() / 1e5;
        let quarter = serde_json::json!({"size":30,"subpixel":4,"lines":[{"x":0,"px":10,"top":0,"glyphs":[[0,43,0.25,ppem(30.0)],[0,44,14.5,ppem(30.0)]],"pens":[0.296875,14.453125]}]});
        let (placed, _) = placements(&quarter, &fonts, false, 1.5);
        assert_eq!(placed.iter().map(|p| p.exact).collect::<Vec<_>>(), vec![Some(10.296875), Some(24.453125)]);
        let (placed, _) = placements(&quarter, &fonts, true, 1.5);
        assert!(placed.iter().all(|p| p.exact.is_none()), "rotated text keeps its exact pens in x");
    }

    #[test]
    fn intrinsic_requirements_detect_partial_atlases_even_while_transparent() {
        let fonts = serde_json::json!([{"file":"font.ttf","ascender":900,"descender":-300,"unitsPerEm":1000,"weight":400}]);
        let mut node = serde_json::json!({"culled":true,"strokes":[{"mode":"Contextual","thickness":1.25,"joins":"Miter","transparency":1},{"mode":"Border","thickness":7}],"text":{"weight":700,"transparency":1,"stroke":{"transparency":1},"runs":[{"weight":700,"transparency":1,"stroke":{"thickness":2,"joins":"Bevel","transparency":1}}],"lines":[{"x":0,"top":0,"glyphs":[[0,7,0,20],[0,8,12,20,0],[0,7,25,20]]}]}});
        let requirements = glyph_requirements(&node, &fonts, 1.5);
        let strings: Vec<Vec<_>> = requirements
            .iter()
            .map(|keys| keys.iter().map(|k| k.0.as_str()).collect())
            .collect();
        assert_eq!(
            strings,
            vec![
                vec!["0|20|7|1.796875|miter+b46", "0|20|7|1.796875|miter"],
                vec!["0|20|8|3|bevel+b46", "0|20|8|3|bevel"],
                vec!["0|20|7|0|b46", "0|20|7|0"],
                vec!["0|20|8|0|b46", "0|20|8|0"]
            ]
        );
        let ready = |present: &std::collections::HashSet<GlyphKey>| {
            requirements
                .iter()
                .all(|alternatives| alternatives.iter().any(|key| present.contains(key)))
        };
        let mut present: std::collections::HashSet<_> = requirements
            .iter()
            .map(|keys| keys.last().unwrap().clone())
            .collect();
        assert!(ready(&present));
        present.remove(requirements[0].last().unwrap());
        assert!(!ready(&present));
        present.insert(GlyphKey::new(0, 20.0, 999, 0.0, None));
        assert!(!ready(&present));
        node["text"]["transparency"] = serde_json::json!(0);
        node["strokes"][0]["transparency"] = serde_json::json!(0);
        node["text"]["runs"][0]["stroke"]["transparency"] = serde_json::json!(0);
        assert_eq!(glyph_requirements(&node, &fonts, 1.5), requirements);
    }
    /// Arimo's metrics at S = 54: a scene of today sizes the face with its line gap and says so
    /// (`sizeUnits`); a scene saved before sized it over ascender - descender. Both are 54 px text whose
    /// baseline is the ascender's share of the 55 px line, 1854 * 55 / 2355 = 43.3.
    #[test]
    fn line_gap_faces_keep_their_size_and_baseline() {
        let sized = serde_json::json!({"ascender":1854,"descender":-434,"unitsPerEm":2048,"lineGap":67,"sizeUnits":2355});
        let saved = serde_json::json!({"ascender":1854,"descender":-434,"unitsPerEm":2048,"lineGap":67});
        for (font, units) in [(&sized, 2355.0), (&saved, 2288.0)] {
            let ppem = 55.0 * 2048.0 / units;
            assert_eq!(font_size(font, ppem), 54.0);
            assert_eq!(ascent(font, ppem), 43.0);
        }
        let plain = serde_json::json!({"ascender":984,"descender":-273,"unitsPerEm":1000,"lineGap":0});
        assert_eq!(font_size(&plain, 55.0 * 1000.0 / 1257.0), 54.0);
        assert_eq!(ascent(&plain, 55.0 * 1000.0 / 1257.0), 43.0);
    }
    #[test]
    fn shaped_positions_share_largest_run_baseline() {
        let fonts = serde_json::json!([{"ascender":900,"descender":-300,"unitsPerEm":1000,"lineGap":120,"weight":400},{"ascender":1100,"descender":-100,"unitsPerEm":1000,"lineGap":0,"weight":700}]);
        let text = serde_json::json!({"weight":700,"quadScale":1.025,"runs":[{"weight":400},{"weight":700,"quadScale":1.125}],"lines":[{"x":10.5,"top":20.5,"glyphs":[[0,2,-0.5,20],[1,3,12.6,20,0],[0,4,28.4,21,1]],"runs":[[0,12,27],[1,27,40]]}]});
        for rotated in [false, true] {
            let (p, lines) = placements(&text, &fonts, rotated, 1.5);
            assert_eq!(
                p.iter().map(|p| p.x).collect::<Vec<_>>(),
                [11.0, 24.0, 39.0]
            );
            assert_eq!(p.iter().map(|p| p.bold).collect::<Vec<_>>(), [46, 0, 48]);
            assert_eq!(
                p.iter().map(|p| p.scale).collect::<Vec<_>>(),
                [1.025, 1.025, 1.125]
            );
            assert!(
                p.iter()
                    .all(|p| p.baseline == if rotated { 37.5 } else { 38.0 })
            );
            assert_eq!(lines.len(), 1);
        }
    }
    #[test]
    fn layers_match_javascript_reference_bytes() {
        // The renderer's own composited text layers (premultiplied like putImageData): overlapping alpha,
        // gradients, and rounded scaled glyph boxes. First frozen from the retired JS reference renderer;
        // re-recorded when gradients took Studio 0.747's shading (notes/gradients.md).
        let expected = [
            1932277669u32,
            2151987651,
            3865013693,
            107218451,
            36224343,
            3596900980,
            3831697897,
            745336558,
            2346253978,
            2407493611,
            2971524314,
            484022522,
            4081710380,
            3510380532,
            3983779230,
            1881406681,
            1012277439,
            1317866715,
            3383924190,
            4141522597,
            2497448911,
            938811360,
            1539427742,
            293323101,
            4217771824,
            3216222403,
            290088886,
            1799847425,
            3347736062,
            9123480,
            1367455976,
            431923343,
        ];
        // Scaled + shaded cases (seed + z = 0 mod 6) re-recorded when shadedGlyph started evaluating the
        // gradient where a scaled quad's texel is drawn (in the retired JS reference renderer)
        let rotated_expected = [
            2394459263u32,
            3845739527,
            2348228749,
            2794967889,
            743280629,
            1625943942,
            1181634440,
            1353965785,
            1912614205,
            2840578386,
            1610427896,
            3524184730,
            1806629210,
            2539997954,
            145893460,
            3304151603,
            494620619,
            1505683533,
            4025088656,
            2305794818,
            2680432833,
            4019654550,
            2334939259,
            3272199215,
            2904627692,
            1488435707,
            4118134363,
            1021702607,
            3772958744,
            3139266782,
            2297257170,
            3906520739,
        ];
        for seed in 0..32usize {
            let gradient = serde_json::json!({"rotation":(seed*29)%360,"offset":[(seed as i32%3-1) as f64*0.13,(seed as i32%5-2) as f64*0.07],"color":[[0,0.1000,0.5020,1],[0.35,1,0.25,0],[0.8,0,0.7,1],[1,0.8,0,0.3]],"transparency":[[0,0.1],[0.6,0.7],[1,0]]});
            let mut quads = Vec::new();
            for z in 0..3usize {
                let w = 3 + z;
                let h = 2 + z;
                let x = (1 + z * 2) as f64;
                let y = (2 + z) as f64;
                let scaled = (seed + z) % 3 == 0;
                let bounds = if scaled {
                    [x - 1.0, y - 1.0, x + w as f64 + 3.0, y + h as f64 + 2.0]
                } else {
                    [x - 1.0, y - 1.0, x + w as f64 + 1.0, y + h as f64 + 1.0]
                };
                let color = [
                    ((seed * 17 + z * 31) % 256) as f64,
                    ((seed * 23 + z * 7) % 256) as f64,
                    ((seed * 11 + z * 47) % 256) as f64,
                ];
                let alpha = ((seed * 19 + z * 59) % 256) as f64;
                let shade = if (seed + z) % 2 == 0 {
                    Some(triangles(
                        &gradient,
                        [0.3, 0.7, 12.25, 9.5],
                        bounds,
                        color,
                        alpha,
                    ))
                } else {
                    None
                };
                quads.push(Quad {
                    x,
                    y,
                    w,
                    h,
                    coverage: (0..w * h)
                        .map(|i| ((i * 37 + seed * 13 + z * 51) % 256) as u8)
                        .collect::<Vec<_>>()
                        .into(),
                    bounds,
                    scaled,
                    skew: 0.0,
                    pivot: 0.0,
                    color,
                    alpha,
                    shade,
                    margin: f64::INFINITY,
                });
            }
            // The JS renderer stored the double-precision layer as putImageData stores it (premultiplied, the
            // straight colour rounded twice); the layer itself is composite_layer's, stored straight since U08
            let layout = composite_layout(&quads).unwrap().unwrap();
            let layer = composite_layer(&quads, layout);
            let mut stored = vec![0u8; layer.len()];
            for k in (0..stored.len()).step_by(4) {
                let a = snap(layer[k + 3]).clamp(0.0, 255.0);
                stored[k + 3] = a as u8;
                if a > 0.0 {
                    for c in 0..3 {
                        stored[k + c] = premul(snap(snap(layer[k + c]).min(a) * 255.0 / a).min(255.0), a);
                    }
                }
            }
            let hash = stored.iter().fold(2166136261u32, |hash, b| {
                (hash ^ (*b as u32)).wrapping_mul(16777619)
            });
            assert_eq!(hash, expected[seed], "JS reference mismatch, case {seed}");
            let straight = composite(&quads).unwrap();
            assert!(straight[0].straight);
            for k in (3..stored.len()).step_by(4) {
                assert_eq!(straight[0].rgba[k], stored[k], "the same alpha, case {seed}");
            }
            let images = rotated(&quads, None);
            let hash = images
                .iter()
                .flat_map(|q| q.rgba.iter())
                .fold(2166136261u32, |hash, b| {
                    (hash ^ (*b as u32)).wrapping_mul(16777619)
                });
            assert_eq!(
                hash, rotated_expected[seed],
                "JS rotated quad mismatch, case {seed}"
            );
            for (q, image) in quads.iter().zip(images.iter()) {
                assert_eq!(
                    image.opacity,
                    if q.shade.is_some() {
                        1.0
                    } else {
                        q.alpha / 255.0
                    }
                );
            }
        }
    }
    #[test]
    fn rotated_gradient_quads_match_javascript_pixels() {
        // The renderer's own pixels (straight bytes premultiplied like premul, with the layer's device
        // x, y, w, h), rotation 0.3 rad plus a translation; scaled and skewed quads included. First frozen
        // from the retired JS reference; re-recorded when gradients took Studio 0.747's shading
        // (notes/gradients.md).
        let expected: [u32; 32] = [586838623, 1011659745, 1958216108, 1335915821, 485531434, 1261274220, 3249525594, 1159370069, 2313921354, 3430172423, 190058411, 4224135584, 3446523647, 1319520680, 1378494408, 2524234903, 967837526, 3049370069, 1356555190, 1611016131, 2168049967, 2746809398, 3050758267, 2817750039, 1680019585, 1070852938, 3542117968, 2246948006, 899939119, 1561029642, 3006450711, 2244093526];
        let (cos, sin) = (0.3f64.cos(), 0.3f64.sin());
        let m = [cos, sin, -sin, cos, 7.25, -3.5];
        for seed in 0..32usize {
            let gradient = serde_json::json!({"rotation":(seed*29)%360,"offset":[(seed as i32%3-1) as f64*0.13,(seed as i32%5-2) as f64*0.07],"color":[[0,0.1,0.502,1],[0.35,1,0.25,0],[0.8,0,0.7,1],[1,0.8,0,0.3]],"transparency":[[0,0.1],[0.6,0.7],[1,0]]});
            let mut hash = 2166136261u32;
            let mut mix = |v: u32| hash = (hash ^ v).wrapping_mul(16777619);
            for z in 0..3usize {
                if (seed + z) % 2 != 0 {
                    continue;
                }
                let (w, h) = (3 + z, 2 + z);
                let (x, y) = ((1 + z * 2) as f64, (2 + z) as f64);
                let scaled = (seed + z) % 3 == 0;
                let bounds = if scaled {
                    [x - 1.0, y - 1.0, x + w as f64 + 3.0, y + h as f64 + 2.0]
                } else {
                    [x - 1.0, y - 1.0, x + w as f64 + 1.0, y + h as f64 + 1.0]
                };
                let color = [
                    ((seed * 17 + z * 31) % 256) as f64,
                    ((seed * 23 + z * 7) % 256) as f64,
                    ((seed * 11 + z * 47) % 256) as f64,
                ];
                let alpha = ((seed * 19 + z * 59) % 256) as f64;
                let q = Quad {
                    x,
                    y,
                    w,
                    h,
                    coverage: (0..w * h).map(|i| ((i * 37 + seed * 13 + z * 51) % 256) as u8).collect::<Vec<_>>().into(),
                    bounds,
                    scaled,
                    skew: if z == 2 { TEXT_ITALIC_SKEW } else { 0.0 },
                    pivot: 0.0,
                    color,
                    alpha,
                    shade: Some(triangles(&gradient, [0.3, 0.7, 12.25, 9.5], bounds, color, alpha)),
                    margin: f64::INFINITY,
                };
                let Some(layer) = rotated_shaded(&q, m) else { continue };
                assert!(layer.translation_only);
                for v in [layer.x + m[4], layer.y + m[5], layer.w, layer.h] {
                    mix((v as i64 as u32) & 0xff);
                }
                for px in layer.rgba.chunks(4) {
                    for c in px {
                        mix(*c as u32);
                    }
                }
            }
            assert_eq!(hash, expected[seed], "JS rotatedShadedPixels mismatch, case {seed}");
        }
    }

    #[test]
    fn alpha_follows_gpu_twelve_bit_conversion() {
        assert_eq!(gpu8(128.0 / 255.0 * 128.0 / 255.0), 64.0);
        assert_eq!(byte(0.5), 128.0);
        assert_eq!(snap(-0.5), 0.0);
    }
    #[test]
    fn overlapping_glyphs_round_once() {
        let q = Quad {
            x: 1.0,
            y: 1.0,
            w: 1,
            h: 1,
            coverage: vec![255].into(),
            bounds: [0.0, 0.0, 3.0, 3.0],
            scaled: false,
            skew: 0.0,
            pivot: 0.0,
            color: [100.0, 200.0, 50.0],
            alpha: 128.0,
            shade: None,
            margin: f64::INFINITY,
        };
        let layer = composite(&[q.clone(), q.clone()]).unwrap();
        // (straight: the colour stays, alpha 128 + 128 x 127 / 255 = 191.75)
        assert_eq!(&layer[0].rgba[16..20], &[100, 200, 50, 192]);
        assert!(layer[0].straight);
        // One quad: its own colour and A = gpu8(coverage x alpha) exactly, the bytes Studio's straight blend reads
        let one = composite(&[Quad { coverage: vec![77].into(), ..q }]).unwrap();
        assert_eq!(&one[0].rgba[16..20], &[100, 200, 50, gpu8(77.0 / 255.0 * 128.0 / 255.0) as u8]);
    }
    /// A text shadow's glow: half strength on the glyph's edge, full one width inside, nothing one width
    /// outside; weaker once the width passes the field's reach (fixtures/shadow-probe-text2.luau)
    #[test]
    fn text_shadow_glow_profile_and_gain() {
        assert_eq!(text_shadow_profile(0.0, 16.0), 0.5);
        assert_eq!(text_shadow_profile(-16.0, 16.0), 1.0);
        assert_eq!(text_shadow_profile(16.0, 16.0), 0.0);
        assert!((text_shadow_profile(-8.0, 16.0) - 0.84375).abs() < 1e-12);
        assert!(text_shadow_gain(0.5) > 0.995);
        // The field glow's strength by its window (shadow-probe-field-l2 to -l4)
        assert_eq!(glow_strength(0.05), 1.0);
        assert!((glow_strength(0.448) - 0.8657).abs() < 1e-9);
        let tail = |t: f64| t * t * (3.0 - 2.0 * t);
        assert!((glow_strength(4.5) - 0.0465 * tail(0.1) / tail(0.45 / 3.36)).abs() < 1e-9);
        let mut last = 1.0;
        for step in 1..400 {
            let strength = glow_strength(step as f64 * 0.01);
            assert!(strength <= last + 1e-12, "{step}");
            last = strength;
        }
        for (over, gain) in [(0.8, 0.94), (1.06, 0.84), (1.32, 0.72), (1.59, 0.61), (1.88, 0.50), (2.63, 0.32)] {
            assert!((text_shadow_gain(over) - gain).abs() < 0.03, "{over}: {}", text_shadow_gain(over));
        }
    }
    /// Distances to a bitmap's edge: half a pixel from the centre of a full edge pixel, less where the
    /// edge pixel is partly covered
    /// A glyph's glow quad lies on whole device pixels with its field stretched over it; a rotated label's stays
    /// exact (fixtures/shadow-probe-glow-pens.luau: SourceSans "I", whose field is 56 x 82 texels from (-22, 56))
    #[test]
    fn a_glow_field_quad_lies_on_whole_pixels() {
        let field = GlyphBitmap { coverage: Arc::from(vec![0u8; 56 * 82]), w: 56, h: 82, left: -22, top: 56, slanted: false, layers: Vec::new() };
        // TextSize 40 at 1.5x (60 px, 15 / 14 px a texel): 0.43 px left of the exact place, 0.14 px taller
        let k = 60.0 / 56.0;
        assert_eq!(field_quad(15.0, 236.0, &field, k, false), [-9.0, 176.0, 51.0, 264.0]);
        let exact = field_quad(15.0, 236.0, &field, k, true);
        assert!((exact[0] - (15.0 - 22.0 * k)).abs() < 1e-12 && (exact[3] - (176.0 + 82.0 * k)).abs() < 1e-12);
        // TextSize 56 at 1.5x: 1.5 px a texel puts every corner on a whole pixel already
        assert_eq!(field_quad(15.0, 236.0, &field, 1.5, false), field_quad(15.0, 236.0, &field, 1.5, true));
    }
    /// A turned label's glow quads are drawn in device space (field_glow): each pixel whose centre lies in the turned
    /// quad samples the field once at that centre (shadow-probe-text's turned label, sim client 0.747: 14 px > 2
    /// levels -> 0 at 1.5x, 7 -> 0 at 1x, where the glow was made unturned and resampled under the turn)
    #[test]
    fn a_turned_glow_quad_covers_the_pixels_whose_centres_it_holds() {
        // A quarter turn about (10, 0): the 4 x 2 quad covers device x 8..10, y 0..4, each centre a texel centre
        let mut hits = Vec::new();
        turned_pixels([0.0, 0.0, 4.0, 2.0], [0.0, 1.0, -1.0, 0.0, 10.0, 0.0], |px, py, x, y| hits.push((px, py, x, y)));
        assert_eq!(hits.len(), 8);
        for (px, py, x, y) in &hits {
            assert!((8..10).contains(px) && (0..4).contains(py));
            assert_eq!((*x, *y), (*py as f64 + 0.5, 10.0 - (*px as f64 + 0.5)));
        }
        // 20 degrees off the grid: exactly the centres inside, each once
        let (c, s) = (20f64.to_radians().cos(), 20f64.to_radians().sin());
        let m = [c, s, -s, c, 31.3, 7.7];
        let quad = [2.25, -3.5, 40.75, 18.0];
        let mut seen = std::collections::HashSet::new();
        turned_pixels(quad, m, |px, py, x, y| {
            assert!(seen.insert((px, py)));
            let (cx, cy) = (px as f64 + 0.5, py as f64 + 0.5);
            assert!(((m[0] * x + m[2] * y + m[4]) - cx).abs() < 1e-9 && ((m[1] * x + m[3] * y + m[5]) - cy).abs() < 1e-9);
        });
        let inside = |cx: f64, cy: f64| {
            let (dx, dy) = (cx - m[4], cy - m[5]);
            let (x, y) = (c * dx + s * dy, -s * dx + c * dy);
            x >= quad[0] && x < quad[2] && y >= quad[1] && y < quad[3]
        };
        let brute = (-40..80).flat_map(|py| (-40..80).map(move |px| (px, py))).filter(|(px, py)| inside(*px as f64 + 0.5, *py as f64 + 0.5)).count();
        assert_eq!(seen.len(), brute);
    }
    /// An underline glows as a UIShadow of its rect, sigma = W / 2, at full vertex alpha whatever its thinness
    /// (fixtures/shadow-probe-glow-marks.luau, 1.5x: Studio's bytes around the 3 px underline of TextSize 40 at
    /// BlurRadius 2 and 4, from the outside in)
    #[test]
    fn an_underline_glows_like_a_shadow_of_its_rect() {
        let cases: [(f64, &[u8]); 2] = [
            (4.0, &[3, 13, 36, 78, 133, 186, 197]),
            (8.0, &[1, 2, 4, 8, 15, 25, 39, 57, 80, 104, 132, 158, 164]),
        ];
        for (width, studio) in cases {
            let (x0, y0, w, h, bytes) = decoration_glow([0.0, 0.0, 330.0, 3.0], width, 255, 1.5);
            assert_eq!(bytes.len(), w * h);
            let at = |y: i64| bytes[(y - y0) as usize * w + (165 - x0) as usize];
            let n = studio.len() as i64;
            // row 1 is the line's middle
            let above: Vec<u8> = (0..n).map(|i| at(1 - (n - 1) + i)).collect();
            let below: Vec<u8> = (0..n).map(|i| at(1 + (n - 1) - i)).collect();
            assert_eq!(above, studio, "W {width}");
            assert_eq!(below, studio, "W {width}");
        }
        // Nothing for an empty line or a clear shadow
        assert!(decoration_glow([0.0, 0.0, 0.0, 3.0], 4.0, 255, 1.5).4.is_empty());
        assert!(decoration_glow([0.0, 0.0, 30.0, 3.0], 4.0, 0, 1.5).4.is_empty());
    }
    /// A line's glow takes its exact thickness: at 1.5x a 30 px text's lines are 1.5 px, the underline drawn 1 px
    /// thick and the strikethrough 2 (fixtures/shadow-probe-glow-marks.luau, TextSize 20 and 50)
    #[test]
    fn a_line_glows_from_its_exact_thickness() {
        let fonts = serde_json::json!([{"ascender":900,"descender":-300,"unitsPerEm":1000,"lineGap":0,"weight":400}]);
        let ppem = 31.0 * 1000.0 / 1200.0;
        let text = serde_json::json!({"runs":[{"underline":true,"strike":true,"mark":{"color":[0,1,0]}}],"lines":[{"x":10,"top":20,"glyphs":[[0,2,0,ppem,0]],"runs":[[0,0,40]]}]});
        let (_, lines) = placements(&text, &fonts, false, 1.5);
        let found = decorations(&text, &fonts, &lines, 1.5);
        let kinds: Vec<Decoration> = found.iter().map(|d| d.kind).collect();
        assert_eq!(kinds, [Decoration::Mark, Decoration::Underline, Decoration::Strike]);
        let (mark, under, strike) = (&found[0], &found[1], &found[2]);
        assert_eq!(mark.rect, mark.exact);
        assert_eq!((under.rect[3] - under.rect[1], under.exact[3] - under.exact[1]), (1.0, 1.5));
        assert_eq!(under.rect[3], under.exact[3]);
        assert_eq!((strike.rect[3] - strike.rect[1], strike.exact[3] - strike.exact[1]), (2.0, 1.5));
        assert_eq!(strike.rect[1], strike.exact[1]);
        assert!(found.iter().all(|d| d.run == 0 && (d.k - 30.0 / 56.0).abs() < 1e-12));
    }
    #[test]
    fn coverage_distances_place_the_edge_within_a_pixel() {
        let d = coverage_distances(&[255.0; 16], 4, 4, 3);
        let at = |x: usize, y: usize| d[y * 10 + x];
        assert_eq!(at(0, 4), 2.5);
        assert_eq!(at(3, 4), -0.5);
        assert_eq!(at(4, 4), -1.5);
        assert!((at(0, 0) - (18.0f64.sqrt() - 0.5)).abs() < 1e-9);
        // The left column a quarter covered: the edge is a quarter pixel into it
        let mut soft = [255.0; 16];
        for row in 0..4 {
            soft[row * 4] = 63.75;
        }
        let d = coverage_distances(&soft, 4, 4, 3);
        assert!((d[4 * 10 + 3] - 0.25).abs() < 1e-9);
        assert!((d[4 * 10 + 1] - 2.25).abs() < 1e-9);
        assert!((d[4 * 10 + 4] + 0.75).abs() < 1e-9);
    }
    #[test]
    fn text_takes_the_gradient_at_its_pixel() {
        let g = serde_json::json!({"color":[[0,1,0,0],[0.5,0,1,0],[1,0,0,1]],"transparency":[[0,0],[1,0]]});
        let shade = triangles(
            &g,
            [0.0, 0.0, 10.0, 10.0],
            [0.0, 0.0, 10.0, 10.0],
            [255.0; 3],
            255.0,
        );
        let q = Quad {
            x: 0.0,
            y: 0.0,
            w: 1,
            h: 1,
            coverage: vec![255].into(),
            bounds: [0.0, 0.0, 10.0, 10.0],
            scaled: false,
            skew: 0.0,
            pivot: 0.0,
            color: [255.0; 3],
            alpha: 255.0,
            shade: Some(shade),
            margin: f64::INFINITY,
        };
        assert_eq!(shading(&q, 5.0, 5.0, 255.0), [0.0, 255.0, 0.0, 255.0]);
    }
    #[test]
    fn text_layer_cache_keeps_node_entries_across_device_scales() {
        let assets = AssetStore::new(std::env::temp_dir().join("r-interface-text-multi-scale"), true);
        let fonts = serde_json::json!([{
            "ascender": 900,
            "descender": -300,
            "unitsPerEm": 1000,
            "lineGap": 0,
            "weight": 400
        }]);
        let ppem = 31.0 * 1000.0 / 1200.0;
        let node = serde_json::json!({
            "rect": [10.0, 20.0, 100.0, 30.0],
            "strokes": [],
            "text": {
                "color": [1.0, 1.0, 1.0],
                "transparency": 1.0,
                "runs": [{"mark": {"color": [0.2, 0.8, 0.4], "transparency": 0.0}}],
                "lines": [{
                    "x": 10.0,
                    "px": 10.0,
                    "top": 20.0,
                    "glyphs": [[0, 2, 0.0, ppem, 0.0]],
                    "runs": [[0, 0, 40]]
                }]
            }
        });
        let render = |cache: &mut TextLayerCache, scale: f64, keep_scales: bool| {
            match cache.plan_with_multi_scale(&node, &fonts, &assets, scale, keep_scales).unwrap() {
                TextPlan::Layers(layers) => layers,
                TextPlan::Composite { layout, pixels, store } => {
                    let rgba: Arc<[u8]> = (pixels.job())().into();
                    cache.store(store, &pixels, rgba.clone());
                    vec![layer_quad(layout, rgba)]
                }
            }
        };
        // Alternating between two device scales keeps distinct node cache entries for both scales
        let mut multi = TextLayerCache::default();
        let a1 = render(&mut multi, 1.5, true);
        let b1 = render(&mut multi, 1.4511719, true);
        assert!(!a1.is_empty() && !b1.is_empty());
        assert_eq!(multi.node_hits, 0);
        assert_eq!(multi.nodes.values().flatten().count(), 2);
        let a2 = render(&mut multi, 1.5, true);
        let b2 = render(&mut multi, 1.4511719, true);
        assert_eq!(multi.node_hits, 2);
        assert_eq!(
            (a1[0].x, a1[0].y, a1[0].width, a1[0].height, &*a1[0].rgba),
            (a2[0].x, a2[0].y, a2[0].width, a2[0].height, &*a2[0].rgba)
        );
        assert_eq!(
            (b1[0].x, b1[0].y, b1[0].width, b1[0].height, &*b1[0].rgba),
            (b2[0].x, b2[0].y, b2[0].width, b2[0].height, &*b2[0].rgba)
        );

        // Kill switch (`keep_scales = false`) restores dropping node entries on scale switches
        let mut single = TextLayerCache::default();
        let _ = render(&mut single, 1.5, false);
        let _ = render(&mut single, 1.4511719, false);
        let a3 = render(&mut single, 1.5, false);
        assert_eq!(single.node_hits, 0);
        assert_eq!(
            (a1[0].x, a1[0].y, a1[0].width, a1[0].height, &*a1[0].rgba),
            (a3[0].x, a3[0].y, a3[0].width, a3[0].height, &*a3[0].rgba)
        );
    }
}
