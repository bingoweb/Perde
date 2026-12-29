# ADR-0004 — Sistem geneli yakalama, açılışta otomatik başlatma ve kill switch

- Tarih: 2026-12-29
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

Kullanıcı trafiğin tüm uygulamalardan sistem düzeyinde yakalanmasını, Windows açılışında uygulamanın kendiliğinden bağlanmasını ve tünel düştüğünde internetin kesilmesini (kill switch) istedi. Windows'ta port bazlı yönlendirme standart yönlendirme tablosuyla yapılamaz.

## Karar

- **Yakalama:** WinDivert sürücüsü (imzalı, `windivert` 0.6.0) dışa giden TCP 80/443 ve DNS (UDP/TCP 53) paketlerini yakalar ve yerel tünel köprüsüne yönlendirir; dönüş paketleri geri yazılır. Uygulama yönetici yetkisiyle çalışır ve yetkiyi kendisi ister.
- **Açılışta başlatma:** Windows Görev Zamanlayıcı görevı (`Perde`) oturum açılışında uygulamayı yönetici olarak başlatır; kaldırılınca görev silinir.
- **Kill switch:** Windows Güvenlik Duvarı kuralları (`netsh advfirewall` / PowerShell `NetSecurity`) tünel kapalıyken dışa giden tüm trafiği engeller; tünel bağlıyken web + DNS tünelden geçer, diğer trafik normal çıkar. Uygulama kaldırılınca kurallar geri alınır.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| WinDivert + güvenlik duvarı (seçilen) | Port bazlı yakalama; olgun imzalı sürücü; sistem geneli | Yönetici yetkisi; sürücü dosyaları (DLL/SYS) paketle birlikte gelir |
| WinTUN + kullanıcı alanı yığın | Port bazlı ayrım esnek | Tüm trafiği kullanıcı alanında işlemek ağır; UDP/oyun karmaşık |
| Sistem proxy'si | Sürücü yok | Tüm uygulamaları kapsamaz; kullanıcı sistem genelini seçti |

## Sonuçlar

- Olumlu: Tüm uygulamaların web + DNS trafiği yakalanır; sızıntı önlenir.
- Olumsuz ya da maliyet: Yönetici yetkisi gerekir; WinDivert dosyaları ikiliyle dağıtılır.
- Geri alma yolu: Görev, güvenlik duvarı kuralları ve sürücü kaldırılır; sistem ayarları eski hâline döner.
- Etkilenen kartlar ve belgeler: 1.4, 1.6, 1.7, 1.9; `AGENTS.md` §6.12.

## Durum

2026-12-29'da kullanıcı onayıyla kabul edildi.

