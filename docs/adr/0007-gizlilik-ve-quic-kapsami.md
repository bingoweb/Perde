# ADR-0007 — Uçtan uca gizlilik, QUIC kapsamı, DoH başlangıcı ve çökme koruması

- Tarih: 2026-12-30
- Durum: Kabul edildi
- Karar sahibi: Taylan (kullanıcı); hazırlayan: asistan (kullanıcı talimatı: "bu hataların tümünü en son ve modern yöntemleri araştırarak çöz")

## Bağlam

Bağımsız ürün denetimi (`Perde-Amac-Denetimi.md`, 30 Aralık 2026) dört P0 ve dört P1 eksik bildirdi: dış TLS Cloudflare'de sonlanıyordu ve istemci–relay arasında ayrı bir içerik şifrelemesi yoktu; HTTP/3 (QUIC, UDP 443) tünel kapsamı dışında kalıyordu; ilk bağlantıda sunucu adı sistem (ISS) DNS'ine soruluyordu; uygulama bağlıyken çökerse kill switch kuralları kalkmış kalıyordu.

## Karar

1. **Uçtan uca şifreleme.** El sıkışmadan sonra her çerçevenin yükü, token ve meydan okuma nonce'undan HKDF-SHA256 ile türetilen yön başına anahtarla ChaCha20-Poly1305 kullanılarak şifrelenir; 12 baytlık çerçeve başlığı AAD'dir ve her yön için artan sayaç nonce'u kullanılır. Böylece Cloudflare ve ağ yolu yalnızca şifreli metin, çerçeve boyu ve zamanını görür. ISS ise yalnızca `perde.taylansoylu.tech` adresine TLS 1.3 bağlantısını, paket boylarını ve zamanını görür.
2. **QUIC kapsamı.** Tünel yalnız TCP 80/443 ve DNS (UDP/TCP 53) taşır. Perde çalışırken çıkış UDP 443 `Perde QUIC Engeli` güvenlik duvarı kuralıyla engellenir; tarayıcılar HTTP/2 (TCP 443) ile tünelden devam eder. Ürün metni "web (TCP 80/443) ve DNS" olarak sınırı açıkça söyler.
3. **Başlangıçta DoH.** Relay adı, sistem çözümleyicisine sorulmadan önce `https://1.1.1.1/dns-query` adresine IP ile TLS üzerinden (DoH) sorulur; bağlantı çözülen IP'ye kurulur, SNI ve Host yine asıl addır. DoH tamamen başarısız olursa sistem çözümleyicisine düşülür.
4. **Çökme koruması.** İstemci yanında aynı ikilinin `--bekci` kipinde çalışan küçük bir gözcü süreç başlatılır. Temiz çıkışta işaret dosyası bırakılır ve gözcü bir şey yapmaz; süreç beklenmedik biçimde sonlanırsa ve kill switch açıksa gözcü varsayılan çıkış engelini yeniden uygular. Normal çıkışta ve kill switch kapalıyken politika önceki yerel değerlerine döner.
5. **Trafik sağlığı.** Yakalama/köprü sayaçları (web, DNS, hata, düşen DNS, son başarılı aktarım) tutulur; ardışık hata veya kuyruk taşması kalıcı olursa "Bağlı" göstergesi kaldırılır, hata durumuna geçilir ve kill switch devreye girer.

## Sonuçlar

- Olumlu: ISS, Cloudflare ve hedef sunucu arasındaki görünürlük ayrıştırıldı; çökme, QUIC ve ilk DNS sızıntıları kapatıldı.
- Olumsuz ya da maliyet: İçerik şifreleme CPU'ya küçük bir yük ekler (ChaCha20-Poly1305); QUIC engeli nedeniyle HTTP/3 kullanamayan tarayıcılar TCP'ye düşer.
- Geri alma yolu: `PERDE_QUIC` engeli kaldırılabilir; E2E katmanı protokol sürümü artırılarak geri alınabilir.
- Etkilenen kartlar ve belgeler: 2.4, 2.5; `docs/PRODUCT.md`, `docs/adr/0002-tunel-mimarisi.md`.

## Durum

2026-12-30'da kullanıcı talimatıyla kabul edildi ve uygulandı.

