# Hız ve gecikme planı

31 Aralık 2026. Amaç: Perde görevini tam yaparken sayfaların açılışını ve yanıt süresini doğrudan bağlantıya olabildiğince yaklaştırmak. Koruma, şifreleme ve DNS gizliliği hiçbir adımda gevşetilmez.

## Bugünkü durum

| Ölçüm | Doğrudan | Perde ile |
|---|---|---|
| Küçük web isteği, yeni bağlantı, ortanca | 154 ms | 285 ms |
| Aynı istek, en yavaşı | 208 ms | 396 ms |
| Aynı istek, indirme sürerken en yavaşı | ölçülmedi | 5734 ms |
| Yük denemesinde web isteği, ortanca | – | 164–169 ms |
| DNS sorgusu, ortanca | 130–236 ms (sistem DNS'i, tek tek denemeler) | 67–74 ms |
| 50 MB indirme | ölçülmedi | 7,8 saniye |
| Kopan bağlantının geri gelmesi | – | yaklaşık 9 saniye (0.1.9'da 12) |

Oyunlar, sesli görüşme ve `ping` komutu tünelden geçmez; Perde bunların yolunu değiştirmez. Bu plan web ve DNS içindir.

## Zaman nerede gidiyor

1. Her yeni bağlantıda istemci, sunucunun "bağlandım" yanıtını bekler, ancak sonra veri yollar. Bir gidiş dönüş boşa geçer.
2. DNS önbelleği her yeniden bağlanmada sıfırlanır, bazı sorgu türlerini hiç saklamaz. Aynı anda gelen aynı sorgular ayrı ayrı sorulur.
3. Sunucu her bağlantıda alan adını yeniden çözer ve yalnız ilk adresi dener. O adres yavaşsa beklenir.
4. Bütün trafik tek bağlantıdan akar. Büyük bir indirme sırasında küçük istekler sıra bekler; canlı denemede biri 5,7 saniye bekledi.

## Adımlar

Beklenen kazançlar tahmindir; her adım önce ve sonra aynı komutla ölçülür, kazanç getirmeyen değişiklik alınmaz.

| Sıra | İş | Beklenen kazanç | Risk |
|---|---|---|---|
| 0 | Tek ölçüm komutu: doğrudan ve tünelli DNS, ilk bayt, indirme sırasında gecikme | Karşılaştırma temeli | Yok |
| 1 | DNS önbelleği: yeniden bağlanınca korunur, sık kullanılan adlar süresi dolmadan yenilenir, aynı sorgular birleşir, bütün yaygın sorgu türleri saklanır | Tekrarlanan adlarda 67–74 ms yerine 1 ms dolayı | Düşük; kayıt süresine uyulur |
| 2 | Veriyi yanıt beklemeden yollamak | Her yeni bağlantıda bir gidiş dönüş, 60–70 ms dolayı | Orta; hata durumları iyi sınanmalı |
| 3 | Sunucuda DNS önbelleği ve birden çok adresi yarıştırarak bağlanma | Her yeni bağlantıda 10–50 ms, takılan adreslerde saniyeler | Düşük |
| 4 | Küçük istek ve DNS'e öncelik; gerekiyorsa ikinci tünel bağlantısı | İndirme sürerken gecikmenin boştakine yaklaşması | Orta |
| 5 | Hızlı yeniden bağlanma: son çalışan sunucu adresini hatırlama, ilk denemeyi beklemeden yapma | Kopmadan sonra birkaç saniye | Düşük |
| 6 | Sunucuya giden yolun seçenekleri | Ölçülmeden söylenemez | Yüksek; gizliliği ve altyapıyı etkiler, ayrı karar ister |

## Sürümler

- **0.1.11:** 0, 1, 2 ve 3. Günlük kullanımda en çok hissedilecek bölüm.
- **0.1.12:** 4 ve 5. İndirme sırasında ve kopmalarda akıcılık.
- **6. adım** yalnız ilk iki sürümün ölçümü yetersiz kalırsa ve kullanıcı onaylarsa ele alınır.

## Bitmiş sayılması için

- Tekrarlanan DNS sorgusu ortancası 5 ms'nin altında.
- Yeni bağlantıyla küçük web isteği ortancası 285 ms yerine en çok 220 ms.
- İndirme sürerken en yavaş küçük istek 1 saniyenin altında.
- Kopan bağlantı 3 saniye içinde geri gelir.
- Koruma denemelerinin hiçbirinde sızıntı yok, indirme hızı bugünkünden düşük değil.
