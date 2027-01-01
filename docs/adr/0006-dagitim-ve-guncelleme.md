# ADR-0006 — Dağıtım ve otomatik güncelleme: GitHub Releases

- Tarih: 2026-12-29
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

Kullanıcı 2026-12-29'da yeni sürümlerin otomatik gelmesini ve deponun özel kalmasını seçti; 2026-12-30'da depoyu herkese açık yaptı (Actions dakikaları ücretsiz olsun diye). Ürün tek Windows bilgisayarda çalışır; VPS'te ayrıca `perde-relay` servisi vardır.

## Karar

Sürümler GitHub Releases'e imzalı olarak yayımlanır (herkese açık depoda `gh release` / GitHub Actions). Her kapıyı geçen ürün push'u sürüm hattını tetikler. İstemci açılışta ve günde bir kez yeni sürümü denetler; imzayı doğrular, indirir ve kendini günceller. VPS relay'i aynı sürüm etiketiyle güncellenir; geri alma önceki sürümün kurulmasıdır.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| GitHub Releases + otomatik güncelleme (seçilen) | Kullanıcı isteği; depo herkese açık (2026-12-30), imza ile bütünlük | Sürüm hattı kurulumu iş ister |
| Elle kurulum | Basit | Kullanıcı otomatiği seçti |
| Kendi güncelleme sunucusu | Tam kontrol | Gereksiz altyapı ve bakım |

## Sonuçlar

- Olumlu: Kullanıcı sürümleri elle indirmez; güncellemeler imzalı gelir.
- Olumsuz ya da maliyet: İmza anahtarı kullanıcıda saklanır; sürüm hattı bakım ister.
- Geri alma yolu: Önceki sürüm GitHub Releases'ten elle kurulur.
- Etkilenen kartlar ve belgeler: 1.9; `docs/codex/STATUS.md`.

## Durum

2026-12-29'da kullanıcı onayıyla kabul edildi. 2027-01-01: istemcinin denetim ve kurulum zamanı ADR-0013 ile değişti.

