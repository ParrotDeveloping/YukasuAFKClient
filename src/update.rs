//! Updates from the project's GitHub releases. Looks for a newer version on its own, but only
//! replaces the program when the user asks for it. The download has to match the checksum GitHub
//! lists for the file.

use crate::auth;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PAGE: &str = "https://github.com/ParrotDeveloping/YukasuAFKClient/releases/latest";
const LATEST: &str = "https://api.github.com/repos/ParrotDeveloping/YukasuAFKClient/releases/latest";
const DOWNLOADS: &str = "https://github.com/ParrotDeveloping/YukasuAFKClient/releases/download/";
const FILE: &str = "yukasu-afk.exe";
const MAX_SIZE: u64 = 200 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    size: u64,
    sha256: String,
}

/// The newest release, if it is newer than `current`.
pub fn check(current: &str) -> Result<Option<Release>, String> {
    let agent = auth::agent(Duration::from_secs(20));
    let request = agent.get(LATEST).header("Accept", "application/vnd.github+json").header("User-Agent", "yukasu-afk");
    let mut response = request.call().map_err(|e| format!("GitHub'a ulaşılamadı: {e}"))?;
    if response.status().as_u16() != 200 {
        return Err(format!("GitHub yanıt vermedi (HTTP {})", response.status().as_u16()));
    }
    let text = response.body_mut().read_to_string().map_err(|e| format!("Yanıt okunamadı: {e}"))?;
    let release = serde_json::from_str(&text).map_err(|e| format!("Yanıt okunamadı: {e}"))?;
    parse(&release, current)
}

fn parse(release: &Value, current: &str) -> Result<Option<Release>, String> {
    let version = release["tag_name"].as_str().unwrap_or("").trim_start_matches('v');
    if numbers(version).ok_or("Sürüm numarası okunamadı")? <= numbers(current).ok_or("Sürüm numarası okunamadı")? {
        return Ok(None);
    }
    let asset = release["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == FILE));
    let asset = asset.ok_or("Yeni sürümün dosyası henüz yüklenmemiş")?;
    let text = |key: &str| asset[key].as_str().unwrap_or("");
    let (url, size) = (text("browser_download_url"), asset["size"].as_u64().unwrap_or(0));
    let sha256 = text("digest").strip_prefix("sha256:").unwrap_or("").to_lowercase();
    if !url.starts_with(DOWNLOADS) || sha256.len() != 64 || !(1..=MAX_SIZE).contains(&size) {
        return Err("Yeni sürümün dosyası doğrulanamıyor".into());
    }
    Ok(Some(Release { version: version.into(), url: url.into(), size, sha256 }))
}

/// "1.10.2" as something that can be compared.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|n| n.parse().ok());
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(found)
}

fn beside(exe: &Path, extension: &str) -> PathBuf {
    exe.with_extension(extension)
}

/// Downloads the release next to `exe` and puts it in its place. The running program keeps
/// working from its renamed file. `progress` gets the percentage.
pub fn install(release: &Release, exe: &Path, progress: impl FnMut(u32)) -> Result<(), String> {
    let new = beside(exe, "new");
    let result = download(release, &new, progress).and_then(|()| swap(exe, &new));
    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    result
}

fn download(release: &Release, to: &Path, mut progress: impl FnMut(u32)) -> Result<(), String> {
    let response = auth::agent(Duration::from_secs(1800)).get(&release.url).header("User-Agent", "yukasu-afk").call();
    let mut response = response.map_err(|e| format!("İndirilemedi: {e}"))?;
    if response.status().as_u16() != 200 {
        return Err(format!("İndirilemedi (HTTP {})", response.status().as_u16()));
    }
    let mut file = std::fs::File::create(to).map_err(|e| format!("Uygulamanın klasörüne yazılamıyor: {e}"))?;
    let mut body = response.body_mut().as_reader().take(release.size + 1);
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 << 10];
    let (mut done, mut shown) = (0, u32::MAX);
    loop {
        let n = body.read(&mut buffer).map_err(|e| format!("İndirme yarıda kaldı: {e}"))?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(|e| format!("Dosya yazılamadı: {e}"))?;
        done += n as u64;
        let percent = (done * 100 / release.size) as u32;
        if percent != shown {
            shown = percent;
            progress(percent.min(100));
        }
    }
    file.sync_all().map_err(|e| format!("Dosya yazılamadı: {e}"))?;
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if done != release.size || sum != release.sha256 {
        return Err("İnen dosya GitHub'dakiyle aynı değil, güncelleme yapılmadı".into());
    }
    Ok(())
}

/// Windows lets a running program be renamed, just not overwritten.
fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    let old = beside(exe, "old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("Eski sürüm değiştirilemedi: {e}"))?;
    std::fs::rename(new, exe).map_err(|e| {
        let _ = std::fs::rename(&old, exe);
        format!("Yeni sürüm yerine konamadı: {e}")
    })
}

/// Removes the version an update left behind. It may take a moment to end.
pub fn clean_up(exe: &Path) {
    let old = beside(exe, "old");
    for _ in 0..20 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, url: &str, digest: &str) -> Value {
        json!({ "tag_name": tag, "assets": [
            { "name": "kaynak.zip" },
            { "name": FILE, "size": 5, "browser_download_url": url, "digest": digest },
        ]})
    }

    #[test]
    fn only_newer_and_verifiable_releases_are_offered() {
        let url = format!("{DOWNLOADS}v0.10.0/{FILE}");
        let digest = format!("sha256:{}", "Ab".repeat(32));
        let good = release("v0.10.0", &url, &digest);
        let found = parse(&good, "0.9.3").unwrap().unwrap();
        assert_eq!((found.version.as_str(), found.sha256), ("0.10.0", "ab".repeat(32)));
        assert_eq!(parse(&good, "0.10.0"), Ok(None));
        assert_eq!(parse(&good, "1.0.0"), Ok(None));
        assert!(parse(&release("v0.10.0", "https://example.com/yukasu-afk.exe", &digest), "0.1.0").is_err());
        assert!(parse(&release("v0.10.0", &url, ""), "0.1.0").is_err());
        assert!(parse(&release("yeni", &url, &digest), "0.1.0").is_err());
        assert!(numbers(VERSION).is_some());
    }

    #[test]
    fn swapping_keeps_the_old_file_until_cleaned_up() {
        let folder = std::env::temp_dir().join(format!("yukasu-afk-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (exe, new) = (folder.join("a.exe"), folder.join("a.new"));
        std::fs::write(&exe, "eski").unwrap();
        // Without a new file everything stays as it was.
        assert!(swap(&exe, &new).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"eski");
        std::fs::write(&new, "yeni").unwrap();
        swap(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"yeni");
        assert_eq!(std::fs::read(folder.join("a.old")).unwrap(), b"eski");
        clean_up(&exe);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
