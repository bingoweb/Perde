# Hız ve gecikme planı

31 Aralık 2026. Amaç: Perde görevini tam yaparken sayfaların açılışını ve yanıt süresini doğrudan bağlantıya olabildiğince yaklaştırmak. Koruma, şifreleme ve DNS gizliliği hiçbir adımda gevşetilmez.

Oyunlar, sesli görüşme ve `ping` komutu tünelden geçmez; Perde bunların yolunu değiştirmez. Bu plan web ve DNS içindir.

## Ölçüm

`perde-client.exe --hiz` aynı küçük isteği doğrudan, tünelden, büyük bir indirme ve büyük bir yükleme sürerken ölçer. Yönetici yetkisi istemez.

| Ölçüm (ortanca) | 0.1.10 | 0.1.11 |
|---|---|---|
| Küçük web isteği, doğrudan | 54 ms | 56 ms |
| Küçük web isteği, tünel boşta | 140 ms | 73 ms |
| Aynı istek, indirme sürerken | 3596 ms | 221 ms |
| Aynı istek, yükleme sürerken | 6754 ms | 231 ms |
| DNS, boşta | 67 ms | 59 ms |
| DNS, indirme sürerken | 1897 ms | 190 ms |
| DNS, yükleme sürerken | 4036 ms | 211 ms |
| İndirme / yükleme hızı | 52,9 / 13,2 Mbit/s | 52,9 / 13,6 Mbit/s |

Her satır, aynı bilgisayar ve hatta 31 Aralık 2026'da yapılan tek ölçümün ortancasıdır (20 istek). Ölçüm tünelden yapıldı; yakalama katmanı dahil değildir.

### 0.1.20 için ölçüm (1 Ocak 2027)

Perde çalışırken doğru ölçüm için tünel, yakalanmayan 8443 numaralı bağlantı noktasından kuruldu.

- Cloudflare bu alan adını Frankfurt'ta karşılıyor: TCP 51 ms (`ping` 15 ms ile İstanbul'dan yanıt alır). Sunucuya Cloudflare üzerinden gidiş dönüş 55 ms, doğrudan 64 ms. Yol değiştirmek kazandırmaz.
- Bağlantı kurma 330–350 ms: TCP 66, TLS 130, WebSocket 82, kimlik doğrulama 55. İlk bağlantıda ad sorgusu eklenir.
- Hattın kendisi (tünelsiz) indirme sürerken 18 → 44 ms, yükleme sürerken 52 ms.

## Adımlar

| İş | Durum |
|---|---|
| Ölçüm komutu | 0.1.11 |
| Büyük aktarımların küçük istekleri bekletmemesi (akış denetimi ve öncelik, ADR-0010) | 0.1.11; ölçüm en büyük gecikmeyi burada gösterdiği için öne alındı |
| Verinin yanıt beklemeden yollanması | 0.1.11 |
| DNS önbelleği: yeniden bağlanınca korunur, "kayıt yok" yanıtlarını ve ek bilgi taşıyan sorguları da saklar, süresi dolmadan yeniler, aynı sorguları birleştirir | 0.1.11 |
| Sunucuda alan adı önbelleği ve adres yarıştırma | Çıkarıldı: istemci sunucuya zaten IP adresi yollar, kazanç olmazdı |
| Hızlı yeniden bağlanma (ADR-0011) | 0.1.12: ölen hat gerçek hatta 2,2–2,3 saniyede yenileniyor; gerçek sunucuya bağlanma 0,95 saniyeden 0,4 saniyeye indi |
| Sunucudaki çözücünün ayarı | 0.1.22: süresi dolmuş 60 adda ortanca 95–102 ms → 38–43 ms, yavaş %10 219–270 ms → 52 ms; boş önbellekte ortanca 62–95 ms → 35–44 ms (ikişer tur, aynı sunucuda yan yana) |
| Sunucuya giden yolun seçenekleri | Gizliliği ve altyapıyı etkiler; yalnız gerekirse ve kullanıcı onaylarsa |

## Bitmiş sayılması için

- Yeni bağlantıyla küçük web isteği, tünel boşta: en çok 100 ms (0.1.10: 140 ms).
- İndirme ve yükleme sürerken küçük web isteği: 500 ms'nin altında.
- İndirme ve yükleme hızı 0.1.10'dakinden en çok %5 düşük.
- Kopan bağlantı 3 saniye içinde geri gelir (0.1.12).
- Koruma denemelerinin hiçbirinde sızıntı yok.
