//! Microsoft sign-in (device code flow) and the Minecraft services that need the resulting token.
//!
//! The user types their password only on microsoft.com; this program never sees it.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// Azure application (client) id used for the Microsoft sign-in. Public by design, not a secret.
const CLIENT_ID: &str = "c36a9fb6-4f2a-41ff-90bd-ae7cc92031eb";
const SCOPE: &str = "XboxLive.signin offline_access";

const DEVICE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const MC: &str = "https://api.minecraftservices.com";

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Tokens {
    pub refresh: String,
    pub access: String,
    /// Unix time at which `access` stops working.
    pub expires: u64,
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub uuid: u128,
    pub tokens: Tokens,
}

pub struct DeviceCode {
    pub user_code: String,
    pub url: String,
    device_code: String,
    interval: u64,
    expires: u64,
}

/// For HTTPS with the certificates Windows trusts. A request may take up to `limit`.
pub(crate) fn agent(limit: Duration) -> Agent {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let config = Agent::config_builder().tls_config(tls).http_status_as_error(false).timeout_global(Some(limit));
    config.build().into()
}

pub struct Http(Agent);

impl Http {
    pub fn new() -> Self {
        Self(agent(Duration::from_secs(20)))
    }

    fn finish(res: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, Value), String> {
        let mut res = res.map_err(|e| format!("İnternet bağlantısı kurulamadı: {e}"))?;
        let status = res.status().as_u16();
        let text = res.body_mut().read_to_string().map_err(|e| format!("Yanıt okunamadı: {e}"))?;
        Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
    }

    fn form(&self, url: &str, fields: &[(&str, &str)]) -> Result<(u16, Value), String> {
        Self::finish(self.0.post(url).send_form(fields.iter().copied()))
    }

    fn json(&self, url: &str, bearer: Option<&str>, body: &Value) -> Result<(u16, Value), String> {
        let mut req = self.0.post(url).header("Accept", "application/json");
        if let Some(token) = bearer {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        Self::finish(req.send_json(body))
    }

    fn get(&self, url: &str, bearer: &str) -> Result<(u16, Value), String> {
        Self::finish(self.0.get(url).header("Authorization", format!("Bearer {bearer}")).call())
    }

    pub fn request_device_code(&self) -> Result<DeviceCode, String> {
        let (status, v) = self.form(
            DEVICE_URL,
            &[("client_id", CLIENT_ID), ("scope", SCOPE)],
        )?;
        let field = |key: &str| v[key].as_str().map(str::to_owned);
        match (field("user_code"), field("verification_uri"), field("device_code")) {
            (Some(user_code), Some(url), Some(device_code)) => Ok(DeviceCode {
                user_code,
                url,
                device_code,
                interval: v["interval"].as_u64().unwrap_or(5).max(1),
                expires: now() + v["expires_in"].as_u64().unwrap_or(900),
            }),
            _ => Err(format!(
                "Microsoft giriş kodu vermedi (HTTP {status}) {}",
                v["error"].as_str().unwrap_or("")
            )),
        }
    }

    /// Polls until the user has approved the code in their browser.
    pub fn wait_for_login(&self, code: &DeviceCode, cancelled: impl Fn() -> bool) -> Result<Profile, String> {
        let mut interval = code.interval;
        loop {
            for _ in 0..interval * 4 {
                std::thread::sleep(Duration::from_millis(250));
                if cancelled() {
                    return Err("Giriş iptal edildi".into());
                }
            }
            if now() > code.expires {
                return Err("Giriş kodunun süresi doldu, tekrar dene".into());
            }
            let (_, v) = self.form(
                TOKEN_URL,
                &[
                    ("client_id", CLIENT_ID),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", &code.device_code),
                ],
            )?;
            match v["error"].as_str() {
                None => return self.minecraft_login(&v),
                Some("authorization_pending") => {}
                Some("slow_down") => interval += 5,
                Some("authorization_declined" | "access_denied") => return Err("Giriş reddedildi".into()),
                Some("expired_token") => return Err("Giriş kodunun süresi doldu, tekrar dene".into()),
                Some(other) => return Err(format!("Microsoft girişi başarısız: {other}")),
            }
        }
    }

    pub fn refresh(&self, refresh_token: &str) -> Result<Profile, String> {
        let (status, v) = self.form(
            TOKEN_URL,
            &[
                ("client_id", CLIENT_ID),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("scope", SCOPE),
            ],
        )?;
        if status >= 500 {
            return Err(format!("Microsoft giriş sunucusu yanıt vermiyor (HTTP {status})"));
        }
        if v["access_token"].is_null() {
            return Err("Microsoft oturumunun süresi dolmuş, hesabı yeniden ekle".into());
        }
        self.minecraft_login(&v)
    }

    /// Microsoft token -> Xbox Live -> XSTS -> Minecraft token -> profile.
    fn minecraft_login(&self, msa: &Value) -> Result<Profile, String> {
        let msa_token = msa["access_token"].as_str().ok_or("Microsoft yanıtında erişim anahtarı yok")?;
        let refresh = msa["refresh_token"].as_str().ok_or("Microsoft yanıtında yenileme anahtarı yok")?;

        let (status, xbl) = self.json(
            "https://user.auth.xboxlive.com/user/authenticate",
            None,
            &json!({
                "Properties": {"AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={msa_token}")},
                "RelyingParty": "http://auth.xboxlive.com",
                "TokenType": "JWT",
            }),
        )?;
        let xbl_token = xbl["Token"].as_str().ok_or(format!("Xbox Live girişi başarısız (HTTP {status})"))?;

        let (status, xsts) = self.json(
            "https://xsts.auth.xboxlive.com/xsts/authorize",
            None,
            &json!({
                "Properties": {"SandboxId": "RETAIL", "UserTokens": [xbl_token]},
                "RelyingParty": "rp://api.minecraftservices.com/",
                "TokenType": "JWT",
            }),
        )?;
        let (Some(xsts_token), Some(hash)) =
            (xsts["Token"].as_str(), xsts["DisplayClaims"]["xui"][0]["uhs"].as_str())
        else {
            return Err(match xsts["XErr"].as_u64() {
                Some(2148916233) => "Bu Microsoft hesabının Xbox profili yok. xbox.com'da bir kez giriş yap".into(),
                Some(2148916235) => "Xbox Live bu hesabın ülkesinde kullanılamıyor".into(),
                Some(2148916236 | 2148916237) => "Hesap için yetişkin doğrulaması gerekiyor".into(),
                Some(2148916238) => "Çocuk hesabı: bir yetişkinin aile grubuna eklenmesi gerekiyor".into(),
                _ => format!("Xbox yetkilendirmesi başarısız (HTTP {status})"),
            });
        };

        let (status, mc) = self.json(
            &format!("{MC}/authentication/login_with_xbox"),
            None,
            &json!({"identityToken": format!("XBL3.0 x={hash};{xsts_token}")}),
        )?;
        let access = mc["access_token"].as_str().ok_or(format!("Minecraft girişi başarısız (HTTP {status})"))?;

        let (status, profile) = self.get(&format!("{MC}/minecraft/profile"), access)?;
        let (Some(name), Some(id)) = (profile["name"].as_str(), profile["id"].as_str()) else {
            return Err(if status == 404 {
                "Bu hesapta Minecraft Java Edition yok".into()
            } else {
                format!("Minecraft profili alınamadı (HTTP {status})")
            });
        };
        Ok(Profile {
            name: name.to_owned(),
            uuid: u128::from_str_radix(id, 16).map_err(|_| "Profil kimliği okunamadı")?,
            tokens: Tokens {
                refresh: refresh.to_owned(),
                access: access.to_owned(),
                expires: now() + mc["expires_in"].as_u64().unwrap_or(86400),
            },
        })
    }

    /// Tells Mojang that this account is joining the server identified by `hash`.
    pub fn join_server(&self, access: &str, uuid: u128, hash: &str) -> Result<(), String> {
        let (status, v) = self.json(
            "https://sessionserver.mojang.com/session/minecraft/join",
            None,
            &json!({"accessToken": access, "selectedProfile": format!("{uuid:032x}"), "serverId": hash}),
        )?;
        match status {
            200..=299 => Ok(()),
            403 => Err("Mojang oturumu reddetti. Hesabı yeniden eklemeyi dene".into()),
            _ => Err(format!("Mojang oturum hatası (HTTP {status}) {}", v["error"].as_str().unwrap_or(""))),
        }
    }

    pub fn player_certificates(&self, access: &str) -> Result<Value, String> {
        match self.json(&format!("{MC}/player/certificates"), Some(access), &json!({}))? {
            (200..=299, v) => Ok(v),
            (status, _) => Err(format!("Sohbet anahtarı alınamadı (HTTP {status})")),
        }
    }
}

/// The UUID an offline-mode server gives to `name` (Java's `UUID.nameUUIDFromBytes`).
pub fn offline_uuid(name: &str) -> u128 {
    use md5::{Digest, Md5};
    let mut b: [u8; 16] = Md5::digest(format!("OfflinePlayer:{name}")).into();
    b[6] = b[6] & 0x0f | 0x30;
    b[8] = b[8] & 0x3f | 0x80;
    u128::from_be_bytes(b)
}

pub fn valid_offline_name(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_uuid_matches_java() {
        assert_eq!(offline_uuid("Notch"), 0xb50ad385829d3141a2167e7d7539ba7f);
    }

    #[test]
    fn names() {
        assert!(valid_offline_name("Yukasu_19"));
        assert!(!valid_offline_name("ab"));
        assert!(!valid_offline_name("boşluk var"));
    }
}
