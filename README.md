# Yukasu AFK

Minecraft'ı açmadan sunucuda AFK kalmanı sağlayan, küçük bir Windows uygulaması. AFK2W (AFK to win) sunucuları için yapıldı: sunucuya girer, seni oyunda tutar, sohbeti gösterir ve mesaj yazmana izin verir.

![Yukasu AFK sohbet ekranı](docs/ekran.png)

## Neden hafif?

Dünyayı çizmez, parçaları (chunk) açmadan atar ve ekran kartını kullanmaz. Pencere açıkken ve sunucuya bağlıyken Görev Yöneticisi'nde yaklaşık 8 MB bellek kullanır. "Tepsiye küçült" dersen bu daha da düşer.

## Özellikler

- Microsoft (premium) hesabıyla ya da offline isimle giriş
- 1.8'den 26.3'e kadar sürüm desteği; sürümü sunucudan kendisi seçer
- Renkli sohbet, tıklanabilir bağlantılar, aksiyon çubuğu ve başlık yazıları
- Kopunca ya da atılınca otomatik yeniden bağlanma
- Girişte sırayla gönderilen komutlar (`/login`, `/warp afk` gibi)
- Ölünce otomatik yeniden doğma
- İsteğe bağlı hareketsiz kalma koruması
- Sistem tepsisinde çalışma

## Kullanım

1. [Releases](../../releases) sayfasından `yukasu-afk.exe` dosyasını indir ve çalıştır. Kurulum gerekmez.
2. **Hesap ekle**'ye bas, Microsoft ile gir ya da offline bir isim yaz.
3. Sunucu adresini yaz ve **Bağlan**'a bas.

Exe imzalı olmadığı için Windows SmartScreen ilk açılışta uyarı gösterebilir.

Hareketsiz kalma korumasını yalnızca buna izin veren sunucularda kullan. AFK istemcilerini yasaklayan sunucular da var, önce kurallarına bak.

## Hesabın ve gizlilik

- Parolanı uygulamaya yazmazsın. Giriş, microsoft.com üzerinde bir kodla yapılır.
- Oturum anahtarları ve giriş komutları `%APPDATA%\YukasuAFK\config.json` içinde, Windows'un kullanıcı hesabına bağlı şifrelemesiyle (DPAPI) saklanır.
- Uygulama yalnızca Microsoft/Xbox/Mojang giriş servislerine ve yazdığın sunucuya bağlanır.

## Bilinen sınırlar

- Karakter yürümez ve düşmez. Havada bir noktaya ışınlanırsan orada kalır, bazı sunucular bunu uçma sayıp atabilir.
- Menü (sandık) tıklaması yok. Sunucu seçimini yalnızca menüyle yapan yerlerde komut gerekir.
- 26.3 için paket numaraları oyunun kendisinden alındı ama henüz canlı bir 26.3 sunucusunda denenmedi.
- Yalnızca 1.19 - 1.19.2 kabul eden sunucular desteklenmez.
- Sunucunun kaynak paketi ve davranış kuralları ekranı otomatik kabul edilir; kaynak paketi indirilmez.

## Kaynaktan derleme

[Rust](https://rustup.rs) (GNU araç zinciri) ve exe simgesi için MinGW'nin `windres` aracı gerekir.

```powershell
cargo build --release
```

Testler:

```powershell
cargo test --lib
cargo build --example headless
node tools/mock_server.js
```

`tools/mock_server.js`, istemciyi 1.8 - 26.1 arasındaki 29 protokolde taklit bir sunucuya bağlar. Paket tanımlarını [minecraft-data](https://github.com/PrismarineJS/minecraft-data)'dan okur.

## Lisans

Kod [MIT](LICENSE) lisanslıdır. Arayüz kütüphanesi Slint kendi lisansıyla gelir.

## Teşekkür

[![Made with Slint](https://img.shields.io/badge/Made%20with-Slint-2379F4)](https://slint.dev)

Bu proje resmi bir Minecraft ürünü değildir. Mojang ya da Microsoft tarafından onaylanmamıştır ve onlarla bağlantılı değildir.
