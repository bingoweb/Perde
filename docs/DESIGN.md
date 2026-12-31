# Perde — Tasarım belgesi

> Ürünün görünüşü burada yazılır. Karar sahibi kullanıcıdır. Ajan bu belgede ya da kartında olmayan bir görsel öğeyi, metni ya da hareketi eklemez; eksik görürse öneri yazar.

## 1. Genel görünüş

Sade, koyu, abartısız bir Windows masaüstü aracı: sistem tepsisinde küçük bir simge ve tek bir sade pencere. Pencere yalnız durumu ve bağlan/kes düğmesini gösterir; süsleme, gradyan, gölge ya da animasyon yoktur.

## 2. Renkler

| Ad | Değer | Kullanım |
|---|---|---|
| Arka plan | `#121417` | Pencere zemini |
| Yüzey | `#1B1E24` | Düğme zemini |
| Kenarlık | `#2A2F38` | Düğme çerçevesi, ayırıcılar |
| Metin | `#E8EAED` | Başlık ve ana metin |
| Soluk metin | `#8B949E` | Durum açıklaması, ikincil yazı, "Bağlı değil" noktası |
| Vurgu | `#3B82F6` | "Bağlan" düğmesi zemini |
| Başarı | `#34D399` | "Bağlı" durum noktası |
| Tehlike | `#F87171` | Hata durumu noktası ve metni |

## 3. Yazı

| Rol | Yazı tipi | Boyut | Ağırlık |
|---|---|---|---|
| Başlık ("Perde") | Segoe UI Variable Display (yoksa Segoe UI) | 22 px | 600 (yarı kalın) |
| Durum metni | Segoe UI Variable Text (yoksa Segoe UI) | 14 px | 400 |
| Düğme | Segoe UI Variable Text (yoksa Segoe UI) | 14 px | 600 |

## 4. Yerleşim

Pencere 380 × 230 px (istemci alanı), tek sütun, sol ve sağ kenar boşluğu 24 px:
- Üstte 20 px boşluk, "Perde" başlığı.
- Başlığın 32 px altında durum satırı: 8 px çaplı yuvarlak nokta + 8 px boşluk + durum metni ("Bağlı değil").
- Altta 24 px boşluk ve 40 px yüksekliğinde, 8 px köşe yarıçaplı, pencere genişliğini dolduran "Bağlan" düğmesi; bağlantı istendiği sürece (bağlanırken, bağlıyken ve yeniden denerken) "Bağlantıyı kes" olur.
- Pencere başlık çubuğu koyu temaya uyar (Windows 11 karanlık başlık çubuğu).
- Kapatma düğmesi pencereyi kapatır, uygulama tepside kalır; çıkış tepsi menüsündedir.

## 5. Hareket

Yok denecek kadar az: durum noktası ve metin anında değişir; hiçbir geçiş animasyonu yoktur.

## 6. Görseller ve simgeler

Tepsi simgesi 16×16 ve 32×32 px basit bir "perde" işareti: koyu zemin üzerinde iki dikey perde kanadı, vurgu rengi `#3B82F6`. F0'da sistem simgesi kullanılır; kart 1.5 kendi simgesini ekler. Başka ikon, resim ya da logo yoktur.

## 7. Metin dili

Sade, kısa, günlük dil: "Bağlı değil", "Bağlan", "Bağlantıyı kes", "Ayarlar", "Çıkış". Hata metinleri ne olduğunu ve ne yapılacağını tek cümlede söyler; teknik terim ya da yığın izi görünmez. Yalnız sürücü ve yerel köprü hatasında, nedeni bulunabilsin diye Windows hata kodu parantez içinde yazılır. Bütün metinler `crates/perde-client/src/text.rs` içindedir.
