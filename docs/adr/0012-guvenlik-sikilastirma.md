# ADR-0012 — Güvenlik sıkılaştırması: el sıkışma, korumalı klasör, sunucu sınırları

- Tarih: 2026-12-31
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı; açıkların kapatılmasını istedi); yöntem: Claude

## Bağlam

Kod, kurulum dosyası ve sunucu hizmeti baştan sona incelendi. Saldırgan olarak bu bilgisayarda yönetici yetkisi olmayan bir program, dış TLS'i sonlandıran aracı ve sunucuya anahtarsız bağlanan yabancı varsayıldı.

## Karar

- **El sıkışma (protokol 2):** sunucu sorusunun sonuna sürüm baytı ekler. İstemci yanıtına kendi 32 baytlık rastgele değerini koyar; kanıt ve oturum anahtarları iki değerden türetilir. İstemci bunu desteklemeyen sunucuyu reddeder. Sunucu 0.1.12 ve öncesi istemcileri eski biçimle kabul etmeyi sürdürür.
- **Durum ve güncelleme dosyaları** program klasörünün altında (`state`, `update`) tutulur; kurulu programda buraya yalnız yöneticiler yazar.
- **Kurulum** yalnız yönetici olarak ve yalnız `Program Files\Perde` klasörüne yapılır.
- **Oturum açma görevi** yalnız `Program Files` altındaki programı başlatır. Başka bir dosyayı gösteren görev silinir (kullanıcıya söylenir); kurulum, var olan görevi kurulu programa çevirir.
- **Ayarların korunan kopyası:** sunucu adresi, kesme koruması ve otomatik başlatma seçimi kurulu programın yanına da yazılır (`settings.json`) ve o kopya geçerlidir. Anahtar yalnız `%APPDATA%\Perde\config.json` içinde kalır. Yönetici yetkisiyle yazılan ayar dosyası bağlantı noktası üzerinden yazılmaz.
- Yönetici yetkisiyle çalışan yardımcı programlar Windows'un bildirdiği sistem klasöründen çalıştırılır; ortam değişkenlerine güvenilmez.
- **Sunucu** tek bir çerçeveden büyük iletiyi kabul etmez; hizmetin yetkileri ve bellek kullanımı sınırlıdır.
- **Yayın hattı** yayımdan önce hizmeti gerçek bir Linux'ta, kurulumu gerçek bir Windows'ta dener; sunucu, sürüm istemcilere görünmeden önce kurulur.
- **Açılış aralığı:** bilgisayar açılırken Perde bağlanana kadar engel yoktur (kullanıcı kararı, 2026-12-31): Perde açılamazsa internet yine çalışır.

## Seçenekler

| Konu | Seçilen | Elenen ve nedeni |
|---|---|---|
| Ayarlar | Korunan kopya, anahtar yerinde | Bütün dosyayı program klasörüne taşımak: anahtar öteki kullanıcılarca okunabilir ya da izinleri elle kurmak gerekir |
| Durum dosyaları | Program klasörü | ProgramData'da izinleri elle kurmak: bağlantı noktası ve sabit bağ tuzakları |
| El sıkışma | İstemci rastgele değeri | Yalnız sunucu değerini saklayıp karşılaştırmak: yeniden başlayınca unutulur |

## Sonuçlar

- El sıkışmanın sunucu yanı 0.1.13'te, istemci yanı 0.1.14'te yayımlanır: böylece her istemci, yayımlanmadan önce canlı sunucuya karşı denenir.
- Sunucu 0.1.12'ye geri alınırsa yeni istemci bağlanamaz; geri alma istemciyle birlikte yapılır.
- Taşınabilir olarak çalıştırılan kopyada otomatik başlatma açılamaz; pencere bunu söyler.
- Kabul edilen sınır: yönetici yetkisi olan bir program Perde'yi ve korumasını kapatabilir.
- Kabul edilen sınır: korunan kopya ilk kurulu açılışta `config.json` ne diyorsa onu alır; o andan önce değiştirilmiş bir dosya fark edilmez.
- Kabul edilen sınır: aynı kullanıcının programları anahtar dosyasını silerek ya da Perde'nin tek kopya adını tutarak Perde'nin bağlanmasını ya da açılmasını engelleyebilir; Perde açıkken sunucusunu ya da korumasını değiştiremez.
- Sınır: yönlendirilen sanal makine trafiği için ADR-0009'daki sınır sürer.
