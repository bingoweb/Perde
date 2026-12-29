# ADR-0003 — Trafik kapsamı: yalnız web (TCP 80/443) ve DNS

- Tarih: 2026-12-29
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

Kullanıcı tünelden yalnız web trafiğinin geçmesini ve DNS sorgularının da tünelden çözülmesini seçti. Oyun ve diğer UDP trafiği doğrudan çıkmalıdır.

## Karar

Tünel kapsamı yalnız şunlardır: TCP 80, TCP 443 ve DNS (UDP 53, TCP 53). Diğer bütün trafik (diğer TCP/UDP portları, oyun trafiği) tünelle karıştırılmaz, doğrudan çıkar. DNS sorguları relay üzerinden çözülür; istemci ISS DNS'ine sorgu göndermez.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Yalnız web + DNS (seçilen) | Kullanıcı isteği; dar kapsam, düşük risk; diğer uygulamalar etkilenmez | Diğer protokoller korunmaz |
| Tüm trafik | Her şey gizlenir | Oyun/UDP desteği ağır; kullanıcı istemedi |
| Yalnız tarayıcı/proxy | En basit | Sistem geneli değil; kullanıcı sistem genelini seçti |

## Sonuçlar

- Olumlu: Yakalama ve yönlendirme yalnız üç hedef portla sınırlı; hata yüzeyi küçük.
- Olumsuz ya da maliyet: SSH, oyun gibi diğer trafik ISS'ye görünür kalır.
- Geri alma yolu: Kapsam listesi tek sabitte tanımlanır; genişletmek yeni bir ADR ister.
- Etkilenen kartlar ve belgeler: 1.4, 1.7, `AGENTS.md` §6.12.

## Durum

2026-12-29'da kullanıcı onayıyla kabul edildi.

