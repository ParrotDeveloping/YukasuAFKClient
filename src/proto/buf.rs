//! Reading and writing Minecraft's primitive wire types.

#[derive(Debug, Clone)]
pub struct Short;

impl std::fmt::Display for Short {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("paket beklenenden kısa ya da bozuk")
    }
}

pub type Res<T> = Result<T, Short>;

pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    pub fn rest(&self) -> &'a [u8] {
        self.data
    }

    pub fn bytes(&mut self, n: usize) -> Res<&'a [u8]> {
        if n > self.data.len() {
            return Err(Short);
        }
        let (head, tail) = self.data.split_at(n);
        self.data = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Res<[u8; N]> {
        Ok(self.bytes(N)?.try_into().unwrap())
    }

    pub fn u8(&mut self) -> Res<u8> {
        Ok(self.bytes(1)?[0])
    }

    pub fn bool(&mut self) -> Res<bool> {
        Ok(self.u8()? != 0)
    }

    pub fn i16(&mut self) -> Res<i16> {
        Ok(i16::from_be_bytes(self.array()?))
    }

    pub fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_be_bytes(self.array()?))
    }

    pub fn i64(&mut self) -> Res<i64> {
        Ok(i64::from_be_bytes(self.array()?))
    }

    pub fn f32(&mut self) -> Res<f32> {
        Ok(f32::from_be_bytes(self.array()?))
    }

    pub fn f64(&mut self) -> Res<f64> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    pub fn uuid(&mut self) -> Res<u128> {
        Ok(u128::from_be_bytes(self.array()?))
    }

    pub fn varint(&mut self) -> Res<i32> {
        let mut value = 0u32;
        for shift in (0..35).step_by(7) {
            let byte = self.u8()?;
            value |= ((byte & 0x7f) as u32) << shift;
            if byte & 0x80 == 0 {
                return Ok(value as i32);
            }
        }
        Err(Short)
    }

    pub fn varlong(&mut self) -> Res<i64> {
        let mut value = 0u64;
        for shift in (0..70).step_by(7) {
            let byte = self.u8()?;
            value |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(value as i64);
            }
        }
        Err(Short)
    }

    pub fn f64s<const N: usize>(&mut self) -> Res<[f64; N]> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.f64()?;
        }
        Ok(out)
    }

    /// A velocity in the packed form used since 1.21.9: three 15-bit fractions and a shared scale.
    pub fn packed_velocity(&mut self) -> Res<[f64; 3]> {
        let first = self.u8()? as u64;
        if first == 0 {
            return Ok([0.0; 3]);
        }
        let second = self.u8()? as u64;
        let bits = (self.i32()? as u32 as u64) << 16 | second << 8 | first;
        let mut scale = first & 3;
        if first & 4 != 0 {
            scale |= (self.varint()? as u32 as u64) << 2;
        }
        Ok([3, 18, 33].map(|at| ((bits >> at & 32767).min(32766) as f64 * 2.0 / 32766.0 - 1.0) * scale as f64))
    }

    /// A varint used as a length; negative values are rejected.
    pub fn len(&mut self) -> Res<usize> {
        usize::try_from(self.varint()?).map_err(|_| Short)
    }

    pub fn string(&mut self) -> Res<&'a str> {
        let len = self.len()?;
        std::str::from_utf8(self.bytes(len)?).map_err(|_| Short)
    }

    pub fn byte_array(&mut self) -> Res<&'a [u8]> {
        let len = self.len()?;
        self.bytes(len)
    }
}

pub struct Writer {
    pub data: Vec<u8>,
}

impl Writer {
    pub fn packet(id: i32) -> Self {
        let mut w = Self { data: Vec::with_capacity(64) };
        w.varint(id);
        w
    }

    pub fn raw(&mut self, bytes: &[u8]) -> &mut Self {
        self.data.extend_from_slice(bytes);
        self
    }

    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.raw(&[v])
    }

    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.u8(v as u8)
    }

    pub fn varint(&mut self, v: i32) -> &mut Self {
        push_varint(&mut self.data, v);
        self
    }

    pub fn string(&mut self, s: &str) -> &mut Self {
        self.byte_array(s.as_bytes())
    }

    pub fn byte_array(&mut self, b: &[u8]) -> &mut Self {
        self.varint(b.len() as i32).raw(b)
    }
}

macro_rules! put {
    ($($name:ident: $t:ty),*) => {
        impl Writer { $(pub fn $name(&mut self, v: $t) -> &mut Self { self.raw(&v.to_be_bytes()) })* }
    };
}
put!(u16: u16, i16: i16, i32: i32, i64: i64, f32: f32, f64: f64, uuid: u128);

impl Writer {
    /// The other direction of `Reader::packed_velocity`.
    pub fn packed_vec(&mut self, v: [f64; 3]) -> &mut Self {
        let max = v.iter().fold(0.0f64, |m, c| m.max(c.abs()));
        if max < 3.051944088384301e-5 {
            return self.u8(0);
        }
        let scale = max.ceil() as u64;
        let more = scale > 3;
        let mut bits = if more { scale & 3 | 4 } else { scale };
        for (c, at) in v.iter().zip([3, 18, 33]) {
            bits |= ((c / scale as f64 * 0.5 + 0.5) * 32766.0).round() as u64 * (1 << at);
        }
        self.u8(bits as u8).u8((bits >> 8) as u8).i32((bits >> 16) as u32 as i32);
        if more { self.varint((scale >> 2) as i32) } else { self }
    }
}

pub fn push_varint(out: &mut Vec<u8>, v: i32) {
    let mut v = v as u32;
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_round_trip() {
        for v in [0, 1, 127, 128, 255, 25565, 2097151, i32::MAX, -1, i32::MIN] {
            let mut out = Vec::new();
            push_varint(&mut out, v);
            assert_eq!(Reader::new(&out).varint().unwrap(), v);
        }
        assert!(Reader::new(&[0xff; 6]).varint().is_err());
    }

    #[test]
    fn truncated_input_is_an_error() {
        assert!(Reader::new(&[5, b'a']).string().is_err());
        assert!(Reader::new(&[0xff, 0xff, 0xff, 0xff, 0x0f]).byte_array().is_err());
    }
}
