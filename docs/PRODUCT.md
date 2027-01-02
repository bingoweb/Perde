# Perde — Ürün belgesi

> Bu belge ürünün neden var olduğunu ve neyi yapıp neyi yapmayacağını anlatır. Karar sahibi kullanıcıdır; belgeyi Claude yazar ve günceller. Kartlar bu belgeye dayanır, belgeyle çelişen kart yazılmaz.

## 1. Amaç

Taylan'ın evindeki MSI Windows 11 bilgisayarında çalışan Perde, internet sağlayıcısının derin paket incelemesiyle (DPI) trafiği izlemesini önler. Bilgisayardaki tüm uygulamaların web (TCP 80/443) ve DNS trafiği, VPS'te çalışan `perde-relay`e kurulan TLS 1.3 tünelinden geçer; ISS yalnızca VPS'e giden sıradan bir TLS bağlantısı görür ve yalnızca gidilen sitenin üst verisi dışında bir şey öğrenemez. Ev ağı MEB ağı gibi değildir; hedef engel aşmak değil, ISS'nin içeriği görmemesi ve kullanıcı gizliliğidir. Tek kullanıcı içindir, tek tıkla bağlanır ve açılışta kendiliğinden devreye girer.

## 2. Kullanıcılar ve durumlar

| Kullanıcı | Bağlam (nerede, hangi cihazda, ne kadar zamanı var) | Ulaşmak istediği sonuç |
|---|---|---|
| Taylan (tek kullanıcı) | Evdeki MSI Windows 11 masaüstünde; bilgisayar açılır açılmaz uygulama kendiliğinden bağlanır, gün içinde hiçbir ayar yapmaz | Tarayıcı ve tüm uygulamaların web trafiği ISS'nin göremeyeceği şekilde çıkar; ISS DPI'ı içeriği okuyamaz; bağlantı düşerse internet sızmadan kesilir |

Tipik gün: bilgisayar açılır; Perde tepsi simgesi görünür ve tünel kısa sürede bağlanır. Kullanıcı tarayıcıyı açar, siteye girer; ISS yalnızca VPS'e TLS bağlantısı görür. Tünel düşerse kill switch devreye girer ve uygulama beş saniyede bir kendisi yeniden bağlanır. Kullanıcı "Bağlantıyı kes" düğmesine basarsa internet Perde'siz, normal hâline döner (ADR-0008).

## 3. Başarı cümlesi

> Taylan, MSI bilgisayarında tarayıcıyı açtığında IP'sinin VPS olduğunu ve paket yakalayıcının yalnızca `perde.taylansoylu.tech` adresine TLS gördüğünü, DPI'ın içeriği okuyamadığını doğrular.

## 4. Olmazsa olmazlar

1. **Sistem geneli web ve DNS tüneli:** tüm uygulamaların TCP 80/443 ve DNS (UDP/TCP 53) trafiği tünelden geçer; diğer trafik doğrudan çıkar. Kabul: kart 1.3, 1.4; kapı 1.
2. **DPI'a karşı gizlilik:** dış bağlantı gerçek TLS 1.3'tür, ClientHello parçalanır, içerik kendi şifreli çerçevesiyle ve dolguyla taşınır. Kabul: kart 1.7; kapı 1.
3. **VPS relay:** mevcut Hostinger VPS'te `perde-relay`; tünel ucu, hedef bağlantıları, DNS çözme. Kabul: kart 1.2, 1.8.
4. **Açılışta otomatik bağlanma ve kill switch:** Windows açılınca bağlanır; tünel düşünce internet kesilir, sızıntı olmaz. Kabul: kart 1.6; kapı 1.
5. **Sistem tepsisi + canlı ekran:** korumayı aç/kapat, durum, kullanım, geçmiş, ayarlar; yalnız gerçek veri (ADR-0015). Kabul: kart 2.20, tasarım `docs/DESIGN.md`.
   Ayrıca ayarlarda iki anahtar vardır: "Bağlantı düşünce interneti kes" ve "Windows açılışında başlat"; ikisi de varsayılan açıktır.
6. **Otomatik güncelleme:** GitHub Releases'ten imzalı sürümler. Kabul: kart 1.9.

## 5. Bilinçli olarak yapılmayacaklar

- Telefon, tahta veya başka cihaz istemcisi — tek kullanıcı, tek makine.
- Tüm trafiği (oyun/UDP, diğer portlar) tünele almak — kullanıcı yalnız web + DNS istedi; diğer trafik doğrudan çıkar.
- Birden fazla kullanıcı, hesap, üyelik ya da bulut senkronizasyonu — tek kullanıcı.
- Yeni VPS veya yeni alan adı satın almak — mevcut Hostinger VPS ve `taylansoylu.tech` alt alan adı yeterli.
- Genel amaçlı VPN ürünü ya da paylaşımlı çıkış — yalnız Taylan'ın kendi bilgisayarı ve kendi relay'i.
- GUI çatısı, ikon kütüphanesi, animasyon kütüphanesi.
- Reklam, telemetri, analitik — yok.

## 6. Veri ve gizlilik

- Bilgisayarda yalnız yapılandırma saklanır: sunucu adresi ve tünel token'ı `%APPDATA%\Perde\config.json` içinde, yalnız kullanıcıya açık; geçici durum bellekten.
- Ekranın geçmişi için yarım saatlik toplamlar (indirilen, gönderilen, engellenen, korunan süre) en çok 8 gün programın yanındaki `state/history.json` içinde tutulur. Site adı ve adres yazılmaz; hiçbir yere gönderilmez. "Görünen" sayfası açıkken site adları ve adresler bellekte en çok 30 saniye tutulur (ADR-0017). "Harita" sayfası açıkken program, site ve yer toplamları bellekte tutulur, sayfa kapanınca silinir (ADR-0018).
- Sunucu yalnız ayın toplam bayt sayısını saklar; kime ya da nereye gittiğini saklamaz (ADR-0020).
- VPS'te trafik içeriği saklanmaz, log tutulmaz (yalnız servis başlangıç/hata logu sistem günlüğünde).
- Hiçbir kişisel veri, çerez, gezinme geçmişi ya da öğrenci verisi toplanmaz; hiçbir veri üçüncü tarafa gönderilmez.
- Gizli anahtarlar ve token'lar depoya girmez; örnek yapılandırma `*.example` adıyla yalnız yer tutucu içerir.
- Koruma açıkken ve ekran görünürken bulut görüntüsü üç saatte bir açık bir kaynaktan tünel üzerinden alınır; istekte kişisel bilgi yoktur.
- Üçüncü taraf hizmet: yalnızca Cloudflare (dış TLS ucu) ve mevcut Hostinger VPS. Dış TLS Cloudflare'de sonlanır; istemci ile relay arasındaki içerik ayrıca uçtan uca (ChaCha20-Poly1305; anahtar her bağlantıda X25519 ve ML-KEM-768 ile yeniden üretilir, token ile doğrulanır, ADR-0016) şifrelenir. Cloudflare ve ağ yolu yalnızca şifreli metni, çerçeve boyunu ve zamanı görür (ADR-0007). ISS bir Cloudflare adresine TLS 1.3 bağlantısını, `cloudflare-ech.com` adını ve paket boyu/zamanını görür; ECH kullanılamazsa `perde.taylansoylu.tech` adı da görülebilir (ADR-0014).
- Bağlantıların yerini sunucudaki veritabanı kopyası söyler; hiçbir adres dışarı sorulmaz. Sunucu bu dosyayı ayda bir DB-IP'den indirir (ADR-0018).
- "Trafiğin izini gizle" açıkken paket boyu ve zamanı da siteyi kolayca ele vermez; kapalıyken verir (ADR-0019).
- DNS sorgularını sunucudaki Unbound çözer, kaydetmez ve bilinen izleme adlarını engeller. Yalnız Unbound çalışmıyorken sorgular Quad9'a TLS ile gider (ADR-0014).
- Kapsam: yalnız TCP 80/443 ve DNS (UDP/TCP 53). Perde çalışırken HTTP/3 (QUIC, UDP 443) engellenir ve tarayıcılar TCP 443 üzerinden tünele devam eder. Relay adı ilk bağlantıda sistem DNS'i yerine DoH (1.1.1.1) ile çözülür (ADR-0007).

## 7. Kısıtlar

- Platform: Windows 11 Home Single Language, MSI PRO ADL-U Cubi 5, Wi-Fi 6E AX211; hedef ağ ev/ISS.
- Başarım: web gezinmesinde belirgin yavaşlama olmaması; bağlantı 1 saniye içinde kurulur; çevrimdışıyken uygulama hata vermeden bekler.
- Bütçe ve bağımlılık: yeni ücretli hizmet yok; Rust 1.100.1 + cargo; izinli crate'ler `AGENTS.md` §3'te.
- Dil: yalnız doğru ve sade Türkçe; kullanıcı metinleri `crates/perde-client/src/text.rs` ve `crates/perde-client/screen/texts.js` içinde.
- Yönetici yetkisi gerekir (WinDivert sürücüsü, Windows Filtre Platformu kill switch'i); uygulama bunu kendisi ister.

## 8. Riskler ve varsayımlar

| Madde | Tür (risk / varsayım) | Doğru çıkmazsa ne olur? | Nasıl sınanır? |
|---|---|---|---|
| Cloudflare tüneli TLS 1.3'ü istemciyle doğrudan kurar | varsayım | İstemci bağlantı kuramaz; doğrudan VPS'e TLS 1.3 ile geçilir | Faz 1 saha testi |
| WinDivert sürücüsü Windows 11 26300'te imzalı ve yüklenebilir | varsayım | Yakalama çalışmaz; WFP/TUN yedeği gerekir | Kart 1.4 testi, MSI'da çalıştırma |
| Ev ISS'si TLS 1.3 bağlantısını engellemez ve parçalı ClientHello'yu geçirir | varsayım | Tünel kurulamaz; parçalama ayarı yumuşatılır | Kapı 1 saha testi |
| Kill switch Windows Filtre Platformu ile yönetici yetkisiyle yapılabilir (ADR-0009) | canlı denendi | Sızıntı olur; WinDivert ile içerik düzeyinde bloklama gerekir | Kart 1.6 testi |
| VPS'te yeni servis diğer TahtaPilot/Classroom servislerini etkilemez | varsayım | Port/servis çakışması; ayrı port ve ayrı unit kullanılır | Kart 1.8'de `systemctl status` |
| DNS tüneli gecikmeyi artırmaz | risk | Gezinme yavaşlar; önbellek eklenir | Kapı 1'de sayfa açılış süresi |
