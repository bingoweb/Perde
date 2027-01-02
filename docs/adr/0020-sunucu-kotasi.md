# ADR-0020 — Sunucunun aylık kotası ağ kartından sayılır

- Tarih: 2027-01-02
- Durum: Kabul edildi
- Karar sahibi: Taylan (göstergeyi, gerçek veriyle, yüzde ve miktar olarak istedi); yöntem: Claude

## Bağlam

Sunucunun sözleşmesinde aylık trafik sınırı vardır; dolunca hız düşer ve bütün internet oradan geçtiği için herkes yavaşlar. Perde'nin kendi sayaçları yetmez: sunucuda başka hizmetler de vardır ve kalkanın dolgusu kullanıcının trafiği sayılmaz.

## Karar

- Relay, internete çıkan ağ kartının çekirdekteki gelen ve giden bayt sayaçlarını 20 saniyede bir okur ve UTC ayına göre toplar. Toplam `/var/lib/perde/usage.json` içinde durur; yeniden başlatma ve açılış kayıp vermez. Başka hiçbir şey yazılmaz.
- Sağlayıcının paneli gelen ve gideni birlikte sayıyor; aynı anda okunan iki değer örtüştü. İlk ayın başlangıcı panele göre elle yazıldı.
- Kota, `PERDE_MONTHLY_QUOTA_GB` ile söylenir (1 TB = 1000 GB). Yoksa yalnız miktar gösterilir, yüzde uydurulmaz.
- Sağlayıcının API'si kullanılmadı: sunucuya hesabın bütün yetkisini taşıyan bir anahtar koymak gerekirdi.
- İstemci `usage.perde.invalid` adını açarak sorar. Eski relay bu adı reddeder; yeni bir çerçeve türü gerekmez.
- Gösterilen yüzde aşağı yuvarlanır. Uyarı %80, %95 ve %100'de, her ay için birer kez çıkar.

## Sonuçlar

- Sınır: Ayın sağlayıcıda hangi saatte döndüğü bilinmiyor; ay başında birkaç saatlik fark olabilir.
- Sınır: Sağlayıcının sayımıyla küçük farklar olabilir; bağlayıcı olan paneldeki değerdir.
- Etkilenen kartlar: 2.26.
