# Text measurement and rendering

How `r-interface` shapes, measures (`native/src/engine/text/`), rasterizes (`native/src/glyphs.rs`), and composites (`native/src/render/text.rs`) text to match Roblox Studio. Constants are verified against `data/studio/` probes and `text-*` compare fixtures.

## Text modes

Roblox has two ways to lay out and draw text, and a server flag picks one. `r-interface` supports both:

| Mode | Roblox flag | Behavior |
|---|---|---|
| **Quarter-pixel** *(default)* | On | Lightly hinted glyphs with quarter-pixel pens up to 32 GUI px. A continuous pen accumulates exact 26.6 advances and rounds once per glyph position, so line width equals `round(pen_end) - round(pen_start)`. |
| **Whole-pixel** | Off | Fully hinted glyph bitmaps. Each glyph advance (plus kerning) rounds half-up to a whole pixel independently. Non-integer pixel sizes rasterize at the floored size and scale quads up. |

The default is what production Roblox draws. Switching modes affects `TextBounds`, line wrapping, truncation, and `TextScaled`.

- **CLI / env switch:** Pass `--text-subpixel off` (whole-pixel) or `--text-subpixel on` (quarter-pixel), or set `R_INTERFACE_TEXT_SUBPIXEL=off`. Run `r-interface doctor` to see the active mode. The web build sets it via its config `env`.
- **Which flag decides:** from 0.749, `FFlagLegacyTextSubpixelRendering2` alone; up to 0.748, `FFlagLegacyTextSubpixelRendering`. A build from 0.749 on ignores the value served for the older name, and `game:GetFastFlag("LegacyTextSubpixelRendering")` returns the newer flag's value there. `r-interface compare` reads the one the build uses and names it when the modes don't match.
- **What Roblox serves (2026-12-12):** `FFlagLegacyTextSubpixelRendering` is False for every platform that has it. `FFlagLegacyTextSubpixelRendering2` is True for the Windows and Mac clients, Windows and Mac Studio, and Android. The Windows client got it on 2026-12-02; from 2026-11-12 until then it drew whole-pixel text. iOS is served no value for the newer flag, so an iOS client uses the default compiled into it. In the Windows 0.749 engine that default is off (whole-pixel); whether iOS builds have the same one is not known. The UWP, Xbox and PlayStation settings name neither flag.

Measured on 2026-12-12 with `fixtures/text-probe-mode.luau` (pens, `TextBounds`, wrapping, truncation and `TextScaled` in BuilderSans, Gotham and SourceSans) at device scales 1, 1.5 and 2. In every row the mode named has 0 px over 2/255 and the other mode 26,261 to 67,807 px. "Older" and "newer" are the two flags above.

| Build | Where | Older flag | Newer flag | Text drawn |
|---|---|---|---|---|
| 0.750.0.7502041 | Studio, edit mode | as served | as served | quarter-pixel |
| 0.750.0.7502041 | Studio, edit mode | on or off | on | quarter-pixel |
| 0.750.0.7502041 | Studio, edit mode | on or off | off | whole-pixel |
| 0.749.0.7491426 | game client (Studio's engine, run as a client) | as served | as served | quarter-pixel |
| 0.749.0.7491426 | game client (Studio's engine, run as a client) | on or off | on | quarter-pixel |
| 0.749.0.7491426 | game client (Studio's engine, run as a client) | on or off | off | whole-pixel |
| 0.748.0.7481526 | Studio, edit mode, scale 1 only | as served | not in the build | whole-pixel |

The text and automatic-size fixtures (129) were compared in quarter-pixel mode too, with Studio 0.750 and a 0.749 client: 108 have 0 px over 2/255 at 1x, 110 at 1.5x and 112 at 2x. About half of the others are as far off in whole-pixel mode. These differ in quarter-pixel mode only: color emoji (drawn up to about half a pixel further right than Roblox draws them since 0.749), text after a tab, glyphs over 100 logical px, some text sizes in a turned `CanvasGroup`, and rich lines with a run of spaces or a tab in a larger size.

The Roblox player application, the Mac, Android and iOS clients, and a 0.750 client were not measured.

- **Maintaining both modes:** Every text fixture has goldens in both modes (`edit/<name>` and `edit/<name>@whole`), separate frozen corpora (`text-corpus.json` / `text-corpus.whole.json`), and separate Studio measurement datasets (`data/studio/` / `data/studio/whole/`). The whole-pixel datasets exist at device scales 1, 1.5, 2 and 3 (`*-1x.json` ... `*-3x.json`; phones run at 2 to 3), the quarter-pixel ones at 1.5 (and the line-gap one at 1). They were measured in a Roblox client with `FFlagTextBoundsRoundUpToLogicalPixels` off: production has it on, and a script then reads every `TextBounds` rounded up to a whole logical pixel, as `r-interface` reports it ([layout.md](layout.md#text-boxes)); the datasets keep the unrounded value that line breaks and `TextScaled` are decided on. If Roblox flips the production flag again, update `subpixel_value` in `native/src/engine/text/mod.rs` and `textSubpixel` in `cli/paths.mjs` (and `TEXT_FLAGS` there if the flag has a new name), swap the `@whole` target in `tools/engine/golden.mjs`, and re-record goldens.

## Fonts and fallback

- Local built-in fonts load from Studio's `content/fonts` (override with `R_INTERFACE_ROBLOX_CONTENT`). Cloud fonts (`rbxassetid://`) download into the asset cache. No font files ship in this repository.
- `Enum.Font` maps to Studio family files (`rbxasset://fonts/families/Arial.json` measures as Arimo, matching Studio).
- A weight or style that a family lacks is drawn with a face it has, picked as a Roblox client picks one: the family's Bold from SemiBold up, else its Regular, in the style asked, else in the other (SourceSansPro ExtraBold is its Bold though the family has Black). CSS's closest weight differs in 74 of the 810 faces of the built-in families.
- Missing glyphs fall back through: Source Sans Pro Regular → Arimo → RobloxEmoji → Twemoji → Noto script fonts → cached cloud CJK fallback.
- **Without Studio's fonts** (no Studio install, or `R_INTERFACE_ROBLOX_CONTENT` unset or naming a folder without `fonts/`), a built-in family and its Source Sans Pro fallback have no face, so text in it is not drawn. r-interface has no font of its own to stand in; a cloud font still draws once it is downloaded. Such a render says so: `summary.json`'s `missingFonts` lists the family (`scene.json`: `diagnostics.unavailableFonts`, and a `diagnostics.fonts` message), `r-interface inspect` notes each label that drew no text, and `r-interface doctor` warns about the Studio folder.
- **Emoji sequences:** Variation selectors, ZWJ, skin-tone modifiers, keycaps, and tag characters inherit the preceding code point's face so emoji ligatures shape in a single run. Default-ignorable code points have zero advance.
- **Joiners:** A ZWJ or ZWNJ forms one grapheme cluster with the character before it; when that character's face has no joiner glyph, both come from the first fallback face that has them (`A\u{200D}` is drawn with the fallback's `A`). A character after a joiner keeps the label's face unless the face lacks it (an emoji sequence).

## Metrics and shaping

- **Face sizing:** Faces scale so their `hhea` line height including line gap (`ascender - descender + lineGap`) equals `S + 1` pixels for pixel size `S` (faces with non-zero line gaps include Arimo, Ubuntu, Permanent Marker, AccanthisADFStd, Guru, and cloud fonts like Poppins).
  - Without a line gap, FreeType requests `(S + 1) * 64` in 26.6 fixed point.
  - With a line gap, it requests `floor((S + 1) * 64 * (ascender - descender) / (ascender - descender + lineGap))`.
- **Whole-pixel mode:** Each advance (including kerning) rounds half-up individually; the truncation ellipsis (`…`) uses its FreeType hinted advance.
- **Quarter-pixel mode:** Advances use 26.6 fixed point (`FT_MulFix(advance, x_scale) + GPOS/kern`). One continuous pen runs across rich-text runs, wrapped lines, and newlines, and rounds half-up at each glyph (Studio 0.746+).
- **Rich text:** Runs shape independently (no cross-run kerning). Runs next to each other with the same formatting are one run (each character in its own identical `<b>` or `<font color>` tag kerns like untagged text); a tag that only repeats the label's own value is still a run of its own. `<font size=N>` resolves to `floor(f32(f32(N * UIScale) * DPI))`, clamped to a `UITextSizeConstraint`'s range; under `TextScaled` it scales with the size picked ([layout.md](layout.md#text-boxes)). The base rich-text size round-trips through unscaled units in `f32`, which can yield 1 px smaller than plain text at identical `TextSize` (e.g., `30` at `UIScale 0.885` is 44 px rich vs. 45 px plain).
- **Rich text markup a client rejects:** The client reads the markup as XML, and where it rejects it, it shows the whole `Text` as plain text, tags and all (`ContentText` is then the source). Measured in a 0.747 client (`fixtures/text-probe-tags.luau`, 138 cases):
  - Every tag, known or not, needs a closing tag of exactly the same name, case included, or must end in `/>`. An unclosed, stray or crossed tag shows the source (`A<foo>V`, `A</foo>V`, `<b>A<foo>V</b>A</foo>`, `<B>AW</b>`).
  - Only the lowercase names format (`b`, `i`, `u`, `s`, `font`, `stroke`, `mark`, `uc`/`uppercase`, `sc`/`smallcaps`, `br`). Any other well-formed tag is dropped and its text kept (`<foo>`, `<B>`, `<UC>`).
  - `<br/>` breaks the line. `<br>` without its slash is a tag like any other: `A<br>V` shows the source, `A<br>V</br>` breaks once.
  - A name follows `<` or `</` at once and is an XML name (`<_x>`, `<a:b>`, `<foo-bar>` are tags). A `<` that starts no tag (`A < V`, `1<2`, `<1>`, `<>`, a `<` at the end) and an unclosed comment show the source; a lone `>` is text.
  - Attributes are white-space separated `name="value"` or `name='value'`, and a quoted value may hold `>`. A closing tag takes none. Names match exactly (`SIZE` is not `size`). A repeated attribute keeps its first value, and unknown ones are ignored.
  - A known attribute's value must parse, or the source shows: colours `#rrggbb`, `#rgb` or `rgb(r, g, b)` (not `red` or `FF0000`); `size` a whole number, white space and a minus sign allowed (not `22.5`, `+30`, `1e1` or `30px`); `transparency`, `thickness` and `weight` numbers (`.5` too), `weight` also its keywords; stroke `joins` `round`, `bevel` or `miter`; `face` an `Enum.Font` or shipped family. An unknown `family` falls back.
  - Entities `&lt;` `&gt;` `&amp;` `&quot;` `&apos;` and numeric ones (`&#66;`, `&#x42;`, taking the number's low byte: `&#9731;` is control character 3) are decoded. Other `&` text stays.
- **Tabs:** A tab is as wide as four spaces of its run's face and size and draws nothing; it breaks and hangs like a space. In whole-pixel mode it is four rounded space advances (FredokaOne at 24 and 1.5x: 4 x 8 px, where the four exact spaces would round to 31 px). The same holds wherever the tab sits in its line, for any alignment, in `TextBox`es, rich runs (`<font size>`) and `TextScaled` labels, which do not scale it (measured in a 0.747 client: `fixtures/text-probe-tabs.luau`).
- **Truncation ellipsis:** Starts its own pen: total width equals kept whole-pixel width + rounded ellipsis advance. (Legacy hinted-ellipsis metrics remain cached under `<state dir>/hinted`.) Truncated rich-text lines draw the ellipsis in the label's face matching the last kept glyph's size, color, and weight, while `TextBounds` stays the longest fitting prefix. A rich line cut so short that it keeps no glyph draws its lone ellipsis at `floor(TextSize * UIScale) * UIScale` logical px (the UIScale applied twice, the size its `TextBounds.Y` reports) and aligns it as a line that tall.
- **Combining marks & baselines:** Base + combining marks compose when the font contains the precomposed glyph. Line baselines come from the label's (or rich-text run's) primary face even when individual glyphs fall back to emoji or other fonts.

## Rasterization

- Uses compiled-in **FreeType 2.14.2** (`native/build.rs`, `src/glyphs/r_interface_glyph.c`) producing grayscale bitmaps at whole device pixels.
- **Glyphs over 100 logical px** (150 device px at 1.5x, 200 at 2x, 300 at 3x, 100 at 1x; `LegacyArial` at `TextSize` 68 and up: the face is sized 1.5 times the `TextSize`) are rasterized at 100 logical px and drawn on quads scaled by `size / cap` about the pen, like a fractional size, so they are soft on both axes; the line keeps the glyph's own size.
- **Synthetic bold:** Applied when requested weight >= 600 and the resolved face is < 600 via `FT_Outline_EmboldenXY(2*S, 2*S)` in 26.6 units (advances unchanged).
- **`UIStroke` on text:** FreeType stroker band with radius `floor(10 * t) / 10` px (`10 t = f32(f32(10 * thickness) * DPI)`: the thickness's tenths of a GUI px, then the device scale), at most 25.5 device px, and opacity `alpha8(1 - stroke_transparency)` (independent of `TextTransparency`).
- **Legacy `TextStroke`:** Renders glyph fills four times at diagonal offsets `(±1, ±1)` behind the fill.

### Text on a SurfaceGui

A Roblox client lays a `SurfaceGui` out at one texel per canvas pixel, rasterizes its glyphs at that size and magnifies them bilinearly with the view, while its frames stay sharp geometry. `--glyph-scale 1` ([render.md](render.md#key-options)) draws a GUI that way at any `--scale`: the layout, line breaks, `TextBounds` and glyph rasters are those of device scale 1, and each text's composited layer is magnified to `--scale`. Measured in a 0.747 client at 6, 12 and 15 device pixels a canvas pixel: the rows of `HIl|Ag` at `TextSize` 4 to 12 and of right, centred and left-aligned SourceSans, Arial and SourceSansBold labels match within 0.034 rms of white, where the text drawn at the view's scale is 0.26 to 0.29 off. `BillboardGui`s are not measured.

### TextScaled in a BillboardGui

In a `BillboardGui` (a `ScreenGui` with `RInterfaceWorldGui` = `"BillboardGui"`, [render.md](render.md#world-guis)) a client
sizes `TextScaled` text its own way. Measured in a 0.747 client at device scales 1 and 1.5 on 32 labels of six faces,
beside the same labels in a `ScreenGui`:

- The text is laid out at `TextSize` 100 (whole-pixel advances, as any text at that size) and scaled by the largest
  factor at which it fits the box: wrapped at the box's width over the factor, no word broken, its lines `LineHeight`
  apart as tall as the box. The factor drawn is 0.99 of that, at most 1 (`TextSize` 100). FredokaOne "Larry", 225 px at
  100, in a 60 x 17 box is drawn at 16.83; "The quick brown fox jumps" in 60 x 50 as three lines of 16.5.
- A `UITextSizeConstraint` is ignored (`MaxTextSize` 12 in an 80 x 22 box: 19.36).
- `TextBounds` are the scaled layout's, with the whitespace that ends a paragraph hanging: fractional at device scale 1
  (37.8675 x 16.83), rounded up to whole logical px at others. `TextFits` keeps the `ScreenGui` rule's.
- Each glyph stands at its 100 px pen times the factor, at quarter pixels, rasterized without hinting at its scaled size.
  The client's glyphs are softer still (a distance field's edges), and r-interface does not match that.

A `SurfaceGui`'s `TextScaled` text keeps the whole sizes of a `ScreenGui`.

## Placement and compositing

- **Line start:** Content alignment anchor snaps half-up, and up from 0.001 GUI px below the half (the anchor plus 0.001 in GUI px, scaled back, in float32): `Left = round(x)`, `Right = round(x + w) - width`, `Center = round(x + w/2) - floor(width/2)`. Rich text aligns its width floored to whole logical px (`L = floor(width / DPI) * DPI`: `Right = round(x + w) - floor(L)`, `Center = round(x + w/2) - floor(L/2)`), so at 1.5x a width that is not a multiple of 3 px starts 1 px further right, at 2x an odd right-aligned one, at 3x up to 2 px; a truncated rich line floors its kept text and its ellipsis apart.
- **Line tops:** An unrotated line's top lands on a whole device pixel as a line's start does: half-up, and up from 0.001 GUI px below the half (the top plus 0.001 in GUI px, scaled back, in float32; `fixtures/text-probe-toptie2.luau` at 1x to 3x). At a `LineHeight` other than 1, line `k` starts at the text block's whole pixel plus `floor(k * height * LineHeight)`, the product taken in float32 (rotated text keeps exact tops).
- **Glyph positions:** Placed at `line_pen + prior_advances` along the line baseline (determined by the largest pixel size on the line, shared by fallback glyphs and `<font size>` runs; in rich text a run of only whitespace counts too, such as a tab or spaces in a larger `<font size>`: `fixtures/text-probe-richspace.luau`).
- **Rotated & fractional text:** Rotated text skips pen/line-top rounding and rotates upright bitmaps around the label center with 8-bit bilinear resampling. Each rotated glyph quad has hard edges, as a GPU rasterizer draws a quad: the glyph's 1 px transparent border keeps the outside empty. Text in a rotated `CanvasGroup` is drawn the same way into the group's texture: unrounded pens and line top, glyphs resampled there (once, also in a resampled texture). Fractional text sizes (rich text under certain `UIScale`s) draw floored-size bitmaps scaled by `unfloored / floored` around each glyph's pen point. Rotated synthetic italic draws the upright bitmap under the skew and the rotation (resampled once), leaning by the exact skew rather than whole pixels. A label that clips its own text under a rotated ancestor cuts it by its axis-aligned `AbsolutePosition`/`AbsoluteSize` box and keeps the pixels whose centres lie inside.
- **Draw order:** `<mark>` highlights → `UIStroke` → rich `<stroke>` → legacy `TextStroke` → glyph fills → `<u>` / `<s>` decorations. A `UIShadow` of `Mode = Text` draws between the highlights and the rest.
- **Blending:** Straight alpha per glyph quad: `A = gpu8(g/255 * alpha8(1 - TextTransparency)/255)`, blended with `round((c * A + D * (255 - A)) / 255)` ([images.md](images.md)). An unrotated label's quads are drawn as one layer that keeps each pixel's colour and `A` and blends that way, so a pixel under one glyph is exact; where glyphs overlap (synthetic italic, strokes under fills) Studio blends them one after the other in 8 bits and the layer stays within a level of that.
- **`<u>` and `<s>`:** Whole-pixel rects of thickness `ceil(S / DPI / 20)` logical px; underline aligns to the bottom rows of the run box, strikethrough starts at `ceil(S / 2) + 1`.
- **`UIGradient` on text:** Evaluates across the label's rect per texel ([images.md](images.md#uigradient)), also tinting strokes that don't have their own gradient.

Fixtures: `text-raster`, `text-probe-blend`, `text-probe-rich`, `text-probe-decor*`, `text-probe-synth`, `text-probe-rotate`, `text-probe-groupturned*`, `text-probe-gradient*`, `text-probe-uiscale`, `layout-textpen*`, `layout-truncate*`, `text-probe-runs`, `text-probe-tie-size`, `text-probe-richtrunc`, `text-probe-richwrap-trunc*`, `text-probe-linepitch`.
