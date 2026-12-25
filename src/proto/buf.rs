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
