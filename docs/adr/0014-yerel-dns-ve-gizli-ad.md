# ADR-0014 — DNS sunucuda çözülür, tünelin adı gizlenir

- Tarih: 2027-01-01
- Durum: Kabul edildi (ADR-0002 ve ADR-0007'yi tamamlar)
- Karar sahibi: Taylan (yerel DNS önerisi ve onayı)

## Bağlam

Sunucu, DNS sorgularını şifresiz olarak 1.1.1.1'e soruyordu. Tünelin önünde de Cloudflare olduğu için aynı şirket hem ev adresini hem sorguları görebiliyordu. Tünelin adı ise ağda yalnız küçük parçalara bölünmüş hâlde gidiyordu.

## Karar

- Sunucuda Unbound çalışır ve yalnız makinenin içinden erişilir. Alan adını kök bölgeden başlayarak kendisi çözer, DNSSEC'i doğrular, her sunucuya yalnız gereken kısmı sorar ve sorguları kaydetmez.
- Reklam ve izleme adları HaGeZi Normal listesiyle (0.1.21: Light) çözülmez. İstisnalar sunucudaki `/etc/unbound/perde-izin.rpz` dosyasındadır.
- Unbound çalışmıyorsa sorgular Quad9'a TLS ile gider. Unbound'un yavaş kalması yedeği çalıştırmaz.
- İstemci tünelin adını ECH (RFC 9849) ile şifreler. Anahtar DoH ile alınır, tünel açıkken 20 dakikada bir yenilenir.
- Sunucu anahtarı reddederse yenisi alınır. Bağlantı yalnız şifresiz adla kurulabiliyorsa bir saat eski yöntem (parçalama) kullanılır.

### 0.1.22 ekleri

- Son üç günde sorulan ad 50 ms içinde yanıtlanır: sunucusu yetişirse yeni, yetişmezse son bilinen adresle. Kısa ömürlü kayıtlar en az 2 dakika saklanır. Bedeli: adresi az önce değişmiş bir site kısa süre eski adresle açılmaya çalışılabilir.
- Önbellek, çözücü yeniden başlarken yalnız bellekte (`/run`) saklanır; sorulan adlar diske yazılmaz. Makine kapanınca silinir.
- Yaygın bölgeler (`com`, `tr` gibi) üç saatte bir sorulur ki ilk ziyaretler de kısalsın.
- Herkese açık bir ad ev ağındaki bir aygıtı gösteremez (DNS rebinding). İstisna: `taylansoylu.tech`.
- İstemci tünelin adını önce yalnız Cloudflare'e sorar; Google 400 ms sonra devreye girer.

## Seçenekler

| Seçenek | Artıları | Eksileri |
|---|---|---|
| Sunucuda Unbound (seçilen) | Bütün sorguları gören bir şirket yok; tekrar sorgular sunucuda anında yanıtlanır; engelleme elimizde | İlk sorgu ortanca 35–40 ms (1.1.1.1: 4–5 ms); alan adı sunucularına giden sorgular çoğunlukla şifresiz |
| Quad9'a TLS | Sunucudan çıkan DNS şifreli, hızlı | Bütün sorguları Quad9 görür |
| 1.1.1.1 (eski) | En hızlı ilk sorgu | Cloudflare iki ucu da görür, sorgular şifresiz |

## Sonuçlar

- Olumlu: İlk pakette yalnız `cloudflare-ech.com` görünür.
- Olumsuz ya da maliyet: Engelleme listesi bir siteyi bozabilir. Sunucu sağlayıcısı, sunucudan çıkan DNS'i görebilir; ECH kullanmayan sitelerin adını bağlantıdan zaten görüyordu.
- Geri alma yolu: `deploy/rollback-dns.sh`; ECH için önceki sürümü kurmak.
- Etkilenen kartlar ve belgeler: 2.18; PRODUCT bölüm 6.
