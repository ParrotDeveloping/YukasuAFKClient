//! TCP connection with Minecraft framing, zlib compression and AES/CFB8 encryption.

use super::buf::{Reader, Writer, push_varint};
use crate::win;
use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const MAX_FRAME: usize = 1 << 21;
const MAX_PACKET: usize = 8 << 20;
/// Buffers that grew past this for a large packet are given back to the system afterwards.
const KEEP_BUFFER: usize = 64 << 10;

fn bad(msg: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg.to_owned())
}

struct Cfb8 {
    aes: Aes128,
    iv: [u8; 16],
}

impl Cfb8 {
    fn new(key: &[u8; 16]) -> Self {
        Self { aes: Aes128::new(key.into()), iv: *key }
    }

    fn apply(&mut self, data: &mut [u8], decrypt: bool) {
        for byte in data {
            let mut block = self.iv.into();
            self.aes.encrypt_block(&mut block);
            let input = *byte;
            *byte ^= block[0];
            self.iv.copy_within(1.., 0);
            self.iv[15] = if decrypt { input } else { *byte };
        }
    }
}

pub struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
    /// Start of the unread bytes in `buf`.
    pos: usize,
    threshold: Option<usize>,
    dec: Option<Cfb8>,
    enc: Option<Cfb8>,
    inflate: Decompress,
    pub bytes_in: u64,
}

impl Conn {
    pub fn open(host: &str, port: u16) -> io::Result<Self> {
        let mut last = bad("adres bulunamadı");
        for addr in (host, port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&addr, Duration::from_secs(8)) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
                    return Ok(Self {
                        stream,
                        buf: Vec::new(),
                        pos: 0,
                        threshold: None,
                        dec: None,
                        enc: None,
                        inflate: Decompress::new(true),
                        bytes_in: 0,
                    });
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    pub fn encrypt(&mut self, key: &[u8; 16]) {
        self.enc = Some(Cfb8::new(key));
        let mut dec = Cfb8::new(key);
        let pos = self.pos;
        dec.apply(&mut self.buf[pos..], true);
        self.dec = Some(dec);
    }

    pub fn set_compression(&mut self, threshold: i32) {
        self.threshold = usize::try_from(threshold).ok();
    }

    /// Waits up to `timeout` for data and buffers it. `Ok(false)` means nothing arrived.
    pub fn fill(&mut self, timeout: Duration) -> io::Result<bool> {
        // Not a read timeout: Windows may lose data when it cancels a read that is just finishing.
        if !win::wait_readable(&self.stream, timeout)? {
            return Ok(false);
        }
        let mut chunk = [0u8; 16 << 10];
        match self.stream.read(&mut chunk) {
            Ok(0) => Err(io::Error::new(ErrorKind::UnexpectedEof, "sunucu bağlantıyı kapattı")),
            Ok(n) => {
                if let Some(dec) = &mut self.dec {
                    dec.apply(&mut chunk[..n], true);
                }
                self.buf.extend_from_slice(&chunk[..n]);
                self.bytes_in += n as u64;
                Ok(true)
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Takes the next buffered packet that `wanted` accepts, as (id, body).
    /// Unwanted packets (chunks, entities...) are dropped after inflating only their first bytes.
    pub fn next(&mut self, wanted: impl Fn(i32) -> bool) -> io::Result<Option<(i32, Vec<u8>)>> {
        loop {
            let avail = &self.buf[self.pos..];
            let mut r = Reader::new(avail);
            let len = match r.varint() {
                Ok(len) if (0..=MAX_FRAME as i32).contains(&len) => len as usize,
                Ok(_) => return Err(bad("geçersiz paket boyutu")),
                Err(_) if avail.len() >= 5 => return Err(bad("geçersiz paket boyutu")),
                Err(_) => {
                    self.compact();
                    return Ok(None);
                }
            };
            let Ok(frame) = r.bytes(len) else {
                self.compact();
                return Ok(None);
            };
            let packet = unpack(frame, self.threshold.is_some(), &mut self.inflate, &wanted);
            self.pos = self.buf.len() - r.rest().len();
            if let Some(packet) = packet? {
                return Ok(Some(packet));
            }
        }
    }

    fn compact(&mut self) {
        self.buf.drain(..self.pos);
        self.pos = 0;
        if self.buf.capacity() > KEEP_BUFFER && self.buf.len() < KEEP_BUFFER / 2 {
            self.buf.shrink_to(KEEP_BUFFER / 2);
        }
    }

    pub fn send(&mut self, packet: &Writer) -> io::Result<()> {
        let body = &packet.data;
        let mut inner = Vec::with_capacity(body.len() + 5);
        match self.threshold {
            None => inner.extend_from_slice(body),
            Some(t) if body.len() < t => {
                inner.push(0);
                inner.extend_from_slice(body);
            }
            Some(_) => {
                push_varint(&mut inner, body.len() as i32);
                // zlib output is never larger than this for our packet sizes.
                inner.reserve(body.len() + 64);
                Compress::new(Compression::fast(), true)
                    .compress_vec(body, &mut inner, FlushCompress::Finish)
                    .map_err(|_| bad("sıkıştırma hatası"))?;
            }
        }
        let mut frame = Vec::with_capacity(inner.len() + 3);
        push_varint(&mut frame, inner.len() as i32);
        frame.extend_from_slice(&inner);
        if let Some(enc) = &mut self.enc {
            enc.apply(&mut frame, false);
        }
        self.stream.write_all(&frame)
    }
}

fn unpack(
    frame: &[u8],
    compressed: bool,
    inflate: &mut Decompress,
    wanted: &impl Fn(i32) -> bool,
) -> io::Result<Option<(i32, Vec<u8>)>> {
    let mut r = Reader::new(frame);
    let short = |_| bad("bozuk paket");
    let size = if compressed { r.len().map_err(short)? } else { 0 };
    if size == 0 {
        if r.rest().is_empty() {
            return Ok(None);
        }
        let id = r.varint().map_err(short)?;
        return Ok(wanted(id).then(|| (id, r.rest().to_vec())));
    }
    if size > MAX_PACKET {
        return Err(bad("paket çok büyük"));
    }
    let broken = |_| bad("açılamayan sıkıştırılmış paket");
    inflate.reset(true);
    let mut head = [0u8; 5];
    inflate.decompress(r.rest(), &mut head, FlushDecompress::None).map_err(broken)?;
    let id = Reader::new(&head[..inflate.total_out() as usize]).varint().map_err(short)?;
    if !wanted(id) {
        return Ok(None);
    }
    inflate.reset(true);
    let mut out = Vec::with_capacity(size);
    inflate.decompress_vec(r.rest(), &mut out, FlushDecompress::Finish).map_err(broken)?;
    if out.len() != size {
        return Err(bad("paket boyutu tutmuyor"));
    }
    let mut body = Reader::new(&out);
    let id = body.varint().map_err(short)?;
    let skip = out.len() - body.rest().len();
    out.drain(..skip);
    Ok(Some((id, out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfb8_matches_known_vector() {
        // NIST SP 800-38A, F.3.7 (CFB8-AES128), first 8 bytes. Minecraft uses the key as IV, the vector does not.
        let key = [0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c];
        let iv = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let plain = [0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96];
        let mut data = plain;
        let mut enc = Cfb8 { iv, ..Cfb8::new(&key) };
        enc.apply(&mut data, false);
        assert_eq!(data, [0x3b, 0x79, 0x42, 0x4c, 0x9c, 0x0d, 0xd4, 0x36]);
        let mut dec = Cfb8 { iv, ..Cfb8::new(&key) };
        dec.apply(&mut data, true);
        assert_eq!(data, plain);
    }

    #[test]
    fn waiting_ends_with_data_or_time() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut conn = Conn::open("127.0.0.1", server.local_addr().unwrap().port()).unwrap();
        let (mut peer, _) = server.accept().unwrap();
        for _ in 0..3 {
            assert!(!conn.fill(Duration::from_millis(5)).unwrap());
        }
        peer.write_all(&[2, 9, 7]).unwrap();
        assert!(conn.fill(Duration::from_secs(5)).unwrap());
        assert_eq!(conn.next(|_| true).unwrap(), Some((9, vec![7])));
        drop(peer);
        assert!(conn.fill(Duration::from_secs(5)).is_err());
    }

    #[test]
    fn compressed_packets_can_be_skipped_or_read() {
        let body = [vec![7u8], vec![42u8; 5000]].concat();
        let mut frame = Vec::new();
        push_varint(&mut frame, body.len() as i32);
        frame.reserve(6000);
        Compress::new(Compression::fast(), true).compress_vec(&body, &mut frame, FlushCompress::Finish).unwrap();
        let mut inflate = Decompress::new(true);
        assert!(unpack(&frame, true, &mut inflate, &|id| id == 8).unwrap().is_none());
        let (id, data) = unpack(&frame, true, &mut inflate, &|id| id == 7).unwrap().unwrap();
        assert_eq!((id, data.len()), (7, 5000));
    }
}
