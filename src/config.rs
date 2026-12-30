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
    /// Missing in files from before every account had its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setup: Option<Setup>,
}

impl SavedAccount {
    pub fn offline(name: &str) -> Self {
        Self { name: name.to_owned(), uuid: None, secret: None, setup: None }
    }

    pub fn microsoft(name: &str, uuid: u128, tokens: &Tokens) -> Self {
        let json = serde_json::to_vec(tokens).unwrap_or_default();
        Self { name: name.to_owned(), uuid: Some(format!("{uuid:032x}")), secret: protect(&json), setup: None }
    }

    pub fn tokens(&self) -> Option<Tokens> {
        serde_json::from_slice(&unprotect(self.secret.as_deref()?)?).ok()
    }

    /// Tells accounts apart: the uuid of a Microsoft account, the name of an offline one.
    pub fn key(&self) -> &str {
        self.uuid.as_deref().unwrap_or(&self.name)
    }

    pub fn same_as(&self, other: &Self) -> bool {
        self.uuid.is_some() == other.uuid.is_some() && self.key() == other.key()
    }

    /// Takes over a fresh sign-in, but keeps the account's settings.
    pub fn renew(&mut self, fresh: Self) {
        *self = Self { setup: self.setup.take(), ..fresh };
    }
}

/// Where an account plays and what it does there.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Setup {
    pub server: String,
    /// `None` picks the version from the server.
    pub protocol: Option<i32>,
    pub reconnect: bool,
    pub anti_afk: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    join_commands: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tasks: Option<String>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            server: String::new(),
            protocol: None,
            reconnect: true,
            anti_afk: false,
            join_commands: None,
            tasks: None,
        }
    }
}

impl Setup {
    /// For another account: commands may hold a password.
    fn without_commands(&self) -> Self {
        Self { join_commands: None, tasks: None, ..self.clone() }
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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub accounts: Vec<SavedAccount>,
    pub selected: usize,
    pub recent: Vec<String>,
    /// Used until there is an account. Older files have only this one, for all accounts.
    #[serde(flatten)]
    base: Setup,
}

const MAX_RECENT: usize = 5;

/// Where the program keeps its files.
pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("YukasuAFK"))
}

impl Config {
    fn path() -> Option<PathBuf> {
        Some(folder()?.join("config.json"))
    }

    pub fn load() -> Self {
        let text = Self::path().and_then(|p| std::fs::read_to_string(p).ok());
        text.and_then(|t| Self::parse(&t)).unwrap_or_default()
    }

    fn parse(text: &str) -> Option<Self> {
        let mut config: Self = serde_json::from_str(text).ok()?;
        config.selected = config.selected.min(config.accounts.len().saturating_sub(1));
        for account in &mut config.accounts {
            account.setup.get_or_insert_with(|| config.base.clone());
        }
        Some(config)
    }

    /// Writes to a temporary file first, so a crash cannot leave a half-written config behind.
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path().ok_or(std::io::ErrorKind::NotFound)?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(temp, path)
    }

    /// The settings of one account.
    pub fn setup_of(&self, index: usize) -> &Setup {
        self.accounts.get(index).and_then(|a| a.setup.as_ref()).unwrap_or(&self.base)
    }

    pub fn setup(&self) -> &Setup {
        self.setup_of(self.selected)
    }

    pub fn setup_mut(&mut self) -> &mut Setup {
        match self.accounts.get_mut(self.selected) {
            Some(account) => account.setup.get_or_insert_with(|| self.base.clone()),
            None => &mut self.base,
        }
    }

    /// Adds the account, or replaces the stored one, and selects it. A Microsoft account also
    /// takes the place of an offline entry with the same name. A new one starts with the server
    /// of the selected account, but not with its commands.
    pub fn upsert(&mut self, mut account: SavedAccount) {
        let twin = |a: &&SavedAccount| {
            account.uuid.is_some() && a.uuid.is_none() && a.name.eq_ignore_ascii_case(&account.name)
        };
        let old = self.accounts.iter().find(|a| a.same_as(&account)).or_else(|| self.accounts.iter().find(twin));
        account.setup = match old {
            Some(old) => old.setup.clone(),
            None if self.accounts.is_empty() => Some(std::mem::take(&mut self.base)),
            None => Some(self.setup().without_commands()),
        };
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
            let gone = self.accounts.remove(index);
            if self.accounts.is_empty() {
                self.base = gone.setup.unwrap_or_default().without_commands();
            }
            if self.selected > index || self.selected == self.accounts.len() {
                self.selected = self.selected.saturating_sub(1);
            }
        }
    }

    pub fn remember_server(&mut self, server: &str) {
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
        config.setup_mut().set_join_commands("/login gizli");
        assert!(!serde_json::to_string(&config).unwrap().contains("gizli"));
        assert_eq!(config.setup().join_commands(), "/login gizli");

        let tasks = [Task { action: Action::Say("/satgizli".into()), every: 30, on: true }];
        config.setup_mut().set_tasks(&tasks);
        let json = serde_json::to_string(&config).unwrap();
        assert!(!json.contains("satgizli"));
        assert_eq!(Config::parse(&json).unwrap().setup().tasks(), tasks);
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
    fn every_account_has_its_own_settings() {
        let mut c = Config::default();
        c.upsert(SavedAccount::offline("Bir"));
        c.setup_mut().server = "a.com".into();
        c.setup_mut().set_join_commands("/login bir");
        c.upsert(SavedAccount::offline("Iki"));
        assert_eq!((c.setup().server.as_str(), c.setup().join_commands().as_str()), ("a.com", ""));
        c.setup_mut().server = "b.com".into();
        let mut c = Config::parse(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!([0, 1].map(|i| c.setup_of(i).server.clone()), ["a.com", "b.com"]);

        // Signing in again, or for the first time, does not lose them.
        let tokens = Tokens { refresh: "r".into(), access: "a".into(), expires: 5 };
        c.upsert(SavedAccount::microsoft("Bir", 7, &tokens));
        assert_eq!((c.selected, c.setup().join_commands().as_str()), (1, "/login bir"));
        c.accounts[1].renew(SavedAccount::microsoft("YeniAd", 7, &tokens));
        assert_eq!((c.accounts[1].name.as_str(), c.setup().server.as_str()), ("YeniAd", "a.com"));
    }

    #[test]
    fn settings_of_older_versions_go_to_every_account() {
        let old = r#"{"accounts":[{"name":"Bir"},{"name":"Iki"}],"selected":1,"server":"a.com","protocol":774,
            "recent":["a.com"],"reconnect":false,"anti_afk":true,"blocky":true,"join_commands":null}"#;
        let c = Config::parse(old).unwrap();
        assert_eq!((c.selected, c.recent.len()), (1, 1));
        for i in 0..2 {
            let s = c.setup_of(i);
            assert_eq!((s.server.as_str(), s.protocol, s.reconnect, s.anti_afk), ("a.com", Some(774), false, true));
        }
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
