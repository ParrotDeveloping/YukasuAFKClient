# Yukasu AFK

Minecraft'ı açmadan sunucuda AFK kalmanı sağlayan, küçük bir Windows uygulaması. AFK2W (AFK to win) sunucuları için yapıldı: sunucuya girer, seni oyunda tutar, sohbeti gösterir ve mesaj yazmana izin verir.

![Yukasu AFK sohbet ekranı](docs/ekran.png)

## Neden hafif?

Dünyayı çizmez ve ekran kartını kullanmaz. Çevredeki bloklardan yalnızca "üstüne basılır mı, içinden geçilir mi" bilgisini tutar. Pencere açıkken ve sunucuya bağlıyken Görev Yöneticisi'nde sunucuya göre 8-13 MB bellek kullanır. "Tepsiye küçült" dersen bu 2 MB'ın altına iner.

## Özellikler

- Microsoft (premium) hesabıyla ya da offline isimle giriş
- Aynı anda birden fazla hesap; her birinin sunucusu, sohbeti ve komutları ayrı
- 1.8'den 26.3'e kadar sürüm desteği; sürümü sunucudan kendisi seçer
- Renkli sohbet, tıklanabilir bağlantılar, aksiyon çubuğu ve başlık yazıları
- Kopunca ya da atılınca otomatik yeniden bağlanma
- Girişte sırayla gönderilen komutlar (`/login`, `/warp afk` gibi)
- Ölünce otomatik yeniden doğma
- Oyundaki gibi hareket: vurulunca savrulur, düşer, duvara çarpar, suda sürüklenir
- Kontrol paneli: kuş bakışı küçük harita, yürüme, etrafa bakma, vurma, envanteri görme ve eşya atma
- Otomatik komutlar: "30 saniyede bir vur" ya da "5 dakikada bir /sat yaz" gibi
- Sol ya da sağ tıka basılı tutma: blok kırar, yemek yer, olta atar, blok koyar
- Envanterde eşyaların oyundaki resimleri
- Log: yanına kim geldi, nerelere gitti, kim öldü, hepsi saatiyle
- Uygulamanın içinden güncelleme
- İsteğe bağlı hareketsiz kalma koruması
- Sistem tepsisinde çalışma

## Birden fazla hesap

Soldaki hesap listesi sekme gibi çalışır: hangi hesaba tıklarsan pencere onu gösterir, diğerleri arkada bağlı kalır. Sunucu, sürüm, giriş komutları, otomatik komutlar ve yeniden bağlanma ayarı her hesap için ayrıdır. **Hepsini bağla** hepsini kayıtlı sunucularına sokar.

Aynı sunucuya giren hesaplar 5 saniye arayla bağlanır, çünkü sunucular aynı adresten art arda gelen girişleri reddeder. Bazı sunucular bir kişinin birden fazla hesapla girmesini yasaklar, önce kurallarına bak.

## Kontrol paneli

![Kontrol sekmesi](docs/kontrol.png)

**Kontrol** sekmesinde harita, baktığın yön yukarıda olacak şekilde çevreni gösterir: açık gri duvar, koyu mavi zemin, kırmızı nokta canlı, sarı nokta oyuncu. Düğmelere basılı tutarak ya da W A S D, boşluk ve ok tuşlarıyla yürür, dönersin. Envanterde bir eşyaya tıklayınca bilgisini görür, yere atar ya da eline alırsın.

**Otomatik** sekmesinde bir iş ve kaç saniyede bir yapılacağını seçersin. "Vur", nişandaki 3 bloktan yakın canlıya vurur; önce Kontrol sekmesinden ona doğru dön.

- **Sol tıka basılı tut**, baktığın bloğu elindeki aletin oyundaki hızıyla kırar ve sıradakine geçer. Canlıya yalnızca bir kez vurur; sürekli vurmak için "Vur"u kullan.
- **Sağ tıka basılı tut**, elindekini saniyede 5 kez kullanır. Kapatınca tuşu bırakmış olursun, yani gerilmiş yay ok atar.
- Sunucu bir menü açarsa menü kapanana kadar ikisi de bekler.

Eşya resimleri bilgisayarında kurulu Minecraft'tan okunur (resmi başlatıcı, ParrotModL, Modrinth, Prism ya da CurseForge). Kurulu oyun yoksa eşyaların adı görünür.

## Log

Uygulama sunucudayken olanları her hesap için günlük bir metin dosyasına yazar. Sağ üstteki **Loglar** düğmesi klasörü açar (`%APPDATA%\YukasuAFK\loglar`). Uygulama eski logları hiç silmez, istemediğini elle silebilirsin.

```
14:02:31  GİRDİN  play.ornek.com
14:05:10  GELDİ   Mert, 23 blok uzakta (x 120 y 64 z -340)
14:05:16  GEZDİ   Mert, 11 blok uzakta (x 131 y 64 z -333)
14:05:40  ÖLDÜ    Mert, 4 blok uzakta (x 137 y 64 z -328)
14:05:41  GİTTİ   Mert, 31 sn kaldı, en yakın 4 blok, son yeri x 137 y 64 z -328
```

- Sen ölünce yerin, saati ve sunucunun yazdığı sebep de kaydedilir.
- Yalnızca sunucunun sana gösterdiği oyuncular yazılır. Uygulama en kısa görüş mesafesini istediği için bu çoğu yerde 30-50 blok demektir; görünmez (vanish) yetkililer görünmez kalır.
- Gezen bir oyuncu en az 8 blok ilerleyince ve en sık 5 saniyede bir yazılır. Kalabalıkta bu aralık uzar.
- Tenha yerde yanına biri gelince sohbette de bir satır görürsün.
- Sohbet ve komutlar loga yazılmaz, çünkü içlerinde `/login` parolan olabilir.

## Kullanım

1. [Releases](../../releases) sayfasından `yukasu-afk.exe` dosyasını indir ve çalıştır. Kurulum gerekmez.
2. **Hesap ekle**'ye bas, Microsoft ile gir ya da offline bir isim yaz.
3. Sunucu adresini yaz ve **Bağlan**'a bas. Başka hesapla da girmek için 2. adımdan devam et.

Yeni sürüm çıkınca uygulama haber verir. **Güncelle**'ye basınca dosyayı GitHub'dan indirir, GitHub'ın verdiği SHA-256 özetiyle karşılaştırır ve yeniden açılır. Sen basmadan hiçbir şey değişmez. Sol üstteki sürüm numarasına basarak elle de bakabilirsin. 0.1.0'da bu özellik yok, o sürümden bir kez elle geçmek gerekir.

Exe imzalı olmadığı için Windows SmartScreen ilk açılışta uyarı gösterebilir.

Hareketsiz kalma korumasını ve otomatik komutları yalnızca buna izin veren sunucularda kullan. AFK istemcilerini yasaklayan sunucular da var, önce kurallarına bak.

## Hesabın ve gizlilik

- Parolanı uygulamaya yazmazsın. Giriş, microsoft.com üzerinde bir kodla yapılır.
- Oturum anahtarları, giriş komutları ve otomatik komutlar `%APPDATA%\YukasuAFK\config.json` içinde, Windows'un kullanıcı hesabına bağlı şifrelemesiyle (DPAPI) saklanır.
- Loglar yalnızca bilgisayarında durur, hiçbir yere gönderilmez.
- Uygulama yalnızca Microsoft/Xbox/Mojang giriş servislerine, yazdığın sunucuya ve yeni sürüm için GitHub'a bağlanır.

## Bilinen sınırlar

- Karakter koşmaz, eğilmez, uçmaz; başka oyuncular onu iterek yerinden oynatamaz.
- Ekin ve şeker kamışı gibi içinden geçilen bloklar kırılamaz.
- 1.20.5 ve 1.20.6'da Verimlilik büyüsü hesaba katılmaz, blok daha yavaş kırılır.
- Sunucunun kaynak paketindeki özel eşya resimleri görünmez.
- Eşya adları İngilizcedir (sunucunun verdiği özel adlar olduğu gibi görünür).
- 1.12 ve öncesinde çit ve cam gibi birbirine bağlanan bloklarda çarpışma yaklaşıktır.
- Menü (sandık) tıklaması yok. Sunucu seçimini yalnızca menüyle yapan yerlerde komut gerekir.
- Girişte istemcini denetleyen bazı sunucular almayabilir. Uygulama tabela sorularına cevap verir ama kendini normal oyun gibi göstermez.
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

`tools/mock_server.js`, istemciyi 1.8 - 26.1 arasındaki 29 protokolde taklit bir sunucuya bağlar; sohbeti, haritayı, savrulmayı, yürümeyi, vurmayı, basılı tutmayı, eşya atmayı ve oyuncu takibini dener. `tools/GameCheck.java` ile `examples/game_check.rs` ise karakterin hareketini 26.2 ve 26.3'ün kendi motoruyla karşılaştırır. Paket tanımlarını [minecraft-data](https://github.com/PrismarineJS/minecraft-data)'dan okur.

## Lisans

Kod [MIT](LICENSE) lisanslıdır. Arayüz kütüphanesi Slint kendi lisansıyla gelir.

## Teşekkür

[![Made with Slint](https://img.shields.io/badge/Made%20with-Slint-2379F4)](https://slint.dev)

Bu proje resmi bir Minecraft ürünü değildir. Mojang ya da Microsoft tarafından onaylanmamıştır ve onlarla bağlantılı değildir.
