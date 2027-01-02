# ADR-0015 — Canlı ekran ayrı ve yetkisiz bir süreçte çalışır

- Tarih: 2027-01-02
- Durum: Kabul edildi (ADR-0005'in yerine geçer; ADR-0001'in "arayüz yalnız Win32" kararını değiştirir)
- Karar sahibi: Taylan (tasarım taslağını onayladı); hazırlayan: Claude

## Bağlam

Kullanıcı, sıradan bir kullanıcının anlayacağı, gerçekçi bir dünya ve tamamen gerçek veriler gösteren bir ekran istedi. Win32 çizimi bunun için yeterli değil. Perde ise trafiği yakaladığı için yönetici yetkisiyle çalışır ve Microsoft, WebView2'nin yönetici yetkili süreçlerde çalıştırılmamasını önerir.

## Karar

- Ekran, aynı `perde-client.exe` dosyasının `--ekran` ile açılan ikinci sürecidir. Gezgin'in yetkisiyle başlar, yönetici değildir. Pencere kapanınca süreç biter.
- İki süreç, adı her açılışta rastgele seçilen adlandırılmış bir kanaldan konuşur. Kanal tek bağlantı kabul eder, ağdan erişilemez, bağlanan sürecin kimliği denetlenir. Ekrandan gelen iletiler beş komutla sınırlıdır.
- Ekran yalnız gösterilecek sayıları alır. Token ve sunucu adresi gönderilmez; bu bilgiler eski Win32 penceresinde düzenlenir.
- "Bağlantı koparsa interneti durdur" ve "Windows açılınca başlat" ayarlarının kapatılmasını yönetici yetkili programın kendi kutusu sorar. Korumayı açıp kapatmak sorulmaz; tepsi menüsünde de sorulmuyordu.
- Sayfa programın içindeki dosyalardan gelir. Tarayıcı bölümü ağa çıkamaz; içerik kuralı (CSP) yalnız bu dosyalara izin verir.
- WebView2 yoksa ya da ekran üst üste üç kez kapanırsa eski pencere açılır. Ekranın kapanması korumayı etkilemez.
- Yeni bağımlılıklar: `webview2-com 0.39.1`, `windows 0.62.2` (onun istediği sürüm) ve depoya kopyalanan `three.js 0.170.0`. Paket yöneticisi ve derleme adımı eklenmez.
- Ekranın metinleri `crates/perde-client/screen/texts.js` içindedir; programın öteki metinleri `text.rs` içinde kalır.

## Gösterilen veriler

| Öğe | Kaynak |
|---|---|
| Durum, süre, hız, toplamlar | Programın kendi sayaçları |
| 24 saat ve 7 gün | `state/history.json`: yarım saatlik toplamlar, en çok 8 gün. Site adı ve adres yazılmaz |
| Engellenen izleyici | Sunucunun işaretlediği DNS yanıtları |
| Gündüz ve gece | Bilgisayarın saatinden hesaplanan güneş konumu |
| Bulutlar | EUMETSAT uydu görüntüsünden düzenlenmiş açık veri; üç saatte bir, yalnız koruma açıkken alınır, 12 saatten eskiyse gösterilmez |
| Sunucunun ve evin yeri | `config.json` içindeki `places`. Evin yeri yaklaşıktır ve bilgisayardan çıkmaz |

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Ayrı süreçte WebView2 (seçilen) | Windows ile gelir; gerçekçi çizim; tarayıcıdaki bir açık yönetici yetkisi vermez | Pencere açıkken birkaç tarayıcı süreci bellek kullanır |
| Yönetici sürecinde WebView2 | Daha az kod | Microsoft önermez; tarayıcıdaki bir açık yönetici yetkisi verir |
| Direct3D ile kendi çizimimiz | En az bellek | Yazı, erişilebilirlik ve yerleşim baştan yazılır |

## Sonuçlar

- Olumlu: Ekran çökse de koruma sürer. Pencere kapalıyken ek bellek kullanılmaz.
- Olumsuz ya da maliyet: Kurulum dosyası yaklaşık 3 MB büyür. Kullanıcının yetkisiyle çalışan başka bir program ekrana müdahale edebilir; yapabileceği en ileri şey tepsiden de yapılabilen "korumayı kapat"tır.
- Geri alma yolu: Eski pencere yerinde duruyor; `show_perde` onu açacak şekilde değiştirilir.
- Etkilenen kartlar ve belgeler: 2.20; `docs/DESIGN.md`, `docs/EKRAN-PLANI.md`, PRODUCT bölüm 4–6, AGENTS bölüm 2, 3 ve 7.
