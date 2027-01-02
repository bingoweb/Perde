# ADR-0018 — Program haritası: yeri kendi sunucumuz bulur, süresi sınar

- Tarih: 2027-01-02
- Durum: Kabul edildi
- Karar sahibi: Taylan (özelliği onayladı); yöntem: Claude

## Bağlam

Kullanıcı, hangi programının dünyada nereye bağlandığını canlı görmek istedi. Gösterilen her şeyin gerçek olması koşul. Adresin yerini bir web hizmetine sormak, gezilen her adresi üçüncü bir tarafa vermek olurdu.

## Karar

- Yeri relay bulur: hedef adresi zaten bilen tek yer orasıdır. DB-IP City Lite veritabanının bir kopyası sunucuda durur ve ayda bir yenilenir (`deploy/perde-places.timer`). Hiçbir adres dışarı sorulmaz, hiçbir şey kaydedilmez. Dosya yoksa ya da bozuksa relay aynen çalışır, yer boş kalır.
- Relay, hedefe bağlanma süresini de ölçer. İkisi OpenOk çerçevesinde gider; eski istemci bu içeriğe bakmaz, eski relay boş gönderir.
- İstemci yeri süreyle sınar. Işık camda 1 ms'de gidip gelerek en çok 100 km yol alır. Veritabanının söylediği yer bundan uzaksa gösterilmez, "sunucunun yakını, en çok N km" yazılır. Aynı adresin en hızlı yanıtı geçerlidir.
- Program adını istemci Windows'un bağlantı tablosundan alır. Tablo yalnız harita açıkken, ayrı bir iş parçacığında okunur. Ortak hizmet süreçleri "Windows" adıyla gösterilir; bulunamayan program tahmin edilmez.
- Toplamlar sayfa açılınca başlar, kapanınca silinir.

## Yeni bağımlılıklar

- `maxminddb = 0.35.0` (relay): veritabanının biçimini okur; saf Rust, ISC. Dosya belleğe okunur, eşlenmez: depoya `unsafe` girmez.
- `serde = 1.0.230` (relay): aynı kayıtları türe çevirir; zaten dolaylı bağımlılıktı.
- DB-IP City Lite (veri): CC BY 4.0. Atıf ve bağlantı harita sayfasında ve `screen/LICENSES.txt` içindedir. Bağlantı, ekran sürecinin açtığı tek dış adrestir ve kullanıcının kendi tarayıcısında açılır.

## Sonuçlar

- Olumlu: Büyük hizmetlerin tek adresle her yerden yanıt verdiği durumda yanlış ülke gösterilmez.
- Sınır: Süre bir üst sınırdır. Yanlış ama yeterince yakın bir yer bununla yakalanmaz; sayfa yerlerin yaklaşık olduğunu söyler.
- Sınır: Sunucunun yeri yapılandırmada yoksa sınama yapılamaz.
- Maliyet: Relay'de yaklaşık 125 MB bellek, yenilenirken kısa süre iki katı; istemcide yalnız sayfa açıkken iş.
- Etkilenen kartlar: 2.23; `docs/DESIGN.md`, PRODUCT bölüm 6.
