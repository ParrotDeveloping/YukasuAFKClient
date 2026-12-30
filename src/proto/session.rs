//! One AFK session: logs in, answers everything the server needs to keep us online,
//! relays chat, and reconnects when the connection drops.

use super::buf::{Reader, Res, Writer};
use super::conn::Conn;
use super::data::Data;
use super::game::{Action, Game, InventoryView, Status, Task};
use super::people::Note;
use super::physics::Input;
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
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BRAND: &str = "yukasu-afk";
/// The game advances in steps of this length, and the server expects the same from us.
const TICK: Duration = Duration::from_millis(50);
/// After a longer stall (the computer slept) missed ticks are not caught up.
const MAX_LAG: Duration = Duration::from_millis(500);
/// Ticks between two updates of the control panel.
const PANEL_TICKS: u32 = 4;
const SILENCE_LIMIT: Duration = Duration::from_secs(30);
/// Servers commonly refuse a second login from the same address within four seconds.
const LOGIN_GAP: Duration = Duration::from_secs(5);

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
    /// Repeated for as long as the player is in the world.
    pub tasks: Vec<Task>,
    /// The control panel is visible and wants `Status` and `Inventory` events.
    pub watch: bool,
}

impl Options {
    /// Keeps the settings among the commands, so they also hold for the next connection.
    fn remember(&mut self, command: &Command) {
        match command {
            Command::AntiAfk(on) => self.anti_afk = *on,
            Command::Reconnect(on) => self.reconnect = *on,
            Command::Tasks(tasks) => self.tasks = tasks.clone(),
            Command::Watch(on) => self.watch = *on,
            _ => {}
        }
    }
}

#[derive(Debug)]
pub enum Command {
    Chat(String),
    AntiAfk(bool),
    Reconnect(bool),
    Tasks(Vec<Task>),
    Watch(bool),
    /// Keys held down from now on.
    Walk(Input),
    /// Degrees to the right and down.
    Turn(f32, f32),
    /// Slot in the inventory window, and whether the whole stack goes.
    Throw(usize, bool),
    /// Hotbar position to take in hand, 0-8.
    Select(usize),
    Act(Action),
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
    Status(Box<Status>),
    Inventory(InventoryView),
    /// For the log: what the players around did, or that we died.
    Note(Note),
    /// The server verifies accounts, but the chosen one is offline.
    PremiumRequired,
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

/// Books the earliest moment at which an account of this program may join `host`.
fn next_turn(host: &str, now: Instant) -> Instant {
    static TURNS: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    turns.retain(|(_, last)| *last + LOGIN_GAP > now);
    let host = host.to_ascii_lowercase();
    match turns.iter_mut().find(|(h, _)| *h == host) {
        Some((_, last)) => {
            *last += LOGIN_GAP;
            *last
        }
        None => {
            turns.push((host, now));
            now
        }
    }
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
            Ok(command) => opts.remember(&command),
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
    game: Game,
    /// Which packets of the play phase are worth unpacking.
    wanted: Box<[bool]>,
    ticks: u32,
    chat_types: Vec<ChatType>,
    /// Signed messages received since the last acknowledgement.
    unacked: i32,
    last_signature: Vec<u8>,
    outbox: VecDeque<(Instant, String)>,
    /// The last few signs the server showed us, by position.
    signs: VecDeque<(i64, Value)>,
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
        if !transferred {
            self.take_turn(&host)?;
        }
        let version = self.pick_version(&host, port)?;
        let (host, port) = dns::resolve(&host, port);
        let conn = Conn::open(&host, port)?;
        self.poll_stop()?;
        let data = Data::shared(version.protocol).ok_or_else(|| End::Fatal("Sürüm verisi açılamadı".into()))?;
        let mut game = Game::new(version, data);
        game.anti_afk = self.opts.anti_afk;
        game.set_tasks(&self.opts.tasks);

        (self.emit)(Event::State(State::LoggingIn));
        let mut link = Link {
            conn,
            v: version,
            phase: Phase::Login,
            uuid: account.uuid(),
            signed_chat: false,
            joined: false,
            game,
            wanted: (0..256).map(|id| wanted(version, id)).collect(),
            ticks: 0,
            chat_types: Vec::new(),
            unacked: 0,
            last_signature: Vec::new(),
            outbox: VecDeque::new(),
            signs: VecDeque::new(),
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
        let end = self.exchange(&mut link, account);
        let clock = link.game.clock();
        link.game.people.left_all(clock);
        self.pass_notes(&mut link);
        end
    }

    /// Everything after the first packet, until the connection ends.
    fn exchange(&mut self, link: &mut Link, account: &Account) -> Step<std::convert::Infallible> {
        let mut last_data = Instant::now();
        let mut next_tick = Instant::now() + TICK;
        loop {
            while let Some((id, body)) = {
                let playing = link.phase == Phase::Play;
                let wanted = &link.wanted;
                link.conn.next(|id| !playing || wanted.get(id as usize).is_some_and(|w| *w))?
            } {
                let mut r = Reader::new(&body);
                match link.phase {
                    Phase::Login => self.login_packet(link, account, id, &mut r)?,
                    Phase::Config => self.config_packet(link, id, &mut r)?,
                    Phase::Play => self.play_packet(link, id, &mut r)?,
                }
                link.flush()?;
            }
            let pause = next_tick.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            if link.conn.fill(pause)? {
                last_data = Instant::now();
            } else if last_data.elapsed() > SILENCE_LIMIT {
                return Err(End::Lost("Sunucudan 30 saniyedir veri gelmiyor (zaman aşımı)".into()));
            }
            self.user_commands(link)?;
            let now = Instant::now();
            if now < next_tick {
                continue;
            }
            next_tick = if now - next_tick > MAX_LAG { now + TICK } else { next_tick + TICK };
            if link.phase == Phase::Play && link.joined {
                self.tick(link, account)?;
            }
        }
    }

    fn pass_notes(&self, link: &mut Link) {
        for note in std::mem::take(&mut link.game.people.notes) {
            (self.emit)(Event::Note(note));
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

    /// Keeps accounts that join the same server at once from being turned away.
    fn take_turn(&mut self, host: &str) -> Step {
        let turn = next_turn(host, Instant::now());
        let left = turn.saturating_duration_since(Instant::now());
        if left > Duration::from_secs(1) {
            self.info(format!("Hesaplar sunucuya sırayla giriyor, {} saniye bekleniyor", left.as_secs_f32().ceil()));
        }
        while Instant::now() < turn {
            self.poll_stop()?;
            std::thread::sleep(Duration::from_millis(50).min(turn.saturating_duration_since(Instant::now())));
        }
        Ok(())
    }

    fn poll_stop(&mut self) -> Step {
        loop {
            match self.commands.try_recv() {
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return Err(End::Stopped),
                Ok(command) => self.opts.remember(&command),
                Err(TryRecvError::Empty) => return Ok(()),
            }
        }
    }

    fn user_commands(&mut self, link: &mut Link) -> Step {
        loop {
            let command = match self.commands.try_recv() {
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return Err(End::Stopped),
                Ok(command) => command,
                Err(TryRecvError::Empty) => return link.flush(),
            };
            self.opts.remember(&command);
            let game = &mut link.game;
            match command {
                Command::Chat(text) => link.outbox.push_back((Instant::now(), text)),
                Command::AntiAfk(on) => game.anti_afk = on,
                Command::Tasks(tasks) => game.set_tasks(&tasks),
                // The panel starts empty and wants everything once.
                Command::Watch(_) => game.inventory.dirty = true,
                Command::Walk(input) => game.walk(input),
                Command::Turn(yaw, pitch) => game.turn(yaw, pitch),
                _ if link.phase != Phase::Play => {}
                Command::Throw(slot, all) => game.throw(slot, all),
                Command::Select(slot) => game.select(slot),
                Command::Act(action) => game.act(&action),
                Command::Reconnect(_) | Command::Stop => {}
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
                (self.emit)(Event::PremiumRequired);
                return Err(End::Fatal(format!(
                    "Sunucu {} için premium doğrulama istiyor, ama bu hesap offline eklenmiş",
                    account.name()
                )));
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
            link.game.teleported(r)?;
        } else if id == i.health {
            let health = r.f32()?;
            let food = r.varint()?;
            (self.emit)(Event::Health { health, food });
            link.game.health(health);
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
            // Chunks per tick; the few in view arrive within a second or two.
            let mut w = Writer::packet(o.chunk_batch_received);
            w.f32(4.0);
            link.conn.send(&w)?;
        } else if id == i.resource_pack {
            self.accept_pack(link, o.resource_pack, r)?;
        } else if id == i.block_entity {
            link.remember_sign(r)?;
        } else if id == i.open_sign {
            link.answer_sign(r)?;
        } else if id == i.start_config {
            link.conn.send(&Writer::packet(o.config_ack))?;
            link.phase = Phase::Config;
            link.game.leave_ready();
            link.game.people.forget_names();
        } else if id == i.cookie_request {
            self.answer_cookie(link, o.cookie_response, r)?;
        } else if id == i.store_cookie {
            self.store_cookie(r)?;
        } else if id == i.transfer {
            return Err(End::Transfer(r.string()?.to_owned(), port(r)?));
        } else {
            let was_blind = link.game.is_blind();
            // A mistake in one of these costs a detail of the panel, not the connection.
            let _ = link.game.packet(id, r);
            if link.game.is_blind() && !was_blind {
                self.info("Sunucunun haritası okunamadı: yürüme ve savrulma kapalı, karakter olduğu yerde duracak");
            }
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
        let registries = link.game.login(r)?;
        if (761..764).contains(&v.protocol) {
            link.chat_types = chat_types_from_codec(&registries);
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
        link.game.tick();
        self.pass_notes(link);
        for text in std::mem::take(&mut link.game.say) {
            link.outbox.push_back((now, text));
        }
        link.ticks += 1;
        if self.opts.watch && link.ticks % PANEL_TICKS == 0 {
            (self.emit)(Event::Status(Box::new(link.game.status())));
            if link.game.inventory.dirty {
                (self.emit)(Event::Inventory(link.game.inventory_view()));
            }
        }
        link.flush()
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
    /// Sends what the game logic collected.
    fn flush(&mut self) -> Step {
        for w in std::mem::take(&mut self.game.out) {
            self.conn.send(&w)?;
        }
        Ok(())
    }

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

    fn remember_sign(&mut self, r: &mut Reader) -> Step {
        let pos = r.i64()?;
        r.varint()?;
        let data = if self.v.protocol >= 764 { nbt::read_unnamed(r)? } else { nbt::read_named(r)? };
        if data["front_text"].is_object() || data["back_text"].is_object() {
            if self.signs.len() == 8 {
                self.signs.pop_front();
            }
            self.signs.push_back((pos, data));
        }
        Ok(())
    }

    /// The server opened a sign editor. The game answers with the sign's text when the editor
    /// closes; we have no editor, so we return the text right away. Key names and unknown
    /// translations stay as they are: this client has no key bindings and must not invent any.
    fn answer_sign(&mut self, r: &mut Reader) -> Step {
        let pos = r.i64()?;
        let front = r.bool()?;
        let sign = self.signs.iter().rev().find(|(at, _)| *at == pos).map_or(&Value::Null, |(_, sign)| sign);
        let lines = sign_lines(&sign[if front { "front_text" } else { "back_text" }]["messages"], self.v.protocol);
        let mut w = Writer::packet(self.v.play_out.sign_update);
        w.i64(pos);
        // 26.3 moved the side behind the text.
        if self.v.protocol < 777 {
            w.bool(front);
        }
        for line in &lines {
            w.string(line);
        }
        if self.v.protocol >= 777 {
            w.bool(front);
        }
        Ok(self.conn.send(&w)?)
    }

    fn read_registry(&mut self, r: &mut Reader) -> Step {
        if self.v.protocol < 766 {
            let registries = nbt::read_unnamed(r)?;
            self.chat_types = chat_types_from_codec(&registries);
            self.game.add_dimensions(&registries);
            return Ok(());
        }
        let chat = match r.string()? {
            "minecraft:chat_type" => true,
            "minecraft:dimension_type" => false,
            _ => return Ok(()),
        };
        if chat {
            self.chat_types.clear();
        } else {
            self.game.clear_dimensions();
        }
        for _ in 0..r.len()? {
            let name = r.string()?.to_owned();
            let data = if r.bool()? { nbt::read_unnamed(r)? } else { Value::Null };
            if chat {
                self.chat_types.push(chat_type(&name, &data));
            } else {
                self.game.add_dimension(&name, &data);
            }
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

/// The four lines of a sign as plain text. Up to 1.21.4 each line is JSON inside a string.
fn sign_lines(messages: &Value, protocol: i32) -> [String; 4] {
    std::array::from_fn(|n| {
        let text = match &messages[n] {
            Value::String(json) if protocol < 770 => Text::from_json(json),
            line => Text::from_component(line),
        };
        text.plain().chars().take(384).collect()
    })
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

/// Unwanted packets are dropped after unpacking only their first bytes.
fn wanted(v: &Version, id: i32) -> bool {
    let i = &v.play_in;
    [
        i.login, i.keep_alive, i.disconnect, i.legacy_chat, i.system_chat, i.player_chat, i.disguised_chat, i.position,
        i.resource_pack, i.health, i.ping, i.transaction, i.start_config, i.transfer, i.cookie_request, i.store_cookie,
        i.chunk_batch_finished, i.legacy_title, i.action_bar, i.title, i.subtitle, i.block_entity, i.open_sign,
    ]
    .contains(&id)
        || Game::wants(v, id)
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
    fn accounts_join_one_after_the_other() {
        let now = Instant::now();
        assert_eq!([0, 1, 2].map(|_| next_turn("Sira.test", now) - now), [0, 5, 10].map(Duration::from_secs));
        assert_eq!(next_turn("baska.test", now), now);
        // Long after the last one there is nobody to wait for.
        let later = now + Duration::from_secs(16);
        assert_eq!(next_turn("sira.test", later), later);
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
    fn sign_text_is_returned_without_inventing_key_bindings() {
        let lines = json!([{"keybind": "key.jump"}, {"translate": "a.b", "fallback": "yok"}, {"translate": "a.b"}, ""]);
        assert_eq!(sign_lines(&lines, 777), ["key.jump", "yok", "a.b", ""]);
        assert_eq!(sign_lines(&json!(["{\"text\":\"selam\"}"]), 765), ["selam", "", "", ""]);
        assert_eq!(sign_lines(&Value::Null, 777), ["", "", "", ""]);
    }

    #[test]
    fn duplicate_login_does_not_reconnect() {
        let text = Text::from_component(&json!({"translate": "multiplayer.disconnect.duplicate_login"}));
        assert!(matches!(kicked(text), End::Fatal(_)));
    }
}
