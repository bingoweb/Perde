# ADR-0016 — Her bağlantının anahtarı tek kullanımlıktır

- Tarih: 2027-01-02
- Durum: Kabul edildi (ADR-0007 ve ADR-0012'yi tamamlar)
- Karar sahibi: Taylan (özelliği onayladı, yöntemi Claude'a bıraktı)

## Bağlam

İç şifrelemenin anahtarı, token ile iki rastgele değerden türetiliyordu. Rastgele değerler dış TLS'in içinde açık gittiği için, dış TLS'i sonlandıran taraf trafiği kaydeder ve token sonradan ele geçirilirse eski kayıtlar açılabilirdi. Dış TLS'in kendi anahtarları bu tarafa karşı korumaz.

## Karar

- İstemci ve sunucu her bağlantıda birer X25519 ve ML-KEM-768 anahtar parçası değiştirir. Ortak sırlar, token ve konuşulan her şey birlikte oturum anahtarını verir. İki yöntemden biri kırılsa da öteki korur; ML-KEM kuantum bilgisayara karşıdır.
- İki taraf da aldığı parçanın gerçekten karşı taraftan geldiğini token ile denetler; araya giren kendi parçasını koyamaz.
- Parçalar mevcut iletilerin içine eklenir, ek gidiş dönüş yoktur.
- Anahtar her 4096 çerçevede tek yönlü olarak ilerletilir ve eskisi silinir. Böylece günlerce açık kalan bir bağlantıda da geçmiş korunur.
- Şifreleme, istemcide zaten bulunan `aws-lc-rs` ile yapılır. Yeni crate eklenmez; `perde-core` ve `perde-relay` de onu kullanır.

## Geçiş

Sunucu yanı 0.1.24'te, istemci yanı 0.1.25'te yayımlanır; istemci yayımlanmadan önce canlı sunucuya karşı denenir. Sunucu eski istemcileri kabul etmeyi sürdürür. 0.1.25 ve sonrası istemci, yeni yöntemi bilmeyen sunucuyu reddeder; kimse onu eski yönteme geri döndüremez.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| X25519 + ML-KEM-768 (seçilen) | Geçmişi korur, kuantuma dayanır, ek gidiş dönüş yok | Bağlantı başına yaklaşık 2,4 KB |
| Yalnız X25519 | Küçük | Kayıt ileride kuantum bilgisayarla açılabilir |
| Noise gibi hazır bir protokol | Bilinen kalıp | Yeni bağımlılık; mevcut çerçevelerle uyumlu geçiş zor |

## Sonuçlar

- Olumlu: Token çalınsa da eski trafik açılamaz.
- Sınır: Token'ı o anda bilen ve araya girebilen biri yeni bağlantılarda sunucunun yerine geçebilir.
- Geri alma yolu: Sunucu 0.1.23'e geri alınırsa 0.1.25 istemcisi bağlanamaz; geri alma istemciyle birlikte yapılır.
- Etkilenen kartlar: 2.21, 2.22.
