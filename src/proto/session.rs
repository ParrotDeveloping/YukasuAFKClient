//! One AFK session: logs in, answers everything the server needs to keep us online,
//! relays chat, and reconnects when the connection drops.

use super::buf::{Reader, Res, Writer};
use super::conn::Conn;
use super::sign::{self, ChatKey};
use super::status::{connect_error, handshake, ping};
use super::text::{Style, Text};
use super::versions::Version;
use super::{by_protocol, nbt};
use crate::auth::{self, Http, Tokens};
use crate::dns;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BRAND: &str = "yukasu-afk";
/// How long the socket read may block; also the worst-case delay for sending a chat message.
const TICK: Duration = Duration::from_millis(100);
const SILENCE_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub enum Account {
    Offline { name: String },
    Microsoft { name: String, uuid: u128, tokens: Tokens },
}

impl Account {
    pub fn name(&self) -> &str {
        match self {
            Self::Offline { name } | Self::Microsoft { name, .. } => name,
        }
    }

    fn uuid(&self) -> u128 {
        match self {
            Self::Offline { name } => auth::offline_uuid(name),
            Self::Microsoft { uuid, .. } => *uuid,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub host: String,
    pub port: Option<u16>,
    /// `None` asks the server.
    pub protocol: Option<i32>,
    pub reconnect: bool,
    pub anti_afk: bool,
    /// Sent one by one after joining (`/login ...`, `/afk`).
    pub join_commands: Vec<String>,
}

#[derive(Debug)]
pub enum Command {
    Chat(String),
    AntiAfk(bool),
    Reconnect(bool),
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Connecting,
    LoggingIn,
    Online,
    Waiting,
    Stopped,
}

#[derive(Debug)]
pub enum Event {
    State(State),
    Chat(Text),
    /// Action bar, title or subtitle.
    Overlay(Text),
    /// A message from this program rather than the server.
    Info(String),
    Error(String),
    Health { health: f32, food: i32 },
    /// Refreshed sign-in tokens that should be saved.
    Tokens { uuid: u128, name: String, tokens: Tokens },
}

/// Why a connection ended.
enum End {
    Stopped,
    Transfer(String, u16),
    /// Retrying cannot help (or would fight the user), so do not reconnect.
    Fatal(String),
    Lost(String),
}

impl From<std::io::Error> for End {
    fn from(e: std::io::Error) -> Self {
        Self::Lost(connect_error(&e))
    }
}

impl From<super::buf::Short> for End {
    fn from(e: super::buf::Short) -> Self {
        Self::Lost(format!("Sunucudan okunamayan veri geldi ({e})"))
    }
}

/// Runs until the user stops it. Blocks, so call it on its own thread.
pub fn run(mut account: Account, mut opts: Options, commands: Receiver<Command>, emit: impl Fn(Event)) {
    let http = Http::new();
    let mut chat_key = None;
    let mut attempt = 0u32;
    let mut transfer: Option<(String, u16)> = None;
    let mut cookies = HashMap::new();
    loop {
        emit(Event::State(State::Connecting));
        let started = Instant::now();
        let mut session = Session {
            http: &http,
            opts: &mut opts,
            commands: &commands,
            emit: &emit,
            chat_key: &mut chat_key,
            cookies: &mut cookies,
        };
        let end = session.connect(&mut account, transfer.take());
        if started.elapsed() > Duration::from_secs(60) {
            attempt = 0;
        }
        let reason = match end {
            End::Stopped => break,
            End::Transfer(host, port) => {
                emit(Event::Info(format!("Sunucu seni {host}:{port} adresine aktarıyor")));
                transfer = Some((host, port));
                continue;
            }
            End::Fatal(reason) => {
                emit(Event::Error(reason));
                break;
            }
            End::Lost(reason) => reason,
        };
        cookies.clear();
        emit(Event::Error(reason));
        if !opts.reconnect {
            break;
        }
        attempt += 1;
        let delay = reconnect_delay(attempt);
        emit(Event::State(State::Waiting));
        emit(Event::Info(format!("{delay} saniye sonra yeniden bağlanılacak ({attempt}. deneme)")));
        if !wait(&commands, &mut opts, Duration::from_secs(delay)) {
            break;
        }
    }
    emit(Event::State(State::Stopped));
}

/// 5, 10, 20, 40... capped at two minutes.
fn reconnect_delay(attempt: u32) -> u64 {
    (5u64 << (attempt - 1).min(5)).min(120)
}

/// Sleeps while still listening to the user. Returns false when they stopped the session.
fn wait(commands: &Receiver<Command>, opts: &mut Options, time: Duration) -> bool {
    let until = Instant::now() + time;
    loop {
        match commands.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return false,
            Ok(Command::Reconnect(false)) => return false,
            Ok(Command::Reconnect(true)) | Ok(Command::Chat(_)) => {}
            Ok(Command::AntiAfk(on)) => opts.anti_afk = on,
            Err(RecvTimeoutError::Timeout) => return true,
        }
    }
}

struct Session<'a, F: Fn(Event)> {
    http: &'a Http,
    opts: &'a mut Options,
    commands: &'a Receiver<Command>,
    emit: &'a F,
    chat_key: &'a mut Option<ChatKey>,
    cookies: &'a mut HashMap<String, Vec<u8>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Login,
    Config,
    Play,
}

/// Everything known about the current connection.
struct Link {
    conn: Conn,
    v: &'static Version,
    phase: Phase,
    uuid: u128,
    /// Set once the server verified the account; only then may chat be signed.
    signed_chat: bool,
    joined: bool,
    loaded_sent: bool,
    spawned: bool,
    pos: [f64; 3],
    rot: [f32; 2],
    chat_types: Vec<ChatType>,
    /// Signed messages received since the last acknowledgement.
    unacked: i32,
    last_signature: Vec<u8>,
    outbox: VecDeque<(Instant, String)>,
    last_position: Instant,
    last_wiggle: Instant,
}

#[derive(Clone, Debug, PartialEq)]
struct ChatType {
    key: String,
    params: Vec<String>,
}

type Step<T = ()> = Result<T, End>;

impl<F: Fn(Event)> Session<'_, F> {
    fn connect(&mut self, account: &mut Account, transfer: Option<(String, u16)>) -> End {
        match self.drive(account, transfer) {
            Ok(never) => match never {},
            Err(end) => end,
        }
    }

    fn info(&self, text: impl Into<String>) {
        (self.emit)(Event::Info(text.into()));
    }

    fn drive(&mut self, account: &mut Account, transfer: Option<(String, u16)>) -> Step<std::convert::Infallible> {
        let transferred = transfer.is_some();
        let (host, port) = match transfer {
            Some((host, port)) => (host, Some(port)),
            None => (self.opts.host.clone(), self.opts.port),
        };
        self.refresh_account(account)?;
        let version = self.pick_version(&host, port)?;
        let (host, port) = dns::resolve(&host, port);
        let conn = Conn::open(&host, port)?;
        self.poll_stop()?;

        (self.emit)(Event::State(State::LoggingIn));
        let mut link = Link {
            conn,
            v: version,
            phase: Phase::Login,
            uuid: account.uuid(),
            signed_chat: false,
            joined: false,
            loaded_sent: false,
            spawned: false,
            pos: [0.0; 3],
            rot: [0.0; 2],
            chat_types: Vec::new(),
            unacked: 0,
            last_signature: Vec::new(),
            outbox: VecDeque::new(),
            last_position: Instant::now(),
            last_wiggle: Instant::now(),
        };
        let next = if transferred { 3 } else { 2 };
        link.conn.send(&handshake(version.protocol, &host, port, next))?;
        let mut hello = Writer::packet(0);
        hello.string(account.name());
        match version.protocol {
            764.. => drop(hello.uuid(link.uuid)),
            761.. => drop(hello.bool(true).uuid(link.uuid)),
            _ => {}
        }
        link.conn.send(&hello)?;

        let mut last_data = Instant::now();
        loop {
            while let Some((id, body)) = {
                let (phase, v) = (link.phase, link.v);
                link.conn.next(|id| wanted(phase, v, id))?
            } {
                let mut r = Reader::new(&body);
                match link.phase {
                    Phase::Login => self.login_packet(&mut link, account, id, &mut r)?,
                    Phase::Config => self.config_packet(&mut link, id, &mut r)?,
                    Phase::Play => self.play_packet(&mut link, id, &mut r)?,
                }
            }
            if link.conn.fill(TICK)? {
                last_data = Instant::now();
            } else if last_data.elapsed() > SILENCE_LIMIT {
                return Err(End::Lost("Sunucudan 30 saniyedir veri gelmiyor (zaman aşımı)".into()));
            }
            self.user_commands(&mut link)?;
            if link.phase == Phase::Play && link.joined {
                self.tick(&mut link, account)?;
            }
        }
    }

    fn refresh_account(&self, account: &mut Account) -> Step {
        let Account::Microsoft { name, uuid, tokens } = account else { return Ok(()) };
        if tokens.expires > auth::now() + 300 {
            return Ok(());
        }
        self.info("Microsoft oturumu yenileniyor");
        let fresh = self.http.refresh(&tokens.refresh).map_err(End::Lost)?;
        *name = fresh.name;
        *uuid = fresh.uuid;
        *tokens = fresh.tokens;
        (self.emit)(Event::Tokens { uuid: *uuid, name: name.clone(), tokens: tokens.clone() });
        Ok(())
    }

    fn pick_version(&self, host: &str, port: Option<u16>) -> Step<&'static Version> {
        if let Some(protocol) = self.opts.protocol {
            return by_protocol(protocol).ok_or_else(|| End::Fatal("Seçilen sürüm desteklenmiyor".into()));
        }
        let status = ping(host, port).map_err(End::Lost)?;
        let version = status.best_version().ok_or_else(|| {
            End::Fatal(format!(
                "Sunucunun sürümü ({}, protokol {}) otomatik seçilemedi. Sürümü elle seçip tekrar dene",
                status.version_name, status.protocol
            ))
        })?;
        self.info(format!("Sürüm {} ile bağlanılıyor", version.name));
        Ok(version)
    }

    fn poll_stop(&mut self) -> Step {
        loop {
            match self.commands.try_recv() {
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return Err(End::Stopped),
                Ok(Command::AntiAfk(on)) => self.opts.anti_afk = on,
                Ok(Command::Reconnect(on)) => self.opts.reconnect = on,
                Ok(Command::Chat(_)) => {}
                Err(TryRecvError::Empty) => return Ok(()),
            }
        }
    }

    fn user_commands(&mut self, link: &mut Link) -> Step {
        loop {
            match self.commands.try_recv() {
                Ok(Command::Chat(text)) => link.outbox.push_back((Instant::now(), text)),
                Ok(Command::AntiAfk(on)) => self.opts.anti_afk = on,
                Ok(Command::Reconnect(on)) => self.opts.reconnect = on,
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return Err(End::Stopped),
                Err(TryRecvError::Empty) => return Ok(()),
            }
        }
    }

    // ---------------------------------------------------------------- login

    fn login_packet(&mut self, link: &mut Link, account: &Account, id: i32, r: &mut Reader) -> Step {
        match id {
            0 => return Err(kicked(Text::from_json(r.string()?))),
            1 => self.encrypt(link, account, r)?,
            2 => {
                if link.v.protocol >= 764 {
                    link.conn.send(&Writer::packet(3))?;
                    link.phase = Phase::Config;
                    let (settings, plugin) = (link.v.config_out.settings, link.v.config_out.plugin);
                    link.send_brand(plugin)?;
                    link.send_settings(settings)?;
                } else {
                    link.phase = Phase::Play;
                }
            }
            3 => {
                let threshold = r.varint()?;
                link.conn.set_compression(threshold);
            }
            4 => {
                let mut w = Writer::packet(2);
                w.varint(r.varint()?).bool(false);
                link.conn.send(&w)?;
            }
            5 => self.answer_cookie(link, 4, r)?,
            _ => {}
        }
        Ok(())
    }

    fn encrypt(&mut self, link: &mut Link, account: &Account, r: &mut Reader) -> Step {
        let server_id = r.string()?;
        let public_key = r.byte_array()?;
        let verify_token = r.byte_array()?;
        let authenticate = link.v.protocol < 766 || r.bool()?;
        let secret: [u8; 16] = sign::random();
        if authenticate {
            let Account::Microsoft { uuid, tokens, .. } = account else {
                return Err(End::Fatal(
                    "Bu sunucu orijinal (premium) hesap istiyor. Microsoft hesabıyla gir".into(),
                ));
            };
            let hash = sign::server_hash(server_id, &secret, public_key);
            self.http.join_server(&tokens.access, *uuid, &hash).map_err(End::Lost)?;
            if link.v.play_out.chat_session >= 0 {
                self.prepare_chat_key(&tokens.access);
                link.signed_chat = self.chat_key.is_some();
            }
        }
        let mut w = Writer::packet(1);
        w.byte_array(&sign::rsa_encrypt(public_key, &secret).map_err(End::Lost)?);
        w.byte_array(&sign::rsa_encrypt(public_key, verify_token).map_err(End::Lost)?);
        link.conn.send(&w)?;
        link.conn.encrypt(&secret);
        Ok(())
    }

    fn prepare_chat_key(&mut self, access: &str) {
        if self.chat_key.as_ref().is_some_and(|k| !k.expired()) {
            return;
        }
        let key = self.http.player_certificates(access).and_then(|v| ChatKey::from_certificates(&v));
        *self.chat_key = match key {
            Ok(key) => Some(key),
            Err(e) => {
                self.info(format!("{e}. Mesajlar imzasız gidecek, bazı sunucular bunu kabul etmeyebilir"));
                None
            }
        };
    }

    fn answer_cookie(&mut self, link: &mut Link, packet: i32, r: &mut Reader) -> Step {
        let key = r.string()?;
        let mut w = Writer::packet(packet);
        w.string(key);
        match self.cookies.get(key) {
            Some(data) => drop(w.bool(true).byte_array(data)),
            None => drop(w.bool(false)),
        }
        Ok(link.conn.send(&w)?)
    }

    // -------------------------------------------------------- configuration

    fn config_packet(&mut self, link: &mut Link, id: i32, r: &mut Reader) -> Step {
        let (i, o) = (&link.v.config_in, &link.v.config_out);
        if id == i.disconnect {
            return Err(kicked(link.text(r)?));
        } else if id == i.finish {
            link.conn.send(&Writer::packet(o.finish))?;
            link.phase = Phase::Play;
        } else if id == i.keep_alive {
            link.echo(o.keep_alive, r.bytes(8)?)?;
        } else if id == i.ping {
            link.echo(o.pong, r.bytes(4)?)?;
        } else if id == i.resource_pack {
            self.accept_pack(link, o.resource_pack, r)?;
        } else if id == i.cookie_request {
            self.answer_cookie(link, o.cookie_response, r)?;
        } else if id == i.store_cookie {
            self.store_cookie(r)?;
        } else if id == i.transfer {
            return Err(End::Transfer(r.string()?.to_owned(), port(r)?));
        } else if id == i.known_packs {
            // An empty list makes the server send full registry data, chat formats included.
            let mut w = Writer::packet(o.known_packs);
            w.varint(0);
            link.conn.send(&w)?;
        } else if id == i.registry {
            link.read_registry(r)?;
        } else if id == i.code_of_conduct {
            let mut text = Text::colored("Sunucu kuralları (otomatik kabul edildi):\n", 0x4d9fff);
            text.append(Text::legacy(r.string()?));
            (self.emit)(Event::Chat(text));
            link.conn.send(&Writer::packet(o.accept_code))?;
        }
        Ok(())
    }

    fn store_cookie(&mut self, r: &mut Reader) -> Step {
        let key = r.string()?.to_owned();
        let data = r.byte_array()?;
        if self.cookies.len() < 64 && data.len() <= 5120 {
            self.cookies.insert(key, data.to_vec());
        }
        Ok(())
    }

    /// Reports the pack as installed without downloading it; there is nothing here to render.
    fn accept_pack(&mut self, link: &mut Link, packet: i32, r: &mut Reader) -> Step {
        let protocol = link.v.protocol;
        let uuid = if protocol >= 765 { Some(r.uuid()?) } else { None };
        r.string()?;
        let hash = r.string()?;
        let statuses: &[i32] = if protocol >= 765 { &[3, 4, 0] } else { &[3, 0] };
        for status in statuses {
            let mut w = Writer::packet(packet);
            if let Some(uuid) = uuid {
                w.uuid(uuid);
            }
            if protocol < 210 {
                w.string(hash);
            }
            w.varint(*status);
            link.conn.send(&w)?;
        }
        Ok(())
    }

    // ----------------------------------------------------------------- play

    fn play_packet(&mut self, link: &mut Link, id: i32, r: &mut Reader) -> Step {
        let (i, o) = (&link.v.play_in, &link.v.play_out);
        if id == i.keep_alive {
            link.echo(o.keep_alive, r.rest())?;
        } else if id == i.system_chat {
            let text = link.text(r)?;
            self.show(text, r.bool()?);
        } else if id == i.player_chat {
            self.player_chat(link, r)?;
        } else if id == i.disguised_chat {
            let message = link.text(r)?;
            let text = link.decorated(message, r)?;
            self.show(text, false);
        } else if id == i.legacy_chat {
            let text = Text::from_json(r.string()?);
            self.show(text, r.u8()? == 2);
        } else if id == i.action_bar || id == i.title || id == i.subtitle {
            let text = link.text(r)?;
            self.show(text, true);
        } else if id == i.legacy_title {
            // 0 title, 1 subtitle, 2 action bar (since 1.11); the rest carry no text.
            let action = r.varint()?;
            if action < 2 || (action == 2 && link.v.protocol >= 316) {
                self.show(Text::from_json(r.string()?), true);
            }
        } else if id == i.position {
            link.teleported(r)?;
        } else if id == i.health {
            let health = r.f32()?;
            let food = r.varint()?;
            (self.emit)(Event::Health { health, food });
            if health <= 0.0 {
                self.info("Öldün, yeniden doğuluyor");
                let mut w = Writer::packet(o.client_command);
                w.varint(0);
                link.conn.send(&w)?;
            }
        } else if id == i.login {
            self.joined(link, r)?;
        } else if id == i.disconnect {
            return Err(kicked(link.text(r)?));
        } else if id == i.ping {
            link.echo(o.pong, r.bytes(4)?)?;
        } else if id == i.transaction {
            let head = r.bytes(3)?;
            if !r.bool()? {
                let mut w = Writer::packet(o.transaction);
                w.raw(head).bool(true);
                link.conn.send(&w)?;
            }
        } else if id == i.chunk_batch_finished {
            // The slowest rate vanilla accepts without starving: we throw chunks away anyway.
            let mut w = Writer::packet(o.chunk_batch_received);
            w.f32(1.0);
            link.conn.send(&w)?;
        } else if id == i.resource_pack {
            self.accept_pack(link, o.resource_pack, r)?;
        } else if id == i.start_config {
            link.conn.send(&Writer::packet(o.config_ack))?;
            link.phase = Phase::Config;
            link.loaded_sent = false;
        } else if id == i.cookie_request {
            self.answer_cookie(link, o.cookie_response, r)?;
        } else if id == i.store_cookie {
            self.store_cookie(r)?;
        } else if id == i.transfer {
            return Err(End::Transfer(r.string()?.to_owned(), port(r)?));
        }
        Ok(())
    }

    fn show(&self, text: Text, overlay: bool) {
        if overlay {
            (self.emit)(Event::Overlay(text));
        } else {
            (self.emit)(Event::Chat(text));
        }
    }

    fn joined(&mut self, link: &mut Link, r: &mut Reader) -> Step {
        let v = link.v;
        if (761..764).contains(&v.protocol) {
            // Entity id, hardcore, game mode, previous game mode, then the world list.
            r.bytes(7)?;
            for _ in 0..r.len()? {
                r.string()?;
            }
            link.chat_types = chat_types_from_codec(&nbt::read_named(r)?);
        }
        if v.protocol < 764 {
            link.send_settings(v.play_out.settings)?;
            link.send_brand(v.play_out.plugin)?;
        }
        if link.joined {
            return Ok(());
        }
        link.joined = true;
        if link.signed_chat {
            self.open_chat_session(link)?;
        }
        (self.emit)(Event::State(State::Online));
        for (n, line) in self.opts.join_commands.iter().enumerate() {
            let at = Instant::now() + Duration::from_millis(2000 + 1500 * n as u64);
            link.outbox.push_back((at, line.clone()));
        }
        Ok(())
    }

    fn open_chat_session(&mut self, link: &mut Link) -> Step {
        let Some(key) = self.chat_key else { return Ok(()) };
        key.start_session();
        let mut w = Writer::packet(link.v.play_out.chat_session);
        w.uuid(key.session).i64(key.expires_ms).byte_array(&key.public_der).byte_array(&key.mojang_signature);
        Ok(link.conn.send(&w)?)
    }

    fn player_chat(&mut self, link: &mut Link, r: &mut Reader) -> Step {
        if link.v.protocol >= 770 {
            r.varint()?;
        }
        r.uuid()?;
        r.varint()?;
        if r.bool()? {
            let signature = r.bytes(256)?;
            if signature != link.last_signature {
                link.last_signature = signature.to_vec();
                link.unacked += 1;
            }
        }
        let plain = r.string()?;
        r.bytes(16)?;
        for _ in 0..r.len()? {
            if r.varint()? == 0 {
                r.bytes(256)?;
            }
        }
        let content = if r.bool()? { link.text(r)? } else { Text::legacy(plain) };
        if r.varint()? == 2 {
            let longs = r.len()?;
            r.bytes(longs.saturating_mul(8))?;
        }
        let text = link.decorated(content, r)?;
        self.show(text, false);
        // Servers disconnect clients that leave thousands of signed messages unacknowledged.
        if link.unacked > 64 {
            let mut w = Writer::packet(link.v.play_out.chat_ack);
            w.varint(std::mem::take(&mut link.unacked));
            link.conn.send(&w)?;
        }
        Ok(())
    }

    /// Periodic work while in the world.
    fn tick(&mut self, link: &mut Link, account: &Account) -> Step {
        let now = Instant::now();
        if let Some(due) = link.outbox.iter().position(|(at, _)| *at <= now) {
            let (_, text) = link.outbox.remove(due).unwrap();
            self.say(link, account, &text)?;
        }
        if !link.spawned {
            return Ok(());
        }
        if self.opts.anti_afk && now - link.last_wiggle > Duration::from_secs(30) {
            link.last_wiggle = now;
            link.rot[0] = (link.rot[0] + 15.0) % 360.0;
            let mut w = Writer::packet(link.v.play_out.swing);
            // 26.3 replaced the swing packet with a bodyless one; 1.8 has no hand field.
            if (110..777).contains(&link.v.protocol) {
                w.varint(0);
            }
            link.conn.send(&w)?;
            link.send_position()?;
        } else if now - link.last_position > Duration::from_secs(1) {
            // A resting vanilla client repeats its position once per second too.
            link.send_position()?;
        }
        Ok(())
    }

    fn say(&mut self, link: &mut Link, account: &Account, text: &str) -> Step {
        let v = link.v;
        let limit = if v.protocol < 316 { 100 } else { 256 };
        let clean: String = text.chars().filter(|c| !c.is_control() && *c != '§').collect();
        let clean = clean.trim();
        if clean.is_empty() {
            return Ok(());
        }
        if v.play_out.chat_command < 0 {
            for part in split_message(clean, limit) {
                let mut w = Writer::packet(v.play_out.chat);
                w.string(&part);
                link.conn.send(&w)?;
            }
            return Ok(());
        }
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        if let Some(command) = clean.strip_prefix('/') {
            let mut w = Writer::packet(v.play_out.chat_command);
            w.string(command);
            if v.protocol < 766 {
                // Timestamp, salt, no argument signatures, nothing newly acknowledged.
                w.i64(millis).i64(0).varint(0).varint(0).raw(&[0; 3]);
            }
            link.conn.send(&w)?;
            return Ok(());
        }
        if link.signed_chat && self.chat_key.as_ref().is_some_and(ChatKey::expired) {
            if let Account::Microsoft { tokens, .. } = account {
                self.prepare_chat_key(&tokens.access);
            }
            link.signed_chat = self.chat_key.is_some();
            if link.signed_chat {
                self.open_chat_session(link)?;
            }
        }
        for part in split_message(clean, limit) {
            let salt = i64::from_be_bytes(sign::random());
            let mut w = Writer::packet(v.play_out.chat);
            w.string(&part).i64(millis).i64(salt);
            match self.chat_key {
                Some(key) if link.signed_chat => {
                    w.bool(true).raw(&key.sign(link.uuid, &part, millis, salt));
                }
                _ => drop(w.bool(false)),
            }
            w.varint(std::mem::take(&mut link.unacked)).raw(&[0; 3]);
            if v.protocol >= 770 {
                // Checksum of the "last seen" list; zero means "not provided".
                w.u8(0);
            }
            link.conn.send(&w)?;
        }
        Ok(())
    }
}

impl Link {
    fn echo(&mut self, packet: i32, body: &[u8]) -> Step {
        let mut w = Writer::packet(packet);
        w.raw(body);
        Ok(self.conn.send(&w)?)
    }

    fn send_brand(&mut self, packet: i32) -> Step {
        let mut w = Writer::packet(packet);
        w.string(if self.v.protocol >= 393 { "minecraft:brand" } else { "MC|Brand" }).string(BRAND);
        Ok(self.conn.send(&w)?)
    }

    fn send_settings(&mut self, packet: i32) -> Step {
        let p = self.v.protocol;
        let mut w = Writer::packet(packet);
        // Smallest view distance: less traffic and less work for the server.
        w.string("tr_tr").u8(2);
        // Chat mode "full" (a varint since 1.9, the same byte), colors on, all skin parts.
        w.u8(0).bool(true).u8(0x7f);
        if p >= 107 {
            w.varint(1);
        }
        if p >= 755 {
            w.bool(false);
        }
        if p >= 757 {
            w.bool(true);
        }
        if p >= 768 {
            w.varint(2);
        }
        Ok(self.conn.send(&w)?)
    }

    /// A component in this version's encoding (NBT since 1.20.3, JSON before).
    fn text(&self, r: &mut Reader) -> Res<Text> {
        if self.v.protocol >= 765 {
            Ok(Text::from_component(&nbt::read_unnamed(r)?))
        } else {
            Ok(Text::from_json(r.string()?))
        }
    }

    fn teleported(&mut self, r: &mut Reader) -> Step {
        let p = self.v.protocol;
        let mut teleport = 0;
        if p >= 768 {
            teleport = r.varint()?;
        }
        let pos = [r.f64()?, r.f64()?, r.f64()?];
        if p >= 768 {
            r.bytes(24)?;
        }
        let rot = [r.f32()?, r.f32()?];
        let flags = if p >= 768 { r.i32()? } else { r.u8()? as i32 };
        if (107..768).contains(&p) {
            teleport = r.varint()?;
        }
        for (n, value) in pos.into_iter().enumerate() {
            self.pos[n] = if flags & (1 << n) != 0 { self.pos[n] + value } else { value };
        }
        for (n, value) in rot.into_iter().enumerate() {
            self.rot[n] = if flags & (8 << n) != 0 { self.rot[n] + value } else { value };
        }
        self.rot[1] = self.rot[1].clamp(-90.0, 90.0);
        if self.v.play_out.teleport_confirm >= 0 {
            let mut w = Writer::packet(self.v.play_out.teleport_confirm);
            w.varint(teleport);
            self.conn.send(&w)?;
        }
        self.send_position()?;
        if self.v.play_out.player_loaded >= 0 && !self.loaded_sent {
            self.loaded_sent = true;
            self.conn.send(&Writer::packet(self.v.play_out.player_loaded))?;
        }
        self.spawned = true;
        Ok(())
    }

    fn send_position(&mut self) -> Step {
        self.last_position = Instant::now();
        let mut w = Writer::packet(self.v.play_out.position_look);
        for value in self.pos {
            w.f64(value);
        }
        // The last byte is "on ground", a flag byte with the same meaning for bit 0 since 1.21.2.
        w.f32(self.rot[0]).f32(self.rot[1]).u8(1);
        Ok(self.conn.send(&w)?)
    }

    fn read_registry(&mut self, r: &mut Reader) -> Step {
        if self.v.protocol < 766 {
            self.chat_types = chat_types_from_codec(&nbt::read_unnamed(r)?);
            return Ok(());
        }
        if r.string()? != "minecraft:chat_type" {
            return Ok(());
        }
        self.chat_types.clear();
        for _ in 0..r.len()? {
            let name = r.string()?.to_owned();
            let data = if r.bool()? { nbt::read_unnamed(r)? } else { Value::Null };
            self.chat_types.push(chat_type(&name, &data));
        }
        Ok(())
    }

    /// Reads chat type, sender and target, and wraps `message` the way the server asked for.
    fn decorated(&self, message: Text, r: &mut Reader) -> Res<Text> {
        let id = r.varint()?;
        let inline;
        let kind = if self.v.protocol >= 767 {
            if id == 0 {
                inline = read_inline_chat_type(r)?;
                Some(&inline)
            } else {
                self.chat_types.get(id as usize - 1)
            }
        } else {
            self.chat_types.get(id as usize)
        };
        let sender = self.text(r)?;
        let target = if r.bool()? { self.text(r)? } else { Text::default() };
        let default = chat_type("minecraft:chat", &Value::Null);
        let kind = kind.unwrap_or(&default);
        let mut out = Text::default();
        for part in pattern_parts(&kind.key, kind.params.len()) {
            match part {
                Part::Literal(text) => out.append(text),
                Part::Arg(i) => out.append(match kind.params[i].as_str() {
                    "sender" => sender.clone(),
                    "target" => target.clone(),
                    _ => message.clone(),
                }),
            };
        }
        Ok(out)
    }
}

enum Part {
    Literal(Text),
    Arg(usize),
}

/// Splits a translated pattern into literals and argument slots.
fn pattern_parts(key: &str, args: usize) -> Vec<Part> {
    // Noncharacters cannot occur in the patterns themselves, so they are safe slot markers.
    const SLOT: u32 = 0xfdd0;
    let markers: Vec<Value> = (0..args as u32)
        .map(|i| Value::from(char::from_u32(SLOT + i).unwrap_or('\u{fdd0}').to_string()))
        .collect();
    let mut text = Text::default();
    text.translate(key, None, &markers, Style::default(), 0);
    let mut parts = Vec::new();
    let mut literal = String::new();
    for c in text.plain().chars() {
        let slot = (c as u32).wrapping_sub(SLOT) as usize;
        if slot < args {
            parts.push(Part::Literal(Text::legacy(&std::mem::take(&mut literal))));
            parts.push(Part::Arg(slot));
        } else {
            literal.push(c);
        }
    }
    parts.push(Part::Literal(Text::legacy(&literal)));
    parts
}

fn chat_type(name: &str, data: &Value) -> ChatType {
    let chat = &data["chat"];
    let params: Vec<String> = chat["parameters"]
        .as_array()
        .map(|p| p.iter().filter_map(Value::as_str).take(8).map(str::to_owned).collect())
        .unwrap_or_default();
    match chat["translation_key"].as_str() {
        Some(key) => ChatType { key: key.to_owned(), params },
        // Paper's "raw" type and unknown ones without data.
        None if name != "minecraft:chat" => ChatType { key: "%s".into(), params: vec!["content".into()] },
        None => ChatType { key: "chat.type.text".into(), params: vec!["sender".into(), "content".into()] },
    }
}

/// The all-in-one registry blob used from 1.19 to 1.20.4.
fn chat_types_from_codec(codec: &Value) -> Vec<ChatType> {
    let entries = codec["minecraft:chat_type"]["value"].as_array();
    entries
        .map(|e| e.iter().map(|e| chat_type(e["name"].as_str().unwrap_or(""), &e["element"])).collect())
        .unwrap_or_default()
}

fn read_inline_chat_type(r: &mut Reader) -> Res<ChatType> {
    let mut read = || -> Res<ChatType> {
        let key = r.string()?.to_owned();
        let mut params = Vec::new();
        for _ in 0..r.len()? {
            params.push(["sender", "target", "content"].get(r.len()?).unwrap_or(&"content").to_string());
        }
        nbt::read_unnamed(r)?;
        Ok(ChatType { key, params })
    };
    let chat = read()?;
    read()?; // narration
    Ok(chat)
}

fn wanted(phase: Phase, v: &Version, id: i32) -> bool {
    match phase {
        Phase::Login | Phase::Config => true,
        Phase::Play => {
            let i = &v.play_in;
            [
                i.login, i.keep_alive, i.disconnect, i.legacy_chat, i.system_chat, i.player_chat,
                i.disguised_chat, i.position, i.resource_pack, i.health, i.ping, i.transaction,
                i.start_config, i.transfer, i.cookie_request, i.store_cookie, i.chunk_batch_finished,
                i.legacy_title, i.action_bar, i.title, i.subtitle,
            ]
            .contains(&id)
        }
    }
}

fn port(r: &mut Reader) -> Res<u16> {
    Ok(u16::try_from(r.varint()?).unwrap_or(dns::DEFAULT_PORT))
}

fn kicked(reason: Text) -> End {
    let reason = reason.plain();
    let message = format!("Sunucudan atıldın: {reason}");
    // Reconnecting after this one would kick the user's own game session in turn.
    if reason.contains("başka bir yerden giriş") || reason.to_lowercase().contains("logged in from another location") {
        return End::Fatal(message);
    }
    End::Lost(message)
}

/// Cuts long messages at spaces so that no part exceeds the server's limit (in UTF-16 units).
fn split_message(text: &str, limit: usize) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let len = word.encode_utf16().count();
        if used + len > limit && used > 0 {
            parts.push(String::new());
            used = 0;
        }
        for c in word.chars() {
            if used + c.len_utf16() > limit {
                parts.push(String::new());
                used = 0;
            }
            parts.last_mut().unwrap().push(c);
            used += c.len_utf16();
        }
    }
    parts.iter().map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn long_messages_are_split() {
        assert_eq!(split_message("kısa", 256), ["kısa"]);
        let parts = split_message(&"kelime ".repeat(60), 100);
        assert!(parts.len() > 1 && parts.iter().all(|p| p.encode_utf16().count() <= 100));
        assert_eq!(split_message(&"x".repeat(250), 100).len(), 3);
    }

    #[test]
    fn backoff_is_capped() {
        assert_eq!([1, 2, 3, 6, 50].map(reconnect_delay), [5, 10, 20, 120, 120]);
    }

    #[test]
    fn decoration_keeps_order_and_literals() {
        let kind = chat_type(
            "minecraft:chat",
            &json!({"chat": {"translation_key": "chat.type.text", "parameters": ["sender", "content"]}}),
        );
        assert_eq!(kind.key, "chat.type.text");
        let shape: Vec<String> = pattern_parts(&kind.key, 2)
            .iter()
            .map(|p| match p {
                Part::Literal(t) => t.plain(),
                Part::Arg(i) => format!("#{i}"),
            })
            .collect();
        assert_eq!(shape, ["<", "#0", "> ", "#1", ""]);
    }

    #[test]
    fn duplicate_login_does_not_reconnect() {
        let text = Text::from_component(&json!({"translate": "multiplayer.disconnect.duplicate_login"}));
        assert!(matches!(kicked(text), End::Fatal(_)));
    }
}
