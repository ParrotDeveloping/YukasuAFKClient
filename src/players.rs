//! The accounts and their sessions. Every account has a chat, settings and a connection of its
//! own, and all of them can be online at once. The window shows the selected one.

use super::{AccountRow, App, BAD, ChatLine, Dialog, GOOD, INFO, MAX_LINES, Status, lines, model, on_ui, styled};
use slint::{Model, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use yukasu_afk::auth::{Http, valid_offline_name};
use yukasu_afk::config::{Config, SavedAccount};
use yukasu_afk::dns::parse_address;
use yukasu_afk::journal::Journal;
use yukasu_afk::proto::people::What;
use yukasu_afk::proto::session::{self, Account, Command, Event, Options, State};
use yukasu_afk::proto::text::Text;
use yukasu_afk::win;

#[derive(Default)]
pub struct Player {
    /// `SavedAccount::key` of the account.
    key: String,
    pub chat: Rc<VecModel<ChatLine>>,
    commands: RefCell<Option<Sender<Command>>>,
    /// Events from sessions the user already closed carry another number and are ignored.
    session: Cell<u64>,
    thread: RefCell<Option<JoinHandle<()>>>,
    pub status: Cell<Status>,
    pub online_since: Cell<Option<Instant>>,
    /// Latest action bar text. Servers may send it 20 times a second, so it is not drawn at once.
    pub overlay: RefCell<Option<String>>,
    pub overlay_changed: Cell<bool>,
    pub health: Cell<f32>,
    pub food: Cell<i32>,
    /// The session was told to report for the control panel.
    watched: Cell<bool>,
    pub sent: RefCell<Vec<String>>,
    pub sent_at: Cell<usize>,
}

impl Player {
    pub fn command(&self, command: Command) {
        if let Some(tx) = &*self.commands.borrow() {
            // The session may have just ended; its final event will update the screen.
            let _ = tx.send(command);
        }
    }

    pub fn watch(&self, on: bool) {
        if self.watched.replace(on) != on {
            self.command(Command::Watch(on));
        }
    }

    fn is_idle(&self) -> bool {
        self.commands.borrow().is_none()
    }
}

impl App {
    // ------------------------------------------------------------- accounts

    /// The selected account's player. Without any account, one that only holds messages.
    pub fn player(&self) -> Rc<Player> {
        let selected = self.config.borrow().selected;
        self.players.borrow().get(selected).unwrap_or(&self.nobody).clone()
    }

    fn is_shown(&self, player: &Rc<Player>) -> bool {
        Rc::ptr_eq(&self.player(), player)
    }

    fn by_session(&self, id: u64) -> Option<Rc<Player>> {
        self.players.borrow().iter().find(|p| p.session.get() == id).cloned()
    }

    /// Keeps one player for each account, in the same order. A removed one ends its session.
    pub fn match_players(&self) {
        let mut players = self.players.borrow_mut();
        let find = |key: &str| players.iter().find(|p| p.key == key).cloned();
        let new = |key: &str| Rc::new(Player { key: key.to_owned(), ..Player::default() });
        let config = self.config.borrow();
        let matched = config.accounts.iter().map(|a| find(a.key()).unwrap_or_else(|| new(a.key()))).collect();
        *players = matched;
    }

    /// Changes the accounts or the selection, and shows the player that is selected then.
    pub fn change_accounts(&self, change: impl FnOnce(&mut Config)) {
        // The one left behind must not keep walking.
        self.walk(0, 0, false);
        self.keep_server();
        change(&mut self.config.borrow_mut());
        self.match_players();
        self.save();
        self.show_player();
    }

    /// The address on the screen belongs to the selected account.
    fn keep_server(&self) {
        if self.player().is_idle() {
            self.config.borrow_mut().setup_mut().server = self.ui.get_server().trim().to_owned();
        }
    }

    pub fn show_accounts(&self) {
        let (config, players) = (self.config.borrow(), self.players.borrow());
        let rows: Vec<AccountRow> = config
            .accounts
            .iter()
            .zip(&*players)
            .enumerate()
            .map(|(i, (a, p))| AccountRow {
                name: a.name.as_str().into(),
                microsoft: a.uuid.is_some(),
                status: p.status.get(),
                server: config.setup_of(i).server.as_str().into(),
            })
            .collect();
        // Replacing the whole list would scroll it back to the top.
        if rows.len() == self.accounts.row_count() {
            for (i, row) in rows.into_iter().enumerate() {
                if self.accounts.row_data(i).as_ref() != Some(&row) {
                    self.accounts.set_row_data(i, row);
                }
            }
        } else {
            self.accounts.set_vec(rows);
        }
        self.ui.set_selected_account(config.selected as i32);
        self.ui.set_all_active(players.iter().all(|p| !p.is_idle()));
    }

    /// Fills the window with what belongs to the selected account.
    pub fn show_player(&self) {
        self.show_accounts();
        self.show_setup();
        let (ui, player) = (&self.ui, self.player());
        ui.set_chat(player.chat.clone().into());
        self.show_chat_end(&player);
        ui.set_chosen_slot(-1);
        ui.set_task_error("".into());
        self.show_vitals(&player);
        player.overlay_changed.set(true);
        ui.set_has_overlay(false);
        self.clear_panel();
        ui.set_status(player.status.get());
        self.watch();
        self.refresh();
    }

    fn show_vitals(&self, player: &Player) {
        self.ui.set_health(format!("{:.0}", player.health.get().max(0.0).ceil()).into());
        self.ui.set_food(player.food.get().to_string().into());
    }

    fn add_account(&self, account: SavedAccount) {
        self.change_accounts(|config| config.upsert(account));
        self.ui.set_dialog(Dialog::None);
    }

    pub fn add_offline(&self, name: &str) {
        let name = name.trim();
        if valid_offline_name(name) {
            self.add_account(SavedAccount::offline(name));
        } else {
            self.ui.set_dialog_error("İsim 3-16 karakter olmalı; harf, rakam ve _ kullanılabilir.".into());
        }
    }

    /// Shown when a server refuses an offline account.
    fn ask_for_microsoft(&self, player: &Rc<Player>) {
        // Not in the way of something else; the chat of the account says the same.
        if self.ui.get_dialog() != Dialog::None {
            return;
        }
        if !self.is_shown(player) {
            let index = self.players.borrow().iter().position(|p| Rc::ptr_eq(p, player));
            self.change_accounts(|config| config.selected = index.unwrap_or(config.selected));
        }
        let config = self.config.borrow();
        let name = config.accounts.get(config.selected).map_or("Bu hesap", |a| a.name.as_str());
        self.ui.set_dialog_error(
            format!("Sunucu premium hesap istiyor, {name} ise offline eklenmiş. Yukarıdan bu hesabın Microsoft girişini yap.")
                .into(),
        );
        drop(config);
        self.ui.set_dialog(Dialog::AddAccount);
        // The window may be hidden in the tray, where nobody would see the question.
        if self.in_tray.get() {
            self.from_tray();
        }
    }

    pub fn start_microsoft(&self) {
        let ui = &self.ui;
        ui.set_dialog_error("".into());
        ui.set_login_code("".into());
        ui.set_code_copied(false);
        ui.set_dialog(Dialog::Microsoft);
        let cancel = Arc::new(AtomicBool::new(false));
        self.login_cancel.replace(cancel.clone());
        std::thread::spawn(move || {
            let result = microsoft_login(&cancel);
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            on_ui(move |app| match result {
                Ok(account) => {
                    let name = account.name.clone();
                    app.add_account(account);
                    app.note(&format!("{name} hesabı eklendi"), GOOD);
                }
                Err(e) => {
                    app.ui.set_login_code("".into());
                    app.ui.set_dialog_error(e.into());
                }
            });
        });
    }

    pub fn cancel_microsoft(&self) {
        self.login_cancel.borrow().store(true, Ordering::Relaxed);
        self.ui.set_dialog(Dialog::None);
    }

    // ------------------------------------------------------------- sessions

    /// To the selected account's session.
    pub fn command(&self, command: Command) {
        self.player().command(command);
    }

    pub fn connect(&self) {
        self.keep_server();
        if self.players.borrow().is_empty() {
            self.ui.set_dialog_error("".into());
            return self.ui.set_dialog(Dialog::AddAccount);
        }
        let selected = self.config.borrow().selected;
        self.join(selected);
    }

    /// Connects every account, or disconnects them when all are connected already.
    pub fn toggle_all(&self) {
        self.keep_server();
        let players = self.players.borrow().clone();
        if players.iter().all(|p| !p.is_idle()) {
            players.iter().for_each(|p| self.leave(p));
        } else {
            (0..players.len()).for_each(|i| self.join(i));
        }
    }

    fn join(&self, index: usize) {
        let Some(player) = self.players.borrow().get(index).cloned() else { return };
        if !player.is_idle() {
            return;
        }
        let prepared = self.prepare(index, player.watched.get());
        let (server, account, opts) = match prepared {
            Ok(prepared) => prepared,
            Err(e) => return self.tell(&player, &e, BAD),
        };
        self.config.borrow_mut().remember_server(&server);
        self.save();
        self.ui.set_recent(model(self.config.borrow().recent.iter().map(|s| s.as_str().into())));

        let (tx, rx) = mpsc::channel();
        player.commands.replace(Some(tx));
        let id = self.sessions.get() + 1;
        self.sessions.set(id);
        player.session.set(id);
        self.tell(&player, &format!("{server} adresine {} olarak bağlanılıyor", account.name()), INFO);
        self.set_status(&player, Status::Connecting);
        let journal = Journal::new(account.name(), &server);
        let thread = std::thread::spawn(move || {
            let emit = |event: Event| {
                if let Some(problem) = journal.record(&event) {
                    forward(id, Event::Error(problem));
                }
                forward(id, event);
            };
            let work = std::panic::AssertUnwindSafe(|| session::run(account, opts, rx, emit));
            if std::panic::catch_unwind(work).is_err() {
                emit(Event::Error("Beklenmeyen bir hata oldu, bağlantı kapandı".into()));
                emit(Event::State(State::Stopped));
            }
        });
        player.thread.replace(Some(thread));
    }

    /// Ends the sessions when the program closes, so that the logs get their last lines.
    pub fn finish(&self) {
        let players = self.players.borrow();
        players.iter().for_each(|p| drop(p.commands.take()));
        let running = |p: &Rc<Player>| p.thread.borrow().as_ref().is_some_and(|t| !t.is_finished());
        // One that is still looking for its server may take longer, but has nothing to write.
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until && players.iter().any(running) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Where and how the account at `index` connects.
    fn prepare(&self, index: usize, watch: bool) -> Result<(String, Account, Options), String> {
        let config = self.config.borrow();
        let (saved, setup) = (&config.accounts[index], config.setup_of(index));
        let (host, port) = parse_address(&setup.server)?;
        let name = saved.name.clone();
        let account = match &saved.uuid {
            None => Account::Offline { name },
            Some(uuid) => match (saved.tokens(), u128::from_str_radix(uuid, 16)) {
                (Some(tokens), Ok(uuid)) => Account::Microsoft { name, uuid, tokens },
                _ => return Err("Kayıtlı oturum okunamadı, Microsoft hesabını yeniden ekle".into()),
            },
        };
        let opts = Options {
            host,
            port,
            protocol: setup.protocol,
            reconnect: setup.reconnect,
            anti_afk: setup.anti_afk,
            join_commands: lines(&setup.join_commands()),
            tasks: setup.tasks(),
            watch,
        };
        Ok((setup.server.clone(), account, opts))
    }

    pub fn disconnect(&self) {
        self.leave(&self.player());
    }

    /// Dropping the channel ends the session thread; the screen does not wait for it.
    fn leave(&self, player: &Rc<Player>) {
        if player.commands.take().is_some() {
            player.session.set(0);
            self.tell(player, "Bağlantı kesildi", INFO);
            self.set_status(player, Status::Idle);
        }
    }

    fn set_status(&self, player: &Rc<Player>, status: Status) {
        if status == Status::Idle {
            player.commands.take();
        }
        player.status.set(status);
        player.online_since.set((status == Status::Online).then(Instant::now));
        player.overlay.take();
        if self.is_shown(player) {
            self.ui.set_has_overlay(false);
            if status != Status::Online {
                self.clear_panel();
            }
            self.ui.set_status(status);
            self.refresh();
        }
        self.show_accounts();
        self.update_tray();
    }

    pub fn update_tray(&self) {
        let players = self.players.borrow();
        let active: Vec<Status> = players.iter().map(|p| p.status.get()).filter(|s| *s != Status::Idle).collect();
        let state = match active[..] {
            [] => "bağlı değil".to_owned(),
            [Status::Online] => "çevrimiçi".to_owned(),
            [Status::Waiting] => "yeniden bağlanmayı bekliyor".to_owned(),
            [_] => "bağlanıyor".to_owned(),
            _ => {
                let online = active.iter().filter(|s| **s == Status::Online).count();
                format!("{online} / {} hesap çevrimiçi", active.len())
            }
        };
        self.tray.set_status(format!("Yukasu AFK: {state}").into());
    }

    // ----------------------------------------------------------------- chat

    /// Writes a line of our own into the selected account's chat.
    pub fn note(&self, text: &str, color: u32) {
        self.tell(&self.player(), text, color);
    }

    fn tell(&self, player: &Rc<Player>, text: &str, color: u32) {
        self.push_line(player, Text::colored(text, color).to_markdown());
    }

    fn push_line(&self, player: &Rc<Player>, markdown: String) {
        let chat = &player.chat;
        chat.push(ChatLine { time: win::local_time().into(), body: styled(&markdown) });
        if chat.row_count() > MAX_LINES + 100 {
            let kept: Vec<ChatLine> = chat.iter().skip(100).collect();
            chat.set_vec(kept);
        }
        if self.is_shown(player) {
            self.show_chat_end(player);
        }
    }

    fn show_chat_end(&self, player: &Player) {
        self.ui.set_chat_count(player.chat.row_count() as i32);
        self.ui.set_chat_serial(self.ui.get_chat_serial().wrapping_add(1));
    }
}

fn microsoft_login(cancel: &AtomicBool) -> Result<SavedAccount, String> {
    let http = Http::new();
    let code = http.request_device_code()?;
    let (user_code, url) = (code.user_code.clone(), code.url.clone());
    if !cancel.load(Ordering::Relaxed) {
        on_ui(move |app| {
            app.ui.set_login_code(user_code.into());
            app.ui.set_login_url(url.into());
        });
    }
    let profile = http.wait_for_login(&code, || cancel.load(Ordering::Relaxed))?;
    Ok(SavedAccount::microsoft(&profile.name, profile.uuid, &profile.tokens))
}

/// Carries a session event to the UI thread. Text is converted here, off the UI thread.
fn forward(id: u64, event: Event) {
    let with_player = |f: Box<dyn FnOnce(&Rc<App>, &Rc<Player>) + Send>| {
        on_ui(move |app| {
            if let Some(player) = app.by_session(id) {
                f(app, &player);
            }
        });
    };
    let line = match event {
        // Saved even if the user has already disconnected: the old refresh token is used up.
        Event::Tokens { uuid, name, tokens } => {
            return on_ui(move |app| {
                let account = SavedAccount::microsoft(&name, uuid, &tokens);
                // Not re-added if the user deleted the account in the meantime.
                if let Some(saved) = app.config.borrow_mut().accounts.iter_mut().find(|a| a.same_as(&account)) {
                    saved.renew(account);
                }
                app.save();
                app.show_accounts();
            });
        }
        Event::State(state) => {
            return with_player(Box::new(move |app, player| {
                let status = match state {
                    State::Connecting => Status::Connecting,
                    State::LoggingIn => Status::LoggingIn,
                    State::Online => Status::Online,
                    State::Waiting => Status::Waiting,
                    State::Stopped => Status::Idle,
                };
                if state == State::Online {
                    app.tell(player, "Sunucuya girildi", GOOD);
                }
                app.set_status(player, status);
            }));
        }
        Event::Health { health, food } => {
            return with_player(Box::new(move |app, player| {
                player.health.set(health);
                player.food.set(food);
                if app.is_shown(player) {
                    app.show_vitals(player);
                }
            }));
        }
        Event::Status(status) => {
            return with_player(Box::new(move |app, player| {
                if app.is_shown(player) {
                    app.show_status(&status);
                }
            }));
        }
        Event::Inventory(view) => {
            return with_player(Box::new(move |app, player| {
                if app.is_shown(player) {
                    app.show_inventory(view);
                }
            }));
        }
        Event::Overlay(text) => {
            if text.is_blank() {
                return;
            }
            let markdown = text.to_markdown();
            return with_player(Box::new(move |_, player| {
                player.overlay.replace(Some(markdown));
                player.overlay_changed.set(true);
            }));
        }
        Event::Note(note) => match note.what {
            What::Came { loud: true } => {
                Text::colored(&format!("{} yakınına geldi ({:.0} blok)", note.name, note.distance), INFO).to_markdown()
            }
            _ => return,
        },
        Event::PremiumRequired => return with_player(Box::new(|app, player| app.ask_for_microsoft(player))),
        Event::Chat(text) => text.to_markdown(),
        Event::Info(text) => Text::colored(&text, INFO).to_markdown(),
        Event::Error(text) => Text::colored(&text, BAD).to_markdown(),
    };
    with_player(Box::new(move |app, player| app.push_line(player, line)));
}
