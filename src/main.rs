#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use players::Player;
use slint::{ComponentHandle, Image, ModelRc, SharedString, StyledText, VecModel};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use yukasu_afk::config::Config;
use yukasu_afk::fonts::use_symbol_font;
use yukasu_afk::journal;
use yukasu_afk::proto::game::InventoryView;
use yukasu_afk::proto::session::Command;
use yukasu_afk::proto::versions::VERSIONS;
use yukasu_afk::update::{self, Release};
use yukasu_afk::win;

mod panel;
mod players;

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
    /// One for each account, in the order of the settings.
    players: RefCell<Vec<Rc<Player>>>,
    /// Takes the messages while there is no account.
    nobody: Rc<Player>,
    /// Number given to the latest session.
    sessions: Cell<u64>,
    login_cancel: RefCell<Arc<AtomicBool>>,
    in_tray: Cell<bool>,
    /// What the shown player carries, as last reported.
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

    fn show_config(&self) {
        let versions = VERSIONS.iter().rev().map(|v| v.name.into());
        self.ui.set_versions(model(std::iter::once("Otomatik".into()).chain(versions)));
        self.ui.set_recent(model(self.config.borrow().recent.iter().map(|s| s.as_str().into())));
        self.match_players();
        self.show_player();
    }

    /// The selected account's settings.
    fn show_setup(&self) {
        {
            let config = self.config.borrow();
            let (setup, ui) = (config.setup(), &self.ui);
            ui.set_server(setup.server.as_str().into());
            let row = VERSIONS.iter().rev().position(|v| Some(v.protocol) == setup.protocol);
            ui.set_version_index(row.map_or(0, |i| i as i32 + 1));
            ui.set_reconnect(setup.reconnect);
            ui.set_anti_afk(setup.anti_afk);
            self.show_join_commands(&setup.join_commands());
        }
        self.show_tasks();
    }

    fn show_join_commands(&self, text: &str) {
        self.ui.set_join_commands(text.into());
        self.ui.set_join_count(lines(text).len() as i32);
    }

    fn options_changed(&self) {
        {
            let mut config = self.config.borrow_mut();
            let setup = config.setup_mut();
            setup.reconnect = self.ui.get_reconnect();
            setup.anti_afk = self.ui.get_anti_afk();
            let row = self.ui.get_version_index() - 1;
            let version = usize::try_from(row).ok().and_then(|i| VERSIONS.iter().rev().nth(i));
            setup.protocol = version.map(|v| v.protocol);
        }
        {
            let (config, player) = (self.config.borrow(), self.player());
            player.command(Command::Reconnect(config.setup().reconnect));
            player.command(Command::AntiAfk(config.setup().anti_afk));
        }
        self.save();
    }

    // ----------------------------------------------------------------- chat

    fn send(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let player = self.player();
        player.command(Command::Chat(text.to_owned()));
        let mut sent = player.sent.borrow_mut();
        if sent.last().map(String::as_str) != Some(text) {
            sent.push(text.to_owned());
            if sent.len() > 50 {
                sent.remove(0);
            }
        }
        player.sent_at.set(sent.len());
    }

    /// Steps through sent messages with the arrow keys, like the game does.
    fn history(&self, step: i32) -> SharedString {
        let player = self.player();
        let sent = player.sent.borrow();
        let at = player.sent_at.get().saturating_add_signed(step as isize).min(sent.len());
        player.sent_at.set(at);
        sent.get(at).map(|s| s.as_str().into()).unwrap_or_default()
    }

    // --------------------------------------------------------------- window

    /// Twice a second: clock, memory figure and the pending action bar text.
    fn refresh(&self) {
        if self.in_tray.get() {
            return;
        }
        let player = self.player();
        if let (true, Some(markdown)) = (player.overlay_changed.take(), &*player.overlay.borrow()) {
            self.ui.set_overlay(styled(markdown));
            self.ui.set_has_overlay(true);
        }
        let secs = player.online_since.get().map_or(0, |t| t.elapsed().as_secs());
        self.ui.set_uptime(format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60).into());
        self.ui.set_memory(format!("{:.0} MB", win::memory_in_use() as f64 / 1048576.0).into());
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

    fn open_logs(&self) {
        if !journal::folder().is_ok_and(|folder| win::open_folder(&folder)) {
            self.note("Log klasörü açılamadı", BAD);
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
        players: RefCell::default(),
        nobody: Rc::default(),
        sessions: Cell::new(0),
        login_cancel: RefCell::default(),
        in_tray: Cell::new(false),
        inventory: RefCell::default(),
        icons: RefCell::default(),
        release: RefCell::default(),
        ui,
    });
    APP.with(|a| a.set(app.clone()).ok());

    app.ui.set_accounts(app.accounts.clone().into());
    app.show_config();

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
        on_toggle_all() => |a: &App| a.toggle_all();
        on_send(text) => |a: &App| a.send(&text);
        on_history(step) => |a: &App| a.history(step);
        on_options_changed() => |a: &App| a.options_changed();
        on_add_offline(name) => |a: &App| a.add_offline(&name);
        on_start_microsoft() => |a: &App| a.start_microsoft();
        on_cancel_microsoft() => |a: &App| a.cancel_microsoft();
        on_to_tray() => |a: &App| a.to_tray();
        on_open_logs() => |a: &App| a.open_logs();
        on_check_update() => |a: &App| a.check_update(true);
        on_install_update() => |a: &App| a.install_update();
        on_show_release() => |_: &App| win::open_url(update::PAGE);
        on_open_link(url) => |_: &App| win::open_url(&url);
        on_select_account(i) => |a: &App| {
            if a.config.borrow().selected != i as usize {
                a.change_accounts(|config| config.selected = i as usize);
            }
        };
        on_remove_account(i) => |a: &App| a.change_accounts(|config| config.remove(i as usize));
        on_open_login_page() => |a: &App| {
            a.ui.set_code_copied(win::set_clipboard(&a.ui.get_login_code()));
            win::open_url(&a.ui.get_login_url());
        };
        on_save_join_commands(text) => |a: &App| {
            a.config.borrow_mut().setup_mut().set_join_commands(&text);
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
    let result = slint::run_event_loop_until_quit();
    app.finish();
    result
}
