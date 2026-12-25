//! Arayüzsüz deneme: `cargo run --example headless -- <adres> <isim> [protokol]`.
//! Konsola yazılan her satır sunucuya gönderilir, `!stop` bağlantıyı bitirir.

use std::sync::mpsc;
use yukasu_afk::dns::parse_address;
use yukasu_afk::proto::session::{Account, Command, Event, Options, run};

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
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            let command = if line == "!stop" { Command::Stop } else { Command::Chat(line) };
            if tx.send(command).is_err() {
                return;
            }
        }
        // Keep the session alive after stdin closes.
        std::thread::park();
    });
    run(Account::Offline { name: args[1].clone() }, opts, rx, |event| match event {
        Event::Chat(t) => println!("CHAT {}", t.plain()),
        Event::Overlay(t) => println!("OVERLAY {}", t.plain()),
        other => println!("{other:?}"),
    });
}
