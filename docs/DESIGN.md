# Perde — Tasarım belgesi

> Ürünün görünüşü burada yazılır. Karar sahibi kullanıcıdır. Ajan bu belgede ya da kartında olmayan bir görsel öğeyi, metni ya da hareketi eklemez; eksik görürse öneri yazar.

Renklerin, boyutların ve aralıkların kesin değerleri `crates/perde-client/screen/screen.css` içindedir; bu belge nedenlerini anlatır.

## 1. Genel görünüş

Koyu, sakin, ticari bir program ekranı. Sıradan bir kullanıcı ilk bakışta üç şeyi anlar: korunuyor mu, internette nerede görünüyor, ne kadar internet kullandı. Teknik sözcük ve benzetme (araba göstergesi gibi) yoktur. Tek gösterişli öğe dünyadır; kalanı düzdür, kart ve gölge kullanılmaz.

## 2. Gerçek veri kuralı

Ekrandaki her sayı ve her hareket gerçek bir ölçüme dayanır. Bilinmeyen değer uydurulmaz: "–" ya da "Kayıt yok" yazılır. Çizgideki ışıklar yalnız veri akarken hareket eder. "Sen" noktası yaklaşıktır.

## 3. Renkler

| Ad | Kullanım |
|---|---|
| Zemin `#080D14` | Pencere |
| Yeşil `#3FDC9A` | Korunuyor |
| Sarı `#FFBD5C` | Açılıyor |
| Kırmızı `#FF6B63` | Koptu |
| Gri `#9AA9B8` | Kapalı |
| Mavi `#4C9DFF`, turkuaz `#35D0C4` | İndirme, yükleme |

Durum hiçbir zaman yalnız renkle anlatılmaz; yanında yazı ve simge vardır.

## 4. Yazı

IBM Plex Sans, sayılarda IBM Plex Sans Condensed; dosyaları programın içindedir.

## 5. Yerleşim

Solda beş sayfa: Koruma, Görünen, Harita, Etkinlik, Ayarlar. Koruma sayfasında üstte durum ile dünya, altında hız grafiği ve bugünün toplamı, en altta son 24 saat. Pencere 1180 × 752 açılır, 460 × 560'a kadar küçülür; dar pencerede bölümler alt alta gelir. Kapatınca program tepside kalır.

Görünen sayfası aynı 30 saniyeyi aynı ölçekle iki yanda çizer. Sol yan bilerek tek renktir; sağda her sitenin kendi rengi vardır. Karşıtlığı renk ve iki büyük sayı anlatır, açıklama yazısı değil (ADR-0017).

Harita sayfasında solda programlar, sağda bütün dünya durur. Her programın bir rengi vardır; çizgisi sunucudan bağlandığı yere gider ve yalnız veri akarken ışık taşır. Küre bağlantıların olduğu yana kendi döner; elle çevrilince kullanıcıya bırakır. Gündüz yüzü ve bulutlar ilk sayfadakinden koyudur, çünkü burada çizgiler ve adlar okunmalıdır. Yeri bilinmeyen ya da sınamadan geçmeyen bağlantı küreye konmaz, listede yazılır (ADR-0018).

Sunucunun aylık kotası ilk sayfada yüzde ve miktar olarak, Etkinlik sayfasında çubukla durur. Çubuk %80'den sonra sarı, %95'ten sonra kırmızıdır; o zaman ilk sayfada bir satır ve saatin yanında bir bildirim de çıkar (ADR-0020).

Sunucu bilgileri ve ekranın açılamadığı durum için sade Win32 penceresi durur; renkleri `ui.rs` içindedir.

## 6. Hareket

Hareket yalnız bir şeyi anlatır: konumun çevresindeki nabız ekranın canlı olduğunu, çizgideki ışık verinin aktığını, kayan grafik zamanın geçtiğini. Windows'ta canlandırmalar kapalıysa hiçbiri çalışmaz.

Pencere öndeyken bütün hareketler ekranın yenileme hızında akar; hafifletmek için akıcılıktan ödün verilmez. Pencere arkada kalınca nabız durur, çizgi ve grafik saniyede en çok 24 kez yenilenir. Küçültülünce hiçbir şey çizilmez.

## 7. Metin dili

Sade, kısa, "sen" diliyle. Hata metni ne olduğunu ve ne yapılacağını tek cümlede söyler. Ekranın metinleri `screen/texts.js`, ötekiler `src/text.rs` içindedir.

## 8. Kaynaklar

Dünya ve gece ışıkları NASA, sınırlar Natural Earth, bulutlar EUMETSAT verisinden, bağlantıların yeri DB-IP'den. Atıflar Ayarlar sayfasındadır; lisanslar `screen/LICENSES.txt` içindedir.
