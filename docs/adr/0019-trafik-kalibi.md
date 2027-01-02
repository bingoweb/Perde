# ADR-0019 — Trafiğin boyu ve zamanı istenirse kalıba dökülür

- Tarih: 2027-01-02
- Durum: Kabul edildi
- Karar sahibi: Taylan (özelliği ve "önce ölç, işe yaramıyorsa ekleme" koşulunu onayladı); yöntem: Claude

## Bağlam

Şifreli trafik okunmaz, ama boyu ve zamanı görünür. Bunlardan hangi siteye girildiği tahmin edilebilir. Tehlikenin gerçek olup olmadığı Taylan'ın kendi hattında ölçüldü: 20 site, her biri boş bir tarayıcıyla 20 kez açıldı, ağ kartından yalnız paket boyları ve zamanları kaydedildi, üzerine iki tahmin modeli eğitildi (karar ağaçları ve evrişimli ağ, 5 parçalı sınama).

| Durum | Doğru tahmin | Veri | Sayfanın %95'inin gecikmesi |
|---|---|---|---|
| 0.1.27 (çerçevelere 0–32 bayt rastgele ek) | %98 | 1 kat | yok |
| Rastgele zamanlı dolgu (FRONT) | %90 | 1,7 kat | yok |
| Dalga başına azalan hız (RegulaTor) | %77–81 | 1,4–2,4 kat | ortalama 0,1–0,7 sn |
| Bu karar | %22–24 | 4,8 kat | ortanca yok, ortalama 0,3 sn |

Rastgele seçen biri %5 tutturur. Son satır, kayıtların yazılan kodun kendisinden geçirilmesiyle ölçüldü.

## Karar

- Küçük alışverişler sabit boylu hücrelerle gider (sunucudan 4096, istemciden 1024 bayt).
- Yarım saniyede 5 KB'ı aşan trafik bir dalga başlatır: her 20 ms'de tam aynı sayıda bayt çıkar, önce veri, kalanı dolgu. İlk hız 2,5 MB/sn.
- Dalga yalnız belirli anlarda bitebilir ya da hızlanabilir: 4., 8. ve sonra her 8. saniyede. Hızlanma ilk kez 8. saniyededir (8 MB/sn). 16. saniyeden sonra süren uzun aktarım serbest kalır; onu gizlemek olanaksızdır.
- Sunucu yönetir, istemci on ikide bir miktarla izler. Gerçek bir yükleme bekletilmez.
- Toplam bayt bayt eşittir. İlk yazılan kodda her dilimdeki birkaç baytlık fark, çerçeve sayısını ele verip tahmini tek başına %38'den %69'a çıkarıyordu.
- Hat doluysa dilim yitirilmez, ertelenir: eksik dilim sayfanın boyunu ele verirdi.
- Özellik Ayarlar'da bir anahtardır ve kapalı gelir, çünkü veri harcar: sayfa açarken yaklaşık beş kat, boştayken saatte yaklaşık 250 MB.
- İstek ve yanıt Pad çerçevesinin içinde gider. 0.1.27 ve öncesi bunları yok sayar; öyle bir sunucuda hiçbir şey değişmez.

## Kurulu sürümle ölçüm (0.1.28)

Aynı 20 site, sayfalar arasında 20 saniye arayla 10'ar kez açıldı: doğru tahmin %99'dan %22'ye indi. Ara verilmeden açılan sayfalarda %6 oldu, çünkü dalga hiç bitmedi. Sayfalar ortanca 0,3, ortalama 0,5 saniye geç yüklendi; en ağır sayfalarda fark 1 saniyeyi geçti.

## Sonuçlar

- Sınır: Tahmin zorlaşır, olanaksızlaşmaz. Çok büyük sayfalar küçüklerden ayırt edilebilir.
- Sınır: Ölçüm yirmi sitelik kapalı bir kümedir ve saldırganın başka hiçbir trafiğin araya karışmadığını bildiğini varsayar.
- Sınır: Anahtar açıkken indirmeler ilk 8 saniye 20 Mbit/sn ile başlar.
- Dolgu, ekrandaki internet kullanımına sayılmaz.
- Etkilenen kartlar: 2.25; `docs/PRODUCT.md` bölüm 6.
