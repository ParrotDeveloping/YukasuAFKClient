#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, StyledText, VecModel};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};
use yukasu_afk::auth::{Http, valid_offline_name};
use yukasu_afk::config::{Config, SavedAccount};
use yukasu_afk::dns::parse_address;
use yukasu_afk::fonts::use_symbol_font;
use yukasu_afk::proto::game::InventoryView;
use yukasu_afk::proto::session::{self, Account, Command, Event, Options, State};
use yukasu_afk::proto::text::Text;
use yukasu_afk::proto::versions::VERSIONS;
use yukasu_afk::update::{self, Release};
use yukasu_afk::win;

mod panel;

slint::include_modules!();

const MAX_LINES: usize = 500;
const UPDATE_CHECK: Duration = Duration::from_secs(6 * 3600);
const INFO: u32 = 0x8c9ab2;
const GOOD: u32 = 0x62c37b;
const BAD: u32 = 0xec7069;

struct App {
    ui: AppWindow,
    tray: Tray,
    config: RefCell<Config>,
    accounts: Rc<VecModel<AccountRow>>,
    chat: Rc<VecModel<ChatLine>>,
    commands: RefCell<Option<Sender<Command>>>,
    /// Events from sessions the user already closed carry an older number and are ignored.
    session: Cell<u64>,
    online_since: Cell<Option<Instant>>,
    /// Latest action bar text not shown yet; servers may send it 20 times a second.
    overlay: RefCell<Option<String>>,
    sent: RefCell<Vec<String>>,
    sent_at: Cell<usize>,
    login_cancel: RefCell<Arc<AtomicBool>>,
    in_tray: Cell<bool>,
    /// What the player carries, as last reported.
    inventory: RefCell<Option<InventoryView>>,
    /// Pictures by item name; `None` where there is none.
    icons: RefCell<HashMap<String, Option<Image>>>,
    /// A newer version waiting for the user's yes.
    release: RefCell<Option<Release>>,
}

thread_local!(static APP: OnceCell<Rc<App>> = const { OnceCell::new() });

/// Runs `f` with the app on the UI thread, from any thread.
fn on_ui(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    // Fails only when the event loop has ended, and then nothing needs updating.
    let _ = slint::invoke_from_event_loop(move || APP.with(|a| a.get().map(f)).unwrap_or(()));
}

impl App {
    // ------------------------------------------------------------- settings

    fn save(&self) {
        if let Err(e) = self.config.borrow().save() {
            self.note(&format!("Ayarlar kaydedilemedi: {e}"), BAD);
        }
    }

    fn show_accounts(&self) {
        let config = self.config.borrow();
        let rows: Vec<AccountRow> = config
            .accounts
            .iter()
            .map(|a| AccountRow { name: a.name.as_str().into(), microsoft: a.uuid.is_some() })
            .collect();
        self.accounts.set_vec(rows);
        self.ui.set_selected_account(config.selected as i32);
    }

    fn show_config(&self) {
        self.show_accounts();
        let config = self.config.borrow();
        let ui = &self.ui;
        ui.set_server(config.server.as_str().into());
        ui.set_recent(model(config.recent.iter().map(|s| s.as_str().into())));
        ui.set_versions(model(
            std::iter::once("Otomatik".into()).chain(VERSIONS.iter().rev().map(|v| v.name.into())),
        ));
        let row = VERSIONS.iter().rev().position(|v| Some(v.protocol) == config.protocol);
        ui.set_version_index(row.map_or(0, |i| i as i32 + 1));
        ui.set_reconnect(config.reconnect);
        ui.set_anti_afk(config.anti_afk);
        ui.global::<Theme>().set_blocky(config.blocky);
        self.show_join_commands(&config.join_commands());
        drop(config);
        self.show_tasks();
        self.clear_panel();
    }

    fn show_join_commands(&self, text: &str) {
        self.ui.set_join_commands(text.into());
        self.ui.set_join_count(lines(text).len() as i32);
    }

    fn options_changed(&self) {
        {
            let mut config = self.config.borrow_mut();
            config.reconnect = self.ui.get_reconnect();
            config.anti_afk = self.ui.get_anti_afk();
            let row = self.ui.get_version_index() - 1;
            config.protocol =
                usize::try_from(row).ok().and_then(|i| VERSIONS.iter().rev().nth(i)).map(|v| v.protocol);
            self.command(Command::Reconnect(config.reconnect));
            self.command(Command::AntiAfk(config.anti_afk));
        }
        self.save();
    }

    // ------------------------------------------------------------- accounts

    fn add_account(&self, account: SavedAccount) {
        self.config.borrow_mut().upsert(account);
        self.save();
        self.show_accounts();
        self.ui.set_dialog(Dialog::None);
    }

    fn add_offline(&self, name: &str) {
        let name = name.trim();
        if valid_offline_name(name) {
            self.add_account(SavedAccount::offline(name));
        } else {
            self.ui.set_dialog_error("İsim 3-16 karakter olmalı; harf, rakam ve _ kullanılabilir.".into());
        }
    }

    /// Shown when a server refuses an offline account.
    fn ask_for_microsoft(&self) {
        let config = self.config.borrow();
        let name = config.accounts.get(config.selected).map_or("Bu hesap", |a| a.name.as_str());
        self.ui.set_dialog_error(
            format!("Sunucu premium hesap istiyor, {name} ise offline eklenmiş. Yukarıdan bu hesabın Microsoft girişini yap.")
                .into(),
        );
        self.ui.set_dialog(Dialog::AddAccount);
        // The window may be hidden in the tray, where nobody would see the question.
        if self.in_tray.get() {
            self.from_tray();
        }
    }

    fn start_microsoft(&self) {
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
                    app.note(&format!("{} hesabı eklendi", account.name), GOOD);
                    app.add_account(account);
                }
                Err(e) => {
                    app.ui.set_login_code("".into());
                    app.ui.set_dialog_error(e.into());
                }
            });
        });
    }

    fn cancel_microsoft(&self) {
        self.login_cancel.borrow().store(true, Ordering::Relaxed);
        self.ui.set_dialog(Dialog::None);
    }

    // -------------------------------------------------------------- session

    fn command(&self, command: Command) {
        if let Some(tx) = &*self.commands.borrow() {
            // The session may have just ended; its final event will update the screen.
            let _ = tx.send(command);
        }
    }

    fn connect(&self) {
        if self.commands.borrow().is_some() {
            return;
        }
        let server = self.ui.get_server().trim().to_owned();
        let (host, port) = match parse_address(&server) {
            Ok(address) => address,
            Err(e) => return self.note(&e, BAD),
        };
        let (account, opts) = {
            let mut config = self.config.borrow_mut();
            let Some(saved) = config.accounts.get(config.selected) else {
                drop(config);
                self.ui.set_dialog_error("".into());
                return self.ui.set_dialog(Dialog::AddAccount);
            };
            let account = match &saved.uuid {
                None => Account::Offline { name: saved.name.clone() },
                Some(uuid) => match (saved.tokens(), u128::from_str_radix(uuid, 16)) {
                    (Some(tokens), Ok(uuid)) => Account::Microsoft { name: saved.name.clone(), uuid, tokens },
                    _ => {
                        drop(config);
                        return self.note("Kayıtlı oturum okunamadı, Microsoft hesabını yeniden ekle", BAD);
                    }
                },
            };
            config.remember_server(&server);
            let opts = Options {
                host,
                port,
                protocol: config.protocol,
                reconnect: config.reconnect,
                anti_afk: config.anti_afk,
                join_commands: lines(&config.join_commands()),
                tasks: config.tasks(),
                watch: self.is_watching(),
            };
            (account, opts)
        };
        self.save();
        self.ui.set_recent(model(self.config.borrow().recent.iter().map(|s| s.as_str().into())));

        let (tx, rx) = mpsc::channel();
        self.commands.replace(Some(tx));
        let id = self.session.get() + 1;
        self.session.set(id);
        self.ui.set_status(Status::Connecting);
        self.note(&format!("{server} adresine {} olarak bağlanılıyor", account.name()), INFO);
        std::thread::spawn(move || {
            let emit = move |event| forward(id, event);
            let work = std::panic::AssertUnwindSafe(|| session::run(account, opts, rx, emit));
            if std::panic::catch_unwind(work).is_err() {
                emit(Event::Error("Beklenmeyen bir hata oldu, bağlantı kapandı".into()));
                emit(Event::State(State::Stopped));
            }
        });
    }

    /// Dropping the channel ends the session thread; the screen does not wait for it.
    fn disconnect(&self) {
        if self.commands.take().is_some() {
            self.session.set(self.session.get() + 1);
            self.note("Bağlantı kesildi", INFO);
        }
        self.set_idle();
    }

    fn set_idle(&self) {
        self.commands.take();
        self.online_since.set(None);
        self.overlay.take();
        self.ui.set_has_overlay(false);
        self.ui.set_status(Status::Idle);
        self.clear_panel();
        self.update_tray();
    }

    fn state_changed(&self, state: State) {
        let status = match state {
            State::Connecting => Status::Connecting,
            State::LoggingIn => Status::LoggingIn,
            State::Online => Status::Online,
            State::Waiting => Status::Waiting,
            State::Stopped => return self.set_idle(),
        };
        if state == State::Online {
            self.online_since.set(Some(Instant::now()));
            self.note("Sunucuya girildi", GOOD);
        } else {
            self.online_since.set(None);
            self.ui.set_has_overlay(false);
            self.clear_panel();
        }
        self.ui.set_status(status);
        self.refresh();
        self.update_tray();
    }

    // ----------------------------------------------------------------- chat

    fn note(&self, text: &str, color: u32) {
        self.push_line(Text::colored(text, color).to_markdown());
    }

    fn push_line(&self, markdown: String) {
        self.chat.push(ChatLine { time: win::local_time().into(), body: styled(&markdown) });
        if self.chat.row_count() > MAX_LINES + 100 {
            let kept: Vec<ChatLine> = self.chat.iter().skip(100).collect();
            self.chat.set_vec(kept);
        }
        self.ui.set_chat_count(self.chat.row_count() as i32);
        self.ui.set_chat_serial(self.ui.get_chat_serial().wrapping_add(1));
    }

    fn send(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.command(Command::Chat(text.to_owned()));
        let mut sent = self.sent.borrow_mut();
        if sent.last().map(String::as_str) != Some(text) {
            sent.push(text.to_owned());
            if sent.len() > 50 {
                sent.remove(0);
            }
        }
        self.sent_at.set(sent.len());
    }

    /// Steps through sent messages with the arrow keys, like the game does.
    fn history(&self, step: i32) -> SharedString {
        let sent = self.sent.borrow();
        let at = self.sent_at.get().saturating_add_signed(step as isize).min(sent.len());
        self.sent_at.set(at);
        sent.get(at).map(|s| s.as_str().into()).unwrap_or_default()
    }

    // --------------------------------------------------------------- window

    /// Twice a second: clock, memory figure and the pending action bar text.
    fn refresh(&self) {
        if self.in_tray.get() {
            return;
        }
        if let Some(markdown) = self.overlay.take() {
            self.ui.set_overlay(styled(&markdown));
            self.ui.set_has_overlay(true);
        }
        let secs = self.online_since.get().map_or(0, |t| t.elapsed().as_secs());
        self.ui.set_uptime(format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60).into());
        self.ui.set_memory(format!("{:.0} MB", win::memory_in_use() as f64 / 1048576.0).into());
    }

    fn update_tray(&self) {
        let state = match self.ui.get_status() {
            Status::Idle => "bağlı değil",
            Status::Online => "çevrimiçi",
            Status::Waiting => "yeniden bağlanmayı bekliyor",
            _ => "bağlanıyor",
        };
        self.tray.set_status(format!("Yukasu AFK: {state}").into());
    }

    fn to_tray(&self) {
        self.update_tray();
        if self.tray.show().is_ok() && self.ui.hide().is_ok() {
            self.in_tray.set(true);
            self.walk(0, 0, false);
            self.watch();
            // Give Windows back the pages that were only needed for drawing.
            slint::Timer::single_shot(Duration::from_secs(1), win::trim_memory);
        }
    }

    // --------------------------------------------------------------- update

    /// Asks GitHub for a newer version. `asked` when the user wants to hear about any outcome.
    fn check_update(&self, asked: bool) {
        if self.ui.get_updating() {
            return;
        }
        if asked {
            self.ui.set_update_note("Yeni sürüm aranıyor".into());
        }
        std::thread::spawn(move || {
            let found = update::check(update::VERSION);
            on_ui(move |app| {
                if app.ui.get_updating() {
                    return;
                }
                match found {
                    Ok(Some(release)) => {
                        app.ui.set_new_version(release.version.as_str().into());
                        app.ui.set_update_note("".into());
                        app.release.replace(Some(release));
                    }
                    Ok(None) if asked => app.ui.set_update_note("En yeni sürümü kullanıyorsun".into()),
                    Err(e) if asked => app.ui.set_update_note(e.into()),
                    _ => {}
                }
            });
        });
    }

    fn install_update(&self) {
        let Some(release) = self.release.borrow().clone() else { return };
        if self.ui.get_updating() {
            return;
        }
        self.ui.set_updating(true);
        self.ui.set_update_note("İndiriliyor".into());
        std::thread::spawn(move || {
            let progress = |percent| on_ui(move |app| app.ui.set_update_note(format!("İndiriliyor: %{percent}").into()));
            let result = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| {
                update::install(&release, &exe, progress)?;
                std::process::Command::new(&exe).spawn().map_err(|e| format!("Güncellendi ama yeniden açılamadı: {e}"))
            });
            on_ui(move |app| match result {
                Ok(_) => drop(slint::quit_event_loop()),
                Err(e) => {
                    app.ui.set_updating(false);
                    app.ui.set_update_note(e.into());
                }
            });
        });
    }

    fn from_tray(&self) {
        self.in_tray.set(false);
        self.watch();
        self.refresh();
        let _ = self.ui.show();
        let _ = self.tray.hide();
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
    let line = match event {
        // Saved even if the user has already disconnected: the old refresh token is used up.
        Event::Tokens { uuid, name, tokens } => {
            return on_ui(move |app| {
                let account = SavedAccount::microsoft(&name, uuid, &tokens);
                {
                    let mut config = app.config.borrow_mut();
                    // Not re-added if the user deleted the account in the meantime.
                    if let Some(saved) = config.accounts.iter_mut().find(|a| a.same_as(&account)) {
                        *saved = account;
                    }
                }
                app.save();
                app.show_accounts();
            });
        }
        Event::State(state) => return on_ui(move |app| {
            if app.session.get() == id {
                app.state_changed(state);
            }
        }),
        Event::Health { health, food } => return on_ui(move |app| {
            if app.session.get() == id {
                app.ui.set_health(format!("{:.0}", health.max(0.0).ceil()).into());
                app.ui.set_food(food.to_string().into());
            }
        }),
        Event::Status(status) => return on_ui(move |app| {
            if app.session.get() == id {
                app.show_status(&status);
            }
        }),
        Event::Inventory(view) => return on_ui(move |app| {
            if app.session.get() == id {
                app.show_inventory(view);
            }
        }),
        Event::Overlay(text) => {
            if text.is_blank() {
                return;
            }
            let markdown = text.to_markdown();
            return on_ui(move |app| {
                if app.session.get() == id {
                    app.overlay.replace(Some(markdown));
                }
            });
        }
        Event::PremiumRequired => return on_ui(move |app| {
            if app.session.get() == id {
                app.ask_for_microsoft();
            }
        }),
        Event::Chat(text) => text.to_markdown(),
        Event::Info(text) => Text::colored(&text, INFO).to_markdown(),
        Event::Error(text) => Text::colored(&text, BAD).to_markdown(),
    };
    on_ui(move |app| {
        if app.session.get() == id {
            app.push_line(line);
        }
    });
}

fn styled(markdown: &str) -> StyledText {
    StyledText::from_markdown(markdown).unwrap_or_else(|_| StyledText::from_plain_text(markdown))
}

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

fn main() -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    let ui = AppWindow::new()?;
    use_symbol_font();
    let app = Rc::new(App {
        tray: Tray::new()?,
        config: RefCell::new(Config::load()),
        accounts: Rc::default(),
        chat: Rc::default(),
        commands: RefCell::default(),
        session: Cell::new(0),
        online_since: Cell::new(None),
        overlay: RefCell::default(),
        sent: RefCell::default(),
        sent_at: Cell::new(0),
        login_cancel: RefCell::default(),
        in_tray: Cell::new(false),
        inventory: RefCell::default(),
        icons: RefCell::default(),
        release: RefCell::default(),
        ui,
    });
    APP.with(|a| a.set(app.clone()).ok());

    app.ui.set_accounts(app.accounts.clone().into());
    app.ui.set_chat(app.chat.clone().into());
    app.show_config();
    app.refresh();

    macro_rules! wire {
        ($($on:ident($($arg:ident),*) => $body:expr;)*) => {
            $({
                let app = app.clone();
                app.clone().ui.$on(move |$($arg),*| {
                    #[allow(clippy::redundant_closure_call)]
                    ($body)(&app)
                });
            })*
        };
    }
    wire! {
        on_connect() => |a: &App| a.connect();
        on_disconnect() => |a: &App| a.disconnect();
        on_send(text) => |a: &App| a.send(&text);
        on_history(step) => |a: &App| a.history(step);
        on_options_changed() => |a: &App| a.options_changed();
        on_add_offline(name) => |a: &App| a.add_offline(&name);
        on_start_microsoft() => |a: &App| a.start_microsoft();
        on_cancel_microsoft() => |a: &App| a.cancel_microsoft();
        on_to_tray() => |a: &App| a.to_tray();
        on_set_blocky(on) => |a: &App| {
            a.ui.global::<Theme>().set_blocky(on);
            a.config.borrow_mut().blocky = on;
            a.save();
        };
        on_check_update() => |a: &App| a.check_update(true);
        on_install_update() => |a: &App| a.install_update();
        on_show_release() => |_: &App| win::open_url(update::PAGE);
        on_open_link(url) => |_: &App| win::open_url(&url);
        on_select_account(i) => |a: &App| {
            a.config.borrow_mut().selected = i as usize;
            a.ui.set_selected_account(i);
            a.save();
        };
        on_remove_account(i) => |a: &App| {
            a.config.borrow_mut().remove(i as usize);
            a.save();
            a.show_accounts();
        };
        on_open_login_page() => |a: &App| {
            a.ui.set_code_copied(win::set_clipboard(&a.ui.get_login_code()));
            win::open_url(&a.ui.get_login_url());
        };
        on_save_join_commands(text) => |a: &App| {
            a.config.borrow_mut().set_join_commands(&text);
            a.show_join_commands(&text);
            a.save();
        };
    }
    panel::wire(&app);
    app.ui.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
    let tray_app = app.clone();
    app.tray.on_open(move || tray_app.from_tray());
    app.tray.on_quit(|| drop(slint::quit_event_loop()));

    let timer = slint::Timer::default();
    let timer_app = app.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || timer_app.refresh());

    app.ui.set_version(update::VERSION.into());
    if let Ok(exe) = std::env::current_exe() {
        std::thread::spawn(move || update::clean_up(&exe));
    }
    app.check_update(false);
    let update_timer = slint::Timer::default();
    let update_app = app.clone();
    update_timer.start(slint::TimerMode::Repeated, UPDATE_CHECK, move || update_app.check_update(false));

    app.ui.show()?;
    slint::run_event_loop_until_quit()
}
