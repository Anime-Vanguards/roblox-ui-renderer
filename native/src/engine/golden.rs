//! The golden check's digest of a scene, made by the engine that made the scene.
//!
//! tools/engine/golden.mjs compares each entry's normalized output with a recorded SHA-256. It used to
//! be sent every scene as JSON text, which it parsed, normalized, wrote out again and hashed, on one
//! thread, for a result that is nearly always "the same as recorded". A batch job that asks for it
//! (`"digest"`, cli.rs) gets the digest instead: [`Normalizer::scene_digest`] walks the scene once and
//! feeds SHA-256 the very bytes the checker's `JSON.stringify({ status: "scene", scene:
//! normalizeScene(scene) })` would have been. The checker compares that digest with the recorded one
//! itself (the engine is never told what is expected) and asks for the scene only when they differ.
//!
//! A live session's `scene` replies go the same way (session.rs `run_commands`): each is answered with
//! [`Normalizer::session_scene_digest`], the digest the checker lists for that scene, and only the last
//! scene of the session is sent, which the checker records whole. The scene is still exported in full
//! for every `scene` command; what is saved is writing it out, sending it and reading it again.
//!
//! The bytes are the checker's, so every rule here is one of JavaScript's or of golden.mjs:
//!
//! - **Keys** come in a JavaScript object's order: array indices (`"0"`, `"7"`, up to 2^32 - 2) ascending,
//!   then every other key in UTF-16 code unit order (golden.mjs sorts them so; serde_json's maps are
//!   in UTF-8 byte order, which differs for keys past U+FFFF).
//! - **Numbers** are written as `Number.prototype.toString` writes the double JavaScript reads from
//!   the scene's text: the shortest digits that read back as it, no exponent from 1e-6 up to 1e21,
//!   `-0` as `0`, whole numbers without a fraction.
//! - **Strings** (values, never keys) are normalized as golden.mjs `normalizeText` does: the frozen
//!   fonts, state, project and repository folders and the Studio install as their placeholders, printed
//!   addresses as `0x?`. The folders are the checker's: it sends them with the job ([`Normalizer::from_job`]).
//! - `diagnostics.timings` and `diagnostics.hint` are left out.
//!
//! What cannot be reproduced exactly here is not attempted: [`Normalizer::scene_digest`] answers why
//! and the scene is sent as before. That is a scene with editable images (the checker renames them by
//! their order), with two or more `diagnostics.fonts` / `missingFontAssets` entries (the checker sorts
//! them by its locale's collation), or with an own `__proto__` key (which JavaScript's assignment drops).

use std::{borrow::Cow, cmp::Ordering, fmt::Write as _};

use serde_json::{Map, Number, Value as Json};
use sha2::{Digest, Sha256};

/// Where the canonical bytes go: a hash, or a buffer for a test to read
pub trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

impl Sink for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// SHA-256 fed in pieces of some size (the writer puts a few bytes at a time)
struct Hash {
    sha: Sha256,
    pending: Vec<u8>,
}

impl Hash {
    fn new() -> Hash {
        Hash { sha: Sha256::new(), pending: Vec::with_capacity(HASH_PIECE + 4096) }
    }

    fn hex(mut self) -> String {
        self.sha.update(&self.pending);
        let mut hex = String::with_capacity(64);
        for byte in self.sha.finalize() {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }
}

const HASH_PIECE: usize = 32 * 1024;

impl Sink for Hash {
    fn put(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        if self.pending.len() >= HASH_PIECE {
            self.sha.update(&self.pending);
            self.pending.clear();
        }
    }
}

/// A folder golden.mjs replaces wherever it is spelled: its parts in any case, one or more `/` or `\`
/// between them and after the last (golden.mjs `fontsPath` / `dirPlaceholder`: a global,
/// case-insensitive regular expression of the escaped parts joined by `[\\/]+`)
struct Folder {
    /// What the folder's spelling starts with before its first part
    lead: Lead,
    /// The parts, lower case
    parts: Vec<Vec<u8>>,
    to: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Lead {
    /// Nothing: the first part (a drive)
    None,
    /// One or more separators (a rooted path)
    Separators,
    /// Exactly two separators (a network share)
    Two,
}

/// golden.mjs's normalization with the checker's folders
pub struct Normalizer {
    folders: Vec<Folder>,
    /// Texts replaced as they are spelled, in this order (golden.mjs `PLACEHOLDERS`)
    literals: Vec<(String, String)>,
}

const fn separator(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}

/// Past the separators at `at`, or None when there is none
fn separators(bytes: &[u8], at: usize) -> Option<usize> {
    let mut end = at;
    while end < bytes.len() && separator(bytes[end]) {
        end += 1;
    }
    (end > at).then_some(end)
}

/// Past `word` (lower case) at `at` in any ASCII case, or None. A regular expression's `i` flag without
/// `u` never matches an ASCII letter with a letter outside ASCII, so ASCII case is the whole of it.
fn word(bytes: &[u8], at: usize, word: &[u8]) -> Option<usize> {
    let end = at.checked_add(word.len())?;
    (end <= bytes.len() && bytes[at..end].eq_ignore_ascii_case(word)).then_some(end)
}

impl Folder {
    /// The end of this folder's spelling at `start`, if it starts there
    fn matched(&self, bytes: &[u8], start: usize) -> Option<usize> {
        let mut at = match self.lead {
            Lead::None => start,
            Lead::Separators => separators(bytes, start)?,
            Lead::Two => (start + 2 <= bytes.len() && separator(bytes[start]) && separator(bytes[start + 1])).then_some(start + 2)?,
        };
        for (index, part) in self.parts.iter().enumerate() {
            if index > 0 {
                at = separators(bytes, at)?;
            }
            at = word(bytes, at, part)?;
        }
        separators(bytes, at)
    }

    /// `text` with every spelling of the folder replaced, leftmost first; None when it has none
    fn replace(&self, text: &str) -> Option<String> {
        let bytes = text.as_bytes();
        let first = self.parts[0][0];
        let begins = |byte: u8| match self.lead {
            Lead::None => byte.eq_ignore_ascii_case(&first),
            _ => separator(byte),
        };
        replace_matches(text, |at| if begins(bytes[at]) { self.matched(bytes, at) } else { None }, |_, out| out.push_str(&self.to))
    }
}

/// `text` with every match replaced, as a global regular expression replaces: the leftmost match, then
/// the leftmost after its end. `matched(at)` is the end of the match that starts at byte `at`;
/// `replacement(start, out)` writes what stands for the match that started at `start`. Matches start
/// and end at ASCII bytes, so the pieces are whole characters. None when nothing matched.
fn replace_matches(text: &str, matched: impl Fn(usize) -> Option<usize>, replacement: impl Fn(usize, &mut String)) -> Option<String> {
    let mut out: Option<String> = None;
    let (mut at, mut copied) = (0, 0);
    while at < text.len() {
        match matched(at) {
            Some(end) => {
                let out = out.get_or_insert_with(|| String::with_capacity(text.len()));
                out.push_str(&text[copied..at]);
                replacement(at, out);
                at = end;
                copied = end;
            }
            None => at += 1,
        }
    }
    out.map(|mut out| {
        out.push_str(&text[copied..]);
        out
    })
}

/// The end of a Studio install's version folder spelled at `start` (golden.mjs `STUDIO`:
/// `[A-Za-z]:[\\/]+(?:[^"\\/]+[\\/]+)*?Roblox[\\/]+Versions[\\/]+version-[0-9a-f]+[\\/]+`, any case), with its
/// `content` folder after it when `content` (`STUDIO_CONTENT`). The folders before `Roblox` are taken
/// lazily, so the first `Roblox/Versions/version-…/` that completes the match ends it; every `+` in it
/// can only take the whole run it stands at (what follows a run never starts with one of its members),
/// so there is nothing else to try.
fn studio(bytes: &[u8], start: usize, content: bool) -> Option<usize> {
    if !(start + 2 < bytes.len() && bytes[start].is_ascii_alphabetic() && bytes[start + 1] == b':') {
        return None;
    }
    let mut at = separators(bytes, start + 2)?;
    loop {
        let tail = (|| {
            let mut at = separators(bytes, word(bytes, at, b"roblox")?)?;
            at = separators(bytes, word(bytes, at, b"versions")?)?;
            at = word(bytes, at, b"version-")?;
            let digits = at;
            while at < bytes.len() && bytes[at].is_ascii_hexdigit() {
                at += 1;
            }
            if at == digits {
                return None;
            }
            at = separators(bytes, at)?;
            if content {
                at = separators(bytes, word(bytes, at, b"content")?)?;
            }
            Some(at)
        })();
        if tail.is_some() {
            return tail;
        }
        // One more folder: characters that are no quote and no separator, then separators
        let name = at;
        while at < bytes.len() && bytes[at] != b'"' && !separator(bytes[at]) {
            at += 1;
        }
        if at == name {
            return None;
        }
        at = separators(bytes, at)?;
    }
}

fn replace_studio(text: &str, content: bool, to: &str) -> Option<String> {
    let bytes = text.as_bytes();
    replace_matches(text, |at| studio(bytes, at, content), |_, out| out.push_str(to))
}

const ADDRESSED: [&str; 5] = ["table", "function", "thread", "userdata", "buffer"];

/// `text` with printed addresses as `0x?` (golden.mjs: `\b(table|function|thread|userdata|buffer): 0x[0-9a-fA-F]+`
/// to `$1: 0x?`), None when it prints none
fn replace_addresses(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let word_byte = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    // (the kind's length, for the replacement, is found again there: a match is rare)
    let kind = |at: usize| ADDRESSED.iter().find(|kind| bytes[at..].starts_with(kind.as_bytes())).filter(|_| at == 0 || !word_byte(bytes[at - 1]));
    let matched = |at: usize| {
        let after = at + kind(at)?.len();
        if !bytes[after..].starts_with(b": 0x") {
            return None;
        }
        let mut end = after + 4;
        while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
            end += 1;
        }
        (end > after + 4).then_some(end)
    };
    replace_matches(text, matched, |at, out| {
        out.push_str(kind(at).expect("matched"));
        out.push_str(": 0x?");
    })
}

fn contains_ignoring_case(bytes: &[u8], lower: &[u8]) -> bool {
    bytes.len() >= lower.len() && bytes.windows(lower.len()).any(|window| window.eq_ignore_ascii_case(lower))
}

impl Normalizer {
    /// The checker's normalization from a job's `digest` object: `{"folders": [{"lead": 0 | 1 | 2,
    /// "parts": [...], "to": text}], "literals": [[from, to]]}`, the folders and texts of golden.mjs in
    /// the order it replaces them. Refused (the checker digests the scene itself) for a folder with a
    /// part that is not plain ASCII, whose case rules a regular expression has and this has not.
    pub fn from_job(config: &Json) -> Result<Normalizer, String> {
        let mut folders = Vec::new();
        for folder in config["folders"].as_array().ok_or("digest.folders: a list")? {
            let lead = match folder["lead"].as_u64() {
                Some(0) => Lead::None,
                Some(1) => Lead::Separators,
                Some(2) => Lead::Two,
                _ => return Err("digest.folders: lead is 0, 1 or 2".into()),
            };
            let parts: Vec<Vec<u8>> = folder["parts"].as_array().ok_or("digest.folders: parts")?.iter().filter_map(Json::as_str).map(|part| part.to_ascii_lowercase().into_bytes()).collect();
            if parts.is_empty() || parts.iter().any(|part| part.is_empty() || !part.is_ascii() || part.iter().any(|byte| separator(*byte))) {
                return Err("digest.folders: a folder's parts are ASCII names".into());
            }
            folders.push(Folder { lead, parts, to: folder["to"].as_str().ok_or("digest.folders: to")?.to_string() });
        }
        let mut literals = Vec::new();
        for pair in config["literals"].as_array().ok_or("digest.literals: a list")? {
            match (pair[0].as_str(), pair[1].as_str()) {
                (Some(from), Some(to)) if !from.is_empty() => literals.push((from.to_string(), to.to_string())),
                _ => return Err("digest.literals: pairs of texts".into()),
            }
        }
        Ok(Normalizer { folders, literals })
    }

    /// golden.mjs `normalizeText`
    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let bytes = text.as_bytes();
        let paths = bytes.iter().any(|byte| separator(*byte));
        let addresses = text.contains(": 0x");
        if !paths && !addresses {
            return Cow::Borrowed(text);
        }
        let mut result = Cow::Borrowed(text);
        if paths {
            for folder in &self.folders {
                if let Some(replaced) = folder.replace(&result) {
                    result = Cow::Owned(replaced);
                }
            }
            for (from, to) in &self.literals {
                if result.contains(from.as_str()) {
                    result = Cow::Owned(result.replace(from.as_str(), to));
                }
            }
            if contains_ignoring_case(result.as_bytes(), b"roblox") {
                if let Some(replaced) = replace_studio(&result, true, "<studio-content>/") {
                    result = Cow::Owned(replaced);
                }
                if let Some(replaced) = replace_studio(&result, false, "<studio>/") {
                    result = Cow::Owned(replaced);
                }
            }
        }
        if addresses && let Some(replaced) = replace_addresses(&result) {
            result = Cow::Owned(replaced);
        }
        result
    }

    /// The digest golden.mjs has of `scene` (a one-shot run's, as it is written: empty arrays as
    /// objects): SHA-256, in hex, of `JSON.stringify({ status: "scene", scene: normalizeScene(scene) })`.
    /// Err says why it is not made here.
    pub fn scene_digest(&self, scene: &Json) -> Result<String, String> {
        let mut hash = Hash::new();
        hash.put(br#"{"status":"scene","scene":"#);
        self.scene(&mut hash, scene)?;
        hash.put(b"}");
        Ok(hash.hex())
    }

    /// The digest golden.mjs has of one scene of a live session (a `scene` reply's, as it is written):
    /// SHA-256, in hex, of `JSON.stringify(normalizeScene(scene))`, which is what the checker lists per
    /// `scene` command of a live entry. Err says why it is not made here.
    pub fn session_scene_digest(&self, scene: &Json) -> Result<String, String> {
        let mut hash = Hash::new();
        self.scene(&mut hash, scene)?;
        Ok(hash.hex())
    }

    /// The text [`scene_digest`](Self::scene_digest) is the SHA-256 of, for a check that shows where it
    /// is not the checker's
    pub fn scene_text(&self, scene: &Json) -> Result<String, String> {
        let mut text = br#"{"status":"scene","scene":"#.to_vec();
        self.scene(&mut text, scene)?;
        text.put(b"}");
        String::from_utf8(text).map_err(|error| error.to_string())
    }

    /// golden.mjs `JSON.stringify(normalizeScene(scene))`
    pub fn scene(&self, out: &mut impl Sink, scene: &Json) -> Result<(), String> {
        let Json::Object(map) = scene else { return Err("the scene is no object".into()) };
        // (nameEditableImages: any image of that folder, a wider net than the checker's pattern)
        if let Some(Json::Array(images)) = map.get("images")
            && images.iter().any(|uri| uri.as_str().is_some_and(|uri| uri.contains("editable-images")))
        {
            return Err("the checker names a scene's editable images by their order".into());
        }
        self.object(out, map, &[], &mut |out, key, value| match value {
            Json::Object(diagnostics) if key == "diagnostics" => self.diagnostics(out, diagnostics),
            _ => self.value(out, value),
        })
    }

    /// A scene's diagnostics as normalizeScene leaves them: without the timings and the mount hint
    fn diagnostics(&self, out: &mut impl Sink, diagnostics: &Map<String, Json>) -> Result<(), String> {
        for key in ["fonts", "missingFontAssets"] {
            if diagnostics.get(key).and_then(Json::as_array).is_some_and(|list| list.len() > 1) {
                return Err(format!("the checker sorts diagnostics.{key} by its locale's collation"));
            }
        }
        self.object(out, diagnostics, &["timings", "hint"], &mut |out, _, value| self.value(out, value))
    }

    fn value(&self, out: &mut impl Sink, value: &Json) -> Result<(), String> {
        match value {
            Json::Null => out.put(b"null"),
            Json::Bool(true) => out.put(b"true"),
            Json::Bool(false) => out.put(b"false"),
            Json::Number(number) => write_number(out, number),
            Json::String(text) => write_string(out, &self.text(text)),
            Json::Array(items) => {
                out.put(b"[");
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.put(b",");
                    }
                    self.value(out, item)?;
                }
                out.put(b"]");
            }
            Json::Object(map) => self.object(out, map, &[], &mut |out, _, value| self.value(out, value))?,
        }
        Ok(())
    }

    /// An object's members but `without`, in a JavaScript object's key order, each value written by `member`
    fn object<S: Sink>(&self, out: &mut S, map: &Map<String, Json>, without: &[&str], member: &mut dyn FnMut(&mut S, &str, &Json) -> Result<(), String>) -> Result<(), String> {
        let mut plain = true;
        for key in map.keys() {
            if key == "__proto__" {
                return Err("an own __proto__ key is dropped by the checker's assignment".into());
            }
            plain &= key.is_ascii() && !key.as_bytes().first().is_some_and(u8::is_ascii_digit);
        }
        let mut first = true;
        let mut write = |out: &mut S, key: &str, value: &Json| -> Result<(), String> {
            if without.contains(&key) {
                return Ok(());
            }
            out.put(if first { b"{" } else { b"," });
            first = false;
            write_string(out, key);
            out.put(b":");
            member(out, key, value)
        };
        if plain {
            // No array index and nothing past ASCII: the map's order (bytes) is JavaScript's
            for (key, value) in map {
                write(out, key, value)?;
            }
        } else {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| javascript_key_order(a, b));
            for key in keys {
                write(out, key, &map[key.as_str()])?;
            }
        }
        out.put(if first { b"{}" } else { b"}" });
        Ok(())
    }
}

/// The index a key is when JavaScript keeps it among an object's array indices: digits without a
/// leading zero, at most 2^32 - 2
fn array_index(key: &str) -> Option<u32> {
    let bytes = key.as_bytes();
    if bytes.is_empty() || bytes.len() > 10 || !bytes.iter().all(u8::is_ascii_digit) || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    key.parse::<u64>().ok().filter(|index| *index < u32::MAX as u64).map(|index| index as u32)
}

/// The order of an object's keys once golden.mjs has sorted them: array indices first, ascending (a
/// JavaScript object lists them so whatever the order they were set in), then the others by UTF-16
/// code units (`Array.prototype.sort`'s default)
fn javascript_key_order(a: &str, b: &str) -> Ordering {
    match (array_index(a), array_index(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.encode_utf16().cmp(b.encode_utf16()),
    }
}

/// A string as `JSON.stringify` writes it (serde_json's escapes are the same for text that is valid
/// Unicode, which a Rust string is)
fn write_string(out: &mut impl Sink, text: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = text.as_bytes();
    out.put(b"\"");
    let mut copied = 0;
    for (index, byte) in bytes.iter().enumerate() {
        let escape: &[u8] = match byte {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            0x08 => b"\\b",
            0x0c => b"\\f",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            b'\t' => b"\\t",
            0x00..=0x1f => {
                out.put(&bytes[copied..index]);
                out.put(&[b'\\', b'u', b'0', b'0', HEX[(byte >> 4) as usize], HEX[(byte & 15) as usize]]);
                copied = index + 1;
                continue;
            }
            _ => continue,
        };
        out.put(&bytes[copied..index]);
        out.put(escape);
        copied = index + 1;
    }
    out.put(&bytes[copied..]);
    out.put(b"\"");
}

/// Text written into a fixed buffer (a number is at most a few dozen bytes)
struct Short {
    bytes: [u8; 48],
    len: usize,
}

impl std::fmt::Write for Short {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let end = self.len + text.len();
        self.bytes.get_mut(self.len..end).ok_or(std::fmt::Error)?.copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// 2^53: every whole number up to it is a double, and its digits are the shortest that read back as it
const WHOLE: f64 = 9007199254740992.0;

/// A number as JavaScript writes the double it reads from the scene's text. serde_json writes a
/// float in the shortest digits that read back as it and JavaScript reads exactly that double; a whole
/// number past 2^53 reads as the nearest double, as the cast gives it.
fn write_number(out: &mut impl Sink, number: &Number) {
    let mut short = Short { bytes: [0; 48], len: 0 };
    if let Some(whole) = number.as_u64().filter(|whole| *whole <= WHOLE as u64) {
        let _ = write!(short, "{whole}");
    } else if let Some(whole) = number.as_i64().filter(|whole| whole.unsigned_abs() <= WHOLE as u64) {
        let _ = write!(short, "{whole}");
    } else {
        let value = number.as_f64().unwrap_or(0.0);
        return write_double(out, value);
    }
    out.put(&short.bytes[..short.len]);
}

/// `Number.prototype.toString` of a double (ECMA-262 Number::toString, radix 10)
fn write_double(out: &mut impl Sink, value: f64) {
    if value == 0.0 {
        return out.put(b"0");
    }
    if !value.is_finite() {
        // (JSON.stringify's; serde_json holds no such number)
        return out.put(b"null");
    }
    let mut short = Short { bytes: [0; 48], len: 0 };
    if value.fract() == 0.0 && value.abs() < WHOLE {
        let _ = write!(short, "{}", value as i64);
        return out.put(&short.bytes[..short.len]);
    }
    // The shortest digits that read back as the value, from the text serde_json writes for it (the
    // scene's own text, which JavaScript reads): where two digit strings of that length are equally
    // near, both it and JavaScript take the even one (634.0994262695312 for the float32
    // 634.09942626953125; Rust's own formatting takes 634.0994262695313). Its layout is another:
    // d[.ddd][e±x], an exponent below 1e-5 and from 1e16.
    let Some(number) = Number::from_f64(value.abs()) else { return out.put(b"null") };
    let _ = write!(short, "{number}");
    let written = &short.bytes[..short.len];
    let (mantissa, exponent) = match written.iter().position(|byte| *byte == b'e') {
        Some(at) => (&written[..at], std::str::from_utf8(&written[at + 1..]).ok().and_then(|text| text.parse::<i32>().ok()).unwrap_or(0)),
        None => (written, 0),
    };
    // value = 0.d1d2…dk × 10^n: the point's place among the digits, less the zeros before the first
    let mut n = mantissa.iter().position(|byte| *byte == b'.').unwrap_or(mantissa.len()) as i32 + exponent;
    let mut digits = [0u8; 24];
    let mut count = 0;
    for byte in mantissa.iter().filter(|byte| byte.is_ascii_digit()) {
        if count == 0 && *byte == b'0' {
            n -= 1;
            continue;
        }
        digits[count] = *byte;
        count += 1;
    }
    while count > 1 && digits[count - 1] == b'0' {
        count -= 1;
    }
    let digits = &digits[..count];
    let k = count as i32;
    let mut text = Short { bytes: [0; 48], len: 0 };
    let mut push = |bytes: &[u8]| {
        text.bytes[text.len..text.len + bytes.len()].copy_from_slice(bytes);
        text.len += bytes.len();
    };
    if value < 0.0 {
        push(b"-");
    }
    if k <= n && n <= 21 {
        push(digits);
        for _ in 0..n - k {
            push(b"0");
        }
    } else if 0 < n && n <= 21 {
        push(&digits[..n as usize]);
        push(b".");
        push(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        push(b"0.");
        for _ in 0..-n {
            push(b"0");
        }
        push(digits);
    } else {
        push(&digits[..1]);
        if k > 1 {
            push(b".");
            push(&digits[1..]);
        }
        push(if n - 1 < 0 { b"e-" } else { b"e+" });
        let mut power = Short { bytes: [0; 48], len: 0 };
        let _ = write!(power, "{}", (n - 1).abs());
        push(&power.bytes[..power.len]);
    }
    out.put(&text.bytes[..text.len]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn normalizer() -> Normalizer {
        Normalizer::from_job(&json!({
            "folders": [
                { "lead": 0, "parts": ["C:", "work", "repo", "out", "golden", "fonts", "studio", "content"], "to": "<studio-content>/" },
                { "lead": 0, "parts": ["C:", "work", "repo", "out", "golden", "fonts", "studio"], "to": "<studio>/" },
                { "lead": 0, "parts": ["C:", "work", "repo", "out", "golden", "fonts", "assets"], "to": "<repo>/.cache/assets/" },
                { "lead": 1, "parts": ["srv", "state"], "to": "<repo>/.cache/" },
            ],
            "literals": [
                ["C:\\work\\repo\\out\\golden\\project", "<project>"], ["C:/work/repo/out/golden/project", "<project>"], ["C:\\\\work\\\\repo\\\\out\\\\golden\\\\project", "<project>"],
                ["C:\\work\\repo", "<repo>"], ["C:/work/repo", "<repo>"], ["C:\\\\work\\\\repo", "<repo>"],
            ],
        }))
        .unwrap()
    }

    fn written(value: &Json) -> String {
        let mut out = Vec::new();
        normalizer().value(&mut out, value).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// Number.prototype.toString's results, as a JavaScript engine prints them
    #[test]
    fn numbers_are_written_as_javascript_writes_them() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-1.5, "-1.5"),
            (0.1, "0.1"),
            (0.180000007, "0.180000007"),
            (123456789.0, "123456789"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.5e21, "1.5e+21"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (-2.6631611e-7, "-2.6631611e-7"),
            (0.000001234, "0.000001234"),
            (9007199254740992.0, "9007199254740992"),
            (9007199254740994.0, "9007199254740994"),
            (9.223372036854776e18, "9223372036854776000"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (0.30000000000000004, "0.30000000000000004"),
            // Two 16-digit strings are equally near these float32 values: the even one, as JavaScript writes
            (634.09942626953125, "634.0994262695312"),
            (0.0001220703125, "0.0001220703125"),
            (9007199254740993.0, "9007199254740992"),
            (1.2345678901234567e-5, "0.000012345678901234568"),
            (1e16, "10000000000000000"),
            (1.2345e16, "12345000000000000"),
            (1234.5678, "1234.5678"),
            (100.0, "100"),
            (4.35, "4.35"),
            (1e15, "1000000000000000"),
            (123e-20, "1.23e-18"),
        ];
        for (value, expected) in cases {
            let mut out = Vec::new();
            write_double(&mut out, *value);
            assert_eq!(String::from_utf8(out).unwrap(), *expected, "{value:e}");
        }
        // Whole numbers a double cannot hold are read as the nearest one
        assert_eq!(written(&json!(9007199254740993u64)), "9007199254740992");
        assert_eq!(written(&json!(u64::MAX)), "18446744073709552000");
        assert_eq!(written(&json!(i64::MIN)), "-9223372036854776000");
        assert_eq!(written(&json!(-17)), "-17");
        assert_eq!(written(&json!(-0.0)), "0");
    }

    #[test]
    fn strings_are_escaped_as_json_stringify_escapes_them() {
        assert_eq!(written(&json!("a\"b\\c\n\r\t\u{8}\u{c}\u{1}\u{1f}\u{7f}é\u{2028}😀")), "\"a\\\"b\\\\c\\n\\r\\t\\b\\f\\u0001\\u001f\u{7f}é\u{2028}😀\"");
    }

    /// Array indices first and ascending, then UTF-16 order, which is not the byte order past U+FFFF
    #[test]
    fn keys_come_in_a_javascript_objects_order() {
        assert_eq!(written(&json!({ "b": 1, "a": 2, "10": 3, "9": 4, "01": 5, "4294967295": 6, "4294967294": 7, "-1": 8 })), r#"{"9":4,"10":3,"4294967294":7,"-1":8,"01":5,"4294967295":6,"a":2,"b":1}"#);
        // U+FF5E sorts after U+1F600 in UTF-16 (0xFF5E > 0xD83D) and before it in UTF-8
        assert_eq!(written(&json!({ "\u{ff5e}": 1, "😀": 2, "a": 3 })), "{\"a\":3,\"😀\":2,\"\u{ff5e}\":1}");
        assert_eq!(written(&json!({})), "{}");
        assert_eq!(written(&json!([{}, [1, "x"], null, true, false])), r#"[{},[1,"x"],null,true,false]"#);
        let mut out = Vec::new();
        assert!(normalizer().value(&mut out, &json!({ "a": { "__proto__": 1 } })).is_err());
    }

    #[test]
    fn folders_read_as_their_placeholders_however_they_are_spelled() {
        let n = normalizer();
        assert_eq!(n.text("plain text"), "plain text");
        assert_eq!(n.text("c:\\WORK\\repo/out//golden\\fonts\\studio\\content\\\\fonts/arial.ttf"), "<studio-content>/fonts/arial.ttf");
        assert_eq!(n.text("C:/work/repo/out/golden/fonts/studio/ExtraContent/x and C:/work/repo/out/golden/fonts/assets/1.ttf"), "<studio>/ExtraContent/x and <repo>/.cache/assets/1.ttf");
        // (a folder without the separator after it is not the folder)
        assert_eq!(n.text("C:/work/repo/out/golden/fonts/studio"), "<repo>/out/golden/fonts/studio");
        assert_eq!(n.text("//srv\\state//modules/x and /SRV/STATE/y"), "<repo>/.cache/modules/x and <repo>/.cache/y");
        // Literal folders are replaced as they are spelled: the project before the repository that holds it
        assert_eq!(n.text("C:\\work\\repo\\out\\golden\\project\\source\\a.luau"), "<project>\\source\\a.luau");
        assert_eq!(n.text("C:/work/repo/out/golden/project/a and C:/work/repo/fixtures/b"), "<project>/a and <repo>/fixtures/b");
        assert_eq!(n.text("C:\\\\work\\\\repo\\\\x"), "<repo>\\\\x");
        assert_eq!(n.text("c:/work/repo/x"), "c:/work/repo/x");
    }

    #[test]
    fn a_studio_install_reads_as_its_placeholders() {
        let n = normalizer();
        assert_eq!(n.text("C:\\Programs\\Local\\Roblox\\Versions\\version-0123abcDEF\\content\\fonts\\a.ttf"), "<studio-content>/fonts\\a.ttf");
        assert_eq!(n.text("d:/x y/ROBLOX//versions/version-ff/ExtraContent/LuaPackages"), "<studio>/ExtraContent/LuaPackages");
        // The folders before Roblox are taken lazily: the first version folder that completes the match,
        // which for the content folder is the first one with a content folder in it
        assert_eq!(n.text("C:/Roblox/Versions/version-1/Roblox/Versions/version-2/x"), "<studio>/Roblox/Versions/version-2/x");
        assert_eq!(n.text("C:/Roblox/Versions/version-1/a/Roblox/Versions/version-2/x"), "<studio>/a/Roblox/Versions/version-2/x");
        assert_eq!(n.text("C:/Roblox/Versions/version-1/Roblox/Versions/version-2/content/x"), "<studio-content>/x");
        assert_eq!(n.text("C:/a/Roblox/Versions/version-1/other/Roblox/Versions/version-2/content/x"), "<studio-content>/x");
        assert_eq!(n.text("C:/Roblox/Versions/version-1/content/C:/Roblox/Versions/version-2/content/x"), "<studio-content>/<studio-content>/x");
        assert_eq!(n.text("C:/Roblox/Versions/version-1/contents/x"), "<studio>/contents/x");
        // A drive letter after another letter, folders of other letters and of mixed separators
        assert_eq!(n.text("xC:/Roblox/Versions/version-1/content/y D:/q/Roblox/Versions/version-2/z"), "x<studio-content>/y <studio>/z");
        assert_eq!(n.text("C:/é/Roblox/Versions/version-1/content/x"), "<studio-content>/x");
        assert_eq!(n.text("C:/a b/c\\d/Roblox\\\\Versions//version-abc\\/content\\x"), "<studio-content>/x");
        // No match: a quote in a folder name, no hex digits, no separator after the version
        assert_eq!(n.text("C:/a\"b/Roblox/Versions/version-1/x"), "C:/a\"b/Roblox/Versions/version-1/x");
        assert_eq!(n.text("C:/Roblox/Versions/version-/x"), "C:/Roblox/Versions/version-/x");
        assert_eq!(n.text("C:/Roblox/Versions/version-12"), "C:/Roblox/Versions/version-12");
        assert_eq!(n.text("see \"C:/p/Roblox/Versions/version-9/content/a\" and \"E:\\Roblox\\Versions\\version-a\\b\""), "see \"<studio-content>/a\" and \"<studio>/b\"");
    }

    #[test]
    fn printed_addresses_read_as_one() {
        let n = normalizer();
        assert_eq!(n.text("table: 0x00000123abc function: 0xDEADbeef, thread: 0x1"), "table: 0x? function: 0x?, thread: 0x?");
        assert_eq!(n.text("userdata: 0x12 buffer: 0x3f"), "userdata: 0x? buffer: 0x?");
        // A word before the kind, no digits, or another kind: as it is
        assert_eq!(n.text("mytable: 0x12 table: 0x table:0x12 vector: 0x12 _table: 0x1"), "mytable: 0x12 table: 0x table:0x12 vector: 0x12 _table: 0x1");
        assert_eq!(n.text("étable: 0x12 (table: 0x12)"), "étable: 0x? (table: 0x?)");
        assert_eq!(n.text("table: 0x12table: 0x34"), "table: 0x?table: 0x34");
    }

    #[test]
    fn a_scene_loses_its_timings_and_hint_and_nothing_else() {
        let scene = json!({
            "status": "ok",
            "nodes": [{ "id": 1, "rect": [0, 0.5, 10.25, 1e-7], "name": "C:/work/repo/fixtures/a.luau" }],
            "diagnostics": { "timings": { "export": 0.01 }, "hint": "mount it", "output": [{ "text": "table: 0x7f" }], "fonts": {}, "missingFontAssets": [12] },
            "images": {},
        });
        let mut out = Vec::new();
        normalizer().scene(&mut out, &scene).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            r#"{"diagnostics":{"fonts":{},"missingFontAssets":[12],"output":[{"text":"table: 0x?"}]},"images":{},"nodes":[{"id":1,"name":"<repo>/fixtures/a.luau","rect":[0,0.5,10.25,1e-7]}],"status":"ok"}"#
        );
        // (Node's sha256 of JSON.stringify({ status: "scene", scene: { status: "ok" } }))
        assert_eq!(normalizer().scene_digest(&json!({ "status": "ok" })).unwrap(), "2009998afee91f40022841f607cfb6cc4bfecbb30358d87cc3d998699d9481b8");
        // A live session's scene is digested alone (Node's sha256 of JSON.stringify({ status: "ok" })), and
        // its timings do not count
        assert_eq!(normalizer().session_scene_digest(&json!({ "status": "ok" })).unwrap(), "a29ee2b15c494311c52521766e44af56a3ad2248e7a8ab465e5206463c13d288");
        assert_eq!(
            normalizer().session_scene_digest(&json!({ "status": "ok", "diagnostics": { "timings": { "export": 1 } } })).unwrap(),
            normalizer().session_scene_digest(&json!({ "status": "ok", "diagnostics": { "timings": { "export": 2 }, "hint": "x" } })).unwrap()
        );
    }

    #[test]
    fn what_the_checker_alone_can_order_is_left_to_it() {
        let n = normalizer();
        assert!(n.scene_digest(&json!({ "images": ["<repo>/.cache/editable-images/12-3.png"] })).is_err());
        assert!(n.scene_digest(&json!({ "diagnostics": { "fonts": ["b", "a"] } })).is_err());
        assert!(n.scene_digest(&json!({ "diagnostics": { "missingFontAssets": [2, 1] } })).is_err());
        assert!(n.scene_digest(&json!({ "diagnostics": { "missingFontAssets": [2] } })).is_ok());
        assert!(n.scene_digest(&json!([])).is_err());
        assert!(Normalizer::from_job(&json!({ "folders": [{ "lead": 0, "parts": ["C:", "é"], "to": "x" }], "literals": [] })).is_err());
    }
}
