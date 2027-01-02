# ADR-0005 — Arayüz: sistem tepsisi ve sade koyu pencere

- Tarih: 2026-12-29
- Durum: Yerini ADR-0015 aldı
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

Kullanıcı arayüz için sistem tepsisi + sade pencereyi ve sade koyu temayı seçti. Tasarımın ayrıntıları `docs/DESIGN.md` içindedir.

## Karar

Uygulama sistem tepsisinde bir simgeyle durur; tıklayınca 380 × 230 px sade koyu pencere açılır. Pencere yalnız başlık, durum satırı ve bağlan/kes düğmesini gösterir. Tüm kullanıcı metinleri `crates/perde-client/src/text.rs` içinden gelir ve Türkçedir. Simge ve pencere Win32 API ile çizilir.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Tepsi + sade koyu pencere (seçilen) | Kullanıcı isteği; arka planda sessiz çalışır | Win32 tepsi kodu dikkat ister |
| Tam pencereli uygulama | Daha çok alan | Kullanıcı istemedi; arka planda durmaz |
| Yalnız komut satırı | En sade | Kullanıcı tepsi + pencere istedi |

## Sonuçlar

- Olumlu: Uygulama gün içinde göz önünde değil, durum tepside görünür.
- Olumsuz ya da maliyet: Tepsi simgesi ve koyu pencere Win32 ile elle çizilir.
- Geri alma yolu: Arayüz ayrı modülde; başka bir sunuma geçilebilir.
- Etkilenen kartlar ve belgeler: F0, 1.5; `docs/DESIGN.md`.

## Durum

2026-12-29'da kullanıcı onayıyla kabul edildi.

