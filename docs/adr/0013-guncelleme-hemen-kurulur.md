# ADR-0013 — Güncelleme gelir gelmez kurulur

- Tarih: 2027-01-01
- Durum: Kabul edildi (ADR-0006'daki denetim ve kurulum zamanını değiştirir)
- Karar sahibi: Taylan (kullanıcı); hazırlayan: Claude

## Bağlam

ADR-0006'ya göre istemci günde bir kez denetliyor, indirdiği sürümü bir sonraki açılışta kuruyordu; yeni sürüm bilgisayara bir iki gün geç geliyordu. Kullanıcı kararı: "güncelleme gelir gelmez yüklenmeli".

## Karar

- Perde açılışta ve beş dakikada bir yeni sürümü denetler.
- İmzası doğrulanan sürüm indirilir indirilmez kurulur ve Perde kendini yeni dosyayla yeniden başlatır.
- Bağlantı isteniyorsa koruma engeli, yeni süreç bağlanana kadar yerinde kalır; engel kurulamazsa eski süreç çalışmayı sürdürür.
- Kullanıcı bağlantıyı kesmişse yeni süreç de bağlanmaz; pencere kapalıysa tepside açılır.
- Ayarlar ekranı açıkken kurulum bekler.
- Yeni süreç, gözcüsü ve kuralları yerine gelince hazır olduğunu bildirir; eski süreç ancak o zaman çıkar. Bildirim gelmeden kapanırsa eski dosyalar geri konur, koruma kuralları yeniden yazılır ve eski sürüm bağlanır; o sürüm bu çalışmada yeniden denenmez. 20 saniye sonra hâlâ çalışıyorsa bildirimsiz de güvenilir.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Hemen kur (seçilen) | Düzeltmeler dakikalar içinde gelir | Güncelleme anında bağlantı birkaç saniye kesilir; süren aktarımlar kopar |
| Boş anı bekle | Aktarım kopmaz | "Boş an" ölçüsü belirsiz; güncelleme gecikebilir |
| Sonraki açılışta kur (eski) | Kesinti yok | Kullanıcı kabul etmedi |

## Sonuçlar

- Olumlu: Yeni sürüm beş dakika içinde kurulur.
- Olumsuz ya da maliyet: Kötü bir sürüm de hemen kurulur; yayın hattının kurulum ve sunucu denemeleri bu yüzden daha önemlidir.
- Geri alma yolu: Denetim aralığı ve anında kurulum küçük bir değişiklikle geri alınır; sürümü geri almak, önceki sürümü kurmaktır.
- Etkilenen kartlar ve belgeler: 2.14; ADR-0006.

## Durum

2027-01-01'de kullanıcı kararıyla kabul edildi.
