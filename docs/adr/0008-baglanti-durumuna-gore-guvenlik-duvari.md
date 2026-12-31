# ADR-0008 — Güvenlik duvarı bağlantı isteğini izler

- Tarih: 2026-12-31
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

ADR-0004 tünel kapalıyken bütün çıkışı engeller. Bu kural 0.1.8'e kadar hiç uygulanamadı, çünkü Windows Güvenlik Duvarı betikteki `::1` adresini reddediyordu. Kural çalışınca, kullanıcı bağlantıyı kendisi kestiğinde de internet kapanacaktı.

## Karar

| Durum | Çıkış | HTTP/3 (UDP 443) |
|---|---|---|
| Kullanıcı bağlantı istemiyor (hiç bağlanmadı, "Bağlantıyı kes"e bastı, ayarlar eksik) | Bilgisayarın kendi ayarı | Serbest |
| Bağlantı isteniyor ama yok (bağlanıyor, koptu, kurulamadı) | Kill switch açıksa engelli | Kill switch açıksa engelli |
| Bağlı | Bilgisayarın kendi ayarı | Engelli |

- Bağlantı istendiği sürece düğme "Bağlantıyı kes" yazar; kullanıcı engelden her an çıkabilir.
- İstemci çökerse gözcü, korunan bir bağlantı isteniyorsa çıkışı engeller, istenmiyorsa Perde'nin kurallarını kaldırır.
- Kurulum programı Perde'yi durdurduktan sonra güvenlik duvarını eski hâline getirir.
- `socket2 = 0.6.7` izinli crate listesine eklenir (IPv6 dinleyicisini IPv4'ten ayrı açmak için).

## Sonuçlar

- Olumlu: Kill switch yalnız gerektiğinde keser.
- Olumsuz ya da maliyet: Kullanıcı bağlantıyı kendisi kestiğinde trafik Perde'siz çıkar; bu bilinçli bir seçimdir.
- Geri alma yolu: `killswitch::desired_policy` tek yerde karar verir.
- ADR-0004'ün kill switch maddesini ve ADR-0007'nin QUIC ile çökme maddelerini daraltır.

## Durum

2026-12-31'de kullanıcı onayıyla kabul edildi ("Normale dönsün").
