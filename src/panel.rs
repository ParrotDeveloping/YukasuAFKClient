//! The control panel and the page with repeated actions: turns session events into what the
//! screen shows, and clicks into commands.

use super::{App, AppWindow, Page, SlotCell, TaskRow, model, on_ui, styled};
use slint::{Color, Image, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, StyledText};
use std::collections::HashSet;
use std::rc::Rc;
use yukasu_afk::icons;
use yukasu_afk::proto::game::{Action, InventoryView, ItemView, Status, Task};
use yukasu_afk::proto::items::HOTBAR;
use yukasu_afk::proto::map;
use yukasu_afk::proto::physics::Input;
use yukasu_afk::proto::session::Command;

/// In the order of the list the user picks from. The first two run all the time and need no
/// seconds, the last one needs a text.
const ACTIONS: [(&str, Action); 8] = [
    ("Sol tıka basılı tut", Action::HoldLeft),
    ("Sağ tıka basılı tut", Action::HoldRight),
    ("Vur (sol tık)", Action::Hit),
    ("Sağ tıkla", Action::Use),
    ("Zıpla", Action::Jump),
    ("İleri geri adım at", Action::Step),
    ("Eldekini yere at", Action::Throw),
    ("Mesaj gönder", Action::Say(String::new())),
];
const MAX_SECONDS: u32 = 24 * 3600;

impl App {
    // -------------------------------------------------------------- control

    pub fn show_page(&self, page: Page) {
        if page != Page::Control {
            self.walk(0, 0, false);
        }
        self.ui.set_page(page);
        self.watch();
    }

    /// Asks for panel updates only from the player someone can see.
    pub fn watch(&self) {
        let (visible, shown) = (self.ui.get_page() == Page::Control && !self.in_tray.get(), self.player());
        for player in &*self.players.borrow() {
            player.watch(visible && Rc::ptr_eq(player, &shown));
        }
    }

    pub fn walk(&self, forward: i32, strafe: i32, jump: bool) {
        self.command(Command::Walk(Input { forward: forward as i8, strafe: strafe as i8, jump }));
    }

    pub fn show_status(&self, status: &Status) {
        let ui = &self.ui;
        let pixels = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&status.map, map::SIZE as u32, map::SIZE as u32);
        ui.set_map(Image::from_rgb8(pixels));
        let [x, y, z] = status.pos.map(|v| format!("{v:.1}").replace('.', ","));
        ui.set_place(format!("X {x}  Y {y}  Z {z}").into());
        ui.set_facing(format!("{} yönü", direction(status.yaw)).into());
        let (target, near) = match &status.target {
            Some((name, distance, near)) => {
                let distance = format!("{distance:.1}").replace('.', ",");
                (format!("Nişanda: {name}, {distance} blok{}", if *near { "" } else { " (uzak)" }), *near)
            }
            None => ("Nişanda kimse yok".into(), false),
        };
        ui.set_target(target.into());
        ui.set_target_near(near);
        let notice = if let Some(menu) = &status.menu {
            format!("Sunucu bir menü açtı: {menu}. Yürürsen ya da bir şey yaparsan kapanır.")
        } else if status.blind {
            "Bu sunucunun haritası okunamadı. Karakter olduğu yerde duruyor, yürüyemez.".into()
        } else if status.riding {
            "Karakter bir şeyin üstünde oturuyor.".into()
        } else if status.flying {
            "Karakter uçuyor, bu yüzden yürüyemez.".into()
        } else {
            String::new()
        };
        ui.set_notice(notice.into());
    }

    // ------------------------------------------------------------ inventory

    pub fn show_inventory(&self, view: InventoryView) {
        self.inventory.replace(Some(view));
        self.draw_inventory();
        self.find_icons();
    }

    pub fn clear_panel(&self) {
        self.inventory.take();
        self.ui.set_map(Image::default());
        self.ui.set_notice("".into());
        for clear in [AppWindow::set_place, AppWindow::set_facing, AppWindow::set_target] {
            clear(&self.ui, "".into());
        }
        self.draw_inventory();
    }

    /// Draws pictures for items not seen before, away from the UI thread.
    fn find_icons(&self) {
        let missing: Vec<String> = {
            let (view, icons) = (self.inventory.borrow(), self.icons.borrow());
            let kinds = view.iter().flat_map(|v| &v.items).map(|i| &i.kind).filter(|k| !icons.contains_key(*k));
            kinds.collect::<HashSet<_>>().into_iter().cloned().collect()
        };
        if missing.is_empty() {
            return;
        }
        // Asked for only once, whether it works or not.
        self.icons.borrow_mut().extend(missing.iter().map(|k| (k.clone(), None)));
        std::thread::spawn(move || {
            let Some(drawn) = icons::draw_all(&missing) else { return };
            on_ui(move |app| {
                let size = icons::SIZE as u32;
                for (kind, icon) in missing.into_iter().zip(drawn) {
                    let image = icon.map(|pixels| {
                        let pixels = pixels.as_flattened();
                        Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, size, size))
                    });
                    app.icons.borrow_mut().insert(kind, image);
                }
                app.draw_inventory();
            });
        });
    }

    fn draw_inventory(&self) {
        let view = self.inventory.borrow();
        let icons = self.icons.borrow();
        let selected = view.as_ref().map(|v| HOTBAR + v.selected);
        let cell = |slot: usize| {
            let item = view.as_ref().and_then(|v| v.items.iter().find(|i| i.slot == slot));
            let icon = item.and_then(|i| icons.get(&i.kind)?.clone());
            SlotCell {
                slot: slot as i32,
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
                label: item.map(|i| i.name.plain()).unwrap_or_default().into(),
                count: item.map_or(0, |i| i.count),
                tint: item.map_or(Color::default(), |i| tint(&i.kind)),
                filled: item.is_some(),
                held: selected == Some(slot),
            }
        };
        let ui = &self.ui;
        ui.set_armor(model([5, 6, 7, 8, 45].map(cell)));
        ui.set_main_slots(model((9..36).map(cell)));
        ui.set_hotbar(model((36..45).map(cell)));
        let used = view.as_ref().map_or(0, |v| v.items.iter().filter(|i| (9..45).contains(&i.slot)).count());
        ui.set_inventory_note(match view.as_ref() {
            Some(v) if v.unreadable => "Bir eşya okunamadı, sonrakiler görünmüyor".into(),
            Some(_) => format!("{used} / 36 yuva dolu").into(),
            None => "".into(),
        });
        let chosen = ui.get_chosen_slot() as usize;
        self.show_item(view.as_ref().and_then(|v| v.items.iter().find(|i| i.slot == chosen)));
    }

    pub fn choose_slot(&self, slot: i32) {
        self.ui.set_chosen_slot(slot);
        self.draw_inventory();
    }

    fn show_item(&self, item: Option<&ItemView>) {
        let info = item.map(describe).unwrap_or_default();
        self.ui.set_has_item(item.is_some());
        self.ui.set_item_name(info.name);
        self.ui.set_item_info(info.line.into());
        self.ui.set_item_lore(model(info.lore));
    }

    // ---------------------------------------------------------------- tasks

    pub fn show_tasks(&self) {
        let tasks = self.config.borrow().setup().tasks();
        let row = |t: &Task| TaskRow { title: title(&t.action).into(), hint: rhythm(t).into(), on: t.on };
        self.ui.set_tasks(model(tasks.iter().map(row)));
        self.ui.set_tasks_on(tasks.iter().filter(|t| t.on).count() as i32);
        self.ui.set_held_actions(ACTIONS.iter().filter(|(_, a)| a.is_held()).count() as i32);
        self.ui.set_task_actions(model(ACTIONS.iter().map(|(name, _)| (*name).into())));
    }

    pub fn change_tasks(&self, change: impl FnOnce(&mut Vec<Task>)) {
        let mut tasks = self.config.borrow().setup().tasks();
        change(&mut tasks);
        self.config.borrow_mut().setup_mut().set_tasks(&tasks);
        self.command(Command::Tasks(tasks));
        self.save();
        self.show_tasks();
    }

    pub fn add_task(&self, kind: i32, every: &str, text: &str) -> bool {
        let task = new_task(kind as usize, every, text);
        self.ui.set_task_error(task.as_ref().err().copied().unwrap_or_default().into());
        let Ok(task) = task else { return false };
        self.change_tasks(|tasks| tasks.push(task));
        true
    }
}

fn new_task(kind: usize, every: &str, text: &str) -> Result<Task, &'static str> {
    let action = ACTIONS.get(kind).ok_or("Bir komut seç.")?.1.clone();
    if action.is_held() {
        return Ok(Task { action, every: 0, on: true });
    }
    let every = every.trim().parse().ok().filter(|s| (1..=MAX_SECONDS).contains(s));
    let every = every.ok_or("Süreyi saniye olarak yaz: 1 ile 86400 arasında bir sayı.")?;
    let action = match action {
        Action::Say(_) if text.trim().is_empty() => return Err("Gönderilecek mesajı yaz."),
        Action::Say(_) => Action::Say(text.trim().to_owned()),
        other => other,
    };
    Ok(Task { action, every, on: true })
}

fn title(action: &Action) -> String {
    match action {
        Action::Say(text) => text.clone(),
        other => ACTIONS.iter().find(|(_, a)| a == other).map_or("", |(name, _)| name).to_owned(),
    }
}

fn rhythm(task: &Task) -> String {
    match task.every {
        _ if task.action == Action::HoldLeft => "Baktığın blokları sürekli kırar".into(),
        _ if task.action == Action::HoldRight => "Elindekini sürekli kullanır".into(),
        s if s % 3600 == 0 => format!("{} saatte bir", s / 3600),
        s if s % 60 == 0 => format!("{} dakikada bir", s / 60),
        s => format!("{s} saniyede bir"),
    }
}

fn direction(yaw: f32) -> &'static str {
    const NAMES: [&str; 8] = ["güney", "güneybatı", "batı", "kuzeybatı", "kuzey", "kuzeydoğu", "doğu", "güneydoğu"];
    NAMES[((yaw / 45.0).round() as i32).rem_euclid(8) as usize]
}

/// The parts of an item shown under the inventory.
#[derive(Default)]
struct ItemInfo {
    name: StyledText,
    line: String,
    lore: Vec<StyledText>,
}

fn describe(item: &ItemView) -> ItemInfo {
    let mut line = format!("{} adet", item.count);
    if item.name.plain() != item.kind {
        line = format!("{}, {line}", item.kind);
    }
    if let Some((left, all)) = item.wear {
        line += &format!(", dayanıklılık {left} / {all}");
    }
    ItemInfo {
        name: styled(&item.name.to_markdown()),
        line,
        lore: item.lore.iter().map(|l| styled(&l.to_markdown())).collect(),
    }
}

/// A color that hints at the material, to find things at a glance.
fn tint(kind: &str) -> Color {
    const MATERIALS: [(&str, u32); 20] = [
        ("Diamond", 0x4ee0d8), ("Netherite", 0x8a7480), ("Emerald", 0x3ddc84), ("Gold", 0xf5c542), ("Iron", 0xdfe3ea),
        ("Copper", 0xd9804f), ("Redstone", 0xe0403a), ("Lapis", 0x3a6be0), ("Coal", 0x4a4f5a), ("Potion", 0xc678dd),
        ("Book", 0xa9744f), ("Shulker", 0xa377c4), ("Ender", 0x2f9e8f), ("Leather", 0xa5683a), ("Stone", 0x8a8f98),
        ("Cobble", 0x8a8f98), ("Deepslate", 0x5c5f69), ("Dirt", 0x8b5e3c), ("Planks", 0xb48a56), ("Log", 0x8c6a42),
    ];
    let color = MATERIALS.iter().find(|(name, _)| kind.contains(name)).map_or(0x4d9fff, |(_, color)| *color);
    Color::from_argb_encoded(0xff00_0000 | color)
}

/// Connects the pages' callbacks. Everything else of the window is wired in `main`.
pub fn wire(app: &Rc<App>) {
    macro_rules! on {
        ($($on:ident($($arg:ident),*) => $body:expr;)*) => {
            $({
                let app = app.clone();
                app.clone().ui.$on(move |$($arg),*| ($body)(&app));
            })*
        };
    }
    on! {
        on_show_page(page) => |a: &App| a.show_page(page);
        on_walk(forward, strafe, jump) => |a: &App| a.walk(forward, strafe, jump);
        on_turn(side, down) => |a: &App| a.command(Command::Turn(side, down));
        on_hit() => |a: &App| a.command(Command::Act(Action::Hit));
        on_use_item() => |a: &App| a.command(Command::Act(Action::Use));
        on_choose_slot(slot) => |a: &App| a.choose_slot(slot);
        on_throw_item(slot, all) => |a: &App| a.command(Command::Throw(slot as usize, all));
        on_hold_slot(slot) => |a: &App| a.command(Command::Select(slot as usize));
        on_add_task(kind, every, text) => |a: &App| a.add_task(kind, &every, &text);
        on_toggle_task(i, on) => |a: &App| a.change_tasks(|t| if let Some(t) = t.get_mut(i as usize) { t.on = on });
        on_remove_task(i) => |a: &App| a.change_tasks(|t| if (i as usize) < t.len() { drop(t.remove(i as usize)) });
    }
}
