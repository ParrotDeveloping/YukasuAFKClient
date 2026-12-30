//! Arayüzsüz deneme: `cargo run --example headless -- <adres> <isim> [protokol]`.
//! İsim uygulamada kayıtlı bir Microsoft hesabıysa o hesapla, değilse offline girer.
//! Konsola yazılan her satır sunucuya gönderilir. `!` ile başlayanlar istemciye komuttur:
//! `!stop`, `!walk <ileri> <sol> [zıpla]` (1, 0, -1), `!turn <sağa> <aşağı>` (derece),
//! `!throw <yuva> [all]`, `!select <0-8>`, `!hit`, `!use`, `!jump`, `!step`, `!drop`,
//! `!task <saniye> <hit|use|jump|step|drop|hold-left|hold-right|mesaj>`, `!watch` (konum ve envanteri yazdırır).
//! `LOG=1` ile log dosyasına da yazar.

use std::sync::mpsc;
use yukasu_afk::config::{Config, SavedAccount};
use yukasu_afk::dns::parse_address;
use yukasu_afk::journal::Journal;
use yukasu_afk::proto::game::{Action, Task};
use yukasu_afk::proto::physics::Input;
use yukasu_afk::proto::session::{Account, Command, Event, Options, run};

fn action(word: &str) -> Action {
    match word {
        "hit" => Action::Hit,
        "use" => Action::Use,
        "jump" => Action::Jump,
        "step" => Action::Step,
        "drop" => Action::Throw,
        "hold-left" => Action::HoldLeft,
        "hold-right" => Action::HoldRight,
        text => Action::Say(text.to_owned()),
    }
}

fn command(line: String) -> Option<Command> {
    let Some(order) = line.strip_prefix('!') else { return Some(Command::Chat(line)) };
    let (name, rest) = order.split_once(' ').unwrap_or((order, ""));
    let mut words = rest.split(' ');
    let mut number = || words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
    Some(match name {
        "stop" => Command::Stop,
        "watch" => Command::Watch(true),
        "walk" => Command::Walk(Input { forward: number() as i8, strafe: number() as i8, jump: number() != 0.0 }),
        "turn" => Command::Turn(number(), number()),
        "select" => Command::Select(number() as usize),
        "throw" => Command::Throw(number() as usize, rest.ends_with("all")),
        "task" => {
            let (every, what) = rest.split_once(' ')?;
            Command::Tasks(vec![Task { action: action(what), every: every.parse().ok()?, on: true }])
        }
        "hit" | "use" | "jump" | "step" | "drop" => Command::Act(action(name)),
        _ => return None,
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (host, port) = parse_address(&args[0]).unwrap();
    let opts = Options {
        host,
        port,
        protocol: args.get(2).map(|p| p.parse().unwrap()),
        reconnect: std::env::var_os("RECONNECT").is_some(),
        anti_afk: std::env::var_os("ANTI_AFK").is_some(),
        join_commands: std::env::var("JOIN").map(|j| j.split(';').map(str::to_owned).collect()).unwrap_or_default(),
        tasks: Vec::new(),
        watch: false,
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            match command(line) {
                Some(command) => {
                    if tx.send(command).is_err() {
                        return;
                    }
                }
                None => println!("anlaşılmayan komut"),
            }
        }
        // Keep the session alive after stdin closes.
        std::thread::park();
    });
    let name = args[1].clone();
    let saved = Config::load().accounts.into_iter().find(|a| a.uuid.is_some() && a.name.eq_ignore_ascii_case(&name));
    let account = match saved.and_then(|a| Some((a.name.clone(), a.uuid.clone()?, a.tokens()?))) {
        Some((name, uuid, tokens)) => {
            Account::Microsoft { name, uuid: u128::from_str_radix(&uuid, 16).unwrap(), tokens }
        }
        None => Account::Offline { name },
    };
    println!("{} hesap: {}", if matches!(account, Account::Offline { .. }) { "offline" } else { "microsoft" }, account.name());
    let journal = std::env::var_os("LOG").map(|_| Journal::new(account.name(), &args[0]));
    run(account, opts, rx, |event| {
        if let Some(problem) = journal.as_ref().and_then(|j| j.record(&event)) {
            println!("{problem}");
        }
        show(event);
    });
}

fn show(event: Event) {
    match event {
        // Never printed: these are credentials. The old ones are used up, so the app needs these.
        Event::Tokens { uuid, name, tokens } => {
            let (mut config, fresh) = (Config::load(), SavedAccount::microsoft(&name, uuid, &tokens));
            if let Some(saved) = config.accounts.iter_mut().find(|a| a.same_as(&fresh)) {
                saved.renew(fresh);
            }
            println!("oturum yenilendi, kaydedildi: {}", config.save().is_ok());
        }
        Event::Chat(t) => println!("CHAT {}", t.plain()),
        Event::Overlay(t) => println!("OVERLAY {}", t.plain()),
        Event::Status(s) => {
            let [x, y, z] = s.pos;
            println!("POS {x:.4} {y:.4} {z:.4} yer={} hedef={:?} menü={:?} kör={}", s.on_ground, s.target, s.menu, s.blind);
        }
        Event::Inventory(view) => {
            println!("ENVANTER el={} okunamayan={}", view.selected, view.unreadable);
            for i in view.items {
                let lore: Vec<String> = i.lore.iter().map(|l| l.plain()).collect();
                println!("  [{}] {}x {} ({}) {:?} {}", i.slot, i.count, i.name.plain(), i.kind, i.wear, lore.join(" | "));
            }
        }
        other => println!("{other:?}"),
    }
}
