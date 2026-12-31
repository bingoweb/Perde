# ADR-0010 — Tünelde akış denetimi ve erken veri

- Tarih: 2026-12-31
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı; hız ve gecikmenin en iyi düzeyde olmasını istedi); yöntem: Claude

## Bağlam

Bütün trafik tek bağlantıdan akar. Ölçümde büyük bir indirme sürerken küçük bir web isteği 3,6 saniye, yükleme sürerken 6,8 saniye bekledi (boşta 140 ms). Neden, yolda ve kuyruklarda biriken megabaytlarca veriydi. Ayrıca her yeni bağlantı, sunucunun hedefe ulaştığını bildirmesini bekliyor, bir gidiş dönüş boşa geçiyordu.

## Karar

- **Akış denetimi (`perde-core/src/flow.rs`):** Alan uç, ne kadar veri aldığını yeni `Report` çerçevesiyle bildirir. Gönderen uç, yoldaki veriyi gidiş dönüş süresine bakarak sınırlar: süre en iyi değerin 60 ms üstüne çıkarsa azaltır, yoksa artırır. Süresi oynayan hatlarda (kablosuz) bu pay ölçülen oynama kadar büyür. On saniyede bir yolu kısaca boşaltıp en iyi süreyi yeniden ölçer.
- **Öncelik:** Bağlantı açma, DNS ve bildirim çerçeveleri aktarımların önüne geçer. Aktarım kuyruğu dört çerçeveyle sınırlıdır; böylece aktarımlar hattı sırayla paylaşır.
- **Erken veri:** İstemci ilk verisini sunucunun "bağlandım" yanıtını beklemeden yollar. Yanıt gelene kadar en çok sekiz parça gönderilir.
- **Uyumluluk:** Yeni sunucu bu özellikleri `AuthOk` içindeki bir baytla duyurur. Eski istemci baytı yok sayar, yeni istemci eski sunucuda önceki gibi çalışır. Protokol sürümü değişmez.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Akış denetimi (seçilen) | Tek bağlantı kalır, hız düşmez | Ayar gerektiren bir denetim döngüsü |
| İkinci tünel bağlantısı | Basit | Büyük aktarım küçük isteklerle aynı bağlantıya düşebilir; hat tamponu yine dolar |
| Sabit pencere | Çok basit | Yavaş hatta gecikme, hızlı hatta hız kaybı |

## Sonuçlar

- Olumlu: Taklit hatta indirme sırasında istek süresi 4586 ms'den 188 ms'ye, yükleme sırasında 8101 ms'den 238 ms'ye indi; aktarım hızı aynı kaldı. Gecikmesi 120 ms oynayan hatta da indirme hızı 52,8 yerine 51,9 Mbit/s oldu.
- Olumsuz ya da maliyet: Bir denetim döngüsü bakım ister. Çok yavaş hatlarda (1 Mbit/s) en küçük pencere yaklaşık bir saniyelik bekleme bırakır.
- Geri alma yolu: `FEATURES` baytı gönderilmezse iki uç da eski davranışa döner.
