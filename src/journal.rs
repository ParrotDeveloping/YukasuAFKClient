//! The log: who came close, where they went, who died and when the connection ended. Every
//! account gets a text file per day in `%APPDATA%\YukasuAFK\loglar`. The program never deletes
//! one. Chat and commands stay out, because they may hold a `/login` password.

use crate::config;
use crate::proto::people::{Note, What};
use crate::proto::physics::Vec3;
use crate::proto::session::{Event, State};
use crate::win;
use std::cell::Cell;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Where the logs are. Created when missing.
pub fn folder() -> io::Result<PathBuf> {
    let folder = config::folder().ok_or(io::ErrorKind::NotFound)?.join("loglar");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Writes the log of one session.
pub struct Journal {
    account: String,
    server: String,
    failed: Cell<bool>,
}

impl Journal {
    pub fn new(account: &str, server: &str) -> Self {
        Self { account: account.to_owned(), server: server.to_owned(), failed: Cell::new(false) }
    }

    /// Writes down what belongs in the log. Returns what to tell the user when that fails, once.
    pub fn record(&self, event: &Event) -> Option<String> {
        let line = describe(event, &self.server)?;
        let (date, time) = win::local_date_time();
        let written = folder().and_then(|folder| self.append(&folder, &date, &format!("{time}  {line}")));
        let news = written.is_err() && !self.failed.get();
        self.failed.set(written.is_err());
        written.err().filter(|_| news).map(|e| format!("Log yazılamadı: {e}"))
    }

    /// The file is closed again after every line, so nothing is lost when the program is killed.
    fn append(&self, folder: &Path, date: &str, line: &str) -> io::Result<()> {
        let path = folder.join(format!("{} {date}.txt", self.account));
        let mut file = std::fs::OpenOptions::new().append(true).create(true).open(path)?;
        let mut text = String::new();
        if file.metadata()?.len() == 0 {
            text = format!("Yukasu AFK logu, hesap: {}, sunucu: {}, tarih: {date}\r\n\r\n", self.account, self.server);
        }
        text += line;
        text += "\r\n";
        file.write_all(text.as_bytes())
    }
}

/// One line without the time, or `None` when the event is not for the log.
fn describe(event: &Event, server: &str) -> Option<String> {
    let (kind, text) = match event {
        Event::State(State::Online) => ("GİRDİN", server.to_owned()),
        Event::State(State::Stopped) => ("ÇIKTIN", "Bağlantı kapandı".to_owned()),
        // The server writes the reason for a kick and may spread it over several lines.
        Event::Error(reason) => ("KOPTU", reason.split_whitespace().collect::<Vec<_>>().join(" ")),
        Event::Note(note) => sentence(note),
        _ => return None,
    };
    Some(format!("{kind:<7} {text}"))
}

fn sentence(note: &Note) -> (&'static str, String) {
    let (name, at, far) = (&note.name, place(note.at), note.distance);
    let seen = format!("{name}, {far:.0} blok uzakta ({at})");
    match &note.what {
        What::Here => ("BURADA", format!("{name} sen geldiğinde buradaydı, {far:.0} blok uzakta ({at})")),
        What::Came { .. } => ("GELDİ", seen),
        What::Moved => ("GEZDİ", seen),
        What::Died => ("ÖLDÜ", seen),
        What::Left { stay, nearest, by_us } => {
            let why = if *by_us { ", sen ayrıldın" } else { "" };
            ("GİTTİ", format!("{name}, {} kaldı, en yakın {nearest:.0} blok, son yeri {at}{why}", duration(*stay)))
        }
        What::OwnDeath(how) => {
            let how = how.split_whitespace().collect::<Vec<_>>().join(" ");
            ("ÖLDÜN", if how.is_empty() { at } else { format!("{at}: {how}") })
        }
    }
}

fn place(at: Vec3) -> String {
    let [x, y, z] = at.map(f64::floor);
    format!("x {x:.0} y {y:.0} z {z:.0}")
}

fn duration(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s} sn"),
        (0, _) => format!("{m} dk {s} sn"),
        _ => format!("{h} sa {m} dk"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(name: &str, what: What) -> Event {
        Event::Note(Note { name: name.to_owned(), at: [120.7, 64.0, -340.2], distance: 22.6, what })
    }

    #[test]
    fn lines_say_who_when_and_where() {
        let say = |e: &Event| describe(e, "oyna.test").unwrap();
        assert_eq!(say(&note("Ahmet", What::Came { loud: false })), "GELDİ   Ahmet, 23 blok uzakta (x 120 y 64 z -341)");
        assert_eq!(
            say(&note("Ahmet", What::Left { stay: 112, nearest: 3.2, by_us: true })),
            "GİTTİ   Ahmet, 1 dk 52 sn kaldı, en yakın 3 blok, son yeri x 120 y 64 z -341, sen ayrıldın"
        );
        assert_eq!(say(&note("", What::OwnDeath("Ben\nöldüm".into()))), "ÖLDÜN   x 120 y 64 z -341: Ben öldüm");
        assert_eq!(say(&note("", What::OwnDeath(String::new()))), "ÖLDÜN   x 120 y 64 z -341");
        assert_eq!(say(&Event::Error("Atıldın:\r\n\r\nGÜLE GÜLE".into())), "KOPTU   Atıldın: GÜLE GÜLE");
        assert_eq!(say(&Event::State(State::Online)), "GİRDİN  oyna.test");
        assert_eq!([5, 65, 7500].map(duration), ["5 sn", "1 dk 5 sn", "2 sa 5 dk"]);
    }

    #[test]
    fn chat_and_commands_stay_out() {
        let text = crate::proto::text::Text::legacy("/login gizli");
        assert!(describe(&Event::Chat(text), "s").is_none());
        assert!(describe(&Event::Info("Microsoft oturumu yenileniyor".into()), "s").is_none());
    }

    #[test]
    fn older_lines_are_kept() {
        let folder = std::env::temp_dir().join(format!("yukasu-afk-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // A device name of Windows is a valid player name.
        for (session, line) in [("bir.test", "ilk"), ("iki.test", "ikinci")] {
            Journal::new("CON", session).append(&folder, "2026-12-30", line).unwrap();
        }
        Journal::new("CON", "iki.test").append(&folder, "2026-12-31", "yeni gün").unwrap();
        let read = |day: &str| std::fs::read_to_string(folder.join(format!("CON {day}.txt"))).unwrap();
        let (first, second) = (read("2026-12-30"), read("2026-12-31"));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(first, "Yukasu AFK logu, hesap: CON, sunucu: bir.test, tarih: 2026-12-30\r\n\r\nilk\r\nikinci\r\n");
        assert!(second.contains("iki.test") && second.ends_with("yeni gün\r\n"));
    }
}
