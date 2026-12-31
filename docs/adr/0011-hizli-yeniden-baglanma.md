# ADR-0011 — Sessiz kalan hatta yedek bağlantı

- Tarih: 2026-12-31
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı; kopan bağlantının en çok 3 saniyede geri gelmesini istedi); yöntem: Claude

## Bağlam

Sunucunun kapattığı bağlantı hemen fark ediliyor, ama yeniden deneme 5 saniye bekliyordu. Hat sessizce ölürse (kablosuz ağ değişimi, modemin bağlantıyı unutması, uyku) bu en geç 65 saniyede anlaşılıyordu.

## Karar

- **Yoklama:** Trafik varken 0,6 saniye, boştayken 5 saniye hiçbir şey gelmezse istemci sunucuya yoklama yollar.
- **Yarış:** Yoklama 0,9 saniye yanıtsız kalırsa ikinci bir bağlantı kurulur, eskisi kapatılmaz. Önce hangisi yanıt verirse o kullanılır. Yaklaşık bir buçuk saniyeye kadar süren duraklamada açık sayfalar ve indirmeler bu yüzden kopmaz; daha uzununda eski bağlantı ancak önce yanıt verirse kalır. Kendiliğinden düzelen ya da bir dakika içinde yeniden değişen hatta bekleme süresi iki katına çıkar (en çok 4 saniye) ve bir dakika sakin geçince eski değerine döner.
- **Geçiş:** Yenisine geçerken kill switch önce keser (kesemezse yakalama durdurulmaz), yakalama yeni bağlantıyla başlar, sonra trafik açılır.
- **Ayrılmış port:** İkinci bağlantı yakalamaya takılmasın diye yerel bir port önceden tutulur. Bu porttan yalnız sunucunun adresine giden paketler tünel dışında kalır.
- **Yeniden deneme:** Çalışan bağlantı kopunca ilk deneme hemen, ikincisi 1, sonrakiler 2 saniye arayla yapılır. 10 saniyeden kısa süren bağlantı çalışan sayılmaz.
- **Adres:** Son çalışan sunucu adresi bellekte tutulur ve önce o denenir. Kimin yanıt verdiğini yine TLS sertifikası kanıtlar.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Yarış (seçilen) | Duraklamada hiçbir şey kopmaz | Yakalama filtresinde ikinci bir istisna |
| Sessizlikte bağlantıyı kapatmak | Basit | Kısa duraklama bütün indirmeleri keser |
| Hep açık yedek bağlantı | En hızlı | Yedek de aynı hatta ölür; sürekli ek trafik |

## Sonuçlar

- Olumlu: Ölen hattın yerine yaklaşık 2 saniyede yenisi geçer.
- Olumsuz ya da maliyet: Geçişte açık bağlantılar kopar; uygulamalar bunları yeniden açar. Üst üste duraklayan hatta fark etme süresi 3 saniyeyi aşabilir.
- Geri alma yolu: `Standby` oluşturulmazsa Perde yalnız kapanan bağlantıyı yeniden kurar.
