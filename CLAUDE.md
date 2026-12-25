# Yukasu AFK

Rust + Slint (yazılımsal çizim) ile Windows için hafif Minecraft AFK istemcisi. Arayüz ve hata metinleri Türkçe, kod ve yorumlar İngilizce.

## Komutlar

- `cargo build` / `cargo build --release` (release LTO yüzünden ~7 dk sürer; arayüz denemelerinde debug kullan)
- `cargo test --lib`
- `cargo build --example headless; node tools/mock_server.js [sürüm ...]` tüm protokolleri taklit sunucuda dener (`ANTI_AFK=1` ile hareketsizlik koruması da)
- `cargo run --example headless -- <adres> <isim> [protokol]` arayüzsüz bağlantı
- `cargo run --example preview -- <klasör>` arayüzün ekran görüntülerini alır (README görseli buradan)

`cargo` PATH'te değilse `%USERPROFILE%\.cargo\bin` altındadır.

## Yapı

- `src/proto/session.rs` bağlantı durum makinesi: giriş, yapılandırma, oyun, yeniden bağlanma
- `src/proto/versions.rs` sürüm başına paket numaraları (üretilmiş tablo, elle düzenleme)
- `src/proto/conn.rs` çerçeveleme, zlib, AES/CFB8; istenmeyen paketleri açmadan atar
- `src/proto/text.rs` sohbet bileşenleri, Türkçe çeviriler, Slint markdown çıktısı
- `src/proto/sign.rs` giriş şifrelemesi ve imzalı sohbet
- `src/auth.rs` Microsoft cihaz kodu girişi, `src/config.rs` ayarlar (DPAPI), `src/win.rs` Windows çağrıları
- `src/main.rs` arayüz bağlantıları, `ui/` Slint dosyaları

## Kurallar

- Bellek kullanımı önceliktir: ekran kartı çizimi, async çalışma zamanı veya ağır bağımlılık ekleme.
- Yeni Minecraft sürümü: paket numaralarını oyunun veri üretecinden al (`net.minecraft.data.Main --reports`), `VERSIONS` sonuna ekle.
- Oturum anahtarları ve giriş komutları düz metin yazılmaz, günlüğe basılmaz.
