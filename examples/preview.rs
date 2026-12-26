//! Draws the interface with sample data and saves screenshots, without any server or account:
//! `cargo run --example preview -- <klasör>`. Also walks through hiding to the tray and back.

use slint::{Color, ComponentHandle, Image, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, StyledText, Timer, VecModel};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use yukasu_afk::proto::data::Data;
use yukasu_afk::proto::entities::Entities;
use yukasu_afk::proto::map;
use yukasu_afk::proto::physics::Body;
use yukasu_afk::proto::text::Text;
use yukasu_afk::proto::world::World;
use yukasu_afk::{fonts, icons, win};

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

/// A platform with walls, a pool and a ledge, seen through the real map code.
fn sample_map() -> Image {
    let mut world = World::new(777, Arc::new(Data::load(777).unwrap()));
    for (x, z) in (0..16).map(|i| (i % 4 - 2, i / 4 - 2)) {
        world.load_empty(x, z);
    }
    const STONE: i32 = 1;
    for (x, z) in (0..32 * 32).map(|i| (i % 32 - 16, i / 32 - 16)) {
        let ring = x * x + z * z;
        if ring < 196 {
            world.set_state([x, 63, z], STONE);
        }
        if (100..121).contains(&ring) && x > -4 {
            world.set_state([x, 64, z], STONE);
            world.set_state([x, 65, z], STONE);
        }
        if (x + 6).pow(2) + (z - 5).pow(2) < 8 {
            world.set_state([x, 63, z], 86);
            world.set_state([x, 62, z], STONE);
        }
        if (4..7).contains(&x) && z < -3 && z > -7 {
            world.set_state([x, 64, z], STONE);
        }
    }
    let mut body = Body::new(777);
    (body.pos, body.yaw) = ([0.5, 64.0, 0.5], 20.0);
    let pixels = map::draw(&world, &body, &Entities::default());
    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&pixels, map::SIZE as u32, map::SIZE as u32))
}

fn slots(range: std::ops::Range<i32>, items: &[(i32, &str, i32, u32)]) -> ModelRc<SlotCell> {
    // The renamed item is a sword.
    let kinds: Vec<String> = items.iter().map(|i| i.1.replace("Ateş Kılıcı", "Diamond Sword")).collect();
    let icons = icons::draw_all(&kinds).unwrap_or_else(|| vec![None; kinds.len()]);
    let size = icons::SIZE as u32;
    let cell = |slot| {
        let item = items.iter().find(|i| i.0 == slot);
        let icon = items.iter().zip(&icons).find(|(i, _)| i.0 == slot).and_then(|(_, icon)| icon.as_ref());
        let image = |pixels: &icons::Icon| {
            Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels.as_flattened(), size, size))
        };
        SlotCell {
            slot,
            label: item.map_or("", |i| i.1).into(),
            count: item.map_or(0, |i| i.2),
            tint: Color::from_argb_encoded(0xff00_0000 | item.map_or(0, |i| i.3)),
            has_icon: icon.is_some(),
            icon: icon.map(image).unwrap_or_default(),
            filled: item.is_some(),
            held: slot == 36,
        }
    };
    ModelRc::new(VecModel::from_iter(range.map(cell)))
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
    let row = |name: &str, microsoft, status, server: &str| AccountRow { name: name.into(), microsoft, status, server: server.into() };
    ui.set_accounts(ModelRc::new(VecModel::from(vec![
        row("Yukasu", true, Status::Online, "play.ornek.com"),
        row("Deneme_01", false, Status::Online, "afk.ornek.com"),
        row("Madenci", true, Status::Waiting, "play.ornek.com"),
        row("Yedek_Hesap", false, Status::Idle, ""),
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
    ui.set_map(sample_map());
    ui.set_place("X -12345,5  Y -64,0  Z 29999,5".into());
    ui.set_facing("güneydoğu yönü".into());
    ui.set_target("Nişanda: Zombie, 2,2 blok".into());
    ui.set_target_near(true);
    let items = [
        (5, "Netherite Helmet", 1, 0x8a7480), (6, "Diamond Chestplate", 1, 0x4ee0d8), (9, "Oak Log", 64, 0x8c6a42), (10, "Oak Log", 23, 0x8c6a42),
        (13, "Emerald", 12, 0x3ddc84), (20, "Shulker Box", 1, 0xa377c4), (27, "Cobblestone", 64, 0x8a8f98), (36, "Ateş Kılıcı", 1, 0x4ee0d8),
        (37, "Golden Apple", 8, 0xf5c542), (39, "Ender Pearl", 16, 0x2f9e8f), (44, "Steak", 31, 0x4d9fff),
    ];
    ui.set_armor(slots(5..10, &items[..2]));
    ui.set_main_slots(slots(9..36, &items));
    ui.set_hotbar(slots(36..45, &items));
    ui.set_inventory_note("9 / 36 yuva dolu".into());
    ui.set_chosen_slot(36);
    ui.set_has_item(true);
    ui.set_item_name(line("", "§b§lAteş Kılıcı").body);
    ui.set_item_info("Diamond Sword, 1 adet".into());
    ui.set_item_lore(ModelRc::new(VecModel::from(vec![line("", "§7Etkinlik ödülü").body, line("", "§6★ Nadir").body])));
    ui.set_task_actions(ModelRc::new(VecModel::from(vec!["Sol tıka basılı tut".into(), "Vur (sol tık)".into(), "Mesaj gönder".into()])));
    ui.set_tasks(ModelRc::new(VecModel::from(vec![
        TaskRow { title: "Sağ tıka basılı tut".into(), hint: "Elindekini sürekli kullanır".into(), on: false },
        TaskRow { title: "Vur (sol tık)".into(), hint: "30 saniyede bir".into(), on: true },
        TaskRow { title: "/sat hepsi".into(), hint: "5 dakikada bir".into(), on: true },
        TaskRow { title: "Zıpla".into(), hint: "1 dakikada bir".into(), on: false },
    ])));
    ui.set_tasks_on(2);
    ui.set_held_actions(1);
    ui.set_version(env!("CARGO_PKG_VERSION").into());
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
                ui.set_new_version("9.9.9".into());
                ui.set_dialog(Dialog::JoinCommands);
            }
            2 => {
                save_png(&ui, out.join("komutlar.png"));
                ui.set_dialog(Dialog::None);
                ui.set_login_code("ABCD1234".into());
                ui.set_login_url("https://www.microsoft.com/link".into());
                ui.set_dialog(Dialog::Microsoft);
            }
            3 => {
                save_png(&ui, out.join("microsoft.png"));
                ui.set_new_version("".into());
                ui.set_dialog(Dialog::None);
                ui.set_page(Page::Control);
            }
            4 => {
                save_png(&ui, out.join("kontrol.png"));
                ui.set_page(Page::Tasks);
            }
            5 => {
                save_png(&ui, out.join("otomatik.png"));
                ui.set_page(Page::Chat);
                ui.set_status(Status::Idle);
                ui.set_selected_account(3);
                ui.set_recent(ModelRc::new(VecModel::from(["play.ornek.com", "afk.ornek.com", "oyna.ornek.net"].map(Into::into).to_vec())));
                ui.window().set_size(slint::LogicalSize::new(1000.0, 640.0));
            }
            6 => {
                save_png(&ui, out.join("kucuk.png"));
                ui.set_dialog(Dialog::AddAccount);
            }
            7 => {
                save_png(&ui, out.join("hesap.png"));
                ui.set_dialog(Dialog::None);
                println!("pencere açık: {} KB", win::memory_in_use() / 1024);
                tray.show().unwrap();
                ui.hide().unwrap();
            }
            8 => win::trim_memory(),
            10 => {
                println!("tepside: {} KB, görünür: {}", win::memory_in_use() / 1024, ui.window().is_visible());
                ui.show().unwrap();
                tray.hide().unwrap();
            }
            12 => {
                println!("geri geldi: görünür: {}", ui.window().is_visible());
                save_png(&ui, out.join("geri.png"));
                slint::quit_event_loop().unwrap();
            }
            _ => {}
        }
    });
    slint::run_event_loop_until_quit().unwrap();
}
