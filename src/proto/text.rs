//! Chat components: flattens them into styled spans and renders those as Slint markdown.

use serde_json::Value;

const MAX_DEPTH: u32 = 64;
const MAX_CHARS: usize = 8192;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub color: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text(pub Vec<Span>);

impl Text {
    /// Text that may contain legacy `§` codes.
    pub fn legacy(text: &str) -> Self {
        let mut out = Self::default();
        out.push_legacy(text, Style::default());
        out
    }

    pub fn colored(text: &str, color: u32) -> Self {
        Self(vec![Span { text: text.into(), style: Style { color: Some(color), ..Default::default() } }])
    }

    pub fn from_component(v: &Value) -> Self {
        let mut out = Self::default();
        out.component(v, Style::default(), 0);
        out
    }

    /// A component serialized as JSON. Falls back to the raw string when it is not valid JSON.
    pub fn from_json(json: &str) -> Self {
        match serde_json::from_str::<Value>(json) {
            Ok(v) => Self::from_component(&v),
            Err(_) => Self::legacy(json),
        }
    }

    pub fn plain(&self) -> String {
        self.0.iter().map(|s| s.text.as_str()).collect()
    }

    pub fn is_blank(&self) -> bool {
        self.0.iter().all(|s| s.text.chars().all(char::is_whitespace))
    }

    pub fn append(&mut self, other: Text) -> &mut Self {
        self.0.extend(other.0);
        self
    }

    fn push(&mut self, text: &str, style: Style) {
        let used: usize = self.0.iter().map(|s| s.text.len()).sum();
        if text.is_empty() || used >= MAX_CHARS {
            return;
        }
        let text: String = text.chars().take(MAX_CHARS).filter(|c| visible(*c)).collect();
        match self.0.last_mut() {
            Some(last) if last.style == style => last.text.push_str(&text),
            _ => self.0.push(Span { text, style }),
        }
    }

    fn push_legacy(&mut self, text: &str, base: Style) {
        let mut style = base;
        let mut parts = text.split('§');
        self.push(parts.next().unwrap_or(""), style);
        // Digits collected after `§x` (hex colors are written as §x§r§r§g§g§b§b).
        let mut hex: Option<String> = None;
        for part in parts {
            let Some(code) = part.chars().next() else { continue };
            let rest = &part[code.len_utf8()..];
            let lower = code.to_ascii_lowercase();
            if let Some(digits) = &mut hex
                && lower.is_ascii_hexdigit()
            {
                digits.push(lower);
                if digits.len() == 6 {
                    style = Style { color: u32::from_str_radix(digits, 16).ok(), ..Default::default() };
                    hex = None;
                }
                self.push(rest, style);
                continue;
            }
            hex = None;
            match lower {
                'x' => hex = Some(String::new()),
                'r' => style = base,
                'l' => style.bold = true,
                'm' => style.strike = true,
                'n' => style.underline = true,
                'o' => style.italic = true,
                'k' => {}
                c => {
                    if let Some(i) = c.to_digit(16) {
                        style = Style { color: Some(PALETTE[i as usize].1), ..Default::default() };
                    }
                }
            }
            self.push(rest, style);
        }
    }

    fn component(&mut self, v: &Value, parent: Style, depth: u32) {
        if depth > MAX_DEPTH {
            return;
        }
        match v {
            Value::String(s) => self.push_legacy(s, parent),
            Value::Number(n) => self.push(&n.to_string(), parent),
            Value::Bool(b) => self.push(&b.to_string(), parent),
            Value::Array(items) => {
                if let Some((first, rest)) = items.split_first() {
                    self.component(first, parent, depth + 1);
                    let style = own_style(first, parent);
                    for item in rest {
                        self.component(item, style, depth + 1);
                    }
                }
            }
            Value::Object(map) => {
                let style = own_style(v, parent);
                let str_of = |key: &str| map.get(key).and_then(Value::as_str);
                if let Some(text) = map.get("text").or_else(|| map.get("")) {
                    self.component(text, style, depth + 1);
                } else if let Some(key) = str_of("translate") {
                    let empty = Vec::new();
                    let args = map.get("with").and_then(Value::as_array).unwrap_or(&empty);
                    self.translate(key, str_of("fallback"), args, style, depth);
                } else if let Some(key) = str_of("keybind").or(str_of("selector")) {
                    self.push(key, style);
                } else if let Some(name) = map.get("score").and_then(|s| s.get("name")) {
                    self.component(name, style, depth + 1);
                }
                if let Some(extra) = map.get("extra").and_then(Value::as_array) {
                    for item in extra {
                        self.component(item, style, depth + 1);
                    }
                }
            }
            Value::Null => {}
        }
    }

    pub fn translate(&mut self, key: &str, fallback: Option<&str>, args: &[Value], style: Style, depth: u32) {
        let known = TRANSLATIONS.iter().find(|(k, _)| *k == key).map(|(_, t)| *t);
        let Some(pattern) = known.or(fallback) else {
            self.push(&readable_key(key), style);
            for (i, arg) in args.iter().enumerate() {
                self.push(if i == 0 { ": " } else { ", " }, style);
                self.component(arg, style, depth + 1);
            }
            return;
        };
        let mut next = 0;
        let mut rest = pattern;
        while let Some(at) = rest.find('%') {
            self.push_legacy(&rest[..at], style);
            rest = &rest[at + 1..];
            if let Some(tail) = rest.strip_prefix('%') {
                self.push("%", style);
                rest = tail;
                continue;
            }
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let index = if digits > 0 && rest[digits..].starts_with("$s") {
                let n = rest[..digits].parse::<usize>().unwrap_or(1);
                rest = &rest[digits + 2..];
                n.wrapping_sub(1)
            } else if let Some(tail) = rest.strip_prefix(['s', 'd']) {
                rest = tail;
                next += 1;
                next - 1
            } else {
                self.push("%", style);
                continue;
            };
            if let Some(arg) = args.get(index) {
                self.component(arg, style, depth + 1);
            }
        }
        self.push_legacy(rest, style);
    }

    /// Markdown for Slint's `StyledText`. Every character that markdown could interpret is escaped.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let mut line_empty = true;
        for span in &self.0 {
            for (i, part) in span.text.split('\n').enumerate() {
                if i > 0 {
                    if line_empty {
                        out.push('\u{a0}');
                    }
                    out.push('\n');
                    line_empty = true;
                }
                if part.is_empty() {
                    continue;
                }
                line_empty = false;
                push_span(&mut out, part, &span.style);
            }
        }
        if line_empty {
            out.push('\u{a0}');
        }
        out
    }
}

fn push_span(out: &mut String, text: &str, style: &Style) {
    // The surrounding tag also guarantees that `**` and friends always sit next to
    // punctuation, which markdown needs to recognise them as emphasis.
    out.push_str(&format!("<font color='#{:06x}'>", legible(style.color.unwrap_or(0xe6e9ef))));
    if style.underline {
        out.push_str("<u>");
    }
    let inner = text.trim();
    let start = text.len() - text.trim_start().len();
    escape(out, &text[..start]);
    if !inner.is_empty() {
        let marks = [(style.strike, "~~"), (style.bold, "**"), (style.italic, "*")];
        marks.iter().filter(|m| m.0).for_each(|m| out.push_str(m.1));
        push_links(out, inner);
        marks.iter().rev().filter(|m| m.0).for_each(|m| out.push_str(m.1));
        escape(out, &text[start + inner.len()..]);
    }
    if style.underline {
        out.push_str("</u>");
    }
    out.push_str("</font>");
}

fn push_links(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(at) = ["https://", "http://"].iter().filter_map(|p| rest.find(p)).min() {
        escape(out, &rest[..at]);
        let tail = &rest[at..];
        let len = tail.find(|c: char| !c.is_ascii_graphic() || "<>\"'`\\(){}[]".contains(c)).unwrap_or(tail.len());
        let url = tail[..len].trim_end_matches(['.', ',', '!', '?', ':', ';', '*', '~']);
        out.push('[');
        escape(out, url);
        out.push_str("](<");
        out.push_str(url);
        out.push_str(">)");
        rest = &tail[url.len()..];
    }
    escape(out, rest);
}

fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(if c == '\t' { ' ' } else { c });
    }
}

/// Drops control characters and private-use glyphs (icons that only exist in a server's resource pack).
fn visible(c: char) -> bool {
    c == '\n' || c == '\t' || !(c.is_control() || matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..))
}

/// Lifts colors that would vanish on the dark background (black, dark blue...).
fn legible(rgb: u32) -> u32 {
    let ch = [(rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255];
    let luma = (ch[0] * 299 + ch[1] * 587 + ch[2] * 114) / 1000;
    const MIN: u32 = 105;
    if luma >= MIN {
        return rgb;
    }
    let lift = |c: u32| c + (255 - c) * (MIN - luma) / (255 - luma);
    lift(ch[0]) << 16 | lift(ch[1]) << 8 | lift(ch[2])
}

fn own_style(v: &Value, parent: Style) -> Style {
    let Some(map) = v.as_object() else { return parent };
    let flag = |key: &str, inherited: bool| match map.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() != Some(0),
        Some(Value::String(s)) => s == "true",
        _ => inherited,
    };
    Style {
        color: map.get("color").and_then(Value::as_str).and_then(parse_color).or(parent.color),
        bold: flag("bold", parent.bold),
        italic: flag("italic", parent.italic),
        underline: flag("underlined", parent.underline),
        strike: flag("strikethrough", parent.strike),
    }
}

fn parse_color(name: &str) -> Option<u32> {
    if let Some(hex) = name.strip_prefix('#') {
        return u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6);
    }
    PALETTE.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

/// `entity.minecraft.cave_spider` -> `cave spider`; other keys are shown as they are.
fn readable_key(key: &str) -> String {
    let kind = key.split('.').next().unwrap_or("");
    if ["entity", "item", "block", "enchantment", "effect", "biome"].contains(&kind) {
        return key.rsplit('.').next().unwrap_or(key).replace('_', " ");
    }
    key.to_owned()
}

/// Indexed by the legacy color code (`§0` to `§f`).
const PALETTE: [(&str, u32); 16] = [
    ("black", 0x000000),
    ("dark_blue", 0x0000aa),
    ("dark_green", 0x00aa00),
    ("dark_aqua", 0x00aaaa),
    ("dark_red", 0xaa0000),
    ("dark_purple", 0xaa00aa),
    ("gold", 0xffaa00),
    ("gray", 0xaaaaaa),
    ("dark_gray", 0x555555),
    ("blue", 0x5555ff),
    ("green", 0x55ff55),
    ("aqua", 0x55ffff),
    ("red", 0xff5555),
    ("light_purple", 0xff55ff),
    ("yellow", 0xffff55),
    ("white", 0xffffff),
];

/// The vanilla messages an AFK player is likely to meet, in Turkish.
const TRANSLATIONS: &[(&str, &str)] = &[
    ("chat.type.text", "<%s> %s"),
    ("chat.type.announcement", "[%s] %s"),
    ("chat.type.emote", "* %s %s"),
    ("chat.type.admin", "[%s: %s]"),
    ("chat.type.team.text", "%s <%s> %s"),
    ("chat.type.team.sent", "-> %s <%s> %s"),
    ("chat.type.advancement.task", "%s bir ilerleme kaydetti: %s"),
    ("chat.type.advancement.goal", "%s bir hedefe ulaştı: %s"),
    ("chat.type.advancement.challenge", "%s bir meydan okumayı tamamladı: %s"),
    ("chat.square_brackets", "[%s]"),
    ("commands.message.display.incoming", "%s sana fısıldadı: %s"),
    ("commands.message.display.outgoing", "%s kişisine fısıldadın: %s"),
    ("multiplayer.player.joined", "%s oyuna katıldı"),
    ("multiplayer.player.joined.renamed", "%s (eski adı %s) oyuna katıldı"),
    ("multiplayer.player.left", "%s oyundan ayrıldı"),
    ("command.unknown.command", "Bilinmeyen ya da eksik komut"),
    ("command.unknown.argument", "Komutta hatalı parametre"),
    ("command.context.here", "<--[BURASI]"),
    ("commands.help.failed", "Bilinmeyen komut ya da yetkin yok"),
    ("commands.generic.notFound", "Bilinmeyen komut"),
    ("commands.generic.permission", "Bu komutu kullanma yetkin yok"),
    ("commands.list.players", "Çevrimiçi oyuncular (%s/%s): %s"),
    ("commands.gamemode.success.self", "Oyun modun %s olarak ayarlandı"),
    ("gameMode.changed", "Oyun modun %s olarak değiştirildi"),
    ("gameMode.survival", "Hayatta Kalma"),
    ("gameMode.creative", "Yaratıcı"),
    ("gameMode.adventure", "Macera"),
    ("gameMode.spectator", "İzleyici"),
    ("sleep.players_sleeping", "%s/%s oyuncu uyuyor"),
    ("sleep.skipping_night", "Gece uyuyarak geçiliyor"),
    ("block.minecraft.set_spawn", "Doğma noktan ayarlandı"),
    ("block.minecraft.spawn.not_valid", "Doğma noktan yok ya da engellenmiş"),
    ("chat.disabled.missingProfileKey", "Sohbet kapalı: profil anahtarı yok"),
    ("chat.disabled.chain_broken", "Sohbet imza zinciri bozuldu, yeniden bağlan"),
    ("chat.disabled.expiredProfileKey", "Sohbet kapalı: profil anahtarının süresi dolmuş"),
    ("chat.disabled.invalid_signature", "Sohbet kapalı: imza geçersiz"),
    ("chat.filtered", "Mesaj sunucu tarafından filtrelendi"),
    ("death.attack.generic", "%1$s öldü"),
    ("death.attack.mob", "%1$s, %2$s tarafından öldürüldü"),
    ("death.attack.mob.item", "%1$s, %2$s tarafından %3$s ile öldürüldü"),
    ("death.attack.player", "%1$s, %2$s tarafından öldürüldü"),
    ("death.attack.player.item", "%1$s, %2$s tarafından %3$s ile öldürüldü"),
    ("death.attack.arrow", "%1$s, %2$s tarafından vuruldu"),
    ("death.attack.arrow.item", "%1$s, %2$s tarafından %3$s ile vuruldu"),
    ("death.attack.fall", "%1$s yere çakıldı"),
    ("death.fell.accident.generic", "%1$s yüksekten düştü"),
    ("death.fell.killer", "%1$s ölüme mahkûm edildi"),
    ("death.attack.outOfWorld", "%1$s boşluğa düştü"),
    ("death.attack.genericKill", "%1$s öldürüldü"),
    ("death.attack.lava", "%1$s lavda yandı"),
    ("death.attack.inFire", "%1$s alevlerin içinde kaldı"),
    ("death.attack.onFire", "%1$s yanarak öldü"),
    ("death.attack.drown", "%1$s boğuldu"),
    ("death.attack.starve", "%1$s açlıktan öldü"),
    ("death.attack.inWall", "%1$s duvarın içinde boğuldu"),
    ("death.attack.cactus", "%1$s kaktüse batarak öldü"),
    ("death.attack.explosion", "%1$s havaya uçtu"),
    ("death.attack.explosion.player", "%1$s, %2$s tarafından havaya uçuruldu"),
    ("death.attack.magic", "%1$s büyüyle öldü"),
    ("death.attack.indirectMagic", "%1$s, %2$s tarafından büyüyle öldürüldü"),
    ("multiplayer.disconnect.kicked", "Bir yetkili tarafından atıldın"),
    ("multiplayer.disconnect.banned", "Bu sunucudan yasaklandın"),
    ("multiplayer.disconnect.banned.reason", "Bu sunucudan yasaklandın. Sebep: %s"),
    ("multiplayer.disconnect.banned.expiration", " (yasağın bitişi: %s)"),
    ("multiplayer.disconnect.duplicate_login", "Hesabınla başka bir yerden giriş yapıldı"),
    ("multiplayer.disconnect.flying", "Bu sunucuda uçmak kapalı"),
    ("multiplayer.disconnect.idling", "Çok uzun süre hareketsiz kaldın"),
    ("multiplayer.disconnect.incompatible", "Sürüm uyumsuz, sunucunun istediği sürüm: %s"),
    ("multiplayer.disconnect.outdated_client", "Sürüm uyumsuz, sunucunun istediği sürüm: %s"),
    ("multiplayer.disconnect.outdated_server", "Sunucu eski bir sürümde: %s"),
    ("multiplayer.disconnect.name_taken", "Bu isim şu an kullanılıyor"),
    ("multiplayer.disconnect.not_whitelisted", "Sunucunun beyaz listesinde değilsin"),
    ("multiplayer.disconnect.server_full", "Sunucu dolu"),
    ("multiplayer.disconnect.server_shutdown", "Sunucu kapandı"),
    ("multiplayer.disconnect.unverified_username", "Hesap doğrulanamadı (sunucu orijinal hesap istiyor)"),
    ("multiplayer.disconnect.authservers_down", "Mojang giriş sunucularına ulaşılamıyor"),
    ("multiplayer.disconnect.missing_public_key", "Profil anahtarı eksik, sunucu imzalı sohbet istiyor"),
    ("multiplayer.disconnect.invalid_public_key_signature", "Profil anahtarının imzası geçersiz"),
    ("multiplayer.disconnect.unsigned_chat", "Sunucu imzasız sohbet mesajını reddetti"),
    ("multiplayer.disconnect.chat_validation_failed", "Sohbet doğrulaması başarısız"),
    ("multiplayer.disconnect.slow_login", "Giriş çok uzun sürdü"),
    ("multiplayer.disconnect.transfers_disabled", "Sunucu aktarım kabul etmiyor"),
    ("multiplayer.requiredTexturePrompt.disconnect", "Sunucu kaynak paketini zorunlu tutuyor"),
    ("disconnect.timeout", "Zaman aşımı"),
    ("disconnect.spam", "Çok hızlı mesaj gönderdin"),
    ("disconnect.loginFailedInfo.invalidSession", "Oturum geçersiz, hesaba yeniden giriş yap"),
    ("disconnect.genericReason", "%s"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plain(v: Value) -> String {
        Text::from_component(&v).plain()
    }

    #[test]
    fn inherits_and_overrides_style() {
        let t = Text::from_component(&json!({"text": "a", "color": "red", "bold": true, "extra": [{"text": "b", "bold": false}]}));
        assert_eq!(t.0.len(), 2);
        assert_eq!(t.0[1].style, Style { color: Some(0xff5555), ..Default::default() });
    }

    #[test]
    fn legacy_and_hex_codes() {
        let t = Text::legacy("§aYeşil §lKalın§r düz §x§f§f§0§0§a§aPembe");
        assert_eq!(t.plain(), "Yeşil Kalın düz Pembe");
        assert_eq!(t.0[0].style.color, Some(0x55ff55));
        assert!(t.0[1].style.bold);
        assert_eq!(t.0.last().unwrap().style.color, Some(0xff00aa));
    }

    #[test]
    fn translations() {
        assert_eq!(plain(json!({"translate": "chat.type.text", "with": ["Ali", {"text": "selam"}]})), "<Ali> selam");
        assert_eq!(plain(json!({"translate": "death.attack.mob", "with": ["Ali", {"translate": "entity.minecraft.cave_spider"}]})), "Ali, cave spider tarafından öldürüldü");
        assert_eq!(plain(json!({"translate": "x.y", "fallback": "%%%s", "with": ["5"]})), "%5");
        assert_eq!(plain(json!({"translate": "x.y", "with": ["5"]})), "x.y: 5");
    }

    #[test]
    fn markdown_is_accepted_by_slint() {
        for t in [
            Text::legacy("§l[Admin]§r *yıldız* <b>_x_</b> # 1. - `kod` & [a](b) ~~x~~ \\"),
            Text::legacy("    dört boşluk\n\n§c§l  kalın  §n§oalt çizgi §m-----"),
            Text::legacy("§bgel: https://example.com/a_b?c=1&d=2. ve (http://x.y)"),
            Text::legacy("- liste"),
            Text::legacy("1. madde"),
            Text::legacy("# başlık"),
            Text::legacy("> alıntı"),
            Text::legacy(""),
            Text::legacy(" "),
        ] {
            let md = t.to_markdown();
            assert!(slint::StyledText::from_markdown(&md).is_ok(), "{md}");
        }
    }

    #[test]
    fn hostile_nesting_is_bounded() {
        let mut v = json!("x");
        for _ in 0..100 {
            v = json!({"text": "", "extra": [v]});
        }
        Text::from_component(&v);
    }
}
