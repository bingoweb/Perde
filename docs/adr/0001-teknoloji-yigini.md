# ADR-0001 — Windows istemcisi ve teknoloji yığını

- Tarih: 2026-12-29
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

Perde tek kullanıcı için, Taylan'ın MSI PRO ADL-U Cubi 5 üzerindeki Windows 11 bilgisayarında çalışacak. Kaynak yönetiminin kalıcı kuralı (2026-11-01) yeni bağımsız araçlarda Rust ve cargo'yu önceleyiştir. Ürünün arayüzü sade bir tepsi simgesi ve tek penceredir.

## Karar

İstemci ve VPS relay'i Rust 1.100.1 (cargo, edition 2024) ile yazılır. Çalışma alanı `crates/perde-core` (ortak tünel çerçevesi), `crates/perde-client` (Windows istemcisi) ve `crates/perde-relay` (VPS) üyelerinden oluşur. Arayüz Win32 API ile (`windows` crate 0.101.0) çizilir; GUI çatısı, UI, ikon ve animasyon kütüphanesi kullanılmaz. Yeni crate'ler yalnız kartta adı ve sürümüyle yazılarak eklenir; her crate sürümü `Cargo.lock`'ta sabitlenir.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Rust + Win32 (seçilen) | Yönetim kuralına uygun; küçük ikili; tam kontrol; az bağımlılık | Arayüz kodu düşük seviye, elle yazılır |
| Rust + eframe/egui | Hızlı arayüz geliştirme | Büyük bağımlılık ağacı; görsel dil kotayı aşar; gereksiz |
| .NET/WPF | Windows'ta olgun | Yönetim kuralı Rust'ı önceler; ek çalışma zamanı |

## Sonuçlar

- Olumlu: Derleme hızlı, ikili küçük, Windows API'sine doğrudan erişim (WinDivert, güvenlik duvarı).
- Olumsuz ya da maliyet: Win32 mesaj döngüsü ve çizim kodu kartlarda ayrıntılı yazılır.
- Geri alma yolu: Arayüz katmanı ayrı modülde olduğundan başka bir çatıya geçiş sınırlı iş gerektirir.
- Etkilenen kartlar ve belgeler: F0, 1.1–1.9, `AGENTS.md` §3, `docs/DESIGN.md`.

## Durum

2026-12-29'da kullanıcı onayıyla kabul edildi.

