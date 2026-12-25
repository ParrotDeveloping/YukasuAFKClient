//! Draws the interface with sample data and saves screenshots, without any server or account:
//! `cargo run --example preview -- <klasör>`. Also walks through hiding to the tray and back.

use slint::{ComponentHandle, ModelRc, StyledText, Timer, VecModel};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use yukasu_afk::proto::text::Text;
use yukasu_afk::{fonts, win};

slint::include_modules!();

fn save_png(ui: &AppWindow, path: PathBuf) {
    let image = ui.window().take_snapshot().unwrap();
    let (w, h) = (image.width(), image.height());
    let mut rows = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for row in image.as_bytes().chunks(w as usize * 4) {
        rows.write_all(&[0]).unwrap();
        rows.write_all(row).unwrap();
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let header = [&w.to_be_bytes()[..], &h.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    for (kind, data) in [(b"IHDR", header), (b"IDAT", rows.finish().unwrap()), (b"IEND", Vec::new())] {
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(&data);
        png.extend((data.len() as u32).to_be_bytes());
        png.extend(kind);
        png.extend(data);
        png.extend(crc.sum().to_be_bytes());
    }
    std::fs::write(&path, png).unwrap();
    println!("{} ({w}x{h})", path.display());
}

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("çıktı klasörü gerekli"));
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select().unwrap();
    let ui = AppWindow::new().unwrap();
    let tray = Tray::new().unwrap();
    fonts::use_symbol_font();

    let line = |time: &str, text: &str| ChatLine {
        time: time.into(),
        body: StyledText::from_markdown(&Text::legacy(text).to_markdown()).unwrap(),
    };
    let chat = [
        line("21:04", "§7play.ornek.com adresine Yukasu olarak bağlanılıyor"),
        line("21:04", "§7Sürüm 1.21.11 ile bağlanılıyor"),
        line("21:04", "§aSunucuya girildi"),
        line("21:04", "§6§l[AFK2W] §eAFK alanına hoş geldin! Bekledikçe puan kazanırsın."),
        line("21:05", "§b✔ §f+5 puan §8(§75 dakika AFK§8)"),
        line("21:07", "§d[VIP] §fMert§7: bugün kaç puan topladınız ⛏"),
        line("21:07", "§a[Oyuncu] §fElif§7: 340 oldu, akşama çekiliş var ★"),
        line("21:08", "§7[Oyuncu] §fYukasu§7: kolay gelsin"),
        line("21:09", "§c§lDUYURU §r§fPuanlarını §b/market §file harcayabilirsin: https://ornek.com/market"),
        line("21:10", "§b✔ §f+5 puan §8(§710 dakika AFK§8)"),
    ];
    ui.set_chat_count(chat.len() as i32);
    ui.set_chat(ModelRc::new(VecModel::from(chat.to_vec())));
    ui.set_accounts(ModelRc::new(VecModel::from(vec![
        AccountRow { name: "Yukasu".into(), microsoft: true },
        AccountRow { name: "Deneme_01".into(), microsoft: false },
    ])));
    ui.set_versions(ModelRc::new(VecModel::from(vec!["Otomatik".into()])));
    ui.set_server("play.ornek.com".into());
    ui.set_reconnect(true);
    ui.set_anti_afk(true);
    ui.set_join_commands("/login parola\n/warp afk".into());
    ui.set_join_count(2);
    ui.set_status(Status::Online);
    ui.set_overlay(line("", "§7AFK süresi: §a§l10 dk 24 sn").body);
    ui.set_has_overlay(true);
    ui.set_uptime("00:10:24".into());
    ui.set_health("20".into());
    ui.set_food("20".into());
    ui.set_memory("8 MB".into());
    ui.show().unwrap();

    let step = Rc::new(std::cell::Cell::new(0));
    let timer = Timer::default();
    let weak = ui.as_weak();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(700), move || {
        let ui = weak.upgrade().unwrap();
        step.set(step.get() + 1);
        match step.get() {
            1 => {
                save_png(&ui, out.join("sohbet.png"));
                ui.set_dialog(Dialog::JoinCommands);
            }
            2 => {
                save_png(&ui, out.join("komutlar.png"));
                ui.set_login_code("ABCD1234".into());
                ui.set_login_url("https://www.microsoft.com/link".into());
                ui.set_dialog(Dialog::Microsoft);
            }
            3 => {
                save_png(&ui, out.join("microsoft.png"));
                ui.set_dialog(Dialog::None);
                println!("pencere açık: {} KB", win::memory_in_use() / 1024);
                tray.show().unwrap();
                ui.hide().unwrap();
            }
            4 => win::trim_memory(),
            6 => {
                println!("tepside: {} KB, görünür: {}", win::memory_in_use() / 1024, ui.window().is_visible());
                ui.show().unwrap();
                tray.hide().unwrap();
            }
            8 => {
                println!("geri geldi: görünür: {}", ui.window().is_visible());
                save_png(&ui, out.join("geri.png"));
                slint::quit_event_loop().unwrap();
            }
            _ => {}
        }
    });
    slint::run_event_loop_until_quit().unwrap();
}
