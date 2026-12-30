pub mod buf;
pub mod conn;
pub mod data;
pub mod entities;
pub mod game;
pub mod items;
pub mod map;
pub mod nbt;
pub mod people;
pub mod physics;
pub mod session;
pub mod sign;
pub mod status;
pub mod text;
pub mod versions;
pub mod world;

use versions::{VERSIONS, Version};

pub fn latest() -> &'static Version {
    VERSIONS.last().unwrap()
}

/// Releases that speak the same protocol as a table entry, or one close enough for our packets.
fn canonical(protocol: i32) -> i32 {
    match protocol {
        315 => 316,
        751 => 753,
        other => other,
    }
}

pub fn by_protocol(protocol: i32) -> Option<&'static Version> {
    VERSIONS.iter().find(|v| v.protocol == canonical(protocol))
}

/// Finds the newest version mentioned in a server's free-form version text,
/// e.g. `Paper 1.21.4` or `Requires MC 1.8 / 1.21`.
pub fn by_text(text: &str) -> Option<&'static Version> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|word| {
            let want = numbers(word)?;
            // The newest table entry that is not newer than the mentioned release, same major line.
            VERSIONS.iter().rev().find(|v| {
                let have = numbers(v.name).unwrap();
                have[..2] == want[..2] && (want[2] == 0 || have[2] <= want[2])
            })
        })
        .max_by_key(|v| v.protocol)
}

fn numbers(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let out = [parts.next()?, parts.next()?, parts.next().unwrap_or(0)];
    (out[0] == 1 || out[0] >= 26).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_sorted_and_found() {
        assert!(VERSIONS.windows(2).all(|w| w[0].protocol < w[1].protocol));
        assert_eq!(by_protocol(777).unwrap().name, "26.3");
        assert!(by_protocol(-1).is_none());
        assert!(by_protocol(759).is_none());
    }

    #[test]
    fn version_from_text() {
        let name = |t| by_text(t).map(|v| v.name);
        assert_eq!(name("Paper 1.21.4"), Some("1.21.4"));
        assert_eq!(name("Requires MC 1.8 / 1.20.1"), Some("1.20.1"));
        assert_eq!(name("1.8.x-1.12.x"), Some("1.12.2"));
        assert_eq!(name("Velocity 1.21"), Some("1.21.11"));
        assert_eq!(name("26.1.2"), Some("26.1"));
        assert_eq!(name("BAKIM MODU"), None);
    }
}
