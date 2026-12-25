//! Settings file in `%APPDATA%\YukasuAFK`. Sign-in tokens, join commands (which often contain a
//! `/login` password) and repeated tasks are encrypted with Windows DPAPI for the current user.

use crate::auth::Tokens;
use crate::proto::game::Task;
use crate::win;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedAccount {
    pub name: String,
    /// Present for Microsoft accounts, as 32 hex digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
}

impl SavedAccount {
    pub fn offline(name: &str) -> Self {
        Self { name: name.to_owned(), uuid: None, secret: None }
    }

    pub fn microsoft(name: &str, uuid: u128, tokens: &Tokens) -> Self {
        let json = serde_json::to_vec(tokens).unwrap_or_default();
        Self { name: name.to_owned(), uuid: Some(format!("{uuid:032x}")), secret: protect(&json) }
    }

    pub fn tokens(&self) -> Option<Tokens> {
        serde_json::from_slice(&unprotect(self.secret.as_deref()?)?).ok()
    }

    pub fn same_as(&self, other: &Self) -> bool {
        self.uuid == other.uuid && (self.uuid.is_some() || self.name == other.name)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub accounts: Vec<SavedAccount>,
    pub selected: usize,
    pub server: String,
    /// `None` picks the version from the server.
    pub protocol: Option<i32>,
    pub recent: Vec<String>,
    pub reconnect: bool,
    pub anti_afk: bool,
    /// Stone buttons and pixel borders instead of the blue look.
    pub blocky: bool,
    join_commands: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tasks: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            accounts: Vec::new(),
            selected: 0,
            server: String::new(),
            protocol: None,
            recent: Vec::new(),
            reconnect: true,
            anti_afk: false,
            blocky: false,
            join_commands: None,
            tasks: None,
        }
    }
}

const MAX_RECENT: usize = 5;

impl Config {
    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("YukasuAFK").join("config.json"))
    }

    pub fn load() -> Self {
        let text = Self::path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut config: Self = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        config.selected = config.selected.min(config.accounts.len().saturating_sub(1));
        config
    }

    /// Writes to a temporary file first, so a crash cannot leave a half-written config behind.
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path().ok_or(std::io::ErrorKind::NotFound)?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(temp, path)
    }

    pub fn join_commands(&self) -> String {
        let bytes = self.join_commands.as_deref().and_then(unprotect).unwrap_or_default();
        String::from_utf8(bytes).unwrap_or_default()
    }

    pub fn set_join_commands(&mut self, text: &str) {
        self.join_commands = if text.trim().is_empty() { None } else { protect(text.as_bytes()) };
    }

    pub fn tasks(&self) -> Vec<Task> {
        let bytes = self.tasks.as_deref().and_then(unprotect);
        bytes.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn set_tasks(&mut self, tasks: &[Task]) {
        self.tasks = if tasks.is_empty() { None } else { protect(&serde_json::to_vec(tasks).unwrap_or_default()) };
    }

    /// Adds the account, or replaces the stored one, and selects it. A Microsoft account also
    /// takes the place of an offline entry with the same name.
    pub fn upsert(&mut self, account: SavedAccount) {
        if account.uuid.is_some() {
            self.accounts.retain(|a| a.uuid.is_some() || !a.name.eq_ignore_ascii_case(&account.name));
        }
        self.selected = match self.accounts.iter().position(|a| a.same_as(&account)) {
            Some(i) => {
                self.accounts[i] = account;
                i
            }
            None => {
                self.accounts.push(account);
                self.accounts.len() - 1
            }
        };
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.accounts.len() {
            self.accounts.remove(index);
            if self.selected > index || self.selected == self.accounts.len() {
                self.selected = self.selected.saturating_sub(1);
            }
        }
    }

    pub fn remember_server(&mut self, server: &str) {
        self.server = server.to_owned();
        self.recent.retain(|s| !s.eq_ignore_ascii_case(server));
        self.recent.insert(0, server.to_owned());
        self.recent.truncate(MAX_RECENT);
    }
}

fn protect(data: &[u8]) -> Option<String> {
    Some(win::dpapi(data, true)?.iter().map(|b| format!("{b:02x}")).collect())
}

fn unprotect(hex: &str) -> Option<Vec<u8>> {
    let bytes: Option<Vec<u8>> =
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
    win::dpapi(&bytes?, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::game::Action;

    #[test]
    fn secrets_round_trip_and_are_not_plain() {
        let tokens = Tokens { refresh: "yenile".into(), access: "eris".into(), expires: 5 };
        let account = SavedAccount::microsoft("Ali", 7, &tokens);
        let json = serde_json::to_string(&account).unwrap();
        assert!(!json.contains("yenile"));
        let back: SavedAccount = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tokens(), Some(tokens));

        let mut config = Config::default();
        config.set_join_commands("/login gizli");
        assert!(!serde_json::to_string(&config).unwrap().contains("gizli"));
        assert_eq!(config.join_commands(), "/login gizli");

        let tasks = [Task { action: Action::Say("/satgizli".into()), every: 30, on: true }];
        config.set_tasks(&tasks);
        let json = serde_json::to_string(&config).unwrap();
        assert!(!json.contains("satgizli"));
        assert_eq!(serde_json::from_str::<Config>(&json).unwrap().tasks(), tasks);
    }

    #[test]
    fn account_selection_survives_edits() {
        let mut c = Config::default();
        for name in ["Aaa", "Bbb", "Ccc"] {
            c.upsert(SavedAccount::offline(name));
        }
        assert_eq!((c.accounts.len(), c.selected), (3, 2));
        c.remove(0);
        assert_eq!(c.accounts[c.selected].name, "Ccc");
        c.remove(1);
        assert_eq!(c.accounts[c.selected].name, "Bbb");
        c.remove(0);
        assert_eq!((c.accounts.len(), c.selected), (0, 0));
    }

    #[test]
    fn microsoft_login_replaces_the_offline_twin() {
        let tokens = Tokens { refresh: "r".into(), access: "a".into(), expires: 5 };
        let mut c = Config::default();
        for name in ["Shadow", "Baska"] {
            c.upsert(SavedAccount::offline(name));
        }
        c.upsert(SavedAccount::microsoft("shadow", 7, &tokens));
        assert_eq!(c.accounts.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Baska", "shadow"]);
        assert_eq!(c.selected, 1);
        // Another offline name never touches Microsoft accounts.
        c.upsert(SavedAccount::offline("Shadow"));
        assert_eq!(c.accounts.len(), 3);
    }

    #[test]
    fn recent_servers_are_unique() {
        let mut c = Config::default();
        for s in ["a", "b", "A", "c", "d", "e", "f"] {
            c.remember_server(s);
        }
        assert_eq!(c.recent, ["f", "e", "d", "c", "A"]);
    }
}
