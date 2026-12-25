//! Minimal NBT reader. Values become `serde_json::Value`, so chat components sent as NBT
//! (1.20.3+) and as JSON (older versions) share one code path.

use super::buf::{Reader, Res, Short};
use serde_json::{Map, Value};

const MAX_DEPTH: u32 = 128;

/// Network NBT without a root name (1.20.2+).
pub fn read_unnamed(r: &mut Reader) -> Res<Value> {
    match r.u8()? {
        0 => Ok(Value::Null),
        tag => payload(r, tag, 0),
    }
}

/// Classic NBT whose root compound carries a name (up to 1.20.1).
pub fn read_named(r: &mut Reader) -> Res<Value> {
    match r.u8()? {
        0 => Ok(Value::Null),
        tag => {
            string(r)?;
            payload(r, tag, 0)
        }
    }
}

/// Steps over a value without building it.
pub fn skip_unnamed(r: &mut Reader) -> Res<()> {
    match r.u8()? {
        0 => Ok(()),
        tag => skip(r, tag, 0),
    }
}

pub fn skip_named(r: &mut Reader) -> Res<()> {
    match r.u8()? {
        0 => Ok(()),
        tag => {
            skip_string(r)?;
            skip(r, tag, 0)
        }
    }
}

fn skip_string(r: &mut Reader) -> Res<()> {
    let len = r.u16()? as usize;
    r.bytes(len).map(drop)
}

fn skip(r: &mut Reader, tag: u8, depth: u32) -> Res<()> {
    if depth > MAX_DEPTH {
        return Err(Short);
    }
    // Bytes per element, for the types whose size does not depend on their content.
    let size = |tag| [0, 1, 2, 4, 8, 4, 8].get(tag as usize).copied().filter(|n| *n > 0);
    if let Some(n) = size(tag) {
        return r.bytes(n).map(drop);
    }
    let mut array = |n: usize| {
        let len = r.i32()?.max(0) as usize;
        r.bytes(len.saturating_mul(n)).map(drop)
    };
    match tag {
        7 => array(1),
        11 => array(4),
        12 => array(8),
        8 => skip_string(r),
        9 => {
            let inner = r.u8()?;
            let len = r.i32()?.max(0);
            if inner == 0 && len > 0 {
                return Err(Short);
            }
            (0..len).try_for_each(|_| skip(r, inner, depth + 1))
        }
        10 => loop {
            let inner = r.u8()?;
            if inner == 0 {
                return Ok(());
            }
            skip_string(r)?;
            skip(r, inner, depth + 1)?;
        },
        _ => Err(Short),
    }
}

fn string(r: &mut Reader) -> Res<String> {
    let len = r.u16()? as usize;
    Ok(decode_mutf8(r.bytes(len)?))
}

fn payload(r: &mut Reader, tag: u8, depth: u32) -> Res<Value> {
    if depth > MAX_DEPTH {
        return Err(Short);
    }
    Ok(match tag {
        1 => (r.u8()? as i8).into(),
        2 => r.i16()?.into(),
        3 => r.i32()?.into(),
        4 => r.i64()?.into(),
        5 => (r.f32()? as f64).into(),
        6 => r.f64()?.into(),
        7 => array(r, |r| Ok((r.u8()? as i8).into()))?,
        8 => string(r)?.into(),
        9 => {
            let inner = r.u8()?;
            let len = r.i32()?.max(0);
            if inner == 0 && len > 0 {
                return Err(Short);
            }
            let mut items = Vec::new();
            for _ in 0..len {
                items.push(payload(r, inner, depth + 1)?);
            }
            Value::Array(items)
        }
        10 => {
            let mut map = Map::new();
            loop {
                let inner = r.u8()?;
                if inner == 0 {
                    break;
                }
                let key = string(r)?;
                map.insert(key, payload(r, inner, depth + 1)?);
            }
            Value::Object(map)
        }
        11 => array(r, |r| Ok(r.i32()?.into()))?,
        12 => array(r, |r| Ok(r.i64()?.into()))?,
        _ => return Err(Short),
    })
}

fn array(r: &mut Reader, item: impl Fn(&mut Reader) -> Res<Value>) -> Res<Value> {
    let len = r.i32()?.max(0);
    (0..len).map(|_| item(r)).collect::<Res<Vec<_>>>().map(Value::Array)
}

/// Java's "modified UTF-8": characters outside the BMP are stored as two 3-byte surrogates.
fn decode_mutf8(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let mut units = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let at = |i: usize| (*bytes.get(i).unwrap_or(&0) & 0x3f) as u16;
    while i < bytes.len() {
        let b = bytes[i] as u16;
        if b < 0x80 {
            units.push(b);
            i += 1;
        } else if b >> 5 == 0b110 {
            units.push((b & 0x1f) << 6 | at(i + 1));
            i += 2;
        } else {
            units.push((b & 0x0f) << 12 | at(i + 1) << 6 | at(i + 2));
            i += 3;
        }
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_compound() {
        // {text:"hi", extra:["a"], bold:1b}
        let data = [
            10, 8, 0, 4, b't', b'e', b'x', b't', 0, 2, b'h', b'i', 9, 0, 5, b'e', b'x', b't', b'r', b'a', 8, 0,
            0, 0, 1, 0, 1, b'a', 1, 0, 4, b'b', b'o', b'l', b'd', 1, 0,
        ];
        let v = read_unnamed(&mut Reader::new(&data)).unwrap();
        assert_eq!(v, serde_json::json!({"text": "hi", "extra": ["a"], "bold": 1}));
        let mut r = Reader::new(&data);
        skip_unnamed(&mut r).unwrap();
        assert!(r.rest().is_empty());
    }

    #[test]
    fn surrogate_pairs_decode() {
        // U+1F600 in modified UTF-8
        assert_eq!(decode_mutf8(&[0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80]), "\u{1F600}");
    }
}
