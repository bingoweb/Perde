# Canlı ekran planı

2 Ocak 2027. Amaç: gerçek verileri anında ve hatasız gösteren, korumayı ve bilgisayarı yormayan bir ekran. Karar ve nedenleri ADR-0015'te, görünüş `DESIGN.md` içindedir.

## Adımlar

| İş | Durum |
|---|---|
| Gerçek sayaçlar: hız, toplam, kopma, engellenen izleyici | 0.1.23 |
| Yarım saatlik geçmiş, en çok 8 gün | 0.1.23 |
| Yetkisiz ayrı süreç, denetlenen kanal, eski pencerenin yedek kalması | 0.1.23 |
| Dünya: yalnız bir şey değişince çizim; güneş dakikada bir, bulut üç saatte bir | 0.1.23 |
| Ölçüm ve hafifletme | 0.1.23, aşağıda |
| Uyku, Wi-Fi değişimi ve oturum açılışında deneme | Kullanıcının bilgisayarında bekliyor |

## Ölçüm

Aynı bilgisayar (Iris Xe, 1920 × 1080, 144 Hz), uydurma sayılarla çalışan deneme programı. Programın ekran süreci ile bütün WebView2 süreçlerinin toplamıdır. Son iki sütun yayımlanan hâldir. İşlemcinin hızı boşta düştüğü için yüzde yerine çevrim sayısı karşılaştırılır.

| Durum | İlk hâl | Adımlı canlandırma | Pencere arkada | Pencere önde, tam akıcı |
|---|---|---|---|---|
| Veri akarken | ölçülmedi (bir çekirdeğin %50'si) | 472 | 419 | 1400 |
| Akış bitti, grafik kayıyor | ölçülmedi (%34) | 283 | 193 | 1388 |
| Tamamen boşta | – | 33 | 40 | nabız sürdüğü için aynı |
| Küçültülmüş | – | 3 | 3 | 3 |

Birim: saniyede milyon çevrim. Öndeki ölçüm kare sayacıyla birlikte yapıldı: saniyede 144 kare, 25 ms'den uzun süren kare yok; işlemcinin tamamının yaklaşık %3'ü. Özel bellek 450 MB'tan 305–330 MB'a indi; pencere kapanınca tamamı geri verilir. Pencerenin görünmesi 0,5 saniye, ilk verinin gelmesi yaklaşık 1 saniye.

Öğrenilenler:
- Bitmeyen tek bir CSS canlandırması bütün pencereyi saniyede 60 kez birleştirtir.
- Çizginin tuvali kendi çevresine küçültülünce yenilenen alan da küçülür.
- Hareket eden her şey tek saati kullanır (`screen/beat.js`): pencere öndeyken ekranın yenileme hızı, arkadayken saniyede 24 vuruş.
