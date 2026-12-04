//! Port of runtime/text/layout.luau: text measurement and line layout in physical pixels,
//! reproducing Roblox's measured behaviour:
//!   size S = floor(floor(TextSize) * pixelScale);
//!   font ppem = (S + 1) * unitsPerEm / (ascender - descender + lineGap); a face with a line gap gets
//!   its ascender - descender requested at that share of S + 1 px, cut to 26.6 (`scales`)
//!   glyph advance = FT_MulFix(nominal, 16.16 scale) + floor(GPOS adjustment at the HarfBuzz scale), in
//!   26.6; the pen adds the exact advances and is rounded half up to a whole pixel (`round_pen`).
//! Every measured rule keeps the comment of the Luau reference (and its measurement).
//! All arithmetic is f64 like Luau numbers; float32 steps go through `f32r`.

use std::sync::Arc;

use super::fonts::{FaceId, FontRegistry};
use super::num::{clamp, f32r, idiv, lmax};
use super::opentype::Font;
use super::utf8::{Codepoint, codepoints_into};
use super::{KeyHasher, TextEngine};
use crate::cache_counts::{self, Cache};

/// A positioned glyph (`TextLayout.Glyph`). `x` is the pen offset in whole px from the line start,
/// `size` the pixel size it is laid out at (rich `<font size>` runs differ from the label's size),
/// `run` the 1-based rich run index (0 for plain text).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub glyph: u32,
    pub face: FaceId,
    pub x: f64,
    pub x_offset: f64,
    pub advance: f64,
    /// 1-based byte position of the glyph's first code point in its (run) text.
    pub cluster: u32,
    pub code: u32,
    pub size: f64,
    pub run: u32,
    /// The exact pen before the glyph in px (26.6 steps), from the start of the text (`round_pen`). A
    /// truncation's ellipsis is a pen of its own, below zero (`TextEngine::ellipsis`).
    pub pen: f64,
    /// The exact pen after the glyph in px.
    pub end: f64,
    /// The GPOS x offset in px, exact in 26.6 (`x_offset` is it in whole pixels).
    pub offset: f64,
}

impl Glyph {
    /// Whether the glyph is part of a truncation's ellipsis (`TextEngine::ellipsis`: the only pens below
    /// zero).
    pub fn is_ellipsis(&self) -> bool {
        self.pen < 0.0
    }
}

/// One laid-out line (`TextLayout.Line`). `first` / `last` are the 1-based glyph range in the
/// paragraph (`last = first - 1` when empty), `width` the drawn width used for alignment.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub glyphs: Vec<Glyph>,
    pub width: f64,
    pub first: usize,
    pub last: usize,
    pub paragraph_end: bool,
    pub split: bool,
    pub truncated: bool,
    pub top: f64,
    pub height: f64,
    pub default_size: f64,
}

impl Line {
    fn new(glyphs: Vec<Glyph>, width: f64, first: usize, last: usize) -> Line {
        Line { glyphs, width, first, last, paragraph_end: false, split: false, truncated: false, top: 0.0, height: 0.0, default_size: 0.0 }
    }
}

/// `TextLayout.Result` (plus the rich wrapper's `Runs` / `Rich`).
#[derive(Clone, Debug)]
pub struct TextLayout {
    pub lines: Vec<Line>,
    pub fits: bool,
    pub natural_width: f64,
    /// The width TextScaled fits to the box: `natural_width` with the whitespace each paragraph ends with hanging.
    pub fit_width: f64,
    pub broken: bool,
    /// TextBounds.X in physical px.
    pub width: f64,
    /// TextBounds.Y in physical px.
    pub height: f64,
    pub line_height: f64,
    /// Pixel size of the text (the rich base size for rich text).
    pub size: f64,
    pub face: Option<FaceId>,
    /// Parsed rich runs (valid rich text only); glyph `run` indexes them 1-based.
    pub runs: Option<Arc<Vec<super::richtext::Run>>>,
    pub rich: bool,
    /// Wrapped lines left out because they did not fit the box height (a diagnostic: nothing draws them).
    pub dropped: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Truncate {
    #[default]
    None,
    AtEnd,
    SplitWord,
}

impl Truncate {
    /// Enum.TextTruncate item name ("AtEnd", "SplitWord"; anything else is none).
    pub fn from_name(name: &str) -> Truncate {
        match name {
            "AtEnd" => Truncate::AtEnd,
            "SplitWord" => Truncate::SplitWord,
            _ => Truncate::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XAlign {
    Left,
    Center,
    Right,
}

impl XAlign {
    /// Enum.TextXAlignment item name; anything but Left / Right centres (like LinePen).
    pub fn from_name(name: &str) -> XAlign {
        match name {
            "Left" => XAlign::Left,
            "Right" => XAlign::Right,
            _ => XAlign::Center,
        }
    }
}

/// `TextLayout.Params` without the rich-only internals.
#[derive(Clone, Copy, Debug)]
pub struct LayoutParams<'a> {
    pub text: &'a [u8],
    pub family: &'a str,
    pub weight: f64,
    pub style: &'a str,
    pub text_size: f64,
    pub pixel_scale: f64,
    pub wrapped: bool,
    pub max_width: Option<f64>,
    pub max_height: Option<f64>,
    pub line_height: Option<f64>,
    pub truncate: Truncate,
    pub scale: Option<f64>,
    pub pixel_size: Option<f64>,
    pub effective_size: Option<f64>,
    /// A plain TextBox's wrap (`wrap_paragraph`): whitespace that does not fit starts the next line. Rich
    /// layouts ignore it.
    pub box_wrap: bool,
    /// Rich TextScaled: the whole unscaled px size N the text is tried or drawn at (`TextEngine::rich_scaled_size`) and the
    /// search's start S0 (floor(TextSize)): its `<font size>` runs scale by N / S0 (richtext.rs `run_pixels`). None otherwise.
    pub scaled_from: Option<(f64, f64)>,
    /// A UITextSizeConstraint's pixel range (floor(MinTextSize x DPI), floor(MaxTextSize x DPI)), to which rich text's
    /// `<font size>` runs are clamped (richtext.rs `run_pixels`). None otherwise.
    pub run_bounds: Option<(f64, f64)>,
}

impl<'a> LayoutParams<'a> {
    pub fn new(text: &'a [u8], family: &'a str, weight: f64, style: &'a str, text_size: f64, pixel_scale: f64) -> Self {
        LayoutParams {
            text,
            family,
            weight,
            style,
            text_size,
            pixel_scale,
            wrapped: false,
            max_width: None,
            max_height: None,
            line_height: None,
            truncate: Truncate::None,
            scale: None,
            pixel_size: None,
            effective_size: None,
            box_wrap: false,
            scaled_from: None,
            run_bounds: None,
        }
    }
}

/// Pre-shaped paragraphs and extras a rich layout hands to the shared line layout.
pub(crate) struct Prepared<'p> {
    pub paragraphs: &'p [Vec<Glyph>],
    pub paragraph_sizes: &'p [f64],
    pub cache_key: &'p str,
    pub empty_height: Option<f64>,
    /// The least height of a line with glyphs, px (`RichText.Layout`: 2 unless TextScaled picks the size; 0: none)
    pub min_line: f64,
}

#[inline]
pub fn is_space(code: u32) -> bool {
    code == 32 || code == 9 || code == 0x3000
}

#[inline]
fn is_cjk(code: u32) -> bool {
    (0x2E80..=0x9FFF).contains(&code)
        || (0xAC00..=0xD7AF).contains(&code)
        || (0xF900..=0xFAFF).contains(&code)
        || (0xFF00..=0xFFEF).contains(&code)
        || (0x20000..=0x2FFFF).contains(&code)
}

/// Luau `tostring` of a number, for diagnostics.
pub fn luau_number(value: f64) -> String {
    // Luau's tostring: "nan" / "inf" / "-inf" (Rust writes NaN / inf)
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// Whole device pixel a position rounds to (a LineHeight line's top). Measured (fixtures/layout-textpen.luau 192/192,
/// tools/analysis/layout_textpen.py): Studio snaps the alignment anchor of the content box (left
/// edge, right edge or centre, device px) half up to the pixel grid, then places the line from it in
/// whole pixels. Rounded to 1/1000 px first: positions that are exactly .5 in Studio's float32
/// arithmetic can land just below .5 in the layout's double arithmetic. Alignment anchors take `snap_anchor`.
#[inline]
pub fn snap_pixel(value: f64) -> f64 {
    ((value * 1000.0 + 0.5).floor() / 1000.0 + 0.5).floor()
}

/// The whole device pixel a line's alignment anchor (`value`, device px at device scale `scale`) snaps to: 0.001 GUI
/// px added to the anchor in GUI px and the sum scaled back, each in float32, then rounded half up, so an anchor up
/// to 0.001 GUI px below a half device px rounds up. Measured in a sim client 0.747 (fixtures/text-probe-anchor-ties.luau
/// and -ties2.luau, 384 left edges, centres and right edges of labels a UIScale puts at N + 1/2 - e device px, 1x to
/// 3x: all 384 pens; the threshold reads 0.000998-0.001009, 0.001001-0.001012, 0.000999-0.001007 and
/// 0.000987-0.001002 GUI px at 1x, 1.5x, 2x and 3x). A centred label at 3x whose anchor is 1751.4975 px starts its
/// lines one device px right of `snap_pixel`'s (layout-autotext-linefit).
#[inline]
pub fn snap_anchor(value: f64, scale: f64) -> f64 {
    let f = |v: f64| v as f32 as f64;
    (f(f(f(value / scale) + f(0.001)) * f(scale)) + 0.5).floor()
}

/// `TextLayout.LinePen`: Left = round(x), Right = round(x + w) - width, Center = round(x + w / 2) -
/// floor(width / 2). Rich text aligns its width floored to whole logical px and scaled back to device px
/// (`rich_align_width`, L = floor(width / DPI) x DPI): Right = round(x + w) - floor(L), Center = round(x + w / 2) -
/// floor(L / 2). At 1.5x that is width - 1 (right) and floor((width - 1) / 2) (centred) for every width not a
/// multiple of 3 px: fixtures/layout-textpen2.luau 128/128 rich lines, text-probe-tie-size 16 of 16 right-aligned
/// ones, the truncated lines of text-probe-richtrunc (50, 77, 139, 175 and 232 px wide but not 120 or 255). At 1x
/// every width is whole. At 2x and 3x (sim client 0.747, 2026-11-26): an odd right-aligned rich line starts one
/// device px further right at 2x, and one or two (width mod 3) at 3x; centred lines at 3x take floor(L / 2):
/// layout-textpen2 128/128 at 3x (88 before), text-probe-tie-size 36/36 at 3x and 35/35 at 2x, text-probe-richtrunc
/// 80/80 at 3x. A truncated rich line floors its kept text and its ellipsis apart (`line_pen_cut`).
/// `exact`: the anchor left unsnapped, as rotated text places its quads before resampling them
/// (text-probe-rotation-size: 0 differing pixels).
pub fn line_pen(alignment: XAlign, content_x: f64, content_w: f64, line_width: f64, rich: bool, exact: bool, pixel_scale: f64) -> f64 {
    line_pen_cut(alignment, content_x, content_w, line_width, 0.0, rich, exact, pixel_scale)
}

/// `line_pen` for a line that ends in a truncation's ellipsis `ellipsis` px wide (part of `line_width`). Rich text
/// floors the kept text's width and the ellipsis' to whole logical px apart: "Relax. This is not…" at 2x, 277 + 27
/// px, aligns 138 + 13 logical px, 2 px less than its 152 (sim client, fixtures/text-probe-richtrunc.luau: 137 of
/// 137 truncated rich lines at 2x and 3x, 101 with the width floored whole).
#[allow(clippy::too_many_arguments)]
pub fn line_pen_cut(alignment: XAlign, content_x: f64, content_w: f64, line_width: f64, ellipsis: f64, rich: bool, exact: bool, pixel_scale: f64) -> f64 {
    let snap = |value: f64| if exact { value } else { snap_anchor(value, pixel_scale) };
    let aligned = || rich_align_width(line_width - ellipsis, pixel_scale) + rich_align_width(ellipsis, pixel_scale);
    match alignment {
        XAlign::Left => snap(content_x),
        XAlign::Right if rich => snap(content_x + content_w) - aligned().floor(),
        XAlign::Right => snap(content_x + content_w) - line_width,
        XAlign::Center if rich => snap(content_x + content_w / 2.0) - idiv(aligned(), 2.0),
        XAlign::Center => snap(content_x + content_w / 2.0) - idiv(line_width, 2.0),
    }
}

/// The device width a rich line (or the part of it before or after a truncation's cut) is aligned by: its width
/// floored to whole logical px at device scale `scale`, scaled back (to 1/1024 px, so a scale that is not a binary
/// fraction keeps whole widths whole). `line_pen_cut`.
pub(crate) fn rich_align_width(width: f64, scale: f64) -> f64 {
    if !(scale > 0.0 && scale.is_finite()) {
        return width;
    }
    let logical = (width / scale + 1e-9).floor();
    (logical * scale * 1024.0).round() / 1024.0
}

/// Families Roblox draws larger than their TextSize (measured: Legacy text is 1.5x).
#[inline]
pub fn size_multiplier(family: Option<&str>) -> f64 {
    match family {
        Some("rbxasset://fonts/families/LegacyArial.json") => 1.5,
        _ => 1.0,
    }
}

/// The UIScale'd TextSize E = floor(f32(TextSize x UIScale)) (`integer` the TextSize floored into 1 .. 100). It goes down
/// to 0: measured (sim client 0.747, U09's tiny-text probe: TextSize 1, 2, 3 and 5 under UIScale 0.1 .. 1 at 1x, 1.5x and
/// 3x, plain and rich, SourceSansPro and LegacyArial; 192 labels) a size UIScale floors to 0 draws nothing and reports
/// TextBounds of a 0 px line (plain "Hg" 1 x 0 device px, rich 1 x 1). A UIScale of 0 or NaN keeps 1 (not measured).
pub fn scaled_text_size(integer: f64, scale: f64) -> f64 {
    let effective = (f32r(integer * scale) + 1e-9).floor();
    if scale > 0.0 && effective >= 0.0 { effective } else { lmax(effective, 1.0) }
}

/// `TextLayout.SizeFor`. Measured (198 samples): under UIScale the size is floor(floor(TextSize *
/// UIScale) * DPI), i.e. the scaled TextSize is floored in logical px before the DPI scale (the
/// product in float32). Returns (integer TextSize, pixel size).
pub fn size_for(text_size: f64, pixel_scale: f64, family: Option<&str>, scale: Option<f64>, effective_size: Option<f64>) -> (f64, f64) {
    let integer = clamp(text_size.floor(), 1.0, 100.0);
    let effective = effective_size.unwrap_or_else(|| scaled_text_size(integer, scale.unwrap_or(1.0)));
    let multiplier = size_multiplier(family);
    (integer, (effective * multiplier * pixel_scale + 1e-9).floor())
}

/// `TextLayout.QuadSizeFor`: the pixel size before flooring, E * multiplier * DPI
/// (fixtures/text-probe-fracsize.luau): Studio rasterizes the glyphs at the floored size but draws every
/// glyph quad scaled by this size over the floored one about the glyph's pen point.
pub fn quad_size_for(text_size: f64, pixel_scale: f64, family: Option<&str>, scale: Option<f64>, effective_size: Option<f64>) -> f64 {
    let integer = clamp(text_size.floor(), 1.0, 100.0);
    let effective = effective_size.unwrap_or_else(|| scaled_text_size(integer, scale.unwrap_or(1.0)));
    effective * size_multiplier(family) * pixel_scale
}

/// `TextLayout.RichSizeFor`. Measured (layout-probe-richsize 424/424, -richsize2, -richempty): rich text
/// takes the scaled size E back to unscaled units and scales it again, all in float32: S =
/// floor(f32(f32(f32(E / UIScale) * UIScale) * DPI)), so E = 30 at UIScale 0.885 is 44 px where plain
/// text is 45. A size set by a UITextSizeConstraint (EffectiveSize) is used as it is, like plain text
/// (layout-probe-scaledcap). Also returns the scaled size E itself (rich text without any character
/// reports TextBounds.Y = E, unfloored: 13.5 px at E = 9).
pub fn rich_size_for(text_size: f64, pixel_scale: f64, family: Option<&str>, scale: Option<f64>, effective_size: Option<f64>) -> (f64, f64) {
    if let Some(effective) = effective_size {
        let (_, size) = size_for(text_size, pixel_scale, family, scale, Some(effective));
        return (size, effective * size_multiplier(family));
    }
    let integer = clamp(text_size.floor(), 1.0, 100.0);
    let ui_scale = f32r(scale.unwrap_or(1.0));
    let effective = scaled_text_size(integer, ui_scale);
    if effective == 0.0 {
        return (0.0, 0.0);
    }
    let multiplier = size_multiplier(family);
    let unscaled = f32r(effective / ui_scale);
    let rescaled = f32r(unscaled * ui_scale);
    (lmax(f32r(rescaled * multiplier * pixel_scale).floor(), 1.0), effective * multiplier)
}

/// `TextLayout.RichScaledPixels`. Rich TextScaled (layout-probe-richscaled2, 3005/3005 labels at
/// UIScale 0.75 .. 1.3): each candidate is a whole unscaled pixel size N; the size drawn is N taken
/// back to a TextSize and through UIScale like RichSizeFor, S = floor(f32(f32(f32(N / DPI) * UIScale)
/// * DPI)).
pub fn rich_scaled_pixels(unscaled: f64, pixel_scale: f64, family: Option<&str>, scale: Option<f64>) -> f64 {
    rich_scaled_unfloored(unscaled, pixel_scale, family, scale).floor()
}

/// The unfloored size behind `rich_scaled_pixels`: glyphs are rasterized at its floor, but every glyph
/// quad is drawn scaled by unfloored / floor (notes/text.md, 2026-09-27: UI kit button labels at UIScale
/// 0.885, N = 35 -> 30.975 px drawn from 30 px glyphs).
pub fn rich_scaled_unfloored(unscaled: f64, pixel_scale: f64, family: Option<&str>, scale: Option<f64>) -> f64 {
    let ui_scale = f32r(scale.unwrap_or(1.0));
    let multiplier = size_multiplier(family);
    let rescaled = f32r(f32r(unscaled / pixel_scale) * ui_scale);
    f32r(rescaled * multiplier * pixel_scale)
}

/// The hhea line height in font units, line gap included: Studio 0.746 sizes a face so that this is
/// S + 1 px (earlier versions left the gap out). Measured on every Studio face with a line gap (Arimo,
/// Ubuntu, Permanent Marker, AccanthisADFStd, Guru) and on Poppins, a cloud family:
/// data/studio/text-bounds-linegap-1.5x.json and -1x.json, where a face sized without the gap keeps 8 to
/// 111 of its 255 widths at DPI 1.5.
#[inline]
pub fn height_units(font: &Font) -> f64 {
    font.ascender - font.descender + font.line_gap
}

/// `TextLayout.Ppem`: FreeType's ppem for a line height of S + 1 px.
#[inline]
pub fn ppem(font: &Font, size: f64) -> f64 {
    (size + 1.0) * font.units_per_em / height_units(font)
}

/// `TextLayout.PixelAdvance`.
pub fn pixel_advance(units: f64, scale: f64) -> f64 {
    let fixed = (units * scale * 64.0 + 0.5).floor() / 64.0;
    (fixed + 0.5).floor()
}

/// `TextLayout.Scales`: the FreeType 16.16 x scale for a line height of S + 1 px and the HarfBuzz font
/// scale (26.6 units per em) derived from it. The scale is FreeType's for a real-dimension size request:
/// the face's ascender - descender at `request` 26.6 px. Without a line gap that is the whole line,
/// (S + 1) * 64. With one it is the line's share without the gap, cut to a whole 26.6 unit, so the scale
/// is a hair under (S + 1) / (ascender - descender + lineGap): Studio 0.746's widths fit only the cut
/// request (text-bounds-1.5x.json 3570/3570 where the uncut scale left 13 Arimo and LegacyArial strings
/// 1 px wide; the line gap datasets 3059/3060 at 1.5x and 3047/3060 at 1x, uncut 2980 and 2975).
#[inline]
pub fn scales(font: &Font, size: f64) -> (f64, f64) {
    let real = font.ascender - font.descender;
    let line = (size + 1.0) * 64.0;
    let request = if font.line_gap == 0.0 { line } else { (line * real / height_units(font)).floor() };
    let x_scale = idiv(request * 65536.0 + idiv(real, 2.0), real);
    let hb_scale = idiv(x_scale * font.units_per_em + 32768.0, 65536.0);
    (x_scale, hb_scale)
}

/// A glyph's unhinted advance in 26.6 as HarfBuzz reads it from FreeType: FT_Get_Advance's 16.16 value
/// (the font units times the scale over 64, rounded) rounded again to 26.6. The two roundings land one
/// 1/64 px above FT_MulFix for a few advances.
#[inline]
pub fn ft_advance(units: f64, x_scale: f64) -> f64 {
    idiv(idiv(units * x_scale + 32.0, 64.0) + 512.0, 1024.0)
}

/// `TextLayout.GlyphAdvance`: a glyph's advance in px, exact in 26.6: the nominal advance scaled with
/// FT_MulFix plus the GPOS adjustment scaled with the HarfBuzz scale and floored. `round_pen` turns a
/// text's advances into whole-pixel pen steps.
#[inline]
pub fn glyph_advance(nominal: f64, adjustment: f64, x_scale: f64, hb_scale: f64, units_per_em: f64) -> f64 {
    (ft_advance(nominal, x_scale) + idiv(adjustment * hb_scale, units_per_em)) / 64.0
}

/// The pen moves by the exact 26.6 advances and is rounded half up to whole pixels, rather than each
/// advance being rounded: every glyph's advance becomes round(pen after it) - round(pen before it). One
/// pen runs through the whole text, across rich text runs, line breaks and newlines, so a line is
/// round(pen at its end) - round(pen at its start) px wide. Measured (Studio 0.746, 1.5x): the
/// text-bounds, sweep and wrap datasets (data/studio/), 528/528 digit strings in four faces at TextSize
/// 8-40 ("11111" in Montserrat Bold at 18 px is 31, where rounding each 6.11 px advance gives 30),
/// "1<font>1</font>111" = "11111", and wrapped text after a newline (wrap-1.5x.json 538/540; restarting
/// the pen per paragraph gives 531, per line 489). Earlier Studio versions rounded each advance.
///
/// Without `subpixel` (FFlagLegacyTextSubpixelRendering off, production since 2026-11-12) each advance is
/// rounded half up on its own again, and a glyph's pen is the sum of the whole-pixel advances before it:
/// there is no exact pen. Measured (Studio 0.747, 1.5x): 1,280 glyphs of fixtures/text-probe-subpixel.luau
/// ("n" x 20 at 7.76 px advances 8 px every time), and TextBounds of tools/studio/measure-text.luau
/// ("iiiii" in SourceSansPro at 8 is 15 px, five advances of 3, where the pen gives 13).
pub fn round_pen(paragraphs: &mut [Vec<Glyph>], subpixel: bool) {
    let mut pen = 0.0;
    let mut rounded = 0.0;
    if !subpixel {
        for glyph in paragraphs.iter_mut().flatten() {
            glyph.pen = pen;
            // (a tab is four whole-pixel spaces: FredokaOne at 24 x 1.5 is 4 x 8 px, not round(4 x 7.8); shape_paragraph)
            glyph.advance = if glyph.code == 9 { 4.0 * idiv(glyph.advance / 4.0 * 64.0 + 32.0, 64.0) } else { idiv(glyph.advance * 64.0 + 32.0, 64.0) };
            pen += glyph.advance;
            glyph.end = pen;
        }
        return;
    }
    for glyph in paragraphs.iter_mut().flatten() {
        glyph.pen = pen / 64.0;
        pen += glyph.advance * 64.0;
        glyph.end = pen / 64.0;
        let next = idiv(pen + 32.0, 64.0);
        glyph.advance = next - rounded;
        rounded = next;
    }
}

/// Code points that continue an emoji sequence: variation selectors, ZWJ, skin tone modifiers, the
/// keycap and tag characters. They take the face of the code point before them when it has them.
#[inline]
fn continues_emoji(code: u32) -> bool {
    matches!(code, 0xFE00..=0xFE0F | 0x200D | 0x1F3FB..=0x1F3FF | 0x20E3 | 0xE0020..=0xE007F)
}

/// Default ignorables HarfBuzz hides when no ligature took them (hb_ot_hide_default_ignorables): zero
/// width spaces and joiners, word joiners, variation selectors, the BOM and tags.
#[inline]
fn hidden(code: u32) -> bool {
    matches!(code, 0x200B..=0x200F | 0x2060..=0x2064 | 0xFE00..=0xFE0F | 0xFEFF | 0xE0000..=0xE0FFF)
}

/// `TextLayout.ShapeParagraph`: shapes one paragraph (no newlines) into glyphs with pixel advances,
/// taking missing glyphs from the fallback faces (cloud fallbacks last). Appends to `out`.
pub fn shape_paragraph(fonts: &mut FontRegistry, codepoints: &[Codepoint], face: FaceId, size: f64, extra: Option<&[&str]>, out: &mut Vec<Glyph>) {
    if codepoints.is_empty() {
        return;
    }
    fonts.fallbacks();
    let primary = fonts.face(face).font.clone();
    // The face of each code point, then runs of consecutive code points with the same face: (face, start, end).
    let mut faces: Vec<FaceId> = Vec::with_capacity(codepoints.len());
    for (index, &(code, _)) in codepoints.iter().enumerate() {
        let mut chosen = face;
        // An emoji sequence stays in one face, so it shapes as one run and its ligature applies (a ZWJ
        // family is one Twemoji glyph in Studio, fixtures/text-probe-emoji.luau Zwj / ZwjCouple); a code point the
        // label's face has stays in it after a ZWJ ("A\u{200D}B" draws its B in the label's face)
        let previous = index.checked_sub(1).map(|before| (codepoints[before].0, faces[before]));
        let joined = previous.filter(|&(before, before_face)| {
            (continues_emoji(code) || (before == 0x200D && !primary.has_glyph(code))) && fonts.face(before_face).font.has_glyph(code)
        });
        if let Some((_, before_face)) = joined {
            chosen = before_face;
        } else if !primary.has_glyph(code) && !is_space(code) {
            let mut found = None;
            for &fallback in fonts.loaded_fallbacks() {
                if fonts.face(fallback).font.has_glyph(code) {
                    found = Some(fallback);
                    break;
                }
            }
            if found.is_none() {
                let cloud: Vec<FaceId> = fonts.cloud_fallbacks().to_vec();
                for fallback in cloud {
                    if fonts.face(fallback).font.has_glyph(code) {
                        found = Some(fallback);
                        break;
                    }
                }
            }
            if let Some(found) = found {
                chosen = found;
            }
        }
        faces.push(chosen);
    }
    // A joiner (ZWJ, ZWNJ) is one grapheme cluster with the character before it, and a cluster takes a face that has
    // all of it: where the character's face has no joiner, both come from the first fallback that has them. Measured
    // (sim client 0.747, 1.5x, fixtures/text-probe-zwj.luau, six faces at TextSize 14 / 20 / 32): "A\u{200D}" is 9 / 12
    // / 19 logical px in every face, Arimo's "A", where SourceSans' own A gives 7 / 9 / 14; "A\u{200C}B" measures as
    // "A\u{200D}B"; a word joiner (a cluster of its own) stays hidden.
    for index in 1..codepoints.len() {
        let (code, before) = (codepoints[index].0, codepoints[index - 1].0);
        if !matches!(code, 0x200C | 0x200D) || is_space(before) || matches!(before, 0x200C | 0x200D) {
            continue;
        }
        if fonts.face(faces[index - 1]).font.has_glyph(code) {
            continue;
        }
        let mut candidates: Vec<FaceId> = fonts.loaded_fallbacks().to_vec();
        candidates.extend(fonts.cloud_fallbacks().iter().copied());
        if let Some(found) = candidates.into_iter().find(|&id| fonts.face(id).font.has_glyph(code) && fonts.face(id).font.has_glyph(before)) {
            faces[index - 1] = found;
            faces[index] = found;
        }
    }
    let mut runs: Vec<(FaceId, usize, usize)> = Vec::new();
    for (index, &chosen) in faces.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.0 == chosen => run.2 = index + 1,
            _ => runs.push((chosen, index, index + 1)),
        }
    }

    for (run_face, start, end) in runs {
        let font = fonts.face(run_face).font.clone();
        let (x_scale, hb_scale) = scales(&font, size);
        let units_per_em = font.units_per_em;
        let run_codepoints = &codepoints[start..end];
        let shaped = font.shape(run_codepoints, if run_face == face { extra } else { None });
        out.reserve(shaped.len());
        for info in shaped {
            let nominal = font.advance(info.glyph) as f64;
            let code = match run_codepoints.binary_search_by_key(&info.cluster, |entry| entry.1) {
                Ok(position) => run_codepoints[position].0,
                Err(_) => run_codepoints.iter().rev().find(|entry| entry.1 == info.cluster).map(|entry| entry.0).unwrap_or(0),
            };
            if code == 9 {
                // A tab: four spaces of its run's face and size, drawn as nothing and wrapped as a space. Measured (a
                // 0.747 client, fixtures/text-probe-tabs.luau): "Hello\t" is "Hello" + 16 logical px in SourceSansPro at 24
                // (a space 4), 21.33 in FredokaOne (5.33), 24 in Arimo, 45.33 in RobotoMono; in every place, alignment,
                // TextBox, rich run (<font size>) and TextScaled label, wherever the tab is in its line. rur took the
                // font's own glyph for U+0009 (SourceSansPro 13, FredokaOne 10).
                let space = font.cmap.get(&32).unwrap_or(info.glyph);
                out.push(Glyph {
                    glyph: space,
                    face: run_face,
                    x: 0.0,
                    x_offset: 0.0,
                    advance: 4.0 * glyph_advance(font.advance(space) as f64, 0.0, x_scale, hb_scale, units_per_em),
                    cluster: info.cluster,
                    code,
                    size,
                    run: 0,
                    pen: 0.0,
                    end: 0.0,
                    offset: 0.0,
                });
                continue;
            }
            if hidden(code) {
                // HarfBuzz's hidden default ignorable: the space glyph, no advance (Studio: "A\u{FE0F}B" and
                // "A\u{200B}B" measure as "AB", "🏜\u{FE0F}" as "🏜"; Twemoji gives U+FE0F a full em)
                out.push(Glyph {
                    glyph: font.cmap.get(&32).unwrap_or(info.glyph),
                    face: run_face,
                    x: 0.0,
                    x_offset: 0.0,
                    advance: 0.0,
                    cluster: info.cluster,
                    code,
                    size,
                    run: 0,
                    pen: 0.0,
                    end: 0.0,
                    offset: 0.0,
                });
                continue;
            }
            // A `kern` table pair (HarfBuzz's fallback kerning): the pair's value is scaled to 26.6 and
            // floored, then split: its floored half on the first glyph's advance, the rest on the second
            // glyph's advance and offset. Studio 0.747's quarter-pixel pens in Permanent Marker
            // (fixtures/text-fonts.luau: pairs of -10 and -20 units at 1229/1024 are -13 and -25, where
            // scaling each half gave -14 and -26).
            let scaled = |units: i64| idiv(units as f64 * hb_scale, units_per_em);
            let kern_first = idiv(scaled(info.kern[0]), 2.0);
            let kern_second = scaled(info.kern[1]) - idiv(scaled(info.kern[1]), 2.0);
            out.push(Glyph {
                glyph: info.glyph,
                face: run_face,
                x: 0.0,
                x_offset: idiv(idiv(info.x_offset as f64 * hb_scale, units_per_em) + kern_second + 32.0, 64.0),
                advance: glyph_advance(nominal, info.advance as f64 - nominal, x_scale, hb_scale, units_per_em) + (kern_first + kern_second) / 64.0,
                cluster: info.cluster,
                code,
                size,
                run: 0,
                pen: 0.0,
                end: 0.0,
                offset: (idiv(info.x_offset as f64 * hb_scale, units_per_em) + kern_second) / 64.0,
            });
        }
    }
}

/// `MakeLine` over glyphs[start..end] (0-based), with 1-based first / last like the Luau. `carried`: the line starts with
/// the whitespace a TextBox's previous line had no room for, drawn at the line's start but not counted in its width
/// (`wrap_paragraph`).
fn make_line(glyphs: &[Glyph], start: usize, end: usize, trim_trailing: bool, carried: bool) -> Line {
    let mut last_counted = end;
    if trim_trailing {
        while last_counted > start && is_space(glyphs[last_counted - 1].code) {
            last_counted -= 1;
        }
    }
    let mut pen = 0.0;
    let mut width = 0.0;
    let mut out = Vec::with_capacity(end - start);
    for (index, glyph) in glyphs.iter().enumerate().take(end).skip(start) {
        let mut copy = *glyph;
        copy.x = pen;
        out.push(copy);
        if index < last_counted {
            pen += glyph.advance;
            if !(carried && index == start) {
                width += glyph.advance;
            }
        }
    }
    Line::new(out, width, start + 1, end)
}

/// Measured: a break opportunity is taken only when more of the following word fits on a fresh line
/// than after the opportunity on the current line; otherwise the word is broken where it overflows.
fn prefer_word_break(glyphs: &[Glyph], line_start: usize, break_at: usize, max_width: f64) -> bool {
    let mut current = 0.0;
    for glyph in &glyphs[line_start..=break_at] {
        current += glyph.advance;
    }
    let mut fresh = 0.0;
    let mut fit_current = 0;
    let mut fit_fresh = 0;
    let mut index = break_at + 1;
    while index < glyphs.len() && !is_space(glyphs[index].code) {
        let advance = glyphs[index].advance;
        current += advance;
        fresh += advance;
        if fresh > max_width + 1e-6 {
            break;
        }
        fit_fresh += 1;
        if current <= max_width + 1e-6 {
            fit_current += 1;
        }
        index += 1;
    }
    fit_fresh > fit_current
}

/// Greedy word wrap of one shaped paragraph into lines no wider than `max_width` (physical px).
/// Whitespace never breaks a line by itself; lines ended at a break opportunity drop their trailing
/// whitespace, lines broken inside a word keep it (measured: "a " in a box narrower than "b").
/// Pushes (line, has source) pairs.
///
/// `box_wrap` (a plain TextBox), measured in a 0.747 client (fixtures/text-probe-boxwrap.luau): whitespace stays on the
/// line only while it fits; the first that does not ends the line (at a paragraph's end too) and starts the next
/// one. There it is drawn first but not counted: the line's width (alignment, TextBounds) and what else fits on it
/// leave it out, and it is no break opportunity. The whitespace after it counts and wraps again when it does not fit
/// ("abc", 50 spaces and "def" in a 100 px box are four lines). TextLabels, TextButtons and rich TextBoxes hang all of
/// it on the line.
///
/// `carry_end` (a wrapped rich paragraph a newline follows), measured in a 0.747 client
/// (fixtures/text-probe-trailspace.luau): the whitespace it ends with stays on its last line while it fits; the rest
/// is a line of its own below, carried as above ("A \nfive" with "A" as wide as the box is three lines). Plain text
/// hangs it, and so does rich text at its end.
fn wrap_paragraph(glyphs: &[Glyph], max_width: Option<f64>, box_wrap: bool, carry_end: bool, out: &mut Vec<(Line, bool)>) {
    let count = glyphs.len();
    if count == 0 {
        out.push((Line::new(Vec::new(), 0.0, 1, 0), false));
        return;
    }
    let Some(max_width) = max_width else {
        out.push((make_line(glyphs, 0, count, false, false), true));
        return;
    };

    // Measured: when the first glyph of a paragraph is wider than the box, the paragraph starts with
    // an empty line ("x" in a narrow box is two lines tall; "x\nx" four).
    if !is_space(glyphs[0].code) && glyphs[0].advance > max_width + 1e-6 {
        let mut line = Line::new(Vec::new(), 0.0, 1, 0);
        line.split = true;
        out.push((line, false));
    }

    let mut line_start = 0;
    // Whether the line starts with whitespace carried from the line before (box_wrap)
    let mut carried = false;
    while line_start < count {
        let mut width = 0.0;
        let mut last_break: Option<usize> = None;
        // 0-based index of the last glyph that fit, None = line_start - 1.
        let mut last_fit: Option<usize> = None;
        let mut index = line_start;
        if carried {
            last_fit = Some(index);
            index += 1;
        }
        // The line's first counted glyph, which goes on it whatever its width
        let counted_start = index;
        while index < count {
            let glyph = &glyphs[index];
            let code = glyph.code;
            if is_space(code) {
                if box_wrap && width + glyph.advance > max_width + 1e-6 && index > counted_start {
                    break;
                }
                last_break = Some(index);
                width += glyph.advance;
                last_fit = Some(index);
                index += 1;
                continue;
            }
            if width + glyph.advance > max_width + 1e-6 && index > counted_start {
                break;
            }
            width += glyph.advance;
            last_fit = Some(index);
            if is_cjk(code) {
                last_break = Some(index);
            }
            index += 1;
        }

        if index >= count {
            let mut end = count;
            if carry_end {
                // the first of the trailing whitespace that ends past the box
                let mut first = count;
                let mut trailing = 0.0;
                while first > counted_start && is_space(glyphs[first - 1].code) {
                    first -= 1;
                    trailing += glyphs[first].advance;
                }
                let mut right = width - trailing;
                for (at, glyph) in glyphs.iter().enumerate().take(count).skip(first) {
                    right += glyph.advance;
                    if right > max_width + 1e-6 && at > counted_start {
                        end = at;
                        break;
                    }
                }
            }
            out.push((make_line(glyphs, line_start, end, false, carried), true));
            if end < count {
                out.push((make_line(glyphs, end, count, false, true), true));
            }
            break;
        }

        if box_wrap && is_space(glyphs[index].code) {
            out.push((make_line(glyphs, line_start, index, true, carried), true));
            line_start = index;
            carried = true;
            continue;
        }

        match last_break {
            Some(break_at) if break_at >= counted_start && prefer_word_break(glyphs, counted_start, break_at, max_width) => {
                out.push((make_line(glyphs, line_start, break_at + 1, true, carried), true));
                line_start = break_at + 1;
            }
            _ => {
                let break_at = last_fit.map_or(line_start, |fit| fit.max(line_start));
                let mut line = make_line(glyphs, line_start, break_at + 1, false, carried);
                line.split = true;
                out.push((line, true));
                line_start = break_at + 1;
            }
        }
        carried = false;
    }
}

/// Width of the last run of whitespace in a line (0 when the line has none).
fn last_space_run(line: &Line) -> f64 {
    let glyphs = &line.glyphs;
    let mut index = glyphs.len();
    while index >= 1 && !is_space(glyphs[index - 1].code) {
        index -= 1;
    }
    let mut run = 0.0;
    while index >= 1 && is_space(glyphs[index - 1].code) {
        run += glyphs[index - 1].advance;
        index -= 1;
    }
    run
}

/// Width of the whitespace a line ends with (0 when it ends in a glyph).
fn trailing_space(line: &Line) -> f64 {
    line.glyphs.iter().rev().take_while(|glyph| is_space(glyph.code)).map(|glyph| glyph.advance).sum()
}

/// Measured: an unwrapped line wider than its box reports its width without the last whitespace run
/// when that makes it fit (the glyphs are still drawn with the spaces); otherwise its full width.
fn bounds_width(line: &Line, box_width: Option<f64>) -> f64 {
    let Some(box_width) = box_width else {
        return line.width;
    };
    if line.width <= box_width + 1e-6 {
        return line.width;
    }
    let trimmed = line.width - last_space_run(line);
    if trimmed <= box_width + 1e-6 { trimmed } else { line.width }
}

// TextTruncate

fn concat(prefix: &[Glyph], suffix: Option<&[Glyph]>, trim: bool) -> Line {
    let suffix = suffix.unwrap_or(&[]);
    let total = prefix.len() + suffix.len();
    let mut last_counted = total;
    if trim {
        while last_counted > 0 {
            let glyph = if last_counted > prefix.len() {
                &suffix[last_counted - 1 - prefix.len()]
            } else {
                &prefix[last_counted - 1]
            };
            if is_space(glyph.code) {
                last_counted -= 1;
            } else {
                break;
            }
        }
    }
    let mut pen = 0.0;
    let mut width = 0.0;
    let mut out = Vec::with_capacity(total);
    for (index, glyph) in prefix.iter().chain(suffix.iter()).enumerate() {
        let mut copy = *glyph;
        copy.x = pen;
        out.push(copy);
        if index < last_counted {
            pen += glyph.advance;
            width += glyph.advance;
        }
    }
    Line::new(out, width, 1, total)
}

fn concat_parts(first: &[Glyph], second: &[Glyph], suffix: &[Glyph]) -> Line {
    let total = first.len() + second.len() + suffix.len();
    let mut pen = 0.0;
    let mut out = Vec::with_capacity(total);
    for glyph in first.iter().chain(second.iter()).chain(suffix.iter()) {
        let mut copy = *glyph;
        copy.x = pen;
        out.push(copy);
        pen += glyph.advance;
    }
    Line::new(out, pen, 1, total)
}

fn trimmed_count(glyphs: &[Glyph]) -> usize {
    let mut count = glyphs.len();
    while count >= 1 && is_space(glyphs[count - 1].code) {
        count -= 1;
    }
    count
}

/// Longest character prefix of glyphs[..limit] that fits `box_width` beside the ellipsis
/// (`ellipsis_width(count)`: the one after `count` glyphs). Measured (AtEnd): a prefix only survives when
/// adding its next character would make it wider than the ellipsis ("aaaa" in a narrow box shows "..."
/// then "aa...", never "a...").
fn character_prefix(glyphs: &[Glyph], limit: usize, box_width: f64, ellipsis_width: &mut dyn FnMut(usize) -> f64) -> usize {
    let limit = limit.min(glyphs.len());
    let mut widths = Vec::with_capacity(limit);
    let mut width = 0.0;
    for glyph in &glyphs[..limit] {
        width += glyph.advance;
        widths.push(width);
    }
    for count in (1..=limit).rev() {
        let ellipsis = ellipsis_width(count);
        let next = if count < limit { widths[count] } else { f64::INFINITY };
        if widths[count - 1] <= box_width - ellipsis + 1e-6 && next > ellipsis + 1e-6 {
            return count;
        }
    }
    0
}

/// SplitWord fill: keeps glyphs[..forced], then more characters while they fit beside the ellipsis
/// (whitespace directly after kept glyphs always hangs on), and appends the ellipsis only if the kept
/// glyphs plus the ellipsis fit the box.
fn split_word_fill(glyphs: &[Glyph], forced: usize, box_width: f64, ellipsis: &[Glyph], ellipsis_width: f64) -> Line {
    let available = box_width - ellipsis_width + 1e-6;
    let mut width = 0.0;
    let mut count = forced;
    for glyph in &glyphs[..forced] {
        width += glyph.advance;
    }
    if width <= available {
        for (index, glyph) in glyphs.iter().enumerate().skip(forced) {
            if is_space(glyph.code) {
                if count < index {
                    break;
                }
                width += glyph.advance;
                count = index + 1;
            } else if width + glyph.advance <= available {
                width += glyph.advance;
                count = index + 1;
            } else {
                break;
            }
        }
    }
    if width + ellipsis_width <= box_width + 1e-6 {
        concat(&glyphs[..count], Some(ellipsis), false)
    } else {
        concat(&glyphs[..count], None, false)
    }
}

/// Measured (layout-probe-autoedge): TextBounds of an unwrapped rich line wider than its box span its
/// longest character prefix that fits, with either TextTruncate mode, and no ellipsis counts in them:
/// "Max Players" (119 px) reads 109 ("Max Player") in 117 px and 46 ("Max ", its space counted) in
/// 58.5 px. What is drawn is another line (`truncate_rich_drawn`).
fn truncate_rich(line: &Line, box_width: f64) -> Line {
    let mut count = 0;
    let mut width = 0.0;
    for (index, glyph) in line.glyphs.iter().enumerate() {
        if width + glyph.advance > box_width + 1e-6 {
            break;
        }
        width += glyph.advance;
        count = index + 1;
    }
    concat(&line.glyphs[..count], None, false)
}

/// Measured (TX8b: fixtures/text-probe-richtrunc-band.luau and -edge.luau in 0.747 clients at 1.5x and 3x, 262 of 264
/// cells; SplitWord: -scaled.luau's "End " under a UIScale of 1.3 at 1.5x): when a cut keeps only a rich line's first
/// grapheme, the client checks the ellipsis after it in logical px: the grapheme's and the ellipsis' widths each divided
/// by the DPI scale in float32, added, and turned back into device px against the box counted to its next whole pixel.
/// Where that fails it draws the grapheme alone. Exact at 1x and 2x; at 1.5x "E" (18 px) and its ellipsis (32 px) add
/// up to 50.000004 and miss a 50 px box, while "A" (19 px) and the same ellipsis fill 51 px. Longer cuts keep the
/// whole-pixel check.
fn first_grapheme_fits(width: f64, ellipsis: f64, box_width: f64, pixel_scale: f64) -> bool {
    let scale = pixel_scale as f32;
    let logical = width as f32 / scale + ellipsis as f32 / scale;
    logical * scale <= box_width as f32
}

/// Ellipsis lookup after a rich glyph (width during scanning, glyphs once the cut point is known).
trait RichEllipsisLookup {
    fn width(&mut self, glyph: Option<&Glyph>) -> f64;
    fn glyphs(&mut self, glyph: Option<&Glyph>) -> &[Glyph];
}

struct RichEllipses<'a> {
    engine: &'a mut TextEngine,
    face: Option<FaceId>,
    size: f64,
    size_bits: u64,
    fallback: &'a Ellipsis,
    styles: Vec<RichEllipsis>,
}

impl<'a> RichEllipses<'a> {
    fn new(engine: &'a mut TextEngine, face: Option<FaceId>, size: f64, fallback: &'a Ellipsis) -> Self {
        Self { engine, face, size, size_bits: size.to_bits(), fallback, styles: Vec::new() }
    }

    fn get(&mut self, glyph: Option<&Glyph>) -> &(Vec<Glyph>, f64) {
        let (Some(face), Some(glyph)) = (self.face, glyph) else {
            return self.fallback;
        };
        let glyph_size = if glyph.size != 0.0 { glyph.size } else { self.size };
        let bits = glyph_size.to_bits();
        if glyph.face == face && bits == self.size_bits {
            return self.fallback;
        }
        if let Some(pos) = self.styles.iter().position(|style| style.0 == glyph.face && style.1 == bits) {
            return &self.styles[pos].2;
        }
        let entry = self.engine.rich_ellipsis_for(face, glyph.face, glyph_size);
        self.styles.push((glyph.face, bits, entry));
        &self.styles.last().unwrap().2
    }
}

impl RichEllipsisLookup for RichEllipses<'_> {
    #[inline]
    fn width(&mut self, glyph: Option<&Glyph>) -> f64 {
        self.get(glyph).1
    }

    #[inline]
    fn glyphs(&mut self, glyph: Option<&Glyph>) -> &[Glyph] {
        &self.get(glyph).0
    }
}

/// The line Studio draws for an unwrapped rich line wider than its box (fixtures/text-probe-richtrunc.luau,
/// Studio 0.747 at 1.5x: 28 box widths by two modes, three alignments and one or two runs, 12 box widths
/// between whole and half pixels, five styled texts). The box counts up to its next whole pixel ("Rel…",
/// 50 px, is drawn from 49.2 px on where plain text needs 50). AtEnd then cuts like plain text. SplitWord
/// keeps the longest character prefix that fits beside the ellipsis, whitespace like any character, and
/// draws nothing when not even the ellipsis fits. The ellipsis is the label face's, at the size and in the
/// run of the last kept glyph (of the line's first glyph when none is kept), but as wide as the ellipsis
/// of that glyph's own face: after a bold run "goin…" would fit 227 px by the label's ellipsis (21 px) and
/// Studio draws "goi…". `ellipses` resolves the ellipsis after each glyph on demand. A bold or italic run's
/// ellipsis is the label face's glyph emboldened or slanted, and with no glyph kept it has the label's
/// colour (export.rs `export_runs`).
fn truncate_rich_drawn(line: &Line, box_width: f64, mode: Truncate, pixel_scale: f64, ellipses: &mut impl RichEllipsisLookup) -> Line {
    let glyphs = &line.glyphs;
    let box_width = (box_width - 1e-6).ceil();
    if box_width - ellipses.width(glyphs.first()) < -1e-6 {
        return concat(&[], None, false);
    }
    let keep = if mode == Truncate::SplitWord {
        let mut width = 0.0;
        let mut keep = 0;
        for (index, glyph) in glyphs.iter().enumerate() {
            width += glyph.advance;
            if width + ellipses.width(Some(glyph)) > box_width + 1e-6 {
                break;
            }
            keep = index + 1;
        }
        keep
    } else {
        at_end_keep(glyphs, box_width, &mut |count| ellipses.width(glyphs.get(count.max(1) - 1)))
    };
    if keep > 0 && glyphs[..keep].iter().all(|glyph| glyph.cluster == glyphs[0].cluster) {
        let width = glyphs[..keep].iter().map(|glyph| glyph.advance).sum();
        if !first_grapheme_fits(width, ellipses.width(glyphs.get(keep - 1)), box_width, pixel_scale) {
            return concat(&glyphs[..keep], None, false);
        }
    }
    let last = glyphs.get(keep.max(1) - 1);
    let (size, run) = match last {
        Some(glyph) => (glyph.size, glyph.run),
        None => (0.0, 0),
    };
    let tail: Vec<Glyph> = ellipses.glyphs(last).iter().map(|glyph| Glyph { run, size, ..*glyph }).collect();
    concat(&glyphs[..keep], Some(&tail), mode != Truncate::SplitWord)
}

/// An ellipsis' glyphs and width (`TextEngine::ellipsis`).
type Ellipsis = Arc<(Vec<Glyph>, f64)>;

/// One ellipsis per face and size among rich glyphs (`RichEllipses`).
type RichEllipsis = (FaceId, u64, Ellipsis);

/// Measured (unwrapped, line wider than the box): AtEnd keeps the longest prefix of whole words
/// (characters of the first word when none fits) beside the ellipsis and always appends it;
/// SplitWord keeps the longest character prefix that fits beside the ellipsis plus the whitespace
/// that follows it, and appends the ellipsis only if that still fits. TextBounds is the displayed
/// width.
fn truncate_unwrapped(line: &Line, box_width: f64, ellipsis: &[Glyph], ellipsis_width: f64, mode: Truncate) -> Line {
    let glyphs = &line.glyphs;
    if mode == Truncate::SplitWord {
        return split_word_fill(glyphs, 0, box_width, ellipsis, ellipsis_width);
    }
    if box_width - ellipsis_width < -1e-6 {
        return concat(&[], None, false);
    }
    let keep = at_end_keep(glyphs, box_width, &mut |_| ellipsis_width);
    concat(&glyphs[..keep], Some(ellipsis), true)
}

/// How many glyphs AtEnd keeps of an unwrapped line wider than `box_width`; `ellipsis_width(count)` is the
/// width of the ellipsis after `count` kept glyphs (one width for plain text).
fn at_end_keep(glyphs: &[Glyph], box_width: f64, ellipsis_width: &mut dyn FnMut(usize) -> f64) -> usize {
    // 1-based counts like the Luau.
    let mut width = 0.0;
    let mut word_end = 0;
    let mut first_word_end = 0;
    for (index0, glyph) in glyphs.iter().enumerate() {
        let index = index0 + 1;
        width += glyph.advance;
        if is_space(glyph.code) {
            continue;
        }
        let available = box_width - ellipsis_width(index);
        let next = glyphs.get(index0 + 1);
        if next.is_none_or(|next| is_space(next.code)) {
            if first_word_end == 0 {
                first_word_end = index;
            }
            if width <= available + 1e-6 {
                word_end = index;
            }
        }
        if width > available + 1e-6 && first_word_end > 0 {
            break;
        }
    }

    // Measured (layout-probe-truncate4, -truncate5: 1527/1536 values): the cut goes inside the next
    // word when the part of that word that fits is wider than everything kept before it (its space
    // included): "A somewhat longer" at 54 px is "A so…" ("so" 19 > "A " 15) but "A…" at 51 px
    // ("s" 8); "W some words" stays "W…" until "W som…" ("som" 35 > "W " 20).
    let mut keep = word_end;
    if keep > 0 {
        let cut = character_prefix(glyphs, glyphs.len(), box_width, ellipsis_width);
        if cut > keep {
            let mut boundary = cut;
            while boundary > 0 && !is_space(glyphs[boundary - 1].code) {
                boundary -= 1;
            }
            if boundary >= keep {
                let mut before = 0.0;
                let mut part = 0.0;
                for glyph in &glyphs[..boundary] {
                    before += glyph.advance;
                }
                for glyph in &glyphs[boundary..cut] {
                    part += glyph.advance;
                }
                if part > before + 1e-6 {
                    keep = cut;
                }
            }
        }
    }
    if keep == 0 {
        keep = character_prefix(glyphs, first_word_end.max(1), box_width, ellipsis_width);
    }
    keep
}

/// Measured (wrapped, lines cut by the box height; only the last visible line changes): the ellipsis
/// is appended when it fits after the line; otherwise AtEnd drops characters of a line that ends
/// inside a word until it fits, and leaves a line ending at a word boundary as it is. SplitWord
/// counts the line's trailing whitespace and never drops characters. None: the line stays as it is.
/// `plain_first`: the last visible line is the text's first; `above`: the lines of its paragraph above it. Plain text
/// only (rich text: `truncate_wrapped_rich`).
#[allow(clippy::too_many_arguments)]
fn truncate_wrapped(line: &Line, source: Option<&[Glyph]>, max_width: f64, ellipsis: &[Glyph], ellipsis_width: f64, mode: Truncate, plain_first: bool, above: &[Line]) -> Option<Line> {
    let rest = match source {
        Some(source) if line.last < source.len() => &source[line.last..],
        _ => &[],
    };
    // Measured (layout-probe-truncate, "Supercalifragilistic" wrapped): on a line broken inside a word
    // SplitWord cuts like AtEnd.
    if mode == Truncate::SplitWord && !line.split {
        // Measured: SplitWord keeps the whole last line with its trailing whitespace, continues with
        // characters of the rest of the paragraph while they fit beside the ellipsis ("of the Nor..."
        // where word wrap gave "of the"), and shows no ellipsis when not even that fits.
        if rest.is_empty() {
            return Some(split_word_fill(&line.glyphs, line.glyphs.len(), max_width, ellipsis, ellipsis_width));
        }
        let mut glyphs = Vec::with_capacity(line.glyphs.len() + rest.len());
        glyphs.extend_from_slice(&line.glyphs);
        glyphs.extend_from_slice(rest);
        return Some(split_word_fill(&glyphs, line.glyphs.len(), max_width, ellipsis, ellipsis_width));
    }

    let count = trimmed_count(&line.glyphs);
    let mut width = 0.0;
    for glyph in &line.glyphs[..count] {
        width += glyph.advance;
    }
    if width + ellipsis_width <= max_width + 1e-6 {
        // Measured (a 0.747 client, SourceSans 16, boxes 10 .. 160 px one and two lines tall: 1493/1530
        // TextBounds, was 1457; layout-probe-autotrunc's wrapped AtEnd label under a MaxSize): AtEnd cuts the
        // line with the rest of its paragraph as an unwrapped line, so it can go into the word that wrapped
        // to the next line: "A somewhat longer label text" in 61 px one line tall is "A some…" (the part
        // "some" is wider than "A "), not "A…"
        if mode == Truncate::AtEnd {
            if rest.is_empty() {
                let keep = at_end_keep(&line.glyphs, max_width, &mut |_| ellipsis_width).max(count);
                return Some(concat(&line.glyphs[..keep], Some(ellipsis), true));
            }
            let mut glyphs = Vec::with_capacity(line.glyphs.len() + rest.len());
            glyphs.extend_from_slice(&line.glyphs);
            glyphs.extend_from_slice(rest);
            let keep = at_end_keep(&glyphs, max_width, &mut |_| ellipsis_width).max(count);
            return Some(concat(&glyphs[..keep], Some(ellipsis), true));
        }
        return Some(concat(&line.glyphs[..count], Some(ellipsis), true));
    }
    // Measured (same probe, boxes 10 px wide, one line tall): when the text's first line is the last that
    // shows, is broken inside a word and not even the ellipsis fits, nothing is drawn, as on an unwrapped
    // line ("Super" shows nothing; a whole first word "A" and a lower line in such a box stay as they are)
    if plain_first && line.split && max_width < ellipsis_width - 1e-6 {
        return Some(concat(&[], None, false));
    }
    if !line.split {
        return None;
    }
    // A later line broken inside a word: one that starts the word or goes on with it
    if let Some(source) = source.filter(|source| !plain_first && line.first <= source.len() + 1) {
        if starts_word(line, source) {
            return Some(cut_word_start(line, source, above, max_width, ellipsis, ellipsis_width, mode));
        }
        return Some(cut_inside_word(line, count, max_width, ellipsis, ellipsis_width, mode));
    }
    if max_width < ellipsis_width - 1e-6 {
        return None;
    }
    let keep = character_prefix(&line.glyphs, count, max_width, &mut |_| ellipsis_width);
    Some(concat(&line.glyphs[..keep], Some(ellipsis), true))
}

/// Whether a line of `source` starts its first word (after whitespace, or at the paragraph's start) rather than going on
/// with a word from the line before.
fn starts_word(line: &Line, source: &[Glyph]) -> bool {
    let start = line.first.saturating_sub(1);
    start == 0 || source.get(start - 1).is_some_and(|glyph| is_space(glyph.code))
}

/// Lines of wrapped text (laid out, `owners` their paragraphs, `empty` whether a paragraph has no glyphs) that a box
/// `max_height` tall holds: the first, then lines while their bottoms are within the box. A box a few float32 roundings
/// short of a line still holds it. An automatic height comes back from its text's bounds through float32 local units and
/// the UIScale, and can end up to about 3 float32 ulps under the line it was measured to hold (87 px of text against an
/// 86.9999974 px box at DPI 1.3333 under UIScale 810 / 806); a 1e-6 px slack alone cut that line.
///
/// Measured (R100-TEXT-CUT EMPTY-LINE-FIT: AtEnd and SplitWord text of two and three paragraphs in boxes one and two
/// lines tall, 256 of 256 plain and 256 of 256 rich labels at 1x and 1.5x, where bottoms alone gave 194 and 242): with
/// `by_top` (truncated wrapped text) a line that is not the text's last fits when its top is within the box, if it starts
/// a paragraph and has glyphs (plain text) or is an empty paragraph (`rich` text). "Hi there\nfriend of mine" in 52 px one
/// line tall shows "friend of" below the box as its last line; rich "A somewhat\n\nlonger label" shows the empty line.
fn fitting_lines(lines: &[Line], owners: &[usize], empty: impl Fn(usize) -> bool, max_height: f64, by_top: bool, rich: bool) -> usize {
    if lines.len() <= 1 {
        return lines.len();
    }
    let slack = lmax(1e-6, max_height * 4.0 * f64::from(f32::EPSILON));
    let mut fit = 1;
    for index in 1..lines.len() {
        let empty = empty(owners[index]);
        let top_fits = by_top && index + 1 < lines.len() && if rich { empty } else { !empty && owners[index] != owners[index - 1] };
        let reach = if top_fits { lines[index].top } else { lines[index].top + lines[index].height };
        // (a NaN height holds the first line only)
        if reach <= max_height + slack {
            fit = index + 1;
        } else {
            break;
        }
    }
    fit
}

/// Measured (TM5: fixtures/text-probe-wrapcut.luau and -line.luau, SourceSans 16 in boxes 10 .. 160 px two and one lines
/// tall, read glyph by glyph in 0.747 clients at 1x, 1.5x and 3x: with `cut_inside_word` and the SplitWord first line,
/// 562 of 564, 564 of 564 and 545 of 546 labels, was 521, 486 and 463): the last visible line of plain wrapped text,
/// broken inside a word it starts (after whitespace, or a later paragraph's first word: "A\nsomewhat" in 22 px shows
/// "A" / "s…" with SplitWord), without room for the ellipsis after it. The client takes the longest prefix of the
/// paragraph that with an ellipsis after it wraps into the paragraph's visible lines when a line ended at whitespace
/// leaves the whitespace to the next line and counts it there (`candidate_lines`). It then keeps as many glyphs as that
/// prefix has characters, whitespace counted, so one more per space before the cut: "Hi there friend" two lines tall
/// shows "Hi" / "the" in 28 px, where " th…" fits, and "th…" in 25 px, where it does not. The ellipsis follows when it
/// fits the box, and AtEnd drops a lone glyph no wider with the next than the ellipsis ("…" in 19 px, not "t…").
///
/// Measured (probes/tm5-why: the long word "Thisisaverylongword…" after "A ", "Relax " and "Relax. ", "A somewhat",
/// "Hi. there", "Relax. somewhat" at 16 and 20, two lines tall, 1x and 1.5x, read glyph by glyph: 738 of 741 labels with
/// tm5-slack, was 502): where those glyphs leave no room for the ellipsis, they stand only while the line above
/// (`above`, its last) is narrower than the ellipsis. From one as wide or wider the client keeps the glyphs that fit
/// beside the ellipsis instead: "Hi. there friend" in 28 px is "Hi." / "th…" where "Hi there friend" is "Hi" / "the"
/// ("Hi." 15 px, "Hi" 12, the ellipsis 13); "Relax. Thisisaverylongword…" in 130 px at 20 is "Thisisaverylong…".
fn cut_word_start(line: &Line, source: &[Glyph], above: &[Line], max_width: f64, ellipsis: &[Glyph], ellipsis_width: f64, mode: Truncate) -> Line {
    let lines = above.len() + 1;
    // A prefix whose glyphs (whitespace aside) are wider than its lines can hold never fits: skip it unmeasured
    let widest = source.iter().fold(ellipsis_width, |widest, glyph| widest.max(glyph.advance));
    let room = lines as f64 * (max_width.max(0.0) + widest);
    let mut solid = Vec::with_capacity(source.len() + 1);
    solid.push(0.0);
    for glyph in source {
        let last = solid[solid.len() - 1];
        solid.push(if is_space(glyph.code) { last } else { last + glyph.advance });
    }
    let longest = (0..=source.len()).rev().find(|&count| solid[count] + ellipsis_width <= room && candidate_lines(&source[..count], ellipsis_width, max_width) <= lines).unwrap_or(0);
    // That many characters taken as glyphs: one more per whitespace passed
    let mut end = 0;
    let mut seen = 0;
    while end < source.len() && seen < longest {
        seen += usize::from(!is_space(source[end].code));
        end += 1;
    }
    let glyphs = &line.glyphs;
    let mut keep = end.saturating_sub(line.first - 1).min(glyphs.len());
    let mut width: f64 = glyphs[..keep].iter().map(|glyph| glyph.advance).sum();
    if width + ellipsis_width > max_width + 1e-6 && above.last().is_some_and(|above| above.width >= ellipsis_width - 1e-6) {
        (keep, width) = (0, 0.0);
        while keep < glyphs.len() && width + glyphs[keep].advance + ellipsis_width <= max_width + 1e-6 {
            width += glyphs[keep].advance;
            keep += 1;
        }
    }
    if mode == Truncate::AtEnd && keep == 1 && glyphs.len() > 1 && glyphs[0].advance + glyphs[1].advance <= ellipsis_width + 1e-6 {
        (keep, width) = (0, 0.0);
    }
    if width + ellipsis_width <= max_width + 1e-6 {
        concat(&glyphs[..keep], Some(ellipsis), true)
    } else {
        concat(&glyphs[..keep], None, false)
    }
}

/// Lines a cut's candidate takes (`cut_word_start`): `glyphs`, then an ellipsis `ellipsis_width` wide, wrapped as
/// `wrap_paragraph` wraps a TextLabel, except that a line ended at whitespace leaves the whitespace to the next line,
/// which starts with it and counts it (also when choosing between breaking there and inside the word).
fn candidate_lines(glyphs: &[Glyph], ellipsis_width: f64, max_width: f64) -> usize {
    let count = glyphs.len() + 1;
    let advance = |index: usize| glyphs.get(index).map_or(ellipsis_width, |glyph| glyph.advance);
    let space = |index: usize| glyphs.get(index).is_some_and(|glyph| is_space(glyph.code));
    // whether a line from `start` breaks at the whitespace at `at`: more of the next word fits on a fresh line (starting
    // with the whitespace) than after the break
    let breaks_at = |start: usize, at: usize| {
        let mut current: f64 = (start..at).map(advance).sum();
        let mut fresh = 0.0;
        let (mut fit_current, mut fit_fresh) = (0, 0);
        let mut next = at;
        while next < count && space(next) {
            current += advance(next);
            fresh += advance(next);
            next += 1;
        }
        while next < count && !space(next) {
            current += advance(next);
            fresh += advance(next);
            if fresh > max_width + 1e-6 {
                break;
            }
            fit_fresh += 1;
            if current <= max_width + 1e-6 {
                fit_current += 1;
            }
            next += 1;
        }
        fit_fresh > fit_current
    };
    let mut lines = usize::from(!space(0) && advance(0) > max_width + 1e-6);
    let mut start = 0;
    while start < count {
        let mut width = 0.0;
        let mut last_break = None;
        let mut last_fit = start;
        let mut index = start;
        while index < count {
            if space(index) {
                if index > start && !space(index - 1) {
                    last_break = Some(index);
                }
            } else if width + advance(index) > max_width + 1e-6 && index > start {
                break;
            }
            width += advance(index);
            last_fit = index;
            index += 1;
        }
        lines += 1;
        if index >= count {
            break;
        }
        start = match last_break {
            Some(at) if at > start && breaks_at(start, at) => at,
            _ => last_fit + 1,
        };
    }
    lines
}

/// Measured (TM5, as `cut_word_start`): a later line broken inside a word that goes on from the line before, without
/// room for the ellipsis after it. AtEnd keeps the longest character prefix that fits beside the ellipsis
/// (`character_prefix`), SplitWord any prefix that fits ("e…" of "Sup" / "erc" in 22 px, where AtEnd shows "…"). When
/// not even the first character fits beside the ellipsis it is drawn alone ("u" of "S" / "u" / "p" in 13 px), unless
/// AtEnd would drop it beside the next ("…" of "G" / "uil"); SplitWord draws it alone with the lone ellipsis'
/// TextBounds (fixtures/layout-truncate.luau SplitWord_w_16), and in a box narrower than the ellipsis either mode draws
/// it alone ("u" of "G" / "ui" in 10 px, where rur kept "ui").
fn cut_inside_word(line: &Line, count: usize, max_width: f64, ellipsis: &[Glyph], ellipsis_width: f64, mode: Truncate) -> Line {
    let glyphs = &line.glyphs[..count];
    let Some(first) = glyphs.first() else {
        return concat(&[], None, false);
    };
    if first.advance + ellipsis_width > max_width + 1e-6 {
        let survives = count < 2 || first.advance + glyphs[1].advance > ellipsis_width + 1e-6;
        if max_width < ellipsis_width - 1e-6 || (mode == Truncate::AtEnd && survives) {
            return concat(&glyphs[..1], None, false);
        }
        // the caller draws SplitWord's first character alone (layout_core)
        return concat(&[], Some(ellipsis), true);
    }
    let keep = if mode == Truncate::SplitWord {
        let mut width = first.advance;
        let mut keep = 1;
        while keep < count && width + glyphs[keep].advance + ellipsis_width <= max_width + 1e-6 {
            width += glyphs[keep].advance;
            keep += 1;
        }
        keep
    } else {
        character_prefix(glyphs, count, max_width, &mut |_| ellipsis_width)
    };
    concat(&glyphs[..keep], Some(ellipsis), true)
}

/// The last visible line of wrapped rich text cut by the box height (None: it stays as it is). Measured in a 0.747 client
/// (fixtures/text-probe-richwrap-trunc.luau and its five texts in boxes two lines tall, 560 labels at 1.5x read glyph by
/// glyph; held out: styled runs, fixtures/text-probe-richwrap-trunc-styled.luau, a UIScale of 1.3, 1x and 3x). The box
/// counts up to its next whole pixel, as for an unwrapped rich line (`truncate_rich_drawn`). AtEnd appends the ellipsis
/// to the line when both fit and otherwise draws the line as it is, a line broken inside a word too ("Guil" in 37.5 px,
/// where rur drew "G…"): 280 of 280. SplitWord cuts the line and the rest of its paragraph as one line: the longest
/// character prefix that fits beside the ellipsis, without the whitespace it ends with ("A…" in 33 px and 37.5 px, where
/// rur kept the whole line "A " and drew "A" and "A …"), and the line as it is when no character fits: 240 of 280. Open
/// (RICH-SPLITWORD-BAND): the others keep one character more with the ellipsis past the box ("A somewh…" in 100.5 px),
/// or a prefix without it ("Supercali" in 96 px). The ellipsis takes the run of the glyph before it.
fn truncate_wrapped_rich(line: &Line, rest: &[Glyph], max_width: f64, mode: Truncate, ellipses: &mut impl RichEllipsisLookup) -> Option<Line> {
    let box_width = (max_width - 1e-6).ceil();
    let line_len = line.glyphs.len();
    let keep = if mode == Truncate::SplitWord {
        let mut width = 0.0;
        let mut keep = 0;
        for glyph in line.glyphs.iter().chain(rest.iter()) {
            if width + glyph.advance + ellipses.width(Some(glyph)) > box_width + 1e-6 {
                break;
            }
            width += glyph.advance;
            keep += 1;
        }
        while keep > 0 {
            let glyph = if keep <= line_len { &line.glyphs[keep - 1] } else { &rest[keep - 1 - line_len] };
            if is_space(glyph.code) {
                keep -= 1;
            } else {
                break;
            }
        }
        if keep == 0 {
            return None;
        }
        keep
    } else {
        let count = trimmed_count(&line.glyphs);
        let width: f64 = line.glyphs[..count].iter().map(|glyph| glyph.advance).sum();
        if width + ellipses.width(count.checked_sub(1).map(|last| &line.glyphs[last])) > box_width + 1e-6 {
            return None;
        }
        count
    };
    // The ellipsis takes the size and run of the glyph before it (`truncate_rich_drawn`)
    let last = keep.checked_sub(1).map(|i| if i < line_len { &line.glyphs[i] } else { &rest[i - line_len] });
    let (size, run) = last.map_or((0.0, 0), |glyph| (glyph.size, glyph.run));
    let tail: Vec<Glyph> = ellipses.glyphs(last).iter().map(|glyph| Glyph { run, size, ..*glyph }).collect();
    if keep <= line_len {
        Some(concat(&line.glyphs[..keep], Some(&tail), false))
    } else {
        Some(concat_parts(&line.glyphs, &rest[..keep - line_len], &tail))
    }
}

/// TextBounds.X of wrapped rich text cut by the box height (measured with `truncate_wrapped_rich`: 280 of 280 AtEnd
/// labels, 239 of 280 SplitWord labels, where spanning every line gave 174 and 133): the widest visible line as it was
/// laid out, or the longest character prefix of the first hidden glyph's paragraph from that glyph on that fits the box up
/// to its next whole pixel, whitespace included ("A" over "somewhat longer" in 51 px reads "some", 30 local px at 1.5x;
/// "Hi there\nfriend" in 51 px "there", 30; "A\nsomewhat longer" in 24 px "so", 12.67; 184 of 192 labels across
/// paragraphs, every AtEnd one, where the rest of the text gave 176 and the line's own paragraph 104). `rest`: those
/// glyphs.
fn rich_cut_width(visible: &[Line], rest: &[Glyph], max_width: f64) -> f64 {
    let box_width = (max_width - 1e-6).ceil();
    let mut width: f64 = 0.0;
    for line in visible {
        let count = trimmed_count(&line.glyphs);
        width = lmax(width, line.glyphs[..count].iter().map(|glyph| glyph.advance).sum());
    }
    let mut filled = 0.0;
    for glyph in rest {
        if filled + glyph.advance > box_width + 1e-6 {
            break;
        }
        filled += glyph.advance;
    }
    lmax(width, filled)
}

// Cache keys

pub(crate) fn opt_bits(value: Option<f64>) -> u64 {
    match value {
        Some(value) => value.to_bits(),
        None => 0x7FF4_0000_0000_0001, // a NaN payload no computation produces
    }
}

impl TextEngine {
    /// Plain shaped paragraphs per (font, size, text) (`ShapedParagraphs`), so a new box only wraps
    /// again. The glyph arrays are shared: never mutated.
    fn shaped_paragraphs(&mut self, text: &[u8], family: &str, weight: f64, style: &str, face: FaceId, size: f64) -> Arc<Vec<Vec<Glyph>>> {
        let mut hasher = KeyHasher::new();
        hasher.bytes(family.as_bytes());
        hasher.u64(weight.to_bits());
        hasher.bytes(style.as_bytes());
        hasher.u64(size.to_bits());
        hasher.bytes(text);
        let hash = hasher.finish();
        if let Some(bucket) = self.shape_cache.get(&hash) {
            for entry in bucket {
                if &*entry.family == family && entry.weight == weight.to_bits() && &*entry.style == style && entry.size == size.to_bits() && &*entry.text == text {
                    cache_counts::hit(Cache::Shapes);
                    return entry.value.clone();
                }
            }
        }
        cache_counts::miss(Cache::Shapes);

        let mut points = std::mem::take(&mut self.scratch_codepoints);
        points.clear();
        codepoints_into(text, &mut points);
        let mut result: Vec<Vec<Glyph>> = if !text.contains(&b'\n') && !text.contains(&b'\r') {
            let mut shaped = Vec::new();
            shape_paragraph(&mut self.fonts, &points, face, size, None, &mut shaped);
            vec![shaped]
        } else {
            let mut result: Vec<Vec<Glyph>> = Vec::new();
            let mut paragraph: Vec<Codepoint> = Vec::new();
            for &entry in &points {
                if entry.0 == 10 {
                    let mut shaped = Vec::new();
                    shape_paragraph(&mut self.fonts, &paragraph, face, size, None, &mut shaped);
                    result.push(shaped);
                    paragraph.clear();
                } else if entry.0 != 13 {
                    paragraph.push(entry);
                }
            }
            let mut shaped = Vec::new();
            shape_paragraph(&mut self.fonts, &paragraph, face, size, None, &mut shaped);
            result.push(shaped);
            result
        };
        round_pen(&mut result, self.subpixel);
        self.scratch_codepoints = points;

        let value = Arc::new(result);
        self.shape_count += 1;
        if self.shape_count > 5000 {
            cache_counts::evicted(Cache::Shapes, self.shape_cache.values().map(Vec::len).sum());
            self.shape_cache.clear();
            self.shape_count = 0;
        }
        self.shape_cache.entry(hash).or_default().push(super::ShapeEntry {
            family: family.into(),
            weight: weight.to_bits(),
            style: style.into(),
            size: size.to_bits(),
            text: text.into(),
            value: value.clone(),
        });
        value
    }

    /// `TextLayout.Ellipsis`: the truncation glyphs ("…", else "...") and their width. They start a pen of
    /// their own after the kept text's whole-pixel width: Studio 0.746 reports round(kept pen) +
    /// round(ellipsis advance) (159/159 samples across three faces and TextSize 8-60; earlier versions
    /// used FreeType's hinted advance).
    pub fn ellipsis(&mut self, face: FaceId, size: f64) -> Arc<(Vec<Glyph>, f64)> {
        let key = (face, size.to_bits());
        if let Some(found) = self.ellipsis_cache.get(&key) {
            return found.clone();
        }
        let font = self.fonts.face(face).font.clone();
        let text: &[u8] = if font.has_glyph(0x2026) { "\u{2026}".as_bytes() } else { b"..." };
        let points = super::utf8::codepoints(text);
        let mut glyphs = Vec::new();
        shape_paragraph(&mut self.fonts, &points, face, size, None, &mut glyphs);
        if self.subpixel {
            round_pen(std::slice::from_mut(&mut glyphs), true);
        } else {
            // Whole-pixel text: the ellipsis advances by FreeType's hinted advance, not its rounded one
            // (SourceSansPro at 30 px: 24 px where the advance rounds to 23; "a…" needs 36 px + 1)
            let (x_scale, _) = scales(&font, size);
            let mut pen = 0.0;
            for glyph in glyphs.iter_mut() {
                // (text a UIScale floors to 0 px, `scaled_text_size`, has no hinted size: its approximation, quietly)
                let hinted = if size > 0.0 { self.fonts.hinted_advance(glyph.face, size, glyph.glyph) } else { None };
                glyph.advance = match hinted {
                    Some(hinted) => hinted,
                    None => (idiv((font.advance(glyph.glyph) as f64).abs() * x_scale + 32768.0, 65536.0) / 64.0).ceil(),
                };
                glyph.pen = pen;
                pen += glyph.advance;
                glyph.end = pen;
            }
        }
        let width: f64 = glyphs.iter().map(|glyph| glyph.advance).sum();
        // The ellipsis is a pen of its own: its exact pens sit below zero, under every pen of the text it
        // follows, so the export starts a new stretch at it (export.rs text_lines)
        for glyph in &mut glyphs {
            glyph.pen -= width + 1.0;
            glyph.end -= width + 1.0;
        }
        let value = Arc::new((glyphs, width));
        self.ellipsis_cache.insert(key, value.clone());
        value
    }

    /// One rich ellipsis for a glyph's face and size: the label face's glyphs, as wide as the ellipsis of the glyph's own
    /// face (`truncate_rich_drawn`).
    fn rich_ellipsis_for(&mut self, face: FaceId, glyph_face: FaceId, glyph_size: f64) -> Ellipsis {
        let drawn = self.ellipsis(face, glyph_size);
        if glyph_face == face {
            return drawn;
        }
        let own = self.ellipsis(glyph_face, glyph_size);
        if own.1 > 0.0 && own.1 != drawn.1 && !drawn.0.is_empty() {
            let mut glyphs = drawn.0.clone();
            let last = glyphs.len() - 1;
            glyphs[last].advance += own.1 - drawn.1;
            Arc::new((glyphs, own.1))
        } else {
            drawn
        }
    }

    /// `TextLayout.Layout`: lays out plain text (cached per inputs; equal inputs give the same Arc).
    pub fn layout_plain(&mut self, params: &LayoutParams) -> Arc<TextLayout> {
        self.layout_core(params, None, None)
    }

    pub(crate) fn layout_core(&mut self, params: &LayoutParams, prepared: Option<&Prepared>, runs: Option<&Arc<Vec<super::richtext::Run>>>) -> Arc<TextLayout> {
        let (_, mut size) = size_for(params.text_size, params.pixel_scale, Some(params.family), params.scale, params.effective_size);
        if let Some(pixel_size) = params.pixel_size {
            // (0 only for a rich size its UIScale floors to 0: `scaled_text_size`)
            size = if pixel_size == 0.0 { 0.0 } else { lmax(pixel_size.floor(), 1.0) };
        }
        let max_width = if params.wrapped { params.max_width.map(|width| lmax(width, 0.0)) } else { None };
        let max_height = if params.wrapped { params.max_height.map(|height| lmax(height, 0.0)) } else { None };
        let box_width = match params.max_width {
            Some(width) if !params.wrapped && width < f64::INFINITY => Some(lmax(width, 0.0)),
            _ => None,
        };
        let truncate = params.truncate;
        let line_factor = params.line_height.unwrap_or(1.0);
        let cache_key = prepared.map_or("", |prepared| prepared.cache_key);
        // (measured: a rich TextBox wraps as a label)
        let box_wrap = params.box_wrap && prepared.is_none() && max_width.is_some();
        let empty_height = prepared.and_then(|prepared| prepared.empty_height);

        let mut hasher = KeyHasher::new();
        hasher.bytes(params.family.as_bytes());
        hasher.u64(params.weight.to_bits());
        hasher.bytes(params.style.as_bytes());
        hasher.u64(size.to_bits());
        hasher.u64(opt_bits(max_width));
        hasher.u64(opt_bits(max_height));
        hasher.u64(opt_bits(box_width));
        hasher.u64(line_factor.to_bits());
        hasher.u64(truncate as u64);
        hasher.u64(u64::from(box_wrap));
        hasher.u64(opt_bits(empty_height));
        let min_line = prepared.map_or(0.0, |prepared| prepared.min_line);
        hasher.u64(min_line.to_bits());
        hasher.bytes(cache_key.as_bytes());
        hasher.bytes(params.text);
        let key = super::MeasureKey {
            family: params.family,
            weight: params.weight.to_bits(),
            style: params.style,
            size: size.to_bits(),
            max_width: opt_bits(max_width),
            max_height: opt_bits(max_height),
            box_width: opt_bits(box_width),
            line_factor: line_factor.to_bits(),
            truncate,
            box_wrap,
            empty_height: opt_bits(empty_height),
            min_line: min_line.to_bits(),
            cache_key,
            text: params.text,
        };
        let hash = hasher.finish();
        if let Some(found) = self.measure_lookup(hash, &key) {
            cache_counts::hit(Cache::Texts);
            return found;
        }
        cache_counts::miss(Cache::Texts);

        let face = self.fonts.get_face(params.family, params.weight, params.style);
        let plain_paragraphs;
        let (paragraphs, paragraph_sizes): (&[Vec<Glyph>], Option<&[f64]>) = match prepared {
            Some(prepared) => (prepared.paragraphs, Some(prepared.paragraph_sizes)),
            None => match face {
                Some(face) => {
                    plain_paragraphs = self.shaped_paragraphs(params.text, params.family, params.weight, params.style, face, size);
                    (&plain_paragraphs[..], None)
                }
                None => (&[], None),
            },
        };

        let mut lines: Vec<Line> = Vec::new();
        // Paragraph index of each line from the wrap (the Luau Line.Source), None for synthetic lines.
        let mut sources: Vec<Option<usize>> = Vec::new();
        // The paragraph of each line (sources leave out a paragraph's leading empty line)
        let mut owners: Vec<usize> = Vec::new();
        let mut wrapped: Vec<(Line, bool)> = Vec::new();
        for (index, shaped) in paragraphs.iter().enumerate() {
            let default_size = match paragraph_sizes {
                Some(sizes) => sizes.get(index).copied().unwrap_or(size),
                None => size,
            };
            wrapped.clear();
            let carry_end = prepared.is_some() && index + 1 < paragraphs.len();
            wrap_paragraph(shaped, max_width, box_wrap, carry_end, &mut wrapped);
            if let Some(last) = wrapped.last_mut() {
                last.0.paragraph_end = true;
            }
            for (mut line, has_source) in wrapped.drain(..) {
                line.default_size = default_size;
                lines.push(line);
                sources.push(if has_source { Some(index) } else { None });
                owners.push(index);
            }
        }

        // Measured: a line is as tall as its largest glyph size (the size of the break that ends an
        // empty rich line); each line starts LineHeight x the previous line's height below the previous
        // one, so plain text is S + (n - 1) * S * LineHeight tall. Wrapped text keeps only the lines that
        // fit the box height (TextBounds.Y and drawing drop the rest).
        let mut top = 0.0;
        for index in 0..lines.len() {
            let mut height: f64 = 0.0;
            for glyph in &lines[index].glyphs {
                height = lmax(height, glyph.size);
            }
            if !lines[index].glyphs.is_empty() {
                height = lmax(height, min_line);
            }
            if lines[index].glyphs.is_empty() {
                height = lines[index].default_size;
            }
            if index > 0 {
                top += lines[index - 1].height * line_factor;
            }
            lines[index].top = top;
            lines[index].height = height;
        }
        let fit = match max_height {
            Some(max_height) => {
                let by_top = params.wrapped && matches!(truncate, Truncate::AtEnd | Truncate::SplitWord);
                fitting_lines(&lines, &owners, |paragraph| paragraphs[paragraph].is_empty(), max_height, by_top, prepared.is_some())
            }
            None => lines.len(),
        };

        let wrapped_lines = lines.len();

        let wants_truncate = matches!(truncate, Truncate::AtEnd | Truncate::SplitWord);
        let mut ellipsis: Option<Ellipsis> = None;

        // Width is TextBounds.X (per-line Width stays the drawn width used for alignment). The trailing
        // whitespace rule applies to the last line of each paragraph (wrapped lines end trimmed).
        // Measured: without truncation it spans every line, including wrapped lines cut off by the box
        // height; truncated text only measures what is displayed.
        let rich = prepared.is_some();
        let bounds_box = if params.wrapped { max_width } else { box_width };
        // Measured (layout-probe-autorich4): an unwrapped rich line keeps its whitespace in TextBounds
        // however far it overflows its box (the last line of a wrapped rich paragraph drops it like
        // plain text does).
        let trim_box = if rich && !params.wrapped { None } else { bounds_box };
        // Measured (fixtures/text-probe-trailspace.luau, 0.747 client): a wrapped paragraph's trailing whitespace hangs when
        // TextScaled tries a size ("one two three four " fits a box as wide as its words at that size; unwrapped text is
        // not measured and keeps it)
        let mut natural_width: f64 = 0.0;
        let mut fit_width: f64 = 0.0;
        let mut broken = false;
        for line in &lines {
            natural_width = lmax(natural_width, line.width);
            fit_width = lmax(fit_width, if line.paragraph_end && max_width.is_some() { line.width - trailing_space(line).min(line.width) } else { line.width });
            if line.split {
                broken = true;
            }
        }
        let mut fits = lines.len() <= fit;
        if let Some(bounds_box) = bounds_box {
            for line in &lines {
                if line.width > bounds_box + 1e-6 {
                    fits = false;
                }
            }
        }
        // Measured (layout-probe-richclip): wrapped rich text keeps (and counts) the lines below the box
        // unless it is truncated, and its truncated TextBounds.X still spans every line.
        let rich_wrapped = rich && params.wrapped;
        // Measured (fixtures/text-probe-trailspace.luau, 0.747 client): only the text's last line drops its whitespace that
        // way; a paragraph a newline follows counts its trailing spaces ("one two three four \nfive" in a box as wide as
        // the words: one space more)
        let mut all_width: f64 = 0.0;
        let last = lines.len().saturating_sub(1);
        for (index, line) in lines.iter().enumerate() {
            all_width = lmax(all_width, if line.paragraph_end && index == last { bounds_width(line, trim_box) } else { line.width });
        }
        let keep = |mut replacement: Line, original: &Line| -> Line {
            replacement.top = original.top;
            replacement.height = original.height;
            replacement.default_size = original.default_size;
            replacement.truncated = true;
            replacement
        };
        // TextBounds widths of the truncated lines that are drawn as another line than the one measured
        // (rich lines: `truncate_rich_drawn`; a SplitWord line broken inside a word, below)
        let mut drawn_bounds: Vec<Option<f64>> = Vec::new();
        // TextBounds.X of wrapped rich text cut by the box height (`rich_cut_width`)
        let mut rich_cut = None;
        if let (true, Some(face_id), Some(box_width)) = (wants_truncate, face, box_width) {
            for index in 0..lines.len() {
                if lines[index].width > box_width + 1e-6 {
                    let ellipsis = ellipsis.get_or_insert_with(|| self.ellipsis(face_id, size));
                    let replacement = if rich {
                        let bounds = truncate_rich(&lines[index], box_width);
                        drawn_bounds.resize(lines.len(), None);
                        drawn_bounds[index] = Some(bounds.glyphs.iter().map(|glyph| glyph.advance).sum());
                        let mut lookup = RichEllipses::new(self, face, size, ellipsis);
                        truncate_rich_drawn(&lines[index], box_width, truncate, params.pixel_scale, &mut lookup)
                    } else {
                        truncate_unwrapped(&lines[index], box_width, &ellipsis.0, ellipsis.1, truncate)
                    };
                    lines[index] = keep(replacement, &lines[index]);
                }
            }
        } else if let (true, Some(face_id), Some(max_width)) = (wants_truncate, face, max_width) && lines.len() > fit {
            lines.truncate(fit);
            let ellipsis = self.ellipsis(face_id, size);
            let index = fit - 1;
            let source = sources[index].map(|paragraph| &paragraphs[paragraph][..]);
            let replacement = if rich {
                // The rest of the line's paragraph; the TextBounds fill takes the next paragraph when that is empty
                let rest = match source {
                    Some(source) if lines[index].last < source.len() => &source[lines[index].last..],
                    _ => &[],
                };
                // (an empty paragraph's line has no source; EMPTY-LINE-FIT: "A somewhat\n\nlonger label" over 64 px
                // three lines tall measures "longer label", 63 px)
                let empty = paragraphs[owners[index]].is_empty();
                let paragraph = sources[index].or(empty.then_some(owners[index]));
                let hidden = if rest.is_empty() { paragraph.and_then(|paragraph| paragraphs.get(paragraph + 1)).map_or(&[][..], |paragraph| &paragraph[..]) } else { rest };
                rich_cut = Some(rich_cut_width(&lines, hidden, max_width));
                if empty {
                    // EMPTY-LINE-FIT: an empty paragraph that is the last visible line stays empty (no ellipsis)
                    None
                } else {
                    let mut lookup = RichEllipses::new(self, face, size, &ellipsis);
                    truncate_wrapped_rich(&lines[index], rest, max_width, truncate, &mut lookup)
                }
            } else {
                // the lines of its paragraph above it (a paragraph's lines are consecutive)
                let start = owners[..index].iter().rposition(|&owner| owner != owners[index]).map_or(0, |at| at + 1);
                truncate_wrapped(&lines[index], source, max_width, &ellipsis.0, ellipsis.1, truncate, index == 0, &lines[start..index])
            };
            match replacement {
                // Measured (fixtures/layout-truncate.luau SplitWord_w_16, "G" / "ui" in 24 px): of a
                // SplitWord line broken inside a word of which no character fits beside the ellipsis,
                // the first character is drawn alone ("u"), while TextBounds are the lone ellipsis'
                // (23 px; "u" is 14 px wide)
                // (in plain text only on a line going on with a word: on the first line SplitWord draws as AtEnd, the
                // lone ellipsis or nothing, and a line starting a word keeps the lone ellipsis; TM5)
                Some(replacement) if truncate == Truncate::SplitWord && lines[index].split && (rich || (index > 0 && !source.is_some_and(|source| starts_word(&lines[index], source)))) && replacement.glyphs.iter().all(Glyph::is_ellipsis) => {
                    drawn_bounds.resize(lines.len(), None);
                    drawn_bounds[index] = Some(replacement.glyphs.iter().map(|glyph| glyph.advance).sum());
                    let first = concat(&lines[index].glyphs[..lines[index].glyphs.len().min(1)], None, false);
                    lines[index] = keep(first, &lines[index]);
                }
                Some(replacement) => lines[index] = keep(replacement, &lines[index]),
                None => lines[index].truncated = true,
            }
        }

        let mut width: f64 = 0.0;
        for (index, line) in lines.iter().enumerate() {
            if let Some(Some(bounds)) = drawn_bounds.get(index) {
                width = lmax(width, *bounds);
            } else if line.truncated {
                let mut displayed = 0.0;
                for glyph in &line.glyphs {
                    displayed += glyph.advance;
                }
                width = lmax(width, if truncate == Truncate::SplitWord { displayed } else { line.width });
            } else {
                width = lmax(width, if line.paragraph_end && index + 1 == lines.len() { bounds_width(line, trim_box) } else { line.width });
            }
        }
        if rich_wrapped {
            width = rich_cut.unwrap_or(all_width);
        }
        if !rich_wrapped || truncate != Truncate::None {
            lines.truncate(fit);
        }
        let result_lines = lines.len();
        let mut height = match lines.last() {
            Some(last) => last.top + last.height,
            None => size,
        };
        if let Some(empty_height) = empty_height {
            height = empty_height;
        }
        let result = Arc::new(TextLayout {
            lines,
            fits,
            natural_width,
            fit_width,
            broken,
            width,
            height,
            line_height: size * line_factor,
            size,
            face,
            runs: runs.cloned(),
            rich: runs.is_some(),
            dropped: wrapped_lines - result_lines,
        });
        self.measure_insert(hash, &key, result.clone());
        result
    }
}

#[cfg(test)]
mod truncation_tests {
    use super::*;

    /// One glyph per character, each `advance` px wide (spaces too), in run 1; `bold` characters are 2 px
    /// wider and in run 2 with another face.
    fn glyphs(text: &str, advance: f64, bold: std::ops::Range<usize>, faces: [FaceId; 2]) -> Vec<Glyph> {
        let mut pen = 0.0;
        text.chars()
            .enumerate()
            .map(|(index, character)| {
                let heavy = bold.contains(&index);
                let width = if heavy { advance + 2.0 } else { advance };
                let glyph = Glyph {
                    glyph: character as u32,
                    face: faces[usize::from(heavy)],
                    x: pen,
                    x_offset: 0.0,
                    advance: width,
                    cluster: index as u32 + 1,
                    code: character as u32,
                    size: 20.0,
                    run: if heavy { 2 } else { 1 },
                    pen,
                    end: pen + width,
                    offset: 0.0,
                };
                pen += width;
                glyph
            })
            .collect()
    }

    fn ellipsis(width: f64, face: FaceId) -> Arc<(Vec<Glyph>, f64)> {
        let glyph = Glyph { glyph: 9, face, x: 0.0, x_offset: 0.0, advance: width, cluster: 1, code: 0x2026, size: 0.0, run: 0, pen: -width - 1.0, end: -1.0, offset: 0.0 };
        Arc::new((vec![glyph], width))
    }

    fn shown(line: &Line) -> String {
        line.glyphs.iter().map(|glyph| char::from_u32(glyph.code).unwrap()).collect()
    }

    #[test]
    fn a_wrapped_atend_line_is_cut_with_the_rest_of_its_paragraph() {
        let faces: [FaceId; 2] = [1, 2];
        // "A somewhat longer" in a box one line tall: line one holds "A " (the word after it wrapped away)
        let source = glyphs("A somewhat longer", 10.0, 0..0, faces);
        let line = make_line(&source, 0, 2, true, false);
        let dots = ellipsis(20.0, faces[0]);
        // The part of "somewhat" that fits beside the ellipsis ("som", 30 px) is wider than "A " (20 px): the cut
        // goes into it, as on an unwrapped line, where it used to be "A…"
        let cut = truncate_wrapped(&line, Some(&source), 71.0, &dots.0, dots.1, Truncate::AtEnd, true, &[]).unwrap();
        assert_eq!(shown(&cut), "A som\u{2026}");
        // "s" (10 px) is not: the line keeps its word and the ellipsis
        let cut = truncate_wrapped(&line, Some(&source), 51.0, &dots.0, dots.1, Truncate::AtEnd, true, &[]).unwrap();
        assert_eq!(shown(&cut), "A\u{2026}");
        // SplitWord keeps filling characters, as before
        let cut = truncate_wrapped(&line, Some(&source), 71.0, &dots.0, dots.1, Truncate::SplitWord, true, &[]).unwrap();
        assert_eq!(shown(&cut), "A som\u{2026}");
        // A box narrower than the ellipsis shows nothing of a first line broken inside a word, nor of a later
        // paragraph's (a 0.747 client draws "A" over nothing for "A\nsomewhat" in 10 px, where rur drew "s"), and
        // leaves a whole first word as it is
        let word = glyphs("Super", 10.0, 0..0, faces);
        let split = Line { split: true, ..make_line(&word, 0, 1, true, false) };
        assert!(truncate_wrapped(&split, Some(&word), 15.0, &dots.0, dots.1, Truncate::AtEnd, true, &[]).unwrap().glyphs.is_empty());
        assert!(truncate_wrapped(&split, Some(&word), 15.0, &dots.0, dots.1, Truncate::AtEnd, false, &[]).unwrap().glyphs.is_empty());
        assert!(truncate_wrapped(&line, Some(&source), 15.0, &dots.0, dots.1, Truncate::AtEnd, true, &[]).is_none());
    }

    /// Glyphs of `text` with whole-px advances `widths`.
    fn pens(text: &str, widths: &[f64], faces: [FaceId; 2]) -> Vec<Glyph> {
        let mut source = glyphs(text, 1.0, 0..0, faces);
        let mut pen = 0.0;
        for (glyph, width) in source.iter_mut().zip(widths) {
            glyph.advance = *width;
            glyph.x = pen;
            pen += width;
        }
        source
    }

    /// Line `row` of `source` wrapped in `box_width` and cut there (the rows above it of the same paragraph).
    fn cut_row(source: &[Glyph], row: usize, box_width: f64, dots: &Ellipsis, mode: Truncate) -> String {
        let mut lines = Vec::new();
        wrap_paragraph(source, Some(box_width), false, false, &mut lines);
        let above: Vec<Line> = lines[..row].iter().map(|line| line.0.clone()).collect();
        shown(&truncate_wrapped(&lines[row].0, Some(source), box_width, &dots.0, dots.1, mode, row == 0, &above).unwrap())
    }

    #[test]
    fn a_cut_word_a_line_starts_keeps_one_glyph_more_per_space_before_it() {
        let faces: [FaceId; 2] = [1, 2];
        // "Hi there friend" two lines tall at SourceSans 16, 1x (a 0.747 client, TM5): line two is "the" or "ther",
        // and " th…" (the space it wrapped after counted) fits 28 px, not 25
        let source = pens("Hi there friend", &[9.0, 3.0, 3.0, 5.0, 7.0, 7.0, 5.0, 7.0, 3.0, 4.0, 5.0, 3.0, 7.0, 7.0, 7.0], faces);
        let dots = ellipsis(13.0, faces[0]);
        for mode in [Truncate::AtEnd, Truncate::SplitWord] {
            assert_eq!(cut_row(&source, 1, 22.0, &dots, mode), "th");
            assert_eq!(cut_row(&source, 1, 25.0, &dots, mode), "th\u{2026}");
            assert_eq!(cut_row(&source, 1, 28.0, &dots, mode), "the");
        }
        // AtEnd drops a lone "t" no wider with the next glyph than the ellipsis
        assert_eq!(cut_row(&source, 1, 19.0, &dots, Truncate::SplitWord), "t\u{2026}");
        assert_eq!(cut_row(&source, 1, 19.0, &dots, Truncate::AtEnd), "\u{2026}");
    }

    #[test]
    fn below_a_line_as_wide_as_the_ellipsis_a_cut_word_keeps_the_glyphs_that_fit_beside_it() {
        let faces: [FaceId; 2] = [1, 2];
        // "Hi. there friend" two lines tall at SourceSans 16, 1x (a 0.747 client, probes/tm5-why): "Hi." (15 px) is at
        // least as wide as the ellipsis (13 px), so where "the" leaves it no room line two shows "th…", where
        // "Hi there friend" ("Hi", 12 px) shows "the"
        let source = pens("Hi. there friend", &[9.0, 3.0, 3.0, 3.0, 5.0, 7.0, 7.0, 5.0, 7.0, 3.0, 4.0, 5.0, 3.0, 7.0, 7.0, 7.0], faces);
        let dots = ellipsis(13.0, faces[0]);
        for mode in [Truncate::AtEnd, Truncate::SplitWord] {
            assert_eq!(cut_row(&source, 1, 28.0, &dots, mode), "th\u{2026}");
            assert_eq!(cut_row(&source, 1, 25.0, &dots, mode), "th\u{2026}");
        }
        // In 22 px "th" leaves it no room either: "t…", which AtEnd drops ("t" and "h" are no wider than the ellipsis)
        assert_eq!(cut_row(&source, 1, 22.0, &dots, Truncate::SplitWord), "t\u{2026}");
        assert_eq!(cut_row(&source, 1, 22.0, &dots, Truncate::AtEnd), "\u{2026}");
    }

    #[test]
    fn a_line_going_on_with_a_cut_word_draws_its_first_glyph_alone_where_no_glyph_fits_beside_the_ellipsis() {
        let faces: [FaceId; 2] = [1, 2];
        let dots = ellipsis(13.0, faces[0]);
        // "Guild": "G" / "uil" in 13 px, "G" / "ui" in 10 px
        let guild = pens("Guild", &[8.0, 7.0, 3.0, 3.0, 7.0], faces);
        assert_eq!(cut_row(&guild, 1, 13.0, &dots, Truncate::AtEnd), "\u{2026}");
        assert_eq!(cut_row(&guild, 1, 10.0, &dots, Truncate::AtEnd), "u");
        assert_eq!(cut_row(&guild, 1, 10.0, &dots, Truncate::SplitWord), "u");
        // "Super": "S" / "u" in 13 px; SplitWord leaves the first glyph to layout_core
        let word = pens("Super", &[7.0, 7.0, 8.0, 7.0, 5.0], faces);
        assert_eq!(cut_row(&word, 1, 13.0, &dots, Truncate::AtEnd), "u");
        assert_eq!(cut_row(&word, 1, 13.0, &dots, Truncate::SplitWord), "\u{2026}");
        // "Supercal": "Sup" / "erc" in 22 px: SplitWord keeps "e" beside the ellipsis, AtEnd drops it
        let longer = pens("Supercal", &[7.0, 7.0, 8.0, 7.0, 5.0, 6.0, 7.0, 3.0], faces);
        assert_eq!(cut_row(&longer, 1, 22.0, &dots, Truncate::SplitWord), "e\u{2026}");
        assert_eq!(cut_row(&longer, 1, 22.0, &dots, Truncate::AtEnd), "\u{2026}");
    }

    #[test]
    fn a_later_paragraph_s_first_line_cuts_as_a_line_starting_a_word() {
        let faces: [FaceId; 2] = [1, 2];
        let dots = ellipsis(13.0, faces[0]);
        // "A\nsomewhat" (EMPTY-LINE-FIT, 1x): the second paragraph's "so" / "me…" in 22 px is "s…" (SplitWord) and "…"
        // (AtEnd: "s" goes beside "o", no wider than the ellipsis), where rur drew "s" alone and "…"
        let source = pens("somewhat", &[6.0, 7.0, 11.0, 7.0, 10.0, 7.0, 7.0, 5.0], faces);
        let mut lines = Vec::new();
        wrap_paragraph(&source, Some(22.0), false, false, &mut lines);
        let cut = |box_width: f64, mode| shown(&truncate_wrapped(&lines[0].0, Some(&source), box_width, &dots.0, dots.1, mode, false, &[]).unwrap());
        assert_eq!(cut(22.0, Truncate::SplitWord), "s\u{2026}");
        assert_eq!(cut(22.0, Truncate::AtEnd), "\u{2026}");
        assert!(starts_word(&lines[0].0, &source));
        assert!(!starts_word(&lines[1].0, &source));
    }

    #[test]
    fn truncated_wrapped_text_keeps_a_later_paragraph_s_first_line_whose_top_is_in_the_box() {
        let row = |top: f64| {
            let mut line = Line::new(Vec::new(), 0.0, 1, 0);
            line.top = top;
            line.height = 16.0;
            line
        };
        let lines = [row(0.0), row(16.0), row(32.0)];
        let full = |_: usize| false;
        // "Hi there\nfriend of\nmine" one line tall: "friend of" starts a paragraph and is not the last line
        assert_eq!(fitting_lines(&lines, &[0, 1, 1], full, 16.0, true, false), 2);
        // not without truncation, nor for the text's last line or a line going on with its paragraph
        assert_eq!(fitting_lines(&lines, &[0, 1, 1], full, 16.0, false, false), 1);
        assert_eq!(fitting_lines(&lines[..2], &[0, 1], full, 16.0, true, false), 1);
        assert_eq!(fitting_lines(&lines, &[0, 0, 1], full, 16.0, true, false), 1);
        assert_eq!(fitting_lines(&lines, &[0, 1, 2], full, 40.0, true, false), 2);
        // rich text: an empty paragraph's line instead ("A somewhat\n\nlonger label"); plain text's needs its bottom in
        let empty = |paragraph: usize| paragraph == 1;
        assert_eq!(fitting_lines(&lines, &[0, 1, 2], empty, 16.0, true, true), 2);
        assert_eq!(fitting_lines(&lines, &[0, 1, 2], full, 16.0, true, true), 1);
        assert_eq!(fitting_lines(&lines, &[0, 1, 2], empty, 16.0, true, false), 1);
        // a NaN height holds the first line only, with or without truncation
        assert_eq!(fitting_lines(&lines, &[0, 1, 1], full, f64::NAN, true, false), 1);
        assert_eq!(fitting_lines(&lines, &[0, 1, 2], empty, f64::NAN, true, true), 1);
        assert_eq!(fitting_lines(&lines, &[0, 0, 0], full, f64::NAN, false, false), 1);
    }

    struct TestEllipses<'a> {
        regular: &'a Ellipsis,
        bold: Option<(FaceId, &'a Ellipsis)>,
    }

    impl TestEllipses<'_> {
        fn pick(&self, glyph: Option<&Glyph>) -> &(Vec<Glyph>, f64) {
            if let (Some((bold_face, bold)), Some(glyph)) = (self.bold, glyph) && glyph.face == bold_face {
                return bold;
            }
            self.regular
        }
    }

    impl RichEllipsisLookup for TestEllipses<'_> {
        fn width(&mut self, glyph: Option<&Glyph>) -> f64 {
            self.pick(glyph).1
        }
        fn glyphs(&mut self, glyph: Option<&Glyph>) -> &[Glyph] {
            &self.pick(glyph).0
        }
    }

    #[test]
    fn a_wrapped_rich_line_is_cut_as_a_client_cuts_it() {
        let faces: [FaceId; 2] = [1, 2];
        // "A somewhat longer" with "som" bold (12 px glyphs, the others 10), in a box one line tall that holds "A "
        let source = glyphs("A somewhat longer", 10.0, 2..5, faces);
        let line = make_line(&source, 0, 2, true, false);
        let dots = ellipsis(20.0, faces[0]);
        let mut after = TestEllipses { regular: &dots, bold: None };
        let mut cut = |width: f64, mode: Truncate| truncate_wrapped_rich(&line, &source[2..], width, mode, &mut after).map(|line| shown(&line));
        // AtEnd: the line and the ellipsis when both fit the box counted to its next pixel, else the line as it is
        assert_eq!(cut(29.2, Truncate::AtEnd).as_deref(), Some("A\u{2026}"));
        assert_eq!(cut(29.0, Truncate::AtEnd), None);
        let word = glyphs("Super", 10.0, 0..0, faces);
        let split = Line { split: true, ..make_line(&word, 0, 4, true, false) };
        assert_eq!(truncate_wrapped_rich(&split, &word[4..], 45.0, Truncate::AtEnd, &mut TestEllipses { regular: &dots, bold: None }), None);
        // SplitWord: the line and the rest of its paragraph cut by characters beside the ellipsis, without the
        // whitespace before it ("A …" before), the line as it is when no character fits
        assert_eq!(cut(41.0, Truncate::SplitWord).as_deref(), Some("A\u{2026}"));
        assert_eq!(cut(51.5, Truncate::SplitWord).as_deref(), Some("A s\u{2026}"));
        assert_eq!(cut(29.0, Truncate::SplitWord), None);
        // The ellipsis takes the run of the glyph before it
        let bold = truncate_wrapped_rich(&line, &source[2..], 66.0, Truncate::SplitWord, &mut TestEllipses { regular: &dots, bold: None }).unwrap();
        assert_eq!(shown(&bold), "A so\u{2026}");
        assert_eq!(bold.glyphs.last().map(|glyph| glyph.run), Some(2));
        // TextBounds: the visible line, or the rest of the text filled by characters into the box ("some")
        assert_eq!(rich_cut_width(std::slice::from_ref(&line), &source[2..], 54.5), 46.0);
        assert_eq!(rich_cut_width(std::slice::from_ref(&line), &source[2..], 9.0), 10.0);
    }

    #[test]
    fn rich_lines_are_drawn_with_an_ellipsis_in_a_box_counted_to_its_next_pixel() {
        let faces: [FaceId; 2] = [1, 2];
        let line = make_line(&glyphs("Relax. This is", 10.0, 0..0, faces), 0, 14, false, false);
        let dots = ellipsis(20.0, faces[0]);
        let mut at = TestEllipses { regular: &dots, bold: None };
        // "Rel" and the ellipsis are 50 px: drawn from 49.2 px on (plain text needs 50)
        assert_eq!(shown(&truncate_rich_drawn(&line, 49.2, Truncate::AtEnd, 1.0, &mut at)), "Rel\u{2026}");
        assert_eq!(shown(&truncate_rich_drawn(&line, 49.0, Truncate::AtEnd, 1.0, &mut at)), "Re\u{2026}");
        assert_eq!(shown(&truncate_unwrapped(&line, 49.2, &dots.0, dots.1, Truncate::AtEnd)), "Re\u{2026}");
        // AtEnd keeps whole words once one fits; SplitWord cuts anywhere and keeps a space like a character
        assert_eq!(shown(&truncate_rich_drawn(&line, 100.0, Truncate::AtEnd, 1.0, &mut at)), "Relax.\u{2026}");
        assert_eq!(shown(&truncate_rich_drawn(&line, 100.0, Truncate::SplitWord, 1.0, &mut at)), "Relax. T\u{2026}");
        assert_eq!(shown(&truncate_rich_drawn(&line, 90.0, Truncate::SplitWord, 1.0, &mut at)), "Relax. \u{2026}");
        // Not even the ellipsis fits: nothing is drawn
        assert!(truncate_rich_drawn(&line, 19.0, Truncate::AtEnd, 1.0, &mut at).glyphs.is_empty());
        assert!(truncate_rich_drawn(&line, 19.0, Truncate::SplitWord, 1.0, &mut at).glyphs.is_empty());
        // The ellipsis is in the run and at the size of the last kept glyph, and stays an ellipsis
        let cut = truncate_rich_drawn(&line, 60.0, Truncate::SplitWord, 1.0, &mut at);
        let last = cut.glyphs.last().unwrap();
        assert!(last.is_ellipsis() && last.run == 1 && last.size == 20.0);
        // TextBounds stay the longest prefix that fits, without an ellipsis
        assert_eq!(shown(&truncate_rich(&line, 49.2)), "Rela");
    }

    #[test]
    fn a_first_letter_keeps_its_ellipsis_by_a_float32_check_in_logical_px() {
        let faces: [FaceId; 2] = [1, 2];
        let dots = ellipsis(32.0, faces[0]);
        let mut at = TestEllipses { regular: &dots, bold: None };
        let line_with = |first: f64| {
            let mut letters = glyphs("Eow", 22.0, 0..0, faces);
            letters[0].advance = first;
            make_line(&letters, 0, 3, false, false)
        };
        // 1.5x (TX8b, SourceSans at 42 px): "E" (18 px) and the ellipsis (32 px) count 50.000004 px in a box that
        // counts 50, so the letter is drawn alone; "A" (19 px) fills 51 px exactly and keeps its ellipsis
        assert_eq!(shown(&truncate_rich_drawn(&line_with(18.0), 49.5, Truncate::AtEnd, 1.5, &mut at)), "E");
        assert_eq!(shown(&truncate_rich_drawn(&line_with(19.0), 50.5, Truncate::AtEnd, 1.5, &mut at)), "E\u{2026}");
        // SplitWord checks the same way
        assert_eq!(shown(&truncate_rich_drawn(&line_with(18.0), 49.5, Truncate::SplitWord, 1.5, &mut at)), "E");
        assert_eq!(shown(&truncate_rich_drawn(&line_with(19.0), 50.5, Truncate::SplitWord, 1.5, &mut at)), "E\u{2026}");
        // A box one pixel wider has room either way, and 1x or 2x count whole pixels
        assert_eq!(shown(&truncate_rich_drawn(&line_with(18.0), 50.5, Truncate::AtEnd, 1.5, &mut at)), "E\u{2026}");
        assert_eq!(shown(&truncate_rich_drawn(&line_with(18.0), 49.5, Truncate::AtEnd, 1.0, &mut at)), "E\u{2026}");
        assert_eq!(shown(&truncate_rich_drawn(&line_with(18.0), 49.5, Truncate::AtEnd, 2.0, &mut at)), "E\u{2026}");
        // Longer cuts keep the whole-pixel check: "Eo" (40 px) and the ellipsis fill 72 px
        assert_eq!(shown(&truncate_rich_drawn(&line_with(18.0), 71.5, Truncate::AtEnd, 1.5, &mut at)), "Eo\u{2026}");
    }

    #[test]
    fn a_rich_ellipsis_is_as_wide_as_the_one_of_the_face_it_follows() {
        let faces: [FaceId; 2] = [1, 2];
        // "ab" regular (10 px each), "cdefgh" bold (12 px each); the ellipsis after a bold glyph counts
        // 24 px, after a regular one 20
        let line = make_line(&glyphs("abcdefgh", 10.0, 2..8, faces), 0, 8, false, false);
        let (regular, bold) = (ellipsis(20.0, faces[0]), ellipsis(24.0, faces[0]));
        let mut at = TestEllipses { regular: &regular, bold: Some((faces[1], &bold)) };
        // 20 + 3 x 12 + 24 = 80 fits 80 px; with a 20 px ellipsis a fourth bold glyph would fit 88
        assert_eq!(shown(&truncate_rich_drawn(&line, 80.0, Truncate::SplitWord, 1.0, &mut at)), "abcde\u{2026}");
        assert_eq!(shown(&truncate_rich_drawn(&line, 88.0, Truncate::SplitWord, 1.0, &mut at)), "abcde\u{2026}");
        assert_eq!(shown(&truncate_rich_drawn(&line, 92.0, Truncate::SplitWord, 1.0, &mut at)), "abcdef\u{2026}");
    }

    /// Whole-pixel text rounds a tab as four rounded spaces (a 0.747 client, fixtures/text-probe-tabs.luau: FredokaOne at
    /// 24 x 1.5 has a 7.8 px space and a 32 px tab, not round(31.2)); quarter-pixel text keeps the exact pen
    #[test]
    fn a_whole_pixel_tab_is_four_rounded_spaces() {
        let glyph = |code: u32, advance: f64| Glyph { glyph: 1, face: 0, x: 0.0, x_offset: 0.0, advance, cluster: 0, code, size: 0.0, run: 0, pen: 0.0, end: 0.0, offset: 0.0 };
        let mut line = vec![glyph(9, 4.0 * 7.8), glyph(97, 4.0 * 7.8)];
        round_pen(std::slice::from_mut(&mut line), false);
        assert_eq!([line[0].advance, line[1].advance], [32.0, 31.0]);
        let mut line = vec![glyph(9, 4.0 * 7.8)];
        round_pen(std::slice::from_mut(&mut line), true);
        assert_eq!(line[0].end, 31.2);
    }

    /// A TextBox's wrap (a 0.747 client, fixtures/text-probe-boxwrap.luau, here with 10 px glyphs): whitespace stays on
    /// a line while it fits; the first that does not starts the next line, drawn first and not counted.
    #[test]
    fn a_text_box_carries_the_whitespace_a_line_has_no_room_for() {
        let faces: [FaceId; 2] = [1, 2];
        let wrap = |text: &str, width: f64, box_wrap: bool| {
            let mut out = Vec::new();
            wrap_paragraph(&glyphs(text, 10.0, 0..0, faces), Some(width), box_wrap, false, &mut out);
            out.into_iter().map(|(line, _)| (shown(&line), line.width, line.glyphs.iter().map(|g| g.x).collect::<Vec<_>>())).collect::<Vec<_>>()
        };
        let texts = |lines: &[(String, f64, Vec<f64>)]| lines.iter().map(|line| line.0.clone()).collect::<Vec<_>>();
        // A label hangs the space; a TextBox starts line 2 with it, 'c' 10 px in, the line counted 20 px
        assert_eq!(texts(&wrap("ab cd", 20.0, false)), ["ab ", "cd"]);
        let boxed = wrap("ab cd", 20.0, true);
        assert_eq!(texts(&boxed), ["ab", " cd"]);
        assert_eq!((boxed[1].1, boxed[1].2.clone()), (20.0, vec![0.0, 10.0, 20.0]));
        // what fits stays: two of three spaces in a 40 px box
        assert_eq!(texts(&wrap("ab   cd", 40.0, true)), ["ab  ", " cd"]);
        // a paragraph's last space opens a line of its own
        assert_eq!(texts(&wrap("ab ", 20.0, true)), ["ab", " "]);
        // the carried space is neither counted nor a break opportunity: "cd" still fits beside it, then the next space
        // that does not fit is carried again
        assert_eq!(texts(&wrap("ab cd ef", 20.0, true)), ["ab", " cd", " ef"]);
        // a run of spaces wider than the box wraps again ("abc", 50 spaces and "def" in 100 px: four lines)
        let long = wrap(&format!("ab{}cd", " ".repeat(8)), 40.0, true);
        assert_eq!(texts(&long), ["ab  ", "     ", " cd"]);
        assert_eq!(long.iter().map(|line| line.1).collect::<Vec<_>>(), [20.0, 0.0, 20.0]);
        // a rich paragraph a newline follows carries the end of its whitespace that does not fit; at the text's end it hangs
        let rich = |text: &str, width: f64, carry_end: bool| {
            let mut out = Vec::new();
            wrap_paragraph(&glyphs(text, 10.0, 0..0, faces), Some(width), false, carry_end, &mut out);
            out.into_iter().map(|(line, _)| (shown(&line), line.width)).collect::<Vec<_>>()
        };
        assert_eq!(rich("ab  ", 30.0, true), [("ab ".to_string(), 30.0), (" ".to_string(), 0.0)]);
        assert_eq!(rich("ab  ", 30.0, false), [("ab  ".to_string(), 40.0)]);
        assert_eq!(rich("ab ", 30.0, true), [("ab ".to_string(), 30.0)]);
    }
}

#[cfg(test)]
mod line_pen_tests {
    use super::*;

    /// Rich lines align their width floored to whole logical px (sim client 0.747 captures of
    /// fixtures/text-probe-tie-size.luau at 2x and 3x; content boxes and widths in device px): an odd right-aligned
    /// line at 2x starts one px further right, at 3x width mod 3 px further; a centred one at 3x halves the floored
    /// width. Plain text keeps the exact width; 1x and 1.5x keep their rules.
    #[test]
    fn rich_lines_align_a_width_floored_to_logical_px() {
        let right = |x: f64, w: f64, width: f64, rich: bool, scale: f64| line_pen(XAlign::Right, x, w, width, rich, false, scale);
        let center = |x: f64, w: f64, width: f64, rich: bool, scale: f64| line_pen(XAlign::Center, x, w, width, rich, false, scale);
        // 2x: "Review craft" 143 px wide in a 274 px box at 306 (client 438); an even width is exact
        assert_eq!(right(306.0, 274.0, 143.0, true, 2.0), 438.0);
        assert_eq!(right(306.0, 274.0, 143.0, false, 2.0), 437.0);
        assert_eq!(right(1796.0, 290.0, 164.0, true, 2.0), 1922.0);
        assert_eq!(center(306.0, 274.0, 143.0, true, 2.0), center(306.0, 274.0, 143.0, false, 2.0));
        // 3x: width mod 3 = 2, 2, 1 and 0 (clients 3372, 1521, 126, 660); a centred 185 px line (client 1000)
        assert_eq!(right(3141.0, 408.0, 179.0, true, 3.0), 3372.0);
        assert_eq!(right(1353.0, 396.0, 230.0, true, 3.0), 1521.0);
        assert_eq!(right(12.0, 399.0, 286.0, true, 3.0), 126.0);
        assert_eq!(right(459.0, 411.0, 210.0, true, 3.0), 660.0);
        assert_eq!(center(906.0, 369.0, 185.0, true, 3.0), 1000.0);
        assert_eq!(center(906.0, 369.0, 185.0, false, 3.0), 999.0);
        // 1.5x: width - 1 and floor((width - 1) / 2) for widths that are not a multiple of 3 px, as before
        for width in [100.0, 101.0, 102.0] {
            let exact = width % 3.0 == 0.0;
            assert_eq!(right(0.0, 300.0, width, true, 1.5), 300.0 - if exact { width } else { width - 1.0 });
            assert_eq!(center(0.0, 300.0, width, true, 1.5), 150.0 - if exact { (width / 2.0f64).floor() } else { ((width - 1.0) / 2.0f64).floor() });
        }
        // A truncated rich line floors its kept text and its ellipsis apart: "Relax. This is not…" at 2x, 277 + 27 px
        // in a 304 px box at 856 (right-aligned, client 858) and at 432 (centred, client 433); 3x keeps the rule
        let cut = |alignment: XAlign, x: f64, width: f64, ellipsis: f64, scale: f64| line_pen_cut(alignment, x, 304.0, width, ellipsis, true, false, scale);
        assert_eq!(cut(XAlign::Right, 856.0, 304.0, 27.0, 2.0), 858.0);
        assert_eq!(cut(XAlign::Center, 432.0, 304.0, 27.0, 2.0), 433.0);
        assert_eq!(cut(XAlign::Right, 856.0, 304.0, 0.0, 2.0), right(856.0, 304.0, 304.0, true, 2.0));
        // 1x: every width is whole
        assert_eq!(center(0.0, 300.0, 101.0, true, 1.0), 100.0);
        assert_eq!(rich_align_width(11.0, 1.1), 11.0);
    }

    /// An alignment anchor rounds up from 0.001 GUI px below the half (sim client 0.747,
    /// fixtures/text-probe-anchor-ties2.luau; layout-autotext-linefit's centred "Claim your" label at 3x, its centre
    /// at 1751.4975 device px, starts its 272 px line at 1616)
    #[test]
    fn alignment_anchors_round_up_from_a_thousandth_of_a_gui_px_below_the_half() {
        assert_eq!(snap_anchor(30.4991, 1.0), 31.0);
        assert_eq!(snap_anchor(30.4989, 1.0), 30.0);
        assert_eq!(snap_anchor(45.4986, 1.5), 46.0);
        assert_eq!(snap_anchor(45.4984, 1.5), 45.0);
        assert_eq!(snap_anchor(90.4971, 3.0), 91.0);
        assert_eq!(snap_anchor(90.4969, 3.0), 90.0);
        assert_eq!(snap_anchor(90.5, 3.0), 91.0);
        assert_eq!(line_pen(XAlign::Center, 1575.0, 352.99498, 272.0, false, false, 3.0), 1616.0);
        assert_eq!(line_pen(XAlign::Left, 30.4989, 80.0, 40.0, false, false, 1.0), 30.0);
    }
}
