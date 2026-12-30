# Yukasu AFK

Rust + Slint (yazılımsal çizim) ile Windows için hafif Minecraft AFK istemcisi. Arayüz ve hata metinleri Türkçe, kod ve yorumlar İngilizce.

## Komutlar

- `cargo build` / `cargo build --release` (release LTO yüzünden ~7 dk sürer; arayüz denemelerinde debug kullan)
- `cargo test --lib`
- `cargo build --example headless; node tools/mock_server.js [sürüm ...]` tüm protokolleri taklit sunucuda dener (`ANTI_AFK=1` ile hareketsizlik koruması ve gelip giden oyuncu da)
- `cargo run --example headless -- <adres> <isim> [protokol]` arayüzsüz bağlantı
- `cargo run --example preview -- <klasör>` arayüzün ekran görüntülerini alır (README görselleri buradan)
- `node tools/gen_data.js <önbellek>` paket numaralarını ve `assets/data.bin`'i yeniden üretir
- `node tools/gen_mining.js <önbellek>` blok sertliklerini (`assets/mining.bin`) yeniden üretir; yeni sürümler için `tools/GameMining.java` gerekir
- `cargo run --example icons -- <çıktı.png> [isim ...]` kurulu oyundan eşya resimlerini tek görselde gösterir
- `cargo run --example update -- <kopya.exe> <sürüm>` güncellemeyi bir kopya üzerinde gerçekten dener
- `cargo run --example game_check -- <kayıt klasörü> <protokol>` hareketi ve eşya okumayı oyunun kendisiyle karşılaştırır; kayıtları `tools/GameCheck.java` üretir

`cargo` PATH'te değilse `%USERPROFILE%\.cargo\bin` altındadır.

## Yapı

- `src/proto/session.rs` bağlantı durum makinesi: giriş, yapılandırma, sohbet, yeniden bağlanma, 50 ms'lik oyun adımı
- `src/proto/game.rs` dünyadaki oyuncu: haritayı, canlıları ve envanteri izler, istekleri (yürü, vur, at) pakete çevirir; soketten habersizdir
- `src/proto/physics.rs` oyunla birebir hareket, `world.rs` çevredeki bloklar (hareket sınıfına indirgenmiş), `map.rs` kuş bakışı harita
- `src/proto/game/hands.rs` tıklama, basılı tutma ve blok kırma
- `src/proto/people.rs` çevredeki oyuncular (adları, gezdikleri yer, ölümleri), `src/journal.rs` bunları hesap ve gün başına bir log dosyasına yazar
- `src/icons.rs` eşya resimleri (kurulu oyunun jar'ından çizer), `src/update.rs` GitHub'dan güncelleme
- `src/proto/items.rs` envanter, `entities.rs` canlılar, `data.rs` sürüm başına blok/eşya/canlı bilgisi (`assets/data.bin`)
- `src/proto/versions.rs` sürüm başına paket numaraları (üretilmiş tablo, elle düzenleme)
- `src/proto/conn.rs` çerçeveleme, zlib, AES/CFB8; istenmeyen paketleri açmadan atar
- `src/proto/text.rs` sohbet bileşenleri, Türkçe çeviriler, Slint markdown çıktısı
- `src/proto/sign.rs` giriş şifrelemesi ve imzalı sohbet
- `src/auth.rs` Microsoft cihaz kodu girişi, `src/config.rs` ayarlar (DPAPI), `src/win.rs` Windows çağrıları
- `src/players.rs` hesaplar ve oturumları: her hesabın kendi sohbeti, bağlantısı ve ayarı (`config::Setup`) var, pencere seçili olanı gösterir
- `src/main.rs` ve `src/panel.rs` arayüz bağlantıları, `ui/` Slint dosyaları

## Kurallar

- Bellek kullanımı önceliktir: ekran kartı çizimi, async çalışma zamanı veya ağır bağımlılık ekleme.
- Yeni Minecraft sürümü: paket numaralarını oyunun veri üretecinden al (`net.minecraft.data.Main --reports`), `VERSIONS` sonuna ekle. Numaralar yetmez: kullanılan paketlerin alanlarını da önceki sürümle karşılaştır (`javap`) ve yerel sunucuda dene. Eşya bileşenlerini `tools/components.js`'e yaz, `gen_data.js` ve `game_check` çalıştır. 26.3 ışınlanma onayını değiştirip adım sonu paketini zorunlu yaptı.
- Hareketi değiştirince `game_check` ile dene: sahnelerin en az %99'u oyunla aynı olmalı. Sunucular küçük sapmaları hile sayabilir.
- Oyunun doku ve yazı tipi dosyaları depoya ya da exe'ye konmaz. Eşya resimleri kullanıcının kurulu oyunundan okunur.
- Yayın: `Cargo.toml` sürümünü artır, exe'yi `RUSTFLAGS="--remap-path-prefix=$USERPROFILE=~"` ile derle (yoksa içinde bilgisayardaki klasör yolları kalır), etiketi `vX.Y.Z` yap, exe'yi `yukasu-afk.exe` adıyla yükle. Uygulama güncellemeyi bu ad ve etiketle bulur.
- Loglar kendiliğinden silinmez (kullanıcının isteği); bu yüzden kalabalıkta da az yazmalı.
- Oturum anahtarları, giriş komutları ve otomatik komutlar düz metin yazılmaz, günlüğe basılmaz.
