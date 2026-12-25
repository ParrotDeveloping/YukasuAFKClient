//! Server list ping: MOTD, player count, latency and the version to connect with.

use super::buf::{Reader, Writer};
use super::conn::Conn;
use super::text::Text;
use super::versions::Version;
use super::{by_protocol, by_text, latest};
use crate::dns;
use serde_json::Value;
use std::time::{Duration, Instant};

pub struct Status {
    pub motd: Text,
    pub online: i64,
    pub max: i64,
    pub version_name: String,
    pub protocol: i32,
    pub latency_ms: u32,
}

impl Status {
    /// The version to log in with, or `None` when the server speaks one we do not know.
    pub fn best_version(&self) -> Option<&'static Version> {
        by_protocol(self.protocol).or_else(|| by_text(&self.version_name))
    }
}

pub fn handshake(protocol: i32, host: &str, port: u16, next: i32) -> Writer {
    let mut w = Writer::packet(0);
    w.varint(protocol).string(host).u16(port).varint(next);
    w
}

pub fn ping(host: &str, port: Option<u16>) -> Result<Status, String> {
    let (host, port) = dns::resolve(host, port);
    let mut conn = Conn::open(&host, port).map_err(|e| connect_error(&e))?;
    let io = |e: std::io::Error| connect_error(&e);
    conn.send(&handshake(latest().protocol, &host, port, 1)).map_err(io)?;
    conn.send(&Writer::packet(0)).map_err(io)?;
    let body = wait_packet(&mut conn, 0)?;
    let json = Reader::new(&body).string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(json).map_err(|_| "Sunucunun durum yanıtı okunamadı")?;

    let started = Instant::now();
    let mut w = Writer::packet(1);
    w.i64(1);
    conn.send(&w).map_err(io)?;
    // Some servers close the connection instead of answering; the status is still good.
    let latency = wait_packet(&mut conn, 1).map_or(0, |_| started.elapsed().as_millis().max(1) as u32);

    Ok(Status {
        motd: Text::from_component(&v["description"]),
        online: v["players"]["online"].as_i64().unwrap_or(0),
        max: v["players"]["max"].as_i64().unwrap_or(0),
        version_name: Text::legacy(v["version"]["name"].as_str().unwrap_or("?")).plain(),
        protocol: v["version"]["protocol"].as_i64().unwrap_or(-1) as i32,
        latency_ms: latency,
    })
}

fn wait_packet(conn: &mut Conn, id: i32) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some((_, body)) = conn.next(|got| got == id).map_err(|e| connect_error(&e))? {
            return Ok(body);
        }
        if Instant::now() > deadline {
            return Err("Sunucu durum isteğine yanıt vermedi".into());
        }
        conn.fill(Duration::from_millis(500)).map_err(|e| connect_error(&e))?;
    }
}

/// Turns OS errors into something a player can act on.
pub fn connect_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "Sunucu kapalı ya da port yanlış (bağlantı reddedildi)".into(),
        TimedOut | WouldBlock => "Sunucu yanıt vermiyor (zaman aşımı)".into(),
        ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof => "Sunucu bağlantıyı kapattı".into(),
        _ if matches!(e.raw_os_error(), Some(11001 | 11002 | 11004)) => "Sunucu adresi bulunamadı".into(),
        _ => format!("Bağlantı hatası: {e}"),
    }
}
