//! Port of runtime/text/opentype.luau: a minimal OpenType reader (head/hhea/OS2/hmtx metrics, cmap
//! formats 0/4/6/12, GDEF glyph classes) and the GSUB/GPOS lookups Roblox's HarfBuzz shaping uses for
//! simple scripts (single + ligature substitution, pair kerning, extension lookups, legacy `kern`).
//!
//! Every read is bounds checked like `buffer.readu8`: an out-of-range read fails the parse (the Luau
//! `pcall` in `Fonts.LoadFile` / `LayoutLookups`).

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Mutex, OnceLock};

/// Multiplicative hasher for integer keys (glyph ids, code points).
#[derive(Default, Clone, Copy)]
pub struct IntHasher(u64);

impl Hasher for IntHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0.rotate_left(5) ^ byte as u64).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.0 = (value as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.0 = value.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (value >> 29);
    }
}

pub type IntMap<K, V> = HashMap<K, V, BuildHasherDefault<IntHasher>>;

type Read<T> = Result<T, ()>;

#[inline]
fn u8_at(data: &[u8], offset: usize) -> Read<u32> {
    data.get(offset).map(|&byte| byte as u32).ok_or(())
}

#[inline]
fn u16_at(data: &[u8], offset: usize) -> Read<u32> {
    Ok(u8_at(data, offset)? * 256 + u8_at(data, offset + 1)?)
}

#[inline]
fn i16_at(data: &[u8], offset: usize) -> Read<i32> {
    let value = u16_at(data, offset)? as i32;
    Ok(if value >= 32768 { value - 65536 } else { value })
}

#[inline]
fn u32_at(data: &[u8], offset: usize) -> Read<u32> {
    Ok(u16_at(data, offset)? * 65536 + u16_at(data, offset + 2)?)
}

#[inline]
fn tag_at(data: &[u8], offset: usize) -> Read<[u8; 4]> {
    let bytes = data.get(offset..offset + 4).ok_or(())?;
    Ok([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// A signed offset sum as the Luau code computes it (offsets never go negative in practice).
#[inline]
fn at(base: usize, delta: u32) -> usize {
    base + delta as usize
}

// Coverage / ClassDef

fn read_coverage(data: &[u8], offset: usize) -> Read<IntMap<u32, u32>> {
    let mut result = IntMap::default();
    let format = u16_at(data, offset)?;
    if format == 1 {
        let count = u16_at(data, offset + 2)? as usize;
        for index in 0..count {
            result.insert(u16_at(data, offset + 4 + index * 2)?, index as u32);
        }
    } else if format == 2 {
        let count = u16_at(data, offset + 2)? as usize;
        for index in 0..count {
            let record = offset + 4 + index * 6;
            let start = u16_at(data, record)?;
            let finish = u16_at(data, record + 2)?;
            let start_coverage = u16_at(data, record + 4)?;
            for glyph in start..=finish {
                result.insert(glyph, start_coverage + glyph - start);
            }
        }
    }
    Ok(result)
}

fn read_class_def(data: &[u8], offset: usize) -> Read<IntMap<u32, u32>> {
    let mut result = IntMap::default();
    let format = u16_at(data, offset)?;
    if format == 1 {
        let start_glyph = u16_at(data, offset + 2)?;
        let count = u16_at(data, offset + 4)? as usize;
        for index in 0..count {
            let class = u16_at(data, offset + 6 + index * 2)?;
            if class != 0 {
                result.insert(start_glyph + index as u32, class);
            }
        }
    } else if format == 2 {
        let count = u16_at(data, offset + 2)? as usize;
        for index in 0..count {
            let record = offset + 4 + index * 6;
            let start = u16_at(data, record)?;
            let finish = u16_at(data, record + 2)?;
            let class = u16_at(data, record + 4)?;
            if class != 0 {
                for glyph in start..=finish {
                    result.insert(glyph, class);
                }
            }
        }
    }
    Ok(result)
}

// ValueRecord (GPOS)

fn value_record_size(format: u32) -> usize {
    (0..8).filter(|bit| format & (1 << bit) != 0).count() * 2
}

/// XPlacement and XAdvance of a value record.
fn read_value_record(data: &[u8], offset: usize, format: u32) -> Read<(i32, i32)> {
    let mut placement = 0;
    let mut advance = 0;
    let mut cursor = offset;
    if format & 0x1 != 0 {
        placement = i16_at(data, cursor)?;
        cursor += 2;
    }
    if format & 0x2 != 0 {
        cursor += 2;
    }
    if format & 0x4 != 0 {
        advance = i16_at(data, cursor)?;
    }
    Ok((placement, advance))
}

// Layout tables

struct Subtable {
    kind: u32,
    offset: usize,
}

struct Lookup {
    flag: u32,
    subtables: Vec<Subtable>,
    parsed: OnceLock<Vec<Parsed>>,
}

enum Parsed {
    None,
    Single(SingleSubst),
    Ligature(LigatureSubst),
    Pair(PairPos),
}

struct SingleSubst {
    coverage: IntMap<u32, u32>,
    delta: Option<i32>,
    substitutes: Vec<u32>,
}

struct Ligature {
    glyph: u32,
    components: Vec<u32>,
}

struct LigatureSubst {
    coverage: IntMap<u32, u32>,
    sets: Vec<Vec<Ligature>>,
}

struct PairPos {
    coverage: IntMap<u32, u32>,
    format: u32,
    /// Format 1: per coverage index, second glyph -> (Advance1, Placement1, Advance2, Placement2).
    sets: Vec<IntMap<u32, [i32; 4]>>,
    class_def1: IntMap<u32, u32>,
    class_def2: IntMap<u32, u32>,
    class1_count: u32,
    class2_count: u32,
    records: usize,
    format1: u32,
    format2: u32,
    size1: usize,
    size2: usize,
}

fn read_lookups(data: &[u8], table_offset: usize, is_gpos: bool) -> Read<Vec<Lookup>> {
    let list = at(table_offset, u16_at(data, table_offset + 8)?);
    let count = u16_at(data, list)? as usize;
    let mut lookups = Vec::with_capacity(count);
    for index in 0..count {
        let lookup_offset = at(list, u16_at(data, list + 2 + index * 2)?);
        let lookup_type = u16_at(data, lookup_offset)?;
        let flag = u16_at(data, lookup_offset + 2)?;
        let sub_count = u16_at(data, lookup_offset + 4)? as usize;
        let mut subtables = Vec::with_capacity(sub_count);
        for sub in 0..sub_count {
            let mut sub_offset = at(lookup_offset, u16_at(data, lookup_offset + 6 + sub * 2)?);
            let mut kind = lookup_type;
            let extension = if is_gpos { 9 } else { 7 };
            if kind == extension {
                kind = u16_at(data, sub_offset + 2)?;
                sub_offset = at(sub_offset, u32_at(data, sub_offset + 4)?);
            }
            subtables.push(Subtable { kind, offset: sub_offset });
        }
        if flag & 0x10 != 0 {
            u16_at(data, lookup_offset + 6 + sub_count * 2)?;
        }
        lookups.push(Lookup { flag, subtables, parsed: OnceLock::new() });
    }
    Ok(lookups)
}

/// Sorted lookup indices enabled by `features` for the script (DFLT when the script is absent).
fn read_feature_lookups(data: &[u8], table_offset: usize, features: &[&[u8; 4]], script_tag: &[u8; 4]) -> Read<Vec<u32>> {
    let script_list = at(table_offset, u16_at(data, table_offset + 4)?);
    let feature_list = at(table_offset, u16_at(data, table_offset + 6)?);

    let script_count = u16_at(data, script_list)? as usize;
    let mut chosen = None;
    let mut fallback = None;
    for index in 0..script_count {
        let record = script_list + 2 + index * 6;
        let tag = tag_at(data, record)?;
        let offset = at(script_list, u16_at(data, record + 4)?);
        if &tag == script_tag {
            chosen = Some(offset);
        } else if &tag == b"DFLT" {
            fallback = Some(offset);
        } else if &tag == b"latn" && fallback.is_none() {
            fallback = Some(offset);
        }
    }
    let Some(script) = chosen.or(fallback) else {
        return Ok(Vec::new());
    };

    let default_lang_sys = u16_at(data, script)?;
    if default_lang_sys == 0 {
        return Ok(Vec::new());
    }
    let lang_sys = at(script, default_lang_sys);

    let feature_count = u16_at(data, feature_list)?;
    let mut enabled: Vec<u32> = Vec::new();
    let add_feature = |feature_index: u32, enabled: &mut Vec<u32>| -> Read<()> {
        if feature_index >= feature_count {
            return Ok(());
        }
        let record = feature_list + 2 + feature_index as usize * 6;
        let tag = tag_at(data, record)?;
        if !features.iter().any(|feature| **feature == tag) {
            return Ok(());
        }
        let feature_offset = at(feature_list, u16_at(data, record + 4)?);
        let lookup_count = u16_at(data, feature_offset + 2)? as usize;
        for lookup in 0..lookup_count {
            enabled.push(u16_at(data, feature_offset + 4 + lookup * 2)?);
        }
        Ok(())
    };

    let required = u16_at(data, lang_sys + 2)?;
    if required != 0xFFFF {
        add_feature(required, &mut enabled)?;
    }
    let count = u16_at(data, lang_sys + 4)? as usize;
    for index in 0..count {
        let feature = u16_at(data, lang_sys + 6 + index * 2)?;
        add_feature(feature, &mut enabled)?;
    }
    enabled.sort_unstable();
    enabled.dedup();
    Ok(enabled)
}

// Font loading

#[derive(Clone, Copy, Debug)]
enum CmapRangeKind {
    /// Format 4 with range_offset == 0: glyph = (code + delta) mod 65536, unmapped if 0.
    DeltaMod16(i32),
    /// Format 12: glyph = start_glyph + (code - start).
    Linear(u32),
    /// Formats 0, 4 (indexed), 6: glyph_ids[offset + (code - start)], unmapped if 0.
    Table(u32),
}

#[derive(Clone, Copy, Debug)]
struct CmapRange {
    start: u32,
    end: u32,
    kind: CmapRangeKind,
}

const UNMAPPED: u32 = u32::MAX;

/// Compact OpenType cmap representation: O(1) array for ASCII (0..128) and sorted range slices
/// for non-ASCII codepoints instead of exploding every codepoint into a hash table.
#[derive(Debug)]
pub struct CompactCmap {
    ascii: [u32; 128],
    ranges: Box<[CmapRange]>,
    glyph_ids: Box<[u32]>,
    /// Fallback only when a non-standard font has overlapping or unsorted segments.
    overflow: Option<Box<IntMap<u32, u32>>>,
}

impl Default for CompactCmap {
    fn default() -> Self {
        Self {
            ascii: [UNMAPPED; 128],
            ranges: Box::new([]),
            glyph_ids: Box::new([]),
            overflow: None,
        }
    }
}

impl CompactCmap {
    #[inline]
    pub fn lookup(&self, code: u32) -> Option<u32> {
        if let Some(map) = &self.overflow {
            return map.get(&code).copied();
        }
        if code < 128 {
            let g = self.ascii[code as usize];
            return (g != UNMAPPED).then_some(g);
        }
        let idx = self.ranges.partition_point(|r| r.end < code);
        let range = self.ranges.get(idx)?;
        if code < range.start {
            return None;
        }
        match range.kind {
            CmapRangeKind::DeltaMod16(delta) => {
                let g = (code as i32 + delta).rem_euclid(65536) as u32;
                (g != 0).then_some(g)
            }
            CmapRangeKind::Linear(start_glyph) => Some(start_glyph.wrapping_add(code - range.start)),
            CmapRangeKind::Table(offset) => {
                let g = self.glyph_ids[offset as usize + (code - range.start) as usize];
                (g != 0).then_some(g)
            }
        }
    }

    #[inline]
    pub fn get(&self, code: &u32) -> Option<u32> {
        self.lookup(*code)
    }

    #[inline]
    pub fn contains_key(&self, code: &u32) -> bool {
        self.lookup(*code).is_some()
    }

    /// Approximate heap bytes occupied by this cmap (for tests & memory diagnostics).
    pub fn heap_bytes(&self) -> usize {
        self.ranges.len() * std::mem::size_of::<CmapRange>()
            + self.glyph_ids.len() * std::mem::size_of::<u32>()
            + self.overflow.as_ref().map_or(0, |m| m.capacity() * 12)
    }
}

fn build_compact_cmap(ranges: Vec<CmapRange>, glyph_ids: Vec<u32>) -> CompactCmap {
    let mut ascii = [UNMAPPED; 128];
    let mut non_ascii: Vec<CmapRange> = Vec::with_capacity(ranges.len());
    let mut sorted_disjoint = true;
    let mut last_end: Option<u32> = None;

    for range in &ranges {
        if range.start > range.end {
            continue;
        }
        if let Some(prev_end) = last_end {
            if range.start <= prev_end {
                sorted_disjoint = false;
                break;
            }
        }
        last_end = Some(range.end);
        // Populate ASCII fast table for any portion in 0..128
        if range.start < 128 {
            let hi = range.end.min(127);
            for code in range.start..=hi {
                let glyph = match range.kind {
                    CmapRangeKind::DeltaMod16(delta) => {
                        let g = (code as i32 + delta).rem_euclid(65536) as u32;
                        if g != 0 { g } else { UNMAPPED }
                    }
                    CmapRangeKind::Linear(start_glyph) => start_glyph.wrapping_add(code - range.start),
                    CmapRangeKind::Table(offset) => {
                        let g = glyph_ids[offset as usize + (code - range.start) as usize];
                        if g != 0 { g } else { UNMAPPED }
                    }
                };
                if glyph != UNMAPPED {
                    ascii[code as usize] = glyph;
                }
            }
        }
        if range.end >= 128 {
            if range.start < 128 {
                let shift = 128 - range.start;
                let kind = match range.kind {
                    CmapRangeKind::DeltaMod16(delta) => CmapRangeKind::DeltaMod16(delta),
                    CmapRangeKind::Linear(start_glyph) => CmapRangeKind::Linear(start_glyph.wrapping_add(shift)),
                    CmapRangeKind::Table(offset) => CmapRangeKind::Table(offset + shift),
                };
                non_ascii.push(CmapRange { start: 128, end: range.end, kind });
            } else {
                non_ascii.push(*range);
            }
        }
    }

    if sorted_disjoint {
        return CompactCmap {
            ascii,
            ranges: non_ascii.into_boxed_slice(),
            glyph_ids: glyph_ids.into_boxed_slice(),
            overflow: None,
        };
    }

    // Rare fallback for overlapping/unsorted cmap segments: exact last-write-wins IntMap semantics.
    let mut map = IntMap::default();
    for range in &ranges {
        if range.start > range.end {
            continue;
        }
        for code in range.start..=range.end {
            match range.kind {
                CmapRangeKind::DeltaMod16(delta) => {
                    let g = (code as i32 + delta).rem_euclid(65536) as u32;
                    if g != 0 {
                        map.insert(code, g);
                    }
                }
                CmapRangeKind::Linear(start_glyph) => {
                    map.insert(code, start_glyph.wrapping_add(code - range.start));
                }
                CmapRangeKind::Table(offset) => {
                    let g = glyph_ids[offset as usize + (code - range.start) as usize];
                    if g != 0 {
                        map.insert(code, g);
                    }
                }
            }
        }
    }
    CompactCmap {
        ascii: [UNMAPPED; 128],
        ranges: Box::new([]),
        glyph_ids: Box::new([]),
        overflow: Some(Box::new(map)),
    }
}

fn parse_cmap(data: &[u8], offset: usize) -> Read<CompactCmap> {
    let count = u16_at(data, offset + 2)? as usize;
    let mut best = None;
    let mut best_score = -1;
    for index in 0..count {
        let record = offset + 4 + index * 8;
        let platform = u16_at(data, record)?;
        let encoding = u16_at(data, record + 2)?;
        let sub_offset = at(offset, u32_at(data, record + 4)?);
        let format = u16_at(data, sub_offset)?;
        let score = if platform == 3 && encoding == 10 && format == 12 {
            5
        } else if platform == 0 && (encoding == 4 || encoding == 6) && format == 12 {
            4
        } else if platform == 3 && encoding == 1 && format == 4 {
            3
        } else if platform == 0 && format == 4 {
            2
        } else if platform == 3 && encoding == 0 {
            1
        } else if format == 0 || format == 6 {
            0
        } else {
            -1
        };
        if score > best_score {
            best = Some(sub_offset);
            best_score = score;
        }
    }

    let Some(best) = best else {
        return Ok(CompactCmap::default());
    };

    let mut ranges: Vec<CmapRange> = Vec::new();
    let mut glyph_ids: Vec<u32> = Vec::new();
    let format = u16_at(data, best)?;
    if format == 4 {
        let seg_count = (u16_at(data, best + 6)? / 2) as usize;
        let end_codes = best + 14;
        let start_codes = end_codes + seg_count * 2 + 2;
        let id_deltas = start_codes + seg_count * 2;
        let id_range_offsets = id_deltas + seg_count * 2;
        ranges.reserve(seg_count);
        for segment in 0..seg_count {
            let end_code = u16_at(data, end_codes + segment * 2)?;
            let start_code = u16_at(data, start_codes + segment * 2)?;
            let delta = i16_at(data, id_deltas + segment * 2)?;
            let range_offset_position = id_range_offsets + segment * 2;
            let range_offset = u16_at(data, range_offset_position)?;
            if start_code == 0xFFFF || start_code > end_code {
                continue;
            }
            if range_offset == 0 {
                ranges.push(CmapRange {
                    start: start_code,
                    end: end_code,
                    kind: CmapRangeKind::DeltaMod16(delta),
                });
            } else {
                let table_off = glyph_ids.len() as u32;
                let len = (end_code - start_code) as usize + 1;
                glyph_ids.reserve(len);
                for code in start_code..=end_code {
                    let glyph_offset = range_offset_position + range_offset as usize + (code - start_code) as usize * 2;
                    let raw = u16_at(data, glyph_offset)?;
                    let glyph = if raw != 0 { (raw as i32 + delta).rem_euclid(65536) as u32 } else { 0 };
                    glyph_ids.push(glyph);
                }
                ranges.push(CmapRange {
                    start: start_code,
                    end: end_code,
                    kind: CmapRangeKind::Table(table_off),
                });
            }
        }
    } else if format == 12 {
        // The groups are 12 bytes each after a 16-byte header: a count the subtable's own length or the bytes that
        // are left cannot hold is a broken table (FreeType's tt_cmap12_validate refuses it too), and nothing is set
        // aside for it (a cut-off font claiming 4 billion groups would ask for tens of gigabytes)
        let length = u32_at(data, best + 4)? as u64;
        let groups = u32_at(data, best + 12)? as u64;
        let room = length.min((data.len() as u64).saturating_sub(best as u64));
        if room < 16 || groups * 12 > room - 16 {
            return Err(());
        }
        let groups = groups as usize;
        ranges.reserve(groups);
        for group in 0..groups {
            let record = best + 16 + group * 12;
            let start = u32_at(data, record)? as u64;
            let mut finish = u32_at(data, record + 4)? as u64;
            let start_glyph = u32_at(data, record + 8)? as u64;
            if finish > start && finish - start > 200000 {
                finish = start + 200000;
            }
            if start <= finish {
                ranges.push(CmapRange {
                    start: start as u32,
                    end: finish as u32,
                    kind: CmapRangeKind::Linear(start_glyph as u32),
                });
            }
        }
    } else if format == 6 {
        let first = u16_at(data, best + 6)?;
        let count = u16_at(data, best + 8)? as usize;
        if count > 0 {
            let table_off = glyph_ids.len() as u32;
            glyph_ids.reserve(count);
            for index in 0..count {
                glyph_ids.push(u16_at(data, best + 10 + index * 2)?);
            }
            ranges.push(CmapRange {
                start: first,
                end: first + count as u32 - 1,
                kind: CmapRangeKind::Table(table_off),
            });
        }
    } else if format == 0 {
        let table_off = glyph_ids.len() as u32;
        glyph_ids.reserve(256);
        for code in 0..=255usize {
            glyph_ids.push(u8_at(data, best + 6 + code)?);
        }
        ranges.push(CmapRange {
            start: 0,
            end: 255,
            kind: CmapRangeKind::Table(table_off),
        });
    }
    Ok(build_compact_cmap(ranges, glyph_ids))
}

struct LayoutTable {
    enabled: Vec<u32>,
    lookups: Vec<Lookup>,
}

pub struct Font {
    pub data: std::sync::Arc<[u8]>,
    sha256: OnceLock<String>,
    tables: HashMap<[u8; 4], (usize, usize)>,
    pub units_per_em: f64,
    pub ascender: f64,
    pub descender: f64,
    pub line_gap: f64,
    pub typo_ascender: f64,
    pub typo_descender: f64,
    pub win_ascent: f64,
    pub win_descent: f64,
    pub num_glyphs: u32,
    pub advances: Vec<i32>,
    pub left_bearings: Vec<i32>,
    pub cmap: CompactCmap,
    glyph_classes: Option<IntMap<u32, u32>>,
    pub is_cff: bool,
    pub name: String,
    gsub: OnceLock<LayoutTable>,
    gpos: OnceLock<LayoutTable>,
    gsub_extra: Mutex<HashMap<String, std::sync::Arc<Vec<u32>>>>,
    legacy_kern: OnceLock<Vec<IntMap<u64, i32>>>,
}

impl std::fmt::Debug for Font {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Font").field("name", &self.name).finish()
    }
}

/// One shaped glyph: advance and x offset in font units.
#[derive(Clone, Copy, Debug)]
pub struct GlyphInfo {
    pub glyph: u32,
    pub cluster: u32,
    pub advance: i64,
    pub x_offset: i64,
    /// A `kern` table pair's value in font units, on the pair's first glyph and on its second: the pair is
    /// scaled whole and then halved (layout.rs `shape_paragraph`), so it is not in `advance` or `x_offset`.
    pub kern: [i64; 2],
}

const DEFAULT_GSUB: [&[u8; 4]; 8] = [b"ccmp", b"locl", b"rlig", b"liga", b"clig", b"calt", b"rclt", b"rvrn"];
const DEFAULT_GPOS: [&[u8; 4]; 4] = [b"kern", b"mark", b"mkmk", b"dist"];

impl Font {
    /// `OpenType.Parse`; Err when a read falls outside the file or a required table is missing.
    pub fn parse(data: Vec<u8>, name: &str) -> Result<Font, String> {
        Self::parse_inner(data, name).map_err(|message| format!("failed to parse font {name}: {message}"))
    }

    fn parse_inner(data: Vec<u8>, name: &str) -> Result<Font, String> {
        let oob = |_| "buffer access out of bounds".to_string();
        let sfnt = tag_at(&data, 0).map_err(oob)?;
        let table_count = u16_at(&data, 4).map_err(oob)? as usize;
        let mut tables = HashMap::new();
        for index in 0..table_count {
            let record = 12 + index * 16;
            let tag = tag_at(&data, record).map_err(oob)?;
            let offset = u32_at(&data, record + 8).map_err(oob)? as usize;
            let length = u32_at(&data, record + 12).map_err(oob)? as usize;
            tables.insert(tag, (offset, length));
        }
        let head = tables.get(b"head").ok_or("font has no head table")?.0;
        let hhea = tables.get(b"hhea").ok_or("font has no hhea table")?.0;
        let maxp = tables.get(b"maxp").ok_or("font has no maxp table")?.0;
        let hmtx = tables.get(b"hmtx").ok_or("font has no hmtx table")?.0;

        let read = || -> Read<Font> {
            let mut font = Font {
                units_per_em: u16_at(&data, head + 18)? as f64,
                ascender: i16_at(&data, hhea + 4)? as f64,
                descender: i16_at(&data, hhea + 6)? as f64,
                line_gap: i16_at(&data, hhea + 8)? as f64,
                typo_ascender: 0.0,
                typo_descender: 0.0,
                win_ascent: 0.0,
                win_descent: 0.0,
                num_glyphs: u16_at(&data, maxp + 4)?,
                advances: Vec::new(),
                left_bearings: Vec::new(),
                cmap: CompactCmap::default(),
                glyph_classes: None,
                is_cff: &sfnt == b"OTTO",
                name: name.to_string(),
                tables: HashMap::new(),
                data: std::sync::Arc::from([]),
                sha256: OnceLock::new(),
                gsub: OnceLock::new(),
                gpos: OnceLock::new(),
                gsub_extra: Mutex::new(HashMap::new()),
                legacy_kern: OnceLock::new(),
            };
            if let Some(&(os2, _)) = tables.get(b"OS/2") {
                font.typo_ascender = i16_at(&data, os2 + 68)? as f64;
                font.typo_descender = i16_at(&data, os2 + 70)? as f64;
                font.win_ascent = u16_at(&data, os2 + 74)? as f64;
                font.win_descent = u16_at(&data, os2 + 76)? as f64;
            }
            let number_of_h_metrics = u16_at(&data, hhea + 34)? as usize;
            let glyphs = font.num_glyphs as usize;
            font.advances.reserve(glyphs);
            font.left_bearings.reserve(glyphs);
            let mut last_advance = 0;
            for glyph in 0..glyphs {
                if glyph < number_of_h_metrics {
                    last_advance = u16_at(&data, hmtx + glyph * 4)? as i32;
                    font.advances.push(last_advance);
                    font.left_bearings.push(i16_at(&data, hmtx + glyph * 4 + 2)?);
                } else {
                    font.advances.push(last_advance);
                    font.left_bearings.push(i16_at(&data, hmtx + number_of_h_metrics * 4 + (glyph - number_of_h_metrics) * 2)?);
                }
            }
            if let Some(&(cmap, _)) = tables.get(b"cmap") {
                font.cmap = parse_cmap(&data, cmap)?;
            }
            if let Some(&(gdef, _)) = tables.get(b"GDEF") {
                let class_offset = u16_at(&data, gdef + 4)?;
                if class_offset != 0 {
                    font.glyph_classes = Some(read_class_def(&data, at(gdef, class_offset))?);
                }
                let mark_offset = u16_at(&data, gdef + 10)?;
                if mark_offset != 0 {
                    read_class_def(&data, at(gdef, mark_offset))?;
                }
            }
            Ok(font)
        };
        let mut font = read().map_err(oob)?;
        font.tables = tables;
        font.data = std::sync::Arc::from(data);
        Ok(font)
    }

    /// Cached SHA-256 hex digest of this font's raw bytes (avoids re-reading / re-hashing in hinted.rs).
    pub fn sha256(&self) -> &str {
        self.sha256.get_or_init(|| super::hinted::sha256_hex(&self.data))
    }

    #[inline]
    pub fn has_glyph(&self, code: u32) -> bool {
        self.cmap.contains_key(&code)
    }

    /// `Font.Advances[glyph] or 0`.
    #[inline]
    pub fn advance(&self, glyph: u32) -> i64 {
        self.advances.get(glyph as usize).copied().unwrap_or(0) as i64
    }

    fn table(&self, tag: &[u8; 4]) -> Option<usize> {
        self.tables.get(tag).map(|entry| entry.0)
    }

    #[inline]
    fn skipped(&self, glyph: u32, flag: u32) -> bool {
        let Some(classes) = &self.glyph_classes else {
            return false;
        };
        match classes.get(&glyph) {
            Some(1) => flag & 0x2 != 0,
            Some(2) => flag & 0x4 != 0,
            Some(3) => flag & 0x8 != 0,
            _ => false,
        }
    }

    fn layout_table(&self, gpos: bool) -> &LayoutTable {
        let cell = if gpos { &self.gpos } else { &self.gsub };
        cell.get_or_init(|| {
            let tag = if gpos { b"GPOS" } else { b"GSUB" };
            let Some(offset) = self.table(tag) else {
                return LayoutTable { enabled: Vec::new(), lookups: Vec::new() };
            };
            let features: &[&[u8; 4]] = if gpos { &DEFAULT_GPOS } else { &DEFAULT_GSUB };
            let result = read_lookups(&self.data, offset, gpos)
                .and_then(|lookups| Ok((lookups, read_feature_lookups(&self.data, offset, features, b"latn")?)));
            match result {
                Ok((lookups, enabled)) => LayoutTable { enabled, lookups },
                Err(()) => LayoutTable { enabled: Vec::new(), lookups: Vec::new() },
            }
        })
    }

    fn extra_gsub_lookups(&self, extra: &[&str]) -> std::sync::Arc<Vec<u32>> {
        let mut key: Vec<&str> = extra.to_vec();
        key.sort_unstable();
        key.dedup();
        let cache_key = key.join(",");
        let mut cache = self.gsub_extra.lock().unwrap();
        if let Some(found) = cache.get(&cache_key) {
            return found.clone();
        }
        let mut features: Vec<[u8; 4]> = DEFAULT_GSUB.iter().map(|tag| **tag).collect();
        for tag in &key {
            let bytes = tag.as_bytes();
            if bytes.len() == 4 {
                features.push([bytes[0], bytes[1], bytes[2], bytes[3]]);
            }
        }
        let refs: Vec<&[u8; 4]> = features.iter().collect();
        let enabled = match self.table(b"GSUB") {
            Some(offset) => read_feature_lookups(&self.data, offset, &refs, b"latn").unwrap_or_default(),
            None => Vec::new(),
        };
        let enabled = std::sync::Arc::new(enabled);
        cache.insert(cache_key, enabled.clone());
        enabled
    }

    fn parsed<'a>(&self, lookup: &'a Lookup, gpos: bool) -> &'a [Parsed] {
        lookup.parsed.get_or_init(|| {
            lookup
                .subtables
                .iter()
                .map(|sub| {
                    let parsed = match (gpos, sub.kind) {
                        (false, 1) => parse_single_subst(&self.data, sub.offset).map(Parsed::Single),
                        (false, 4) => parse_ligature_subst(&self.data, sub.offset).map(Parsed::Ligature),
                        (true, 2) => parse_pair_pos(&self.data, sub.offset).map(Parsed::Pair),
                        _ => Ok(Parsed::None),
                    };
                    parsed.unwrap_or(Parsed::None)
                })
                .collect()
        })
    }

    fn apply_gsub(&self, glyphs: &mut Vec<GlyphInfo>, extra: Option<&[&str]>) {
        let table = self.layout_table(false);
        let extra_enabled;
        let enabled: &[u32] = match extra {
            Some(extra) => {
                extra_enabled = self.extra_gsub_lookups(extra);
                &extra_enabled
            }
            None => &table.enabled,
        };
        for &lookup_index in enabled {
            let Some(lookup) = table.lookups.get(lookup_index as usize) else {
                continue;
            };
            let parsed = self.parsed(lookup, false);
            for sub in parsed {
                match sub {
                    Parsed::Single(single) => {
                        for info in glyphs.iter_mut() {
                            if let Some(&coverage_index) = single.coverage.get(&info.glyph) {
                                if !self.skipped(info.glyph, lookup.flag) {
                                    info.glyph = match single.delta {
                                        Some(delta) => (info.glyph as i64 + delta as i64).rem_euclid(65536) as u32,
                                        None => single.substitutes.get(coverage_index as usize).copied().unwrap_or(info.glyph),
                                    };
                                }
                            }
                        }
                    }
                    Parsed::Ligature(ligatures) => {
                        apply_ligatures_linear(glyphs, ligatures, |g| self.skipped(g, lookup.flag));
                    }
                    _ => {}
                }
            }
        }
    }

    fn apply_gpos(&self, glyphs: &mut [GlyphInfo]) {
        let table = self.layout_table(true);
        for &lookup_index in &table.enabled {
            let Some(lookup) = table.lookups.get(lookup_index as usize) else {
                continue;
            };
            let parsed = self.parsed(lookup, true);
            let mut index = 0;
            while index + 1 < glyphs.len() {
                if self.skipped(glyphs[index].glyph, lookup.flag) {
                    index += 1;
                    continue;
                }
                let mut next = index + 1;
                while next < glyphs.len() && self.skipped(glyphs[next].glyph, lookup.flag) {
                    next += 1;
                }
                if next >= glyphs.len() {
                    break;
                }
                let mut advanced = false;
                for (sub_index, sub) in lookup.subtables.iter().enumerate() {
                    if sub.kind != 2 {
                        continue;
                    }
                    let Parsed::Pair(pair) = &parsed[sub_index] else {
                        continue;
                    };
                    if let Some([advance1, placement1, advance2, placement2]) = self.pair_value(pair, glyphs[index].glyph, glyphs[next].glyph) {
                        glyphs[index].advance += advance1 as i64;
                        glyphs[index].x_offset += placement1 as i64;
                        glyphs[next].advance += advance2 as i64;
                        glyphs[next].x_offset += placement2 as i64;
                        index = if pair.size2 > 0 { next + 1 } else { next };
                        advanced = true;
                        break;
                    }
                }
                if !advanced {
                    index += 1;
                }
            }
        }
    }

    fn pair_value(&self, sub: &PairPos, first: u32, second: u32) -> Option<[i32; 4]> {
        let coverage = *sub.coverage.get(&first)?;
        if sub.format == 1 {
            return sub.sets.get(coverage as usize)?.get(&second).copied();
        }
        let class1 = sub.class_def1.get(&first).copied().unwrap_or(0);
        let class2 = sub.class_def2.get(&second).copied().unwrap_or(0);
        if class1 >= sub.class1_count || class2 >= sub.class2_count {
            return Some([0, 0, 0, 0]);
        }
        let record_size = sub.size1 + sub.size2;
        let record = sub.records + (class1 as usize * sub.class2_count as usize + class2 as usize) * record_size;
        let (placement1, advance1) = read_value_record(&self.data, record, sub.format1).unwrap_or((0, 0));
        let (placement2, advance2) = read_value_record(&self.data, record + sub.size1, sub.format2).unwrap_or((0, 0));
        Some([advance1, placement1, advance2, placement2])
    }

    fn has_gpos_kern(&self) -> Read<bool> {
        let Some(offset) = self.table(b"GPOS") else {
            return Ok(false);
        };
        let feature_list = at(offset, u16_at(&self.data, offset + 6)?);
        for index in 0..u16_at(&self.data, feature_list)? as usize {
            if &tag_at(&self.data, feature_list + 2 + index * 6)? == b"kern" {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn read_legacy_kern(&self) -> Read<Vec<IntMap<u64, i32>>> {
        let mut subtables = Vec::new();
        let Some(offset) = self.table(b"kern") else {
            return Ok(subtables);
        };
        if self.has_gpos_kern()? {
            return Ok(subtables);
        }
        let data = &self.data;
        if u16_at(data, offset)? != 0 {
            return Ok(subtables);
        }
        let mut cursor = offset + 4;
        for _ in 0..u16_at(data, offset + 2)? {
            let length = u16_at(data, cursor + 2)? as usize;
            let coverage = u16_at(data, cursor + 4)?;
            let horizontal = coverage & 0x1 != 0;
            let minimum = coverage & 0x2 != 0;
            let cross_stream = coverage & 0x4 != 0;
            if coverage >> 8 == 0 && horizontal && !minimum && !cross_stream {
                let mut pairs = IntMap::default();
                for index in 0..u16_at(data, cursor + 6)? as usize {
                    let record = cursor + 14 + index * 6;
                    let key = u16_at(data, record)? as u64 * 65536 + u16_at(data, record + 2)? as u64;
                    pairs.insert(key, i16_at(data, record + 4)?);
                }
                subtables.push(pairs);
            }
            cursor += length;
        }
        Ok(subtables)
    }

    fn apply_legacy_kern(&self, glyphs: &mut [GlyphInfo]) {
        // A malformed kern table raises in the Luau reader; nothing is kerned here then.
        let subtables = self.legacy_kern.get_or_init(|| self.read_legacy_kern().unwrap_or_default());
        let classes = self.glyph_classes.as_ref();
        for pairs in subtables {
            let mut index = 0;
            while index + 1 < glyphs.len() {
                let mut next = index + 1;
                while next < glyphs.len() && classes.is_some_and(|classes| classes.get(&glyphs[next].glyph) == Some(&3)) {
                    next += 1;
                }
                if next >= glyphs.len() {
                    break;
                }
                let key = glyphs[index].glyph as u64 * 65536 + glyphs[next].glyph as u64;
                if let Some(&value) = pairs.get(&key) {
                    if value != 0 {
                        glyphs[index].kern[0] += value as i64;
                        glyphs[next].kern[1] += value as i64;
                    }
                }
                index = next;
            }
        }
    }

    /// `OpenType.Shape`: shapes (code, cluster) pairs with the default features (plus `extra` GSUB
    /// features); advances and offsets in font units.
    pub fn shape(&self, codepoints: &[(u32, u32)], extra: Option<&[&str]>) -> Vec<GlyphInfo> {
        // HarfBuzz composes a character and the mark after it when the font has the composed glyph
        // (measured, fixtures/text-probe-graphemes.luau CombiningN4: "e" + U+0301 is drawn as the
        // font's "é", not as "e" and the mark after it)
        let mut glyphs: Vec<GlyphInfo> = Vec::with_capacity(codepoints.len());
        let mut last_code = None;
        for &(code, cluster) in codepoints {
            let composed = last_code.and_then(|last| super::compose::compose(last, code)).and_then(|composed| Some((composed, self.cmap.lookup(composed)?)));
            if let (Some((composed, glyph)), Some(last)) = (composed, glyphs.last_mut()) {
                last.glyph = glyph;
                last_code = Some(composed);
                continue;
            }
            glyphs.push(GlyphInfo { glyph: self.cmap.lookup(code).unwrap_or(0), cluster, advance: 0, x_offset: 0, kern: [0; 2] });
            last_code = Some(code);
        }
        self.apply_gsub(&mut glyphs, extra);
        for info in glyphs.iter_mut() {
            info.advance = self.advance(info.glyph);
        }
        self.apply_gpos(&mut glyphs);
        self.apply_legacy_kern(&mut glyphs);
        glyphs
    }
}

fn parse_single_subst(data: &[u8], offset: usize) -> Read<SingleSubst> {
    let format = u16_at(data, offset)?;
    let coverage = read_coverage(data, at(offset, u16_at(data, offset + 2)?))?;
    if format == 1 {
        return Ok(SingleSubst { coverage, delta: Some(i16_at(data, offset + 4)?), substitutes: Vec::new() });
    }
    let count = u16_at(data, offset + 4)? as usize;
    let mut substitutes = Vec::with_capacity(count);
    for index in 0..count {
        substitutes.push(u16_at(data, offset + 6 + index * 2)?);
    }
    Ok(SingleSubst { coverage, delta: None, substitutes })
}

fn parse_ligature_subst(data: &[u8], offset: usize) -> Read<LigatureSubst> {
    let coverage = read_coverage(data, at(offset, u16_at(data, offset + 2)?))?;
    let set_count = u16_at(data, offset + 4)? as usize;
    let mut sets = Vec::with_capacity(set_count);
    for set_index in 0..set_count {
        let set_offset = at(offset, u16_at(data, offset + 6 + set_index * 2)?);
        let ligature_count = u16_at(data, set_offset)? as usize;
        let mut ligatures = Vec::with_capacity(ligature_count);
        for ligature_index in 0..ligature_count {
            let ligature_offset = at(set_offset, u16_at(data, set_offset + 2 + ligature_index * 2)?);
            let glyph = u16_at(data, ligature_offset)?;
            let component_count = u16_at(data, ligature_offset + 2)? as usize;
            let mut components = Vec::with_capacity(component_count.saturating_sub(1));
            for component in 1..component_count {
                components.push(u16_at(data, ligature_offset + 2 + component * 2)?);
            }
            ligatures.push(Ligature { glyph, components });
        }
        sets.push(ligatures);
    }
    Ok(LigatureSubst { coverage, sets })
}

fn parse_pair_pos(data: &[u8], offset: usize) -> Read<PairPos> {
    let format = u16_at(data, offset)?;
    let coverage = read_coverage(data, at(offset, u16_at(data, offset + 2)?))?;
    let format1 = u16_at(data, offset + 4)?;
    let format2 = u16_at(data, offset + 6)?;
    let size1 = value_record_size(format1);
    let size2 = value_record_size(format2);
    let mut result = PairPos {
        coverage,
        format,
        sets: Vec::new(),
        class_def1: IntMap::default(),
        class_def2: IntMap::default(),
        class1_count: 0,
        class2_count: 0,
        records: 0,
        format1,
        format2,
        size1,
        size2,
    };
    if format == 1 {
        let set_count = u16_at(data, offset + 8)? as usize;
        for set_index in 0..set_count {
            let set_offset = at(offset, u16_at(data, offset + 10 + set_index * 2)?);
            let pair_count = u16_at(data, set_offset)? as usize;
            let mut pairs = IntMap::default();
            pairs.reserve(pair_count);
            for pair in 0..pair_count {
                let record = set_offset + 2 + pair * (2 + size1 + size2);
                let second = u16_at(data, record)?;
                let (placement1, advance1) = read_value_record(data, record + 2, format1)?;
                let (placement2, advance2) = read_value_record(data, record + 2 + size1, format2)?;
                pairs.insert(second, [advance1, placement1, advance2, placement2]);
            }
            result.sets.push(pairs);
        }
        return Ok(result);
    }
    result.class_def1 = read_class_def(data, at(offset, u16_at(data, offset + 8)?))?;
    result.class_def2 = read_class_def(data, at(offset, u16_at(data, offset + 10)?))?;
    result.class1_count = u16_at(data, offset + 12)?;
    result.class2_count = u16_at(data, offset + 14)?;
    result.records = offset + 16;
    Ok(result)
}

/// Applies one GSUB LigatureSubst subtable in O(N) time by unlinking matched component glyphs in a
/// lazy doubly-linked index list and compacting once at the end, avoiding O(N^2) `Vec::remove` shifts.
fn apply_ligatures_linear(
    glyphs: &mut Vec<GlyphInfo>,
    ligatures: &LigatureSubst,
    skipped: impl Fn(u32) -> bool,
) {
    let len = glyphs.len();
    if len == 0 {
        return;
    }
    let mut positions: Vec<usize> = Vec::new();
    // Lazily allocated only on the first ligature match in this subtable.
    let mut next: Vec<usize> = Vec::new();
    let mut prev: Vec<usize> = Vec::new();
    let mut removed_any = false;
    let mut index = 0usize;

    while index < len {
        let first = glyphs[index].glyph;
        if let Some(&coverage_index) = ligatures.coverage.get(&first) {
            if !skipped(first) {
                if let Some(set) = ligatures.sets.get(coverage_index as usize) {
                    for ligature in set {
                        let mut matches = true;
                        positions.clear();
                        positions.push(index);
                        let mut cursor = index;
                        for &component in &ligature.components {
                            cursor = if removed_any { next[cursor] } else { cursor + 1 };
                            while cursor < len && skipped(glyphs[cursor].glyph) {
                                cursor = if removed_any { next[cursor] } else { cursor + 1 };
                            }
                            if cursor >= len || glyphs[cursor].glyph != component {
                                matches = false;
                                break;
                            }
                            positions.push(cursor);
                        }
                        if matches {
                            glyphs[index].glyph = ligature.glyph;
                            if positions.len() > 1 {
                                if !removed_any {
                                    next = (1..=len).collect();
                                    prev = (0..len).map(|i| i.saturating_sub(1)).collect();
                                    removed_any = true;
                                }
                                for &rem in &positions[1..] {
                                    let p = prev[rem];
                                    let n = next[rem];
                                    next[p] = n;
                                    if n < len {
                                        prev[n] = p;
                                    }
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
        index = if removed_any { next[index] } else { index + 1 };
    }

    if removed_any {
        let mut write = 0usize;
        let mut cur = 0usize;
        while cur < len {
            if write != cur {
                glyphs[write] = glyphs[cur];
            }
            write += 1;
            cur = next[cur];
        }
        glyphs.truncate(write);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `cmap` table of one format 12 subtable: its declared length, its declared group count and the groups given
    fn cmap12(length: u32, groups: u32, given: &[[u32; 3]]) -> Vec<u8> {
        let mut data = vec![0, 0, 0, 1, 0, 3, 0, 10, 0, 0, 0, 12, 0, 12, 0, 0];
        for value in [length, 0, groups] {
            data.extend_from_slice(&value.to_be_bytes());
        }
        for value in given.iter().flatten() {
            data.extend_from_slice(&value.to_be_bytes());
        }
        data
    }

    /// A format 12 subtable that claims more groups than its length or its bytes hold is refused before anything
    /// is set aside for them
    #[test]
    fn a_format_12_cmap_claiming_groups_it_does_not_hold_is_refused() {
        let groups = [[0x41, 0x5A, 10], [0x1F600, 0x1F64F, 900]];
        let whole = parse_cmap(&cmap12(16 + 24, 2, &groups), 0).expect("a whole table");
        assert_eq!((whole.lookup(0x41), whole.lookup(0x5A), whole.lookup(0x1F601), whole.lookup(0x5B)), (Some(10), Some(35), Some(901), None));
        // Cut off after its header, claiming u32::MAX groups (and a length to match)
        assert!(parse_cmap(&cmap12(u32::MAX, u32::MAX, &[]), 0).is_err());
        assert!(parse_cmap(&cmap12(u32::MAX, u32::MAX, &groups), 0).is_err());
        // One group more than the bytes left, and one more than the declared length
        assert!(parse_cmap(&cmap12(16 + 36, 3, &groups), 0).is_err());
        assert!(parse_cmap(&cmap12(16 + 12, 2, &groups), 0).is_err());
        assert!(parse_cmap(&cmap12(8, 0, &[]), 0).is_err());
        // (no groups at all is a table that maps nothing)
        assert_eq!(parse_cmap(&cmap12(16, 0, &[]), 0).expect("an empty table").lookup(0x41), None);
    }

    #[test]
    fn compact_cmap_matches_reference_ranges_and_saves_memory() {
        // Large format-12 style range (65,536 codepoints in 1 range) + ASCII + indexed table
        let ranges = vec![
            CmapRange { start: 32, end: 126, kind: CmapRangeKind::DeltaMod16(10) },
            CmapRange { start: 0x0100, end: 0x0103, kind: CmapRangeKind::Table(0) },
            CmapRange { start: 0x4E00, end: 0x9FFF, kind: CmapRangeKind::Linear(500) },
        ];
        let glyph_ids = vec![70, 0, 72, 73];
        let cmap = build_compact_cmap(ranges, glyph_ids);
        assert_eq!(cmap.lookup(31), None);
        assert_eq!(cmap.lookup(32), Some(42));
        assert_eq!(cmap.lookup(65), Some(75));
        assert_eq!(cmap.lookup(126), Some(136));
        assert_eq!(cmap.lookup(127), None);
        assert_eq!(cmap.lookup(0x0100), Some(70));
        assert_eq!(cmap.lookup(0x0101), None);
        assert_eq!(cmap.lookup(0x0102), Some(72));
        assert_eq!(cmap.lookup(0x0103), Some(73));
        assert_eq!(cmap.lookup(0x4E00), Some(500));
        assert_eq!(cmap.lookup(0x9FFF), Some(500 + (0x9FFF - 0x4E00)));
        assert_eq!(cmap.lookup(0xA000), None);
        // 21,000+ covered codepoints stored in < 256 heap bytes instead of ~400 KB hash table
        assert!(cmap.heap_bytes() < 256, "unexpected heap bytes: {}", cmap.heap_bytes());
    }

    #[test]
    fn gsub_ligature_removal_scales_linearly_for_5000_ligatures_and_preserves_marks() {
        let mut coverage = IntMap::default();
        coverage.insert(10, 0);
        let ligs = LigatureSubst {
            coverage,
            sets: vec![vec![
                Ligature { glyph: 99, components: vec![11, 12] },
                Ligature { glyph: 98, components: vec![11] },
            ]],
        };
        // Exactness with skipped marks (glyph 500 is a mark)
        let mk = |g: u32, c: u32| GlyphInfo { glyph: g, cluster: c, advance: 0, x_offset: 0, kern: [0; 2] };
        let mut with_marks = vec![mk(10, 0), mk(500, 1), mk(11, 2), mk(500, 3), mk(10, 4), mk(11, 5), mk(12, 6)];
        apply_ligatures_linear(&mut with_marks, &ligs, |g| g == 500);
        let ids: Vec<(u32, u32)> = with_marks.iter().map(|g| (g.glyph, g.cluster)).collect();
        assert_eq!(ids, vec![(98, 0), (500, 1), (500, 3), (99, 4)]);

        // Scaling: 5,000 consecutive 2-component ligatures (previously 24,995,000 Vec shifts)
        let mut run = Vec::with_capacity(10_000);
        for i in 0..5_000u32 {
            run.push(mk(10, i * 2));
            run.push(mk(11, i * 2 + 1));
        }
        let started = std::time::Instant::now();
        apply_ligatures_linear(&mut run, &ligs, |_| false);
        let elapsed = started.elapsed();
        assert_eq!(run.len(), 5_000);
        assert!(run.iter().all(|g| g.glyph == 98));
        assert!(elapsed.as_millis() < 250, "5,000 ligatures took {:?}", elapsed);
    }
    /// The ligature pass as it was (each matched component taken out of the middle of the vector): the reference
    /// the linked pass is compared with
    fn apply_ligatures_reference(glyphs: &mut Vec<GlyphInfo>, ligatures: &LigatureSubst, skipped: impl Fn(u32) -> bool) {
        let mut index = 0;
        let mut positions: Vec<usize> = Vec::new();
        while index < glyphs.len() {
            let first = glyphs[index].glyph;
            if let Some(&coverage_index) = ligatures.coverage.get(&first) {
                if !skipped(first) {
                    if let Some(set) = ligatures.sets.get(coverage_index as usize) {
                        for ligature in set {
                            let mut matches = true;
                            positions.clear();
                            positions.push(index);
                            let mut cursor = index;
                            for &component in &ligature.components {
                                cursor += 1;
                                while cursor < glyphs.len() && skipped(glyphs[cursor].glyph) {
                                    cursor += 1;
                                }
                                if cursor >= glyphs.len() || glyphs[cursor].glyph != component {
                                    matches = false;
                                    break;
                                }
                                positions.push(cursor);
                            }
                            if matches {
                                glyphs[index].glyph = ligature.glyph;
                                for &remove in positions[1..].iter().rev() {
                                    glyphs.remove(remove);
                                }
                                break;
                            }
                        }
                    }
                }
            }
            index += 1;
        }
    }

    /// The linked ligature pass gives the glyphs the reference pass gives (random runs with marks between components,
    /// ligatures of one to four components, ligature glyphs that start further ligatures), and a run of n ligatures
    /// costs in proportion to n where the reference moved n^2 / 2 glyph records.
    #[test]
    fn the_ligature_pass_is_the_reference_pass_and_scales_with_the_run() {
        let mk = |glyph: u32, cluster: u32| GlyphInfo { glyph, cluster, advance: cluster as i64, x_offset: 0, kern: [0; 2] };
        let mut coverage = IntMap::default();
        coverage.insert(10, 0);
        coverage.insert(20, 1);
        coverage.insert(99, 2);
        let ligatures = LigatureSubst {
            coverage,
            sets: vec![
                vec![
                    Ligature { glyph: 99, components: vec![11, 12] },
                    Ligature { glyph: 98, components: vec![11] },
                    Ligature { glyph: 97, components: vec![] },
                ],
                vec![Ligature { glyph: 96, components: vec![10, 11, 12] }, Ligature { glyph: 95, components: vec![20] }],
                // (a ligature's glyph starts another: the pass goes on from the glyph after it, as the reference does)
                vec![Ligature { glyph: 94, components: vec![10] }],
            ],
        };
        let flat = |glyphs: &[GlyphInfo]| glyphs.iter().map(|g| (g.glyph, g.cluster, g.advance)).collect::<Vec<_>>();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let alphabet = [10u32, 11, 12, 20, 99, 500, 501, 7];
        for round in 0..4000u32 {
            let length = (next() % 40) as usize;
            let run: Vec<GlyphInfo> = (0..length).map(|index| mk(alphabet[(next() % alphabet.len() as u64) as usize], index as u32)).collect();
            // (rounds differ in what is skipped: nothing, the two marks, a mark and a ligature's first glyph)
            let skipped = |glyph: u32| match round % 3 {
                0 => false,
                1 => glyph >= 500,
                _ => glyph == 500 || glyph == 20,
            };
            let (mut linked, mut reference) = (run.clone(), run.clone());
            apply_ligatures_linear(&mut linked, &ligatures, skipped);
            apply_ligatures_reference(&mut reference, &ligatures, skipped);
            assert_eq!(flat(&linked), flat(&reference), "round {round}: {:?}", flat(&run));
        }

        // Scaling: n two-component ligatures in a row
        let run_of = |count: u32| -> Vec<GlyphInfo> { (0..count * 2).map(|index| mk(10 + index % 2, index)).collect() };
        let least = |runs: usize, count: u32, pass: &dyn Fn(&mut Vec<GlyphInfo>)| {
            (0..runs)
                .map(|_| {
                    let mut run = run_of(count);
                    let started = std::time::Instant::now();
                    pass(&mut run);
                    let elapsed = started.elapsed().as_secs_f64();
                    assert_eq!(run.len(), count as usize);
                    elapsed
                })
                .fold(f64::INFINITY, f64::min)
        };
        let mut rows = Vec::new();
        for count in [1250u32, 2500, 5000, 10000, 20000, 40000] {
            let linked = least(5, count, &|run| apply_ligatures_linear(run, &ligatures, |_| false));
            let reference = (count <= 10000).then(|| least(2, count, &|run| apply_ligatures_reference(run, &ligatures, |_| false)));
            eprintln!(
                "ligature pass, {count:>5} ligatures: linked {:>8.1} us, reference {}",
                linked * 1e6,
                reference.map_or("-".to_string(), |reference| format!("{:>10.1} us ({:.0}x)", reference * 1e6, reference / linked))
            );
            rows.push(linked);
        }
        // 32 times the ligatures cost about 32 times the time (the reference: 1,024 times): well under 8 times that
        assert!(rows[5] / rows[0].max(1e-7) < 32.0 * 8.0, "40,000 ligatures took {:.0} times 1,250's time", rows[5] / rows[0]);
        assert!(rows[2] < 0.05, "5,000 ligatures took {:.1} ms", rows[2] * 1e3);
    }
}
