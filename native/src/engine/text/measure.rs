//! Port of `LayoutText` / `RichScaledSize` / `LargestFitting` in runtime/layout/init.luau: lays out a
//! text object's text for a content box (TextWrapped, TextScaled, UITextSizeConstraint, TextTruncate,
//! automatic width) and converts TextBounds to logical and local px. Pure: the layout port reads the
//! instance's properties into a [`TextObject`] and calls [`TextEngine::layout_text`].

use std::sync::Arc;

use super::TextEngine;
use super::layout::{LayoutParams, TextLayout, Truncate, quad_size_for, rich_scaled_pixels, rich_scaled_unfloored, size_multiplier};
use super::num::{clamp, f32r, lmax, lmin};
// (what the engine's layout reads of a text object, and its rounding of TextBounds: roblox-engine-emulator gui::text)
pub use roblox_engine_emulator::gui::text::{SizeConstraint, TextObject, text_bounds};
use roblox_engine_emulator::gui::text::{largest_fitting, local_bounds};

/// This text engine's [`TextMeasure`] of a text the engine's layout laid out (`TextService`'s [`FontText`] laid it out), from
/// a layout record's text; None for text laid out without it.
///
/// [`FontText`]: crate::engine::text_service::FontText
pub fn drawn(text: &roblox_engine_emulator::gui::text::TextMeasure) -> Option<&TextMeasure> {
    text.drawn::<TextMeasure>()
}

/// What the engine's layout reads of `measured`, which rides along for drawing ([`drawn`]).
pub fn for_layout(measured: TextMeasure) -> roblox_engine_emulator::gui::text::TextMeasure {
    roblox_engine_emulator::gui::text::TextMeasure {
        text_size: measured.text_size,
        pixel_scale: measured.pixel_scale,
        absolute_x: measured.absolute_x,
        absolute_y: measured.absolute_y,
        bounds_x: measured.bounds_x,
        bounds_y: measured.bounds_y,
        fit_x: measured.fit_x,
        fit_y: measured.fit_y,
        layout_fits: measured.layout_fits,
        width: measured.layout.width,
        rich: measured.layout.rich,
        last_run: last_run(&measured.layout),
        // (equal inputs give the identical layout while it is cached: the layout compares records' text by it)
        key: Arc::as_ptr(&measured.layout) as usize,
        drawn: Some(std::rc::Rc::new(measured)),
    }
}

/// The advance in device px of the last run of spaces or tabs on `layout`'s last line (0 without one): the change of
/// TextBounds a client's first read after a new layout can miss (the engine's layout, pass.rs `holds_text_bounds`).
pub fn last_run(layout: &TextLayout) -> f64 {
    let mut run = 0.0;
    if let Some(line) = layout.lines.last() {
        for glyph in line.glyphs.iter().rev() {
            if glyph.code == 32 || glyph.code == 9 {
                run += glyph.advance;
            } else if run > 0.0 {
                break;
            }
        }
    }
    run
}

/// `LayoutText`'s result.
#[derive(Clone, Debug)]
pub struct TextMeasure {
    pub layout: Arc<TextLayout>,
    /// The TextSize actually used (TextScaled / constraints), unscaled.
    pub text_size: f64,
    /// The UIScale'd size the text is sized by, in logical px: floor(TextSize x UIScale) (size_for's E),
    /// TextScaled's or a UITextSizeConstraint's pick; rich TextScaled: used_size x UIScale. The reference
    /// of a ScaledSize text UIStroke (export.rs).
    pub effective_size: f64,
    /// DPI x UIScale.
    pub pixel_scale: f64,
    /// TextBounds in absolute (UIScale-multiplied) logical px, rounded up to whole logical px
    /// ([`text_bounds`]).
    pub absolute_x: f64,
    pub absolute_y: f64,
    /// Local (unscaled) bounds for automatic sizes, from the rounded TextBounds.
    pub bounds_x: f64,
    pub bounds_y: f64,
    /// Local (unscaled) bounds of the text as laid out, before the rounding: what TextFits compares with
    /// the box.
    pub fit_x: f64,
    pub fit_y: f64,
    /// An unwrapped rich line its truncation cut to no glyph: TextBounds.Y is not the layout's height (E x UIScale)
    pub cut_to_nothing: bool,
    /// The size such a line's lone ellipsis is drawn at, in logical px: E x UIScale, the TextBounds.Y above before the
    /// rounding (export.rs `lone_ellipsis`)
    pub cut_size: Option<f64>,
    pub weight: f64,
    pub style: String,
    /// Quad scale for the renderer (unfloored over floored pixel size), None when 1.
    pub quad_scale: Option<f64>,
    /// TextScaled text in a BillboardGui ([`TextEngine::billboard_scaled`]): `layout` is the text's at TextSize 100,
    /// drawn scaled by this factor (its pens, line tops and glyphs; the glyphs unhinted at the scaled size). None
    /// otherwise.
    pub world_scale: Option<f64>,
    /// Whether the text as laid out fits its box, the half of TextFits the layout gives (`TextLayout::fits`): a
    /// BillboardGui's TextScaled text keeps the ScreenGui rule's ([`TextEngine::billboard_scaled`]).
    pub layout_fits: bool,
}

struct Box {
    rich: bool,
    box_width: f64,
    strict_width: f64,
    logical_height: f64,
    inverse: f64,
    dpi: f64,
}

impl Box {
    fn logical(&self, px: f64) -> f64 {
        if self.rich { f32r(px / self.dpi) } else { f32r(px * self.inverse) }
    }

    fn fits(&self, full: &TextLayout) -> bool {
        full.fit_width <= (if self.rich { self.box_width } else { self.strict_width }) + 1e-6
            && self.logical(full.height) <= self.logical_height
            && (self.rich || !full.broken)
    }
}

impl TextEngine {
    /// `LayoutText`: lays out a text object's text for a content box of (width, height) logical px
    /// at the accumulated UIScale `scale` and device pixel scale `dpi`. `auto_width`: measuring an
    /// automatic width (no wrapping, no truncation against the box).
    pub fn layout_text(&mut self, object: &TextObject, width: f64, height: f64, scale: f64, dpi: f64, auto_width: bool) -> TextMeasure {
        let rich = object.rich;
        let wrapped = object.wrapped && !auto_width;
        let mut box_width = width * scale * dpi;
        let box_height = height * scale * dpi;

        // Measured (layout-probe-autorich2/3/4): a line of W whole px fits its box when W <= float32(box
        // x DPI) for plain text (340/340 boxes within a few ulps of their text). Rich text only wraps a
        // line that is at least 1 px wider than that (W px fits a box of W - 0.99 px, not W - 1 px, so
        // W <= ceil(box px)); TextScaled's size search keeps the strict test for both (a 26 px rich line
        // does not fit a 25.999998 px box, layout-probe-richscaled3).
        let inverse = f32r(1.0 / dpi);
        let logical_height = f32r(height * scale);
        let mut strict_width = box_width;
        if box_width < f64::INFINITY {
            let pixels = f32r(f32r(width * scale) * dpi);
            strict_width = pixels.floor();
            box_width = if rich { pixels.ceil() } else { strict_width };
        }
        // Measuring an automatic width: the text keeps its natural width (no truncation against the
        // box being measured; layout-probe-autotrunc).
        if auto_width {
            box_width = f64::INFINITY;
            strict_width = f64::INFINITY;
        }
        let line_height = object.line_height;
        let text_size = object.text_size;
        let truncate = object.truncate;

        // Measured (layout-probe-scaledcap): a UITextSizeConstraint bounds the UIScale'd text size
        // (floor(TextSize x UIScale) is clamped to [floor(MinTextSize), floor(MaxTextSize)]), so capped
        // text is as large under any UIScale.
        let constraint = object.constraint;
        let min_effective = constraint.map(|constraint| lmax(constraint.min_text_size.floor(), 1.0));
        let max_effective = constraint.map(|constraint| lmax(constraint.max_text_size.floor(), 1.0));

        let fit_box = Box { rich, box_width, strict_width, logical_height, inverse, dpi };
        // Measured (sim client 0.747, U09's rich TextScaled probes, 1.5x and 3x): a UITextSizeConstraint clamps every
        // <font size> run as it clamps the label's own size, TextScaled or not ("Ab<font size=\"40\">cd</font>" under
        // MaxTextSize 30: one 30 px line; 20: everything 20)
        let run_bounds = min_effective.zip(max_effective).map(|(low, high)| (lmax((low * dpi + 1e-9).floor(), 1.0), lmax((lmax(high, low) * dpi + 1e-9).floor(), 1.0)));
        let parsed_rich = if rich { Some(self.cached_parse(object.text)) } else { None };
        let parsed_ref = parsed_rich.as_deref();
        let measure = |engine: &mut TextEngine, size: f64, capped: bool, pixel_size: Option<f64>, effective_size: Option<f64>, scaled_from: Option<(f64, f64)>, unwrapped: bool| {
            let params = LayoutParams {
                text: object.text,
                family: object.family,
                weight: object.weight,
                style: object.style,
                text_size: size,
                pixel_scale: dpi,
                wrapped: wrapped && !unwrapped,
                max_width: Some(if unwrapped { f64::INFINITY } else { box_width }),
                max_height: if capped { Some(box_height) } else { None },
                line_height: Some(line_height),
                truncate: if capped { truncate } else { Truncate::None },
                scale: Some(scale),
                pixel_size,
                effective_size,
                box_wrap: object.box_wrap,
                scaled_from,
                run_bounds,
            };
            if let Some(parsed) = parsed_ref { engine.layout_rich_parsed(&params, parsed) } else { engine.layout_plain(&params) }
        };

        let used_size;
        let mut scaled_from: Option<(f64, f64)> = None;
        let mut pixel_size: Option<f64> = None;
        let mut effective_size: Option<f64> = None;
        let mut rich_quad_size: Option<f64> = None;
        if object.scaled {
            // Measured: TextScaled picks the largest size whose layout fits the box without breaking a
            // word (every line within the width, all lines within the height). Plain text steps through
            // whole (UIScale'd) TextSizes; smaller text fits whenever larger text does, so the largest
            // fitting size is found by bisection.
            let low_effective = min_effective.unwrap_or_else(|| lmax((f32r(scale) + 1e-9).floor(), 1.0));
            let mut high_effective = max_effective.unwrap_or_else(|| lmax((f32r(100.0 * scale) + 1e-9).floor(), 1.0));
            high_effective = lmax(high_effective, low_effective);
            if rich {
                let low_pixels = lmax((low_effective * dpi + 1e-9).floor(), 1.0);
                let high_pixels = match max_effective {
                    Some(max_effective) => lmax((max_effective * dpi + 1e-9).floor(), 1.0),
                    None => lmax((100.0 * scale * dpi).floor(), 1.0),
                };
                // Every size Studio tries is a whole unscaled pixel size N drawn through UIScale (and the
                // UITextSizeConstraint), see rich_scaled_size.
                let high_clamp = lmax(high_pixels, low_pixels);
                let has_constraint = constraint.is_some();
                let family = object.family;
                // The size the search runs on: the start S0 = floor(TextSize), or a larger <font size> run's, of which
                // the label's own size is the share start / reference (`base`; richtext.rs run_pixels)
                let start = clamp(text_size.floor(), 1.0, 100.0);
                let reference = parsed_ref.and_then(|parsed| parsed.largest_size).map_or(start, |largest| lmax(start, largest));
                let base = move |unscaled: f64| -> f64 { if reference == start { unscaled } else { super::richtext::scaled_run(start, unscaled, reference) } };
                let drawn = move |unscaled: f64| -> f64 {
                    let pixels = rich_scaled_pixels(base(unscaled), dpi, Some(family), Some(scale));
                    if has_constraint { clamp(pixels, low_pixels, high_clamp) } else { lmax(pixels, 1.0) }
                };
                // Rich text does not pick the largest fitting size but whatever Studio's own search lands
                // on (rich_scaled_size); when that search gives up, the largest fitting size among those
                // Studio can draw (whole unscaled px N).
                let unscaled = match self.rich_scaled_size(text_size, reference, width, height, scale, dpi, &drawn, &fit_box, &measure) {
                    Some(unscaled) => unscaled,
                    None => {
                        let high_unscaled = if has_constraint {
                            lmax((high_clamp / f32r(scale)).ceil() + 2.0, 1.0)
                        } else {
                            lmax((100.0 * dpi).floor(), (high_clamp / f32r(scale)).ceil() + 2.0)
                        };
                        let best = largest_fitting(1.0, high_unscaled, |candidate| {
                            let full = measure(self, text_size, false, Some(drawn(candidate)), None, Some((candidate, reference)), false);
                            fit_box.fits(&full)
                        });
                        best
                    }
                };
                let picked = drawn(unscaled);
                scaled_from = Some((unscaled, reference));
                // Measured (2026-09-27, UI kit button labels at UIScale 0.885): the whole size N is drawn
                // from floor(unfloored) px glyphs, each quad scaled by unfloored / floor like a fractional
                // TextSize. A size clamped by a UITextSizeConstraint takes the bound's unfloored size, like
                // plain text: floor(MaxTextSize) (or floor(MinTextSize)) x multiplier x DPI (round 8,
                // fixtures/text-probe-richcap.luau: a list row's "VIEW" button, MaxTextSize 17 ->
                // 25.5 px drawn from 25 px glyphs, the "W" stroke band 27 -> 28 px wide).
                let raw = lmax(rich_scaled_pixels(base(unscaled), dpi, Some(family), Some(scale)), 1.0);
                let clamped_to = if has_constraint && raw != picked {
                    if picked == high_clamp { max_effective } else { min_effective }
                } else {
                    None
                };
                let unfloored = match clamped_to {
                    Some(effective) => effective * size_multiplier(Some(family)) * dpi,
                    None => rich_scaled_unfloored(base(unscaled), dpi, Some(family), Some(scale)),
                };
                if picked > 0.0 && unfloored.floor() == picked && unfloored - picked > 1e-6 {
                    rich_quad_size = Some(unfloored);
                }
                pixel_size = Some(picked);
                used_size = picked / (scale * dpi);
            } else {
                // Measured: the search runs over whole UIScale'd sizes (1.3x reaches 30, which no whole
                // TextSize gives), whole in the size drawn, the face's size multiplier included: a
                // LegacyArial line of 5 logical px (TextSize 3.33) in a box 5 tall (sim client 0.747, U09's
                // tiny-text probe at 1x, 1.5x and 3x). No size under 3 is kept: in a box less than 3 tall (or
                // wide enough only for less) the text takes the least size, never 2 (2 .. 2.875 px tall
                // boxes: 1, where 2 fits; the pick does not depend on the TextSize; SourceSansPro, LegacyArial and FredokaOne, height and width
                // sweeps, under UIScale 0.25 and 0.5 the same in absolute px).
                let multiplier = size_multiplier(Some(object.family));
                let fits = |engine: &mut TextEngine, line: f64| {
                    let full = measure(engine, text_size, false, None, Some(line / multiplier), None, false);
                    fit_box.fits(&full)
                };
                // (a size under 3 falls back to the least: a line 1 absolute px tall whatever the face or UIScale, LegacyArial
                // and SourceSansPro under UIScale 2 too; a UITextSizeConstraint's MinTextSize where there is one)
                let low = if min_effective.is_some() { (low_effective * multiplier + 1e-9).floor() } else { low_effective };
                let least = if min_effective.is_some() { low } else { 1.0 };
                let high = lmax((high_effective * multiplier + 1e-9).floor(), low);
                let picked = largest_fitting(low, high, |candidate| fits(self, candidate));
                let picked = if picked < 3.0 { least } else { picked };
                effective_size = Some(picked / multiplier);
                used_size = picked / multiplier / scale;
            }
        } else if let (Some(min_effective), Some(max_effective)) = (min_effective, max_effective) {
            let effective = lmax((f32r(clamp(text_size.floor(), 1.0, 100.0) * scale) + 1e-9).floor(), 1.0);
            let picked = clamp(effective, min_effective, lmax(max_effective, min_effective));
            effective_size = Some(picked);
            used_size = picked / scale;
        } else {
            used_size = text_size;
        }
        let result = measure(self, used_size, true, pixel_size, effective_size, scaled_from, false);

        // Measured: TextBounds is in absolute (UIScale-multiplied) px; BoundsX/Y stay local for sizing.
        // Plain text converts with the float32 reciprocal of the DPI scale (layout-probe-uiscaletext
        // 396/396 bit-exact); rich text divides (layout-probe-richsize 424/424).
        let (exact_x, exact_y) = if rich {
            (f32r(result.width / dpi), f32r(result.height / dpi))
        } else {
            (f32r(result.width * inverse), f32r(result.height * inverse))
        };
        // Measured (Roblox 0.747 client, 1.5x, SourceSans 17 / 18 / 26 at UIScale 0.885 / 0.9 / 1.3, box widths 1 .. 45 local
        // px, AtEnd and SplitWord: 2880 values): an unwrapped rich line cut so short that it keeps no glyph (its
        // ellipsis alone, or nothing) reports TextBounds.Y = E x UIScale, the scaled size E taken through the UIScale
        // again (13.275 for TextSize 17 at 0.885, where its line is 14.667); from the width at which the first
        // grapheme and the ellipsis fit, the line's own height. TextBounds.X is the kept text's, as before. (TextScaled
        // text is left out: not measured.)
        let cut_to_nothing = rich
            && !wrapped
            && !object.scaled
            && result.lines.len() == 1
            && result.lines[0].truncated
            && result.lines[0].glyphs.iter().all(|glyph| glyph.is_ellipsis());
        let cut_size = cut_to_nothing.then(|| {
            let (_, scaled) = super::layout::rich_size_for(used_size, dpi, Some(object.family), Some(scale), effective_size);
            f32r(scaled * f32r(scale))
        });
        let exact_y = cut_size.unwrap_or(exact_y);
        let (absolute_x, absolute_y) = (text_bounds(exact_x), text_bounds(exact_y));

        // Local (unscaled) bounds for automatic sizes: float32(bounds / UIScale), except that a whole
        // number of px that would come back below itself (float32(local x UIScale) < bounds) rounds up
        // instead (layout-probe-autorich5: 54/54 such labels).
        let local_bounds = |absolute: f64| local_bounds(absolute, scale);

        // For the renderer: glyphs are rasterized at the floored pixel size but every glyph
        // quad is drawn scaled by the unfloored size over it, about the glyph's pen point
        // (TextLayout.QuadSizeFor; fixtures/text-probe-fracsize.luau). Rich TextScaled: the unfloored size
        // of the picked whole unscaled size (above).
        let mut quad_scale = None;
        if let Some(unfloored) = rich_quad_size {
            if result.size > 0.0 {
                quad_scale = Some(unfloored / result.size);
            }
        } else if pixel_size.is_none() && result.size > 0.0 {
            let unfloored = quad_size_for(used_size, dpi, Some(object.family), Some(scale), effective_size);
            if (unfloored - result.size).abs() > 1e-6 {
                quad_scale = Some(unfloored / result.size);
            }
        }

        let effective_size = match effective_size {
            Some(picked) => picked,
            None if pixel_size.is_some() => used_size * scale,
            None => super::layout::scaled_text_size(clamp(used_size.floor(), 1.0, 100.0), scale),
        };
        let mut measured = TextMeasure {
            text_size: used_size,
            effective_size,
            pixel_scale: dpi * scale,
            absolute_x,
            absolute_y,
            bounds_x: local_bounds(absolute_x),
            bounds_y: local_bounds(absolute_y),
            fit_x: local_bounds(exact_x),
            fit_y: local_bounds(exact_y),
            cut_to_nothing,
            cut_size,
            weight: object.weight,
            style: object.style.to_string(),
            quad_scale,
            layout_fits: result.fits,
            layout: result,
            world_scale: None,
        };
        if object.scaled
            && object.billboard
            && !auto_width
            && let Some((layout, k)) = self.billboard_scaled(object, parsed_ref, width, height, scale, dpi)
        {
            // TextBounds: the scaled layout's, fractional at device scale 1 and rounded up to whole logical px at
            // others (text_bounds); TextFits stays the ScreenGui rule's (a 0.747 client: MinTextSize 30 in a 40 x 22
            // billboard label reads false while its text, ignoring the constraint, fits)
            let exact = |px: f64| f32r(px * k / dpi);
            let bounds = |px: f64| if dpi == 1.0 { exact(px) } else { text_bounds(exact(px)) };
            let (x, y) = (bounds(layout.fit_width), bounds(layout.height));
            measured = TextMeasure {
                text_size: 100.0 * k,
                effective_size: 100.0 * k * scale,
                absolute_x: x,
                absolute_y: y,
                bounds_x: local_bounds(x),
                bounds_y: local_bounds(y),
                cut_to_nothing: false,
                cut_size: None,
                quad_scale: None,
                layout,
                world_scale: Some(k),
                ..measured
            };
        }
        measured
    }

    /// A BillboardGui's TextScaled text: its layout at TextSize 100 and the factor it is drawn scaled by. Measured in a
    /// 0.747 client at device scales 1 and 1.5 (rur R11b, 32 labels of six faces beside the same labels in a
    /// ScreenGui and their text at TextSize 100): the text is laid out at TextSize 100 (whole-pixel advances, as any
    /// text at that size) and scaled by the largest factor at which it fits the box, wrapped at the box's width over
    /// the factor (no word broken) and as tall as its lines at that size (`LineHeight` apart); the factor drawn is
    /// 0.99 of that, at most 1 (TextSize 100). TextBounds are that layout scaled ("Larry" in FredokaOne, 225 px at
    /// 100, in a 60 x 17 box: 37.8675 x 16.83; "The quick brown fox jumps" in 60 x 50: three lines of 16.5); the
    /// whitespace a paragraph ends with hangs. A UITextSizeConstraint is ignored (MaxTextSize 12 in 80 x 22: 19.36).
    /// None for empty text or an empty box (the ScreenGui rule's layout stays).
    fn billboard_scaled(&mut self, object: &TextObject, parsed: Option<&super::richtext::ParsedEntry>, width: f64, height: f64, scale: f64, dpi: f64) -> Option<(Arc<TextLayout>, f64)> {
        let box_w = f32r(f32r(width * scale) * dpi);
        let box_h = f32r(f32r(height * scale) * dpi);
        if object.text.is_empty() || !(box_w > 0.0 && box_h > 0.0 && box_w.is_finite() && box_h.is_finite()) {
            return None;
        }
        // The text at TextSize 100 wrapped at `max_width` device px
        let at = |engine: &mut TextEngine, max_width: f64| {
            let params = LayoutParams {
                text: object.text,
                family: object.family,
                weight: object.weight,
                style: object.style,
                text_size: 100.0,
                pixel_scale: dpi,
                wrapped: true,
                max_width: Some(max_width),
                max_height: None,
                line_height: Some(object.line_height),
                truncate: Truncate::None,
                scale: Some(scale),
                pixel_size: None,
                effective_size: None,
                box_wrap: false,
                scaled_from: None,
                run_bounds: None,
            };
            if let Some(parsed) = parsed { engine.layout_rich_parsed(&params, parsed) } else { engine.layout_plain(&params) }
        };
        let fits = |layout: &TextLayout, k: f64| !layout.broken && layout.fit_width * k <= box_w * (1.0 + 1e-12) && layout.height * k <= box_h * (1.0 + 1e-12);
        // Scaled by k the text wraps at box_w / k: the larger k, the more lines, so the factors that fit run from 0 to
        // the largest; past the one-line height bound none does
        let mut fitting = at(self, f64::INFINITY);
        if fitting.height.is_nan() || fitting.height <= 0.0 {
            return None;
        }
        let mut low = 0.0;
        let mut high = box_h / fitting.height;
        let tallest = at(self, box_w / high);
        if fits(&tallest, high) {
            fitting = tallest;
        } else {
            for _ in 0..48 {
                let middle = (low + high) / 2.0;
                let layout = at(self, box_w / middle);
                if fits(&layout, middle) {
                    low = middle;
                    fitting = layout;
                } else {
                    high = middle;
                }
            }
        }
        // The fit, exact: the lines found bound it by their height or their widest line
        let fit = lmin(box_h / fitting.height, if fitting.fit_width > 0.0 { box_w / fitting.fit_width } else { f64::INFINITY });
        Some((fitting, lmin(1.0, 0.99 * fit)))
    }

    /// Rich TextScaled's size search (runtime/layout/init.luau RichScaledSize; round 4,
    /// tools/studio/layout-probe-richscaled2 .. 15, 50 000+ Studio labels). Studio does not take the
    /// largest size that fits: it bisects between the label's own TextSize and an estimate, over
    /// unscaled logical sizes, and whole sizes with no tried size in them are skipped:
    ///  * start S0 = floor(TextSize) (a UITextSizeConstraint does not move it, -richscaled15), or the largest
    ///    `<font size>` run's when larger (the label's own size then scales as a run does, richtext.rs `scaled_run`),
    ///    laid out at `drawn(S0 x DPI)`: S0 x DPI taken through UIScale unfloored (TM1, U09: under UIScale 1.062 an odd
    ///    TextSize's start of floor(f32(TextSize x 1.062) x 1.5) px no longer fits a box sized for floor(S0 x 1.5) px
    ///    drawn, so the search takes the fallback below and lands one size smaller: P5d's held-out probe 352 -> 408 of
    ///    408 labels, layout-probe-richscaled18 717 -> 742 of 744; at UIScale 1 nothing moves);
    ///  * estimate E = S0 x sqrt(box area / area of the start layout's TextBounds), all float32, the
    ///    start laid out in the box as the label lays it out (wrapped when TextWrapped, words that do not
    ///    fit a line broken: the TextBounds Studio reports at that size; round 7, -richscaled16/17);
    ///  * a tried size s is laid out at N = floor(f32(s x DPI) + 0.999) unscaled px, drawn at
    ///    RichScaledPixels(N) and clamped to the UITextSizeConstraint's pixel range (`drawn`), and fits
    ///    by the usual rules;
    ///  * lo = S0, hi = E; while hi fits, (lo, hi) = (hi, 2 hi - lo); then while hi - lo > 1: mid =
    ///    f32((lo + hi) / 2) replaces lo if it fits, else hi. The pick is lo's size.
    ///  * a start that does not fit (notes/text.md rounds 6 and 7; -richscaled8/10/12/14/16/17 and
    ///    fixtures/text-probe-richscaled.luau): bisect lo = 0, hi = 2 E (so E itself is tried first),
    ///    and whenever mid fits, hi also drops to S0 if it is above it.
    /// Returns lo's whole unscaled size N (drawn at `drawn(N)`).
    /// None when nothing tried fits (the caller takes the largest fitting drawable size) or when there
    /// is nothing to estimate from (empty text or box).
    #[allow(clippy::too_many_arguments)]
    fn rich_scaled_size<D, F>(&mut self, text_size: f64, start: f64, width: f64, height: f64, scale: f64, dpi: f64, drawn: &D, fit_box: &Box, measure: &F) -> Option<f64>
    where
        D: Fn(f64) -> f64,
        F: Fn(&mut TextEngine, f64, bool, Option<f64>, Option<f64>, Option<(f64, f64)>, bool) -> Arc<TextLayout>,
    {
        let area = f32r(width * height);
        if !(area > 0.0 && area < f64::INFINITY) {
            return None;
        }
        let unscaled = |size: f64| -> f64 { f32r(f32r(size * dpi) + f32r(0.999)).floor() };
        // a tried size s: laid out at its whole unscaled px N, drawn at `drawn(N)`
        let try_size = |engine: &mut TextEngine, size: f64| -> bool {
            let n = unscaled(size);
            let full = measure(engine, text_size, false, Some(drawn(n)), None, Some((n, start)), false);
            fit_box.fits(&full)
        };

        let start_n = f32r(start * dpi);
        let start_pixels = drawn(start_n);
        // The start layout's TextBounds in unscaled logical px: drawn px / (DPI x UIScale), laid out in
        // the box like the label itself (wrapped, breaking words that do not fit a line, when TextWrapped).
        let layout = measure(self, text_size, false, Some(start_pixels), None, Some((start_n, start)), false);
        let start_fits = fit_box.fits(&layout);
        let unit = f32r(dpi * f32r(scale));
        let text_area = f32r(f32r(layout.width / unit) * f32r(layout.height / unit));
        if !(text_area > 0.0) {
            return None;
        }
        if !start_fits {
            let estimate = f32r(start * f32r(f32r(area / text_area).sqrt()));
            let mut low = 0.0;
            let mut high = f32r(2.0 * estimate);
            let mut found = false;
            while high - low > 1.0 && high - low < f64::INFINITY {
                let middle = f32r((low + high) / 2.0);
                if try_size(self, middle) {
                    low = middle;
                    found = true;
                    if high > start {
                        high = start;
                    }
                } else {
                    high = middle;
                }
            }
            return if found { Some(unscaled(low)) } else { None };
        }
        let mut low = start;
        let mut high = f32r(start * f32r(f32r(area / text_area).sqrt()));
        for _ in 0..32 {
            if !try_size(self, high) {
                break;
            }
            let next = f32r(2.0 * high - low);
            low = high;
            high = next;
        }
        // (An infinite estimate, from a start layout of denormal area, is not bisected.)
        while high - low > 1.0 && high - low < f64::INFINITY {
            let middle = f32r((low + high) / 2.0);
            if try_size(self, middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        Some(unscaled(low))
    }
}

#[cfg(test)]
mod last_run_tests {
    use super::*;
    use super::super::layout::{Glyph, Line};

    /// The last line's last run of spaces and tabs, walked forward
    fn reference(layout: &TextLayout) -> f64 {
        let lines = &layout.lines;
        let start = lines.len().saturating_sub(1);
        let (mut last, mut run) = (0.0, 0.0);
        for glyph in lines[start.min(lines.len())..].iter().flat_map(|line| &line.glyphs) {
            if glyph.code == 32 || glyph.code == 9 {
                run += glyph.advance;
            } else if run > 0.0 {
                (last, run) = (run, 0.0);
            }
        }
        if run > 0.0 { run } else { last }
    }

    fn glyph(code: u32, advance: f64) -> Glyph {
        Glyph { glyph: 1, face: 0, x: 0.0, x_offset: 0.0, advance, cluster: 1, code, size: 16.0, run: 0, pen: 0.0, end: advance, offset: 0.0 }
    }

    fn line(glyphs: Vec<Glyph>, paragraph_end: bool) -> Line {
        let width: f64 = glyphs.iter().map(|g| g.advance).sum();
        let last = glyphs.len();
        Line { glyphs, width, first: 1, last, paragraph_end, split: false, truncated: false, top: 0.0, height: 16.0, default_size: 16.0 }
    }

    fn layout(lines: Vec<Line>) -> TextLayout {
        TextLayout { lines, fits: true, natural_width: 0.0, fit_width: 0.0, broken: false, width: 0.0, height: 16.0, line_height: 16.0, size: 16.0, face: None, runs: None, rich: false, dropped: 0 }
    }

    #[test]
    fn the_last_run_is_the_last_lines_last_run_of_spaces() {
        let a = |advance| glyph(b'a' as u32, advance);
        let line_sets: Vec<Vec<Line>> = vec![
            vec![],
            vec![line(vec![], true)],
            vec![line(vec![a(8.0)], true)],
            vec![line(vec![a(8.0), glyph(32, 4.0)], true)],
            vec![line(vec![a(8.0), glyph(9, 16.0)], true)],
            vec![line(vec![glyph(32, 4.0), a(8.0), glyph(32, 0.0)], true)],
            vec![line(vec![glyph(32, 4.0), a(8.0), glyph(32, 0.0), a(8.0)], true)],
            vec![line(vec![glyph(32, 4.0), glyph(32, 4.0), a(8.0), glyph(32, 3.0)], true)],
            vec![line(vec![a(8.0), glyph(32, 4.0)], true), line(vec![a(8.0)], true)],
            vec![line(vec![a(8.0), glyph(32, 4.0)], false), line(vec![a(8.0)], true)],
            vec![line(vec![a(8.0), glyph(32, 4.0)], true), line(vec![a(8.0), glyph(32, 6.0)], false), line(vec![a(8.0)], false)],
        ];
        for lines in line_sets {
            let layout = layout(lines);
            assert_eq!(last_run(&layout), reference(&layout), "{:?}", layout.lines.iter().map(|line| line.glyphs.iter().map(|g| (g.code, g.advance)).collect::<Vec<_>>()).collect::<Vec<_>>());
        }
    }
}
