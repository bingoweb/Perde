# ADR-0017 — "Sağlayıcının gözünden" sayfası ölçer, iddia etmez

- Tarih: 2027-01-02
- Durum: Kabul edildi
- Karar sahibi: Taylan (özelliği onayladı); yöntem: Claude

## Bağlam

Kullanıcı, Perde'nin işini gözüyle görebileceği bir ekran istedi. Gösterilen her şeyin gerçek olması koşul (DESIGN bölüm 2).

## Karar

- Sol yan, ağ kartına giren ve çıkan paketlerin kopyasından ölçülür. Gelen paketler Perde'den önce, giden paketler Perde'den sonra dinlenir; böylece bilgisayarın içinde çevrilen paketler karışmaz. Dinleme hiçbir paketi değiştirmez ya da bekletmez.
- Bir site adı, yalnız o paketlerden birinde açıkça okunabiliyorsa "görülmüş" sayılır: DNS sorusu, TLS karşılaması ve düz HTTP isteği. Koruma açıkken bu sayının 0 olması bir ölçüm sonucudur.
- Ev ağındaki adresler sayılmaz; sağlayıcı onları görmez.
- Sağ yan, köprünün taşıdığı bağlantılardan gelir. Ad, programın kendi karşılamasından ya da DNS yanıtından alınır. Aynı adresi birden çok site kullanıyorsa tahmin edilmez, "Adı bilinmeyen bağlantı" yazılır.
- Dinleme yalnız sayfa açıkken çalışır. Adlar ve adresler bellekte en çok 30 saniye tutulur, hiçbir dosyaya yazılmaz.
- Koruma kapalıyken sol yan çalışmayı sürdürür ve açıkta kalan adları gösterir.

## Sonuçlar

- Olumlu: Bir sızıntı olursa sayfada görünür; sayfa aynı zamanda bir sızıntı denetimidir.
- Sınır: Şifreli bağlantının adı parçalara bölünmüş gidiyorsa burada okunmaz; parçaları birleştiren bir cihaz okuyabilir. ECH kullanılan tünelde bu ad zaten gerçek ad değildir.
- Sınır: Paket boyu ve zamanlaması görünmeye devam eder; bunu gizlemek ayrı bir iştir.
- Maliyet: Gerçek hatta 15 saniyelik dinleme 0,16 saniye işlemci harcadı.
- Etkilenen kartlar: 2.21; `docs/DESIGN.md`, PRODUCT bölüm 6.
