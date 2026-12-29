# ADR-0002 — Tünel mimarisi: VPS relay ve Cloudflare üzerinden TLS 1.3

- Tarih: 2026-12-29
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

Ürünün amacı ISS'nin derin paket incelemesinden web ve DNS trafiğini gizlemek ve engelleri aşmaktır. Kullanıcı mevcut Hostinger VPS'in kullanılmasını ve yeni servisin diğer projelerin (TahtaPilot, Classroom) servislerine dokunmamasını istedi. Alan adı `taylansoylu.tech` zaten Cloudflare üzerindedir.

## Karar

İstemci, `wss://perde.taylansoylu.tech/tunnel` adresine gerçek TLS 1.3 ile bağlanır. Cloudflare Named Tunnel bu adresi VPS'te yalnız `127.0.0.1` üzerinde dinleyen `perde-relay` servisine iletir. İstemci ile relay arasında kendi çerçeve katmanı (`perde-core`) çalışır: token ile kimlik doğrulama, çoklu akış (TCP 80/443 hedefleri), DNS aktarımı (UDP/TCP 53), dolgu. İçerik TLS'in içinde şifrelidir; istemci ayrıca ClientHello parçalama ve çerçeve dolgusuyla DPI'yi şaşırtır. VPS'te yeni servis yalnız `perde-relay` adıyla, ayrı systemd birimi ve ayrı portla kurulur; gizli token VPS'te yalnız servis dosyasında tutulur.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Cloudflare Named Tunnel + TLS 1.3 (seçilen) | Geçerli sertifika, VPS IP'si gizli, ISS sıradan TLS görür; mevcut altyapı | Cloudflare'e bağımlılık; WebSocket üzerinden aktarım |
| Doğrudan VPS'e TLS 1.3 | Cloudflare yok | VPS IP'si görünür; sertifika yönetimi; ISS IP engeli riski |
| WireGuard + gizleme | Hazır protokol | El sıkışması DPI imzası taşır; ayrı sürücü; daha çok iş |

## Sonuçlar

- Olumlu: ISS yalnız `perde.taylansoylu.tech` adresine TLS 1.3 görür; içerik okunamaz.
- Olumsuz ya da maliyet: Cloudflare ve VPS erişilebilir olmalı; relay gecikmesi eklenir.
- Geri alma yolu: Alan adı ve tünel yönlendirmesi kaldırılır, istemci doğrudan adrese çevrilir.
- Etkilenen kartlar ve belgeler: 1.2, 1.3, 1.7, 1.8, 1.9.

## Durum

2026-12-29'da kullanıcı onayıyla kabul edildi.

