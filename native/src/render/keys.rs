//! Layer cache keys: what a layer is made from, written as tagged binary values instead of JSON text. Two values
//! give the same key exactly when their JSON text was the same (a float by its bits, a whole one by its integer;
//! NaN and the infinities are JSON's null), so the caches hit and miss as they did; the key is built without
//! formatting a number and is shorter for the whole numbers most sizes and positions are.
//!
//! The bytes are kept in a `String` (each byte the char of that code), since the caches and their diagnostics
//! name layers by `"<kind>:<key>"` strings. R_INTERFACE_TEXT_LAYER_KEYS=1 writes the JSON text instead, for reading a key
//! in a diagnostic (R_INTERFACE_DEBUG_LAYER_MISSES).

use serde::ser::{self, Serialize};

const NULL: u8 = 0x00;
const FALSE: u8 = 0x01;
const TRUE: u8 = 0x02;
const INT: u8 = 0x03;
const WHOLE_F64: u8 = 0x04;
const F64: u8 = 0x05;
const WHOLE_F32: u8 = 0x06;
const F32: u8 = 0x07;
const STR: u8 = 0x08;
const BYTES: u8 = 0x09;
const SEQ: u8 = 0x0a;
const END: u8 = 0x0b;
const VARIANT: u8 = 0x0c;
const MAP: u8 = 0x0d;
const SHORT_F64: u8 = 0x0e;

/// Never made: writing a key cannot fail (the `Result` is what `serde_json::to_string` gave its callers)
#[derive(Debug)]
pub struct KeyError(String);

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for KeyError {}
impl ser::Error for KeyError {
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        KeyError(message.to_string())
    }
}

fn text_keys() -> bool {
    static TEXT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TEXT.get_or_init(|| std::env::var("R_INTERFACE_TEXT_LAYER_KEYS").as_deref() == Ok("1"))
}

/// The key of `value`
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String, KeyError> {
    if text_keys() {
        return serde_json::to_string(value).map_err(|error| KeyError(error.to_string()));
    }
    let mut out = String::with_capacity(96);
    value.serialize(Writer { out: &mut out })?;
    Ok(out)
}

struct Writer<'a> {
    out: &'a mut String,
}

impl Writer<'_> {
    #[inline]
    fn byte(&mut self, byte: u8) {
        self.out.push(byte as char);
    }
    /// A length or a zigzag integer, seven bits a byte
    #[inline]
    fn varint(&mut self, mut value: u128) {
        while value >= 0x80 {
            self.byte(value as u8 | 0x80);
            value >>= 7;
        }
        self.byte(value as u8);
    }
    #[inline]
    fn int(&mut self, tag: u8, value: i128) {
        self.byte(tag);
        self.varint(((value << 1) ^ (value >> 127)) as u128);
    }
    fn str(&mut self, text: &str) {
        self.byte(STR);
        self.varint(text.len() as u128);
        self.out.push_str(text);
    }
}

impl<'a> ser::Serializer for Writer<'a> {
    type Ok = ();
    type Error = KeyError;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn serialize_bool(mut self, value: bool) -> Result<(), KeyError> {
        self.byte(if value { TRUE } else { FALSE });
        Ok(())
    }
    fn serialize_i8(mut self, value: i8) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_i16(mut self, value: i16) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_i32(mut self, value: i32) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_i64(mut self, value: i64) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_i128(mut self, value: i128) -> Result<(), KeyError> {
        self.int(INT, value);
        Ok(())
    }
    fn serialize_u8(mut self, value: u8) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_u16(mut self, value: u16) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_u32(mut self, value: u32) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_u64(mut self, value: u64) -> Result<(), KeyError> {
        self.int(INT, value.into());
        Ok(())
    }
    fn serialize_u128(mut self, value: u128) -> Result<(), KeyError> {
        // (JSON writes every integer by its digits: one above i128's range keeps its own tag byte)
        match i128::try_from(value) {
            Ok(value) => self.int(INT, value),
            Err(_) => {
                self.byte(BYTES);
                self.varint(16);
                value.to_le_bytes().into_iter().for_each(|byte| self.byte(byte));
            }
        }
        Ok(())
    }
    fn serialize_f32(mut self, value: f32) -> Result<(), KeyError> {
        if !value.is_finite() {
            self.byte(NULL);
        } else if value == (value as i32) as f32 && value.abs() < 16_777_216.0 && !(value == 0.0 && value.is_sign_negative()) {
            self.int(WHOLE_F32, (value as i32).into());
        } else {
            self.byte(F32);
            value.to_bits().to_le_bytes().into_iter().for_each(|byte| self.byte(byte));
        }
        Ok(())
    }
    fn serialize_f64(mut self, value: f64) -> Result<(), KeyError> {
        if !value.is_finite() {
            self.byte(NULL);
        } else if value == (value as i64) as f64 && value.abs() < 9_007_199_254_740_992.0 && !(value == 0.0 && value.is_sign_negative()) {
            self.int(WHOLE_F64, (value as i64).into());
        } else if f64::from(value as f32) == value {
            // (a float32 value, as halves and quarters are: its four bytes)
            self.byte(SHORT_F64);
            (value as f32).to_bits().to_le_bytes().into_iter().for_each(|byte| self.byte(byte));
        } else {
            self.byte(F64);
            value.to_bits().to_le_bytes().into_iter().for_each(|byte| self.byte(byte));
        }
        Ok(())
    }
    fn serialize_char(mut self, value: char) -> Result<(), KeyError> {
        self.str(value.encode_utf8(&mut [0; 4]));
        Ok(())
    }
    fn serialize_str(mut self, value: &str) -> Result<(), KeyError> {
        self.str(value);
        Ok(())
    }
    fn serialize_bytes(mut self, value: &[u8]) -> Result<(), KeyError> {
        // (JSON writes bytes as a sequence of numbers)
        self.byte(SEQ);
        for &byte in value {
            self.int(INT, byte.into());
        }
        self.byte(END);
        Ok(())
    }
    fn serialize_none(mut self) -> Result<(), KeyError> {
        self.byte(NULL);
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), KeyError> {
        value.serialize(self)
    }
    fn serialize_unit(mut self) -> Result<(), KeyError> {
        self.byte(NULL);
        Ok(())
    }
    fn serialize_unit_struct(mut self, _name: &'static str) -> Result<(), KeyError> {
        self.byte(NULL);
        Ok(())
    }
    fn serialize_unit_variant(mut self, _name: &'static str, _index: u32, variant: &'static str) -> Result<(), KeyError> {
        self.str(variant);
        Ok(())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _name: &'static str, value: &T) -> Result<(), KeyError> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(mut self, _name: &'static str, _index: u32, variant: &'static str, value: &T) -> Result<(), KeyError> {
        self.byte(VARIANT);
        self.str(variant);
        value.serialize(self)
    }
    fn serialize_seq(mut self, _len: Option<usize>) -> Result<Self, KeyError> {
        self.byte(SEQ);
        Ok(self)
    }
    fn serialize_tuple(mut self, _len: usize) -> Result<Self, KeyError> {
        self.byte(SEQ);
        Ok(self)
    }
    fn serialize_tuple_struct(mut self, _name: &'static str, _len: usize) -> Result<Self, KeyError> {
        self.byte(SEQ);
        Ok(self)
    }
    fn serialize_tuple_variant(mut self, _name: &'static str, _index: u32, variant: &'static str, _len: usize) -> Result<Self, KeyError> {
        self.byte(VARIANT);
        self.str(variant);
        self.byte(SEQ);
        Ok(self)
    }
    fn serialize_map(mut self, _len: Option<usize>) -> Result<Self, KeyError> {
        self.byte(MAP);
        Ok(self)
    }
    fn serialize_struct(mut self, _name: &'static str, _len: usize) -> Result<Self, KeyError> {
        self.byte(MAP);
        Ok(self)
    }
    fn serialize_struct_variant(mut self, _name: &'static str, _index: u32, variant: &'static str, _len: usize) -> Result<Self, KeyError> {
        self.byte(VARIANT);
        self.str(variant);
        self.byte(MAP);
        Ok(self)
    }
}

impl ser::SerializeSeq for Writer<'_> {
    type Ok = ();
    type Error = KeyError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), KeyError> {
        value.serialize(Writer { out: self.out })
    }
    fn end(mut self) -> Result<(), KeyError> {
        self.byte(END);
        Ok(())
    }
}
impl ser::SerializeTuple for Writer<'_> {
    type Ok = ();
    type Error = KeyError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), KeyError> {
        value.serialize(Writer { out: self.out })
    }
    fn end(mut self) -> Result<(), KeyError> {
        self.byte(END);
        Ok(())
    }
}
impl ser::SerializeTupleStruct for Writer<'_> {
    type Ok = ();
    type Error = KeyError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), KeyError> {
        value.serialize(Writer { out: self.out })
    }
    fn end(mut self) -> Result<(), KeyError> {
        self.byte(END);
        Ok(())
    }
}
impl ser::SerializeTupleVariant for Writer<'_> {
    type Ok = ();
    type Error = KeyError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), KeyError> {
        value.serialize(Writer { out: self.out })
    }
    fn end(mut self) -> Result<(), KeyError> {
        self.byte(END);
        Ok(())
    }
}
impl ser::SerializeMap for Writer<'_> {
    type Ok = ();
    type Error = KeyError;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), KeyError> {
        key.serialize(Writer { out: self.out })
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), KeyError> {
        value.serialize(Writer { out: self.out })
    }
    fn end(mut self) -> Result<(), KeyError> {
        self.byte(END);
        Ok(())
    }
}
impl ser::SerializeStruct for Writer<'_> {
    type Ok = ();
    type Error = KeyError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<(), KeyError> {
        self.str(name);
        value.serialize(Writer { out: self.out })
    }
    fn end(mut self) -> Result<(), KeyError> {
        self.byte(END);
        Ok(())
    }
}
impl ser::SerializeStructVariant for Writer<'_> {
    type Ok = ();
    type Error = KeyError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<(), KeyError> {
        self.str(name);
        value.serialize(Writer { out: self.out })
    }
    fn end(mut self) -> Result<(), KeyError> {
        self.byte(END);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key<T: Serialize + ?Sized>(value: &T) -> String {
        let mut out = String::new();
        value.serialize(Writer { out: &mut out }).unwrap();
        out
    }

    /// Values of one shape have the same key exactly when they have the same JSON text
    #[test]
    fn keys_are_equal_where_the_json_text_was() {
        type Fill = ([f64; 2], [f64; 2], [f64; 4], [u8; 3], f64, [f64; 4], Option<[i64; 2]>, bool);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        // Numbers drawn from a few values that JSON tells apart or does not: whole and not, the zeros, NaN and
        // the infinities (all null), neighbours one bit apart
        let numbers = [0.0, -0.0, 1.0, -1.0, 0.5, 0.1, f64::from_bits(0.1f64.to_bits() + 1), 120.0, 1e300, 9_007_199_254_740_992.0, 9_007_199_254_740_994.0, f64::NAN, -f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 123.456];
        let mut number = || numbers[(next() % numbers.len() as u64) as usize];
        // (two numbers vary, so many pairs of the 400 are equal)
        let fills: Vec<Fill> = (0..400)
            .map(|index| ([number(), 7.5], [number(), 2.0], [1.0, 0.0, 10.0, 20.0], [3, 0, 255], 0.25, [4.0; 4], (index % 2 != 0).then_some([-2, 0]), true))
            .collect();
        let (mut same, mut different) = (0, 0);
        for a in &fills {
            for b in &fills {
                let text = serde_json::to_string(a).unwrap() == serde_json::to_string(b).unwrap();
                assert_eq!(key(a) == key(b), text, "{a:?} and {b:?}");
                same += usize::from(text);
                different += usize::from(!text);
            }
        }
        assert!(same > 400 && different > 10_000, "{same} pairs equal, {different} not");

        // Scene values (a UIGradient object as a key holds it): maps, strings, nested arrays, integers and floats
        let values = [
            json!({"rotation": 90, "colors": [[0, [255, 0, 0]], [1, [0, 0, 255]]], "transparency": [[0, 0], [1, 0.5]]}),
            json!({"rotation": 90.0, "colors": [[0, [255, 0, 0]], [1, [0, 0, 255]]], "transparency": [[0, 0], [1, 0.5]]}),
            json!({"rotation": 90, "colors": [[0, [255, 0, 0]], [1, [0, 0, 254]]], "transparency": [[0, 0], [1, 0.5]]}),
            json!({"rotation": 90, "colors": [[0, [255, 0, 0]], [1, [0, 0, 255]]]}),
            json!([[0, [255, 0, 0]], [1, [0, 0, 255]]]),
            json!([[0, 255, 0, 0], [1, 0, 0, 255]]),
            json!([[0, [255, 0, 0], 1], [0, 0, 255]]),
            json!(["a", "b"]),
            json!(["ab"]),
            json!(["a\u{b}", "b"]),
            json!([null, 0]),
            json!([0, null]),
            json!(null),
            json!("null"),
            json!(-1),
            json!(18446744073709551615u64),
            json!(true),
            json!(1),
            json!(1.0),
        ];
        for a in &values {
            for b in &values {
                assert_eq!(key(a) == key(b), serde_json::to_string(a).unwrap() == serde_json::to_string(b).unwrap(), "{a} and {b}");
            }
        }
        // (a value read back from its text has the key it had)
        for value in &values {
            let read: serde_json::Value = serde_json::from_str(&value.to_string()).unwrap();
            assert_eq!(key(&read), key(value));
        }
    }

    /// A key is built faster than its JSON text and is no longer for the whole numbers most keys hold
    #[test]
    fn keys_cost_less_than_json_text() {
        let fill = ([312.0f64, 96.0], [1280.5, 720.25], [0.0, 0.0, 312.0, 96.0], [41u8, 44, 52], 0.85f64, [12.0f64, 12.0, 12.0, 12.0], Some([1i64, 0]));
        let gradient = json!({"rotation": 90, "colors": [[0, [255, 255, 255]], [0.5, [201, 220, 255]], [1, [120, 150, 255]]], "transparency": [[0, 0], [1, 0.35]], "offset": [0, 0]});
        let stroke = (&gradient, [0.5f64, 0.5, 1280.5, 720.25], [10.125f64, 20.875, 300.0, 80.0], [255u8, 255, 255], 1.0f64, [8.0f64; 4], [0.25f64, 0.75]);
        let least = |work: &dyn Fn() -> usize| {
            (0..7)
                .map(|_| {
                    let started = std::time::Instant::now();
                    let mut bytes = 0;
                    for _ in 0..20_000 {
                        bytes += work();
                    }
                    (started.elapsed().as_secs_f64() * 1e9 / 20_000.0, bytes / 20_000)
                })
                .fold((f64::INFINITY, 0), |best, run| if run.0 < best.0 { run } else { best })
        };
        let rows = [
            ("fill", least(&|| key(std::hint::black_box(&fill)).len()), least(&|| serde_json::to_string(std::hint::black_box(&fill)).unwrap().len())),
            ("gradient stroke", least(&|| key(std::hint::black_box(&stroke)).len()), least(&|| serde_json::to_string(std::hint::black_box(&stroke)).unwrap().len())),
        ];
        for (name, (key_ns, key_bytes), (json_ns, json_bytes)) in rows {
            eprintln!("layer key, {name}: {key_ns:.0} ns and {key_bytes} bytes; JSON text {json_ns:.0} ns and {json_bytes} bytes ({:.1}x)", json_ns / key_ns);
            assert!(key_bytes <= json_bytes, "{name}: {key_bytes} bytes, JSON {json_bytes}");
        }
    }
}
