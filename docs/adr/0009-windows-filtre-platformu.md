# ADR-0009 — Kill switch Windows Filtre Platformu ile yapılır

- Tarih: 2026-12-31
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı; DNS açığının ve donmanın giderilmesini istedi); yöntem: Claude

## Bağlam

0.1.9'a kadar kill switch, Windows Güvenlik Duvarı'nın varsayılan çıkış ayarını bir PowerShell betiğiyle değiştiriyordu. Canlı denemede üç sorun ölçüldü:

- Engel sırasında DNS sorguları yanıt aldı. Bilgisayarda kendi izin kuralı olan programlar (DNS istemcisi, mağaza uygulamaları) engelin dışında kalıyordu.
- Her değişiklik 4–5 saniye sürüyor, pencere bu sırada yanıt vermiyordu. Bağlanma ve yeniden bağlanma da bu kadar uzuyordu.
- Bilgisayarın ayarı değiştiği için yedek ve geri yükleme gerekiyordu; bunların her biri ayrı bir hata kaynağıydı.

## Karar

- Engel, Windows Filtre Platformu'nda Perde'ye ait ayrı bir katmanda kurulur (`wfp.rs`). Bu katmandaki engel kesindir; başka programların izin kuralları onu aşamaz.
- Engel sırasında bu bilgisayardaki programlardan yalnız Perde'nin kendisi, bilgisayarın kendi içindeki bağlantılar ve ağ bağlantısını ayakta tutan iletiler (DHCP, IPv6 komşu bulma) geçer.
- Kurallar tek işlemde değişir; arada korumasız an yoktur.
- Kurallar Perde kapansa da kalır, bilgisayar yeniden başlayınca silinir.
- Windows Güvenlik Duvarı ayarlarına dokunulmaz. Eski sürümden kalan ayar varsa bir kez geri alınır (`policy.ps1`).
- Sunucu adresi iki ayrı güvenli DNS hizmetine aynı anda sorulur, ilk yanıt kullanılır; engel sırasında sistemin DNS'i de kapalıdır.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Windows Filtre Platformu (seçilen) | Kesin engel, milisaniyeler, geri yükleme yok | Doğrudan sistem çağrısı gerekir |
| Betiği arka planda çalıştırmak | Küçük değişiklik | Sızıntı ve yavaşlık kalır |
| 53 numaralı bağlantı noktasını ayrıca engellemek | DNS'i kapatır | Mağaza uygulamaları yine geçer |

## Sonuçlar

- Olumlu: Sızıntı, donma ve ayar kaybı riski birlikte kalkar.
- Olumsuz ya da maliyet: Çökmeden sonra bilgisayar yeniden başlatılırsa engel, Perde açılana kadar yoktur. Her iki güvenli DNS hizmeti de kapalıysa engel sırasında sunucu adresi bulunamaz.
- Sınır: Sanal makine ve WSL gibi yönlendirilen trafik bu katmandan geçmez; bu trafiğin engeli ölçülmedi.
- Sınır: 0.1.10 engel sırasında çöker ve ardından 0.1.9 kurulursa kurallar bilgisayar yeniden başlayana kadar kalır.
- Geri alma yolu: `wfp::apply` tek giriş noktasıdır.
- ADR-0004'ün ve ADR-0007'nin güvenlik duvarı kuralı maddelerinin yerini alır. ADR-0008'deki karar tablosu geçerlidir.
