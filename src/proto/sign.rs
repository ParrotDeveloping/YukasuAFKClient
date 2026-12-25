//! Login encryption helpers and signed chat (1.19.3+ message format).

use crate::auth::now;
use rsa::pkcs1v15::{Pkcs1v15Encrypt, SigningKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use rsa::{PrivateKey, PublicKey};
use serde_json::Value;
use sha1::{Digest, Sha1};
use sha2::Sha256;

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("işletim sistemi rastgele sayı üretemedi");
    bytes
}

pub fn rsa_encrypt(public_key_der: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    let key = PublicKey::from_public_key_der(public_key_der).map_err(|_| "Sunucunun anahtarı okunamadı")?;
    key.encrypt(&mut rsa::rand_core::UnwrapErr(getrandom::SysRng), Pkcs1v15Encrypt, data)
        .map_err(|_| "Şifreleme başarısız".into())
}

/// Minecraft's server hash: SHA-1 printed as a signed hexadecimal number.
pub fn server_hash(server_id: &str, secret: &[u8], public_key: &[u8]) -> String {
    let digest = Sha1::new().chain_update(server_id).chain_update(secret).chain_update(public_key).finalize();
    signed_hex(digest.into())
}

fn signed_hex(mut digest: [u8; 20]) -> String {
    let negative = digest[0] & 0x80 != 0;
    if negative {
        let mut carry = true;
        for byte in digest.iter_mut().rev() {
            let (value, overflow) = (!*byte).overflowing_add(carry as u8);
            *byte = value;
            carry = overflow;
        }
    }
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}{}", if negative { "-" } else { "" }, hex.trim_start_matches('0'))
}

/// The signing key Mojang issued for this account, plus the state of the current chat session.
pub struct ChatKey {
    key: SigningKey<Sha256>,
    pub public_der: Vec<u8>,
    pub mojang_signature: Vec<u8>,
    pub expires_ms: i64,
    pub session: u128,
    index: i32,
}

impl ChatKey {
    pub fn from_certificates(v: &Value) -> Result<Self, String> {
        let field = |v: &Value| v.as_str().map(str::to_owned).ok_or("Sohbet anahtarı eksik geldi");
        let private = pem_bytes(&field(&v["keyPair"]["privateKey"])?)?;
        let key = PrivateKey::from_pkcs8_der(&private).map_err(|_| "Sohbet anahtarı okunamadı")?;
        Ok(Self {
            key: SigningKey::new(key),
            public_der: pem_bytes(&field(&v["keyPair"]["publicKey"])?)?,
            mojang_signature: base64(&field(&v["publicKeySignatureV2"])?)?,
            expires_ms: parse_iso_ms(&field(&v["expiresAt"])?).ok_or("Anahtar tarihi okunamadı")?,
            session: 0,
            index: 0,
        })
    }

    pub fn expired(&self) -> bool {
        self.expires_ms <= (now() as i64 + 60) * 1000
    }

    /// Each connection needs a fresh session whose message index starts at zero.
    pub fn start_session(&mut self) {
        self.session = u128::from_be_bytes(random()) & !(0xf << 76) & !(0b11 << 62) | 4 << 76 | 0b10 << 62;
        self.index = 0;
    }

    pub fn sign(&mut self, sender: u128, message: &str, timestamp_ms: i64, salt: i64) -> Vec<u8> {
        let payload = signed_payload(sender, self.session, self.index, message, timestamp_ms, salt);
        self.index += 1;
        self.key.sign(&payload).to_vec()
    }
}

/// We always report an empty "last seen messages" list, hence the trailing zero count.
fn signed_payload(sender: u128, session: u128, index: i32, message: &str, timestamp_ms: i64, salt: i64) -> Vec<u8> {
    let mut p = Vec::with_capacity(72 + message.len());
    p.extend(1i32.to_be_bytes());
    p.extend(sender.to_be_bytes());
    p.extend(session.to_be_bytes());
    p.extend(index.to_be_bytes());
    p.extend(salt.to_be_bytes());
    p.extend((timestamp_ms / 1000).to_be_bytes());
    p.extend((message.len() as i32).to_be_bytes());
    p.extend(message.as_bytes());
    p.extend(0i32.to_be_bytes());
    p
}

/// Mojang labels these PEM blocks "RSA PRIVATE KEY" although they hold PKCS#8 / SPKI data,
/// so the label is ignored and only the body is decoded.
fn pem_bytes(pem: &str) -> Result<Vec<u8>, String> {
    base64(&pem.lines().filter(|l| !l.starts_with("-----")).collect::<String>())
}

fn base64(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("Bozuk base64 verisi".into()),
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

/// `2026-12-24T10:20:30.123456Z` -> Unix milliseconds.
fn parse_iso_ms(text: &str) -> Option<i64> {
    let num = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    let millis: i64 = text
        .get(19..)
        .and_then(|t| t.strip_prefix('.'))
        .map(|t| t.chars().take_while(char::is_ascii_digit).chain("000".chars()).take(3).collect::<String>())
        .and_then(|t| t.parse().ok())
        .unwrap_or(0);
    Some(((days * 24 + num(11..13)?) * 60 + num(14..16)?) * 60_000 + num(17..19)? * 1000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_examples_from_the_protocol_docs() {
        let hash = |s: &str| server_hash(s, b"", b"");
        assert_eq!(hash("Notch"), "4ed1f46bbe04bc756bcb17c0c7ce3e4632f06a48");
        assert_eq!(hash("jeb_"), "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1");
        assert_eq!(hash("simon"), "88e16a1019277b15d58faf0541e11910eb756f6");
    }

    #[test]
    fn iso_dates() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso_ms("2024-02-29T12:34:56.7891Z"), Some(1709210096789));
    }

    #[test]
    fn base64_decodes() {
        assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
        assert!(base64("a$").is_err());
    }

    /// Expected bytes were produced by the 26.2 game's own PlayerChatMessage.updateSignature.
    #[test]
    fn payload_matches_the_game() {
        let payload = signed_payload(
            0x112233445566778899aabbccddeeff00,
            0x0102030405060708090a0b0c0d0e0f10,
            3,
            "selam ğüş",
            1766600000123,
            0x1234567890abcdef,
        );
        let hex: String = payload.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "00000001112233445566778899aabbccddeeff000102030405060708090a0b0c0d0e0f1000000003\
             1234567890abcdef00000000694c2d400000000c73656c616d20c49fc3bcc59f00000000"
        );
    }

    #[test]
    fn certificates_are_parsed_and_sign() {
        use rsa::pkcs1v15::{Signature, VerifyingKey};
        use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};
        use rsa::signature::Verifier;

        let private = PrivateKey::new(&mut rsa::rand_core::UnwrapErr(getrandom::SysRng), 1024).unwrap();
        let public = private.to_public_key();
        let pem = |label: &str, der: &[u8]| {
            format!("-----BEGIN RSA {label} KEY-----\n{}\n-----END RSA {label} KEY-----\n", encode(der))
        };
        let mut key = ChatKey::from_certificates(&serde_json::json!({
            "keyPair": {
                "privateKey": pem("PRIVATE", private.to_pkcs8_der().unwrap().as_bytes()),
                "publicKey": pem("PUBLIC", public.to_public_key_der().unwrap().as_bytes()),
            },
            "publicKeySignatureV2": "AAEC",
            "expiresAt": "2099-01-01T00:00:00.123456Z",
        }))
        .unwrap();
        assert!(!key.expired());
        assert_eq!(key.mojang_signature, [0, 1, 2]);

        key.start_session();
        let first = key.sign(7, "merhaba", 5000, 9);
        let second = key.sign(7, "merhaba", 5000, 9);
        assert_ne!(first, second, "message index must advance");
        let verifier = VerifyingKey::<Sha256>::new(public);
        let payload = signed_payload(7, key.session, 0, "merhaba", 5000, 9);
        verifier.verify(&payload, &Signature::try_from(first.as_slice()).unwrap()).unwrap();
    }

    fn encode(data: &[u8]) -> String {
        const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        data.chunks(3)
            .map(|c| {
                let n = c.iter().fold(0u32, |n, b| n << 8 | *b as u32) << (8 * (3 - c.len()));
                (0..4)
                    .map(|i| if i <= c.len() { ABC[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' })
                    .collect::<String>()
            })
            .collect()
    }
}
