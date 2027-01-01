# Perde 0.1.5 düzeltme kaydı

İlk inceleme `e2fa5f1` üzerinde yapıldı. Uygulama sırasında `1aac046` ve `2546986` değişiklikleri de alındı. Aşağıdaki tablo önceki düzeltmeleri bu çalışmada yapılanlardan ayırır. Tüm satırlar için Windows saha kabulü tamamlanmış sayılmıyor.

| No | Önceki durum | Bu değişiklik ve doğrulama |
|---|---|---|
| 01 | `1aac046` yakalama hatasında bağlantıyı reddediyordu. | `app.rs` iki dinleyicinin de hazır olmasını ister. Yakalama açılamazsa kullanıcı hata görür. Yerel sahte sunucuyla `failed_capture_never_reports_connected` geçti. |
| 02 | Okuyucunun kapanışı izleniyordu. | `tunnel.rs` yazıcı hatasını, 20 saniyelik yoklamayı ve 65 saniyelik yanıtsızlığı izler. `app.rs` köprü ve işçi bitişlerini kontrol eder. Yeni deneme eski sonuç kanalını kullanmaz. Sessiz kesinti saha testi bekliyor. |
| 03 | Enjektör kendi kapanışı için arayüzün elindeki göndericiyi bekliyordu. | `capture.rs` iptal edilebilir görev kullanıyor. Yerel tutamaç son sahibi bırakıldığında kapanır. `bridge.rs` alt görevleri sahiplenir. Boştaki köprünün iptalinden sonra dinleyici ve kanalların bırakılması 100 döngüde sınandı. |
| 04 | Önceki sürüm varsayılan çıkış politikasını değiştirip sabit bir değere dönüyordu. Bazı hatalar başarı sayılıyordu. | `killswitch.rs` ve `policy.ps1` yerel profil değerlerini değişiklikten önce saklar. Giriş ayarını değiştirmez. Geri yüklemeyi doğrular ve başarısızlığı bildirir. Başarısız geri yükleme için tekrar testi geçti. Gerçek Windows kurallarıyla doğrulama gerekiyor. |
| 05 | `1aac046` temel IPv6 paketlerini destekliyordu. | İkinci dinleyicinin kurulum hatası artık sessizce geçilmez. Kapsama giren, işlenemeyen dış IPv6 paketleri doğrudan gönderilmez. Ek başlık zincirleri tam desteklenmiyor. IPv6 dinleyicisi açılamazsa bağlantı reddedilir. |
| 06 | `1aac046` ve `2546986` sürüm artırırken Cargo.lock güncellemesini ekledi. | `scripts/kapi.ps1` test ve Clippy için `--locked` kullanır. Kilit güncellemesine ihtiyaç duyan sürüm artık yerel kontrolde de durur. |
| 07 | `1aac046` önbellek yanıtını yeni sorgu kimliğine bağlıyordu. | `bridge.rs` sıfır ömürlü kayıtları saklamaz, kalan ömrü hesaplar, standart dışı sorgularda önbelleği kullanmaz. Önbellek 1024 kayıt, eşzamanlı çözümleme 32 işle sınırlı. Kimlik ve kalan süre testleri geçti. |
| 08 | Önceki değişiklikte varsayılan izin listesi ile kurulum betiği farklıydı. | Yeni kurulum ayarı eşitlendi. `server.rs` TCP DNS için yapılandırılmış çözümleyiciyi kullanır. Aynı bağlantıda iki ardışık aktarım yerel testten geçti. Mevcut kurulum dosyalarının üzerine yazılmaz. |
| 09 | Yavaş bağlantı açılışı ana mesaj döngüsünü bekletiyordu. | Açılışlar ayrı görevlerde yürür. Oturum, akış ve DNS kuyruklarına sınırlar getirildi. Aşırı yükte yavaş akış kapanabilir. Eşzamanlı aktarım testi geçti. Gecikme ve bellek için saha ölçümü yapılmadı. |
| 10 | Kaynak portu tek başına akışları ayıramıyordu. Kapanış iki kere gönderilebiliyordu. | `bridge.rs` kaynak adresi, portu ve hedefi eşler. Çakışmada ayrı yerel port kullanılır. `capture.rs` dönüşte özgün portu geri koyar. Yarım kapanışta yanıt okunabilir. Çakışma ve tek kapanış testleri geçti. |
| 11 | Ayar dosyası yazılamasa bile form kapanıyordu. | `config.rs` yükleme ve kayıtta aynı doğrulamayı kullanır. Geçici dosyaya yazıp taşır. `ui.rs` kayıt veya başlangıç görevi hatasında açık kalır. Etkin bağlantı bilgisi tünelden alınır. Hatalı kayıt testi geçti. |
| 12 | Önceki sürüm günlük denetimi ve EXE geri dönüşünü eklemişti. | `update.rs` kurulumdan önce imzayı, sürümü, boyutları ve özetleri tekrar doğrular. Dosya değiştirme hatasında taşınan parçaları ters sırayla geri alır. Değiştirilmiş paket, son dosyada hata ve ikinci güncelleme sınandı. Güç kesilmesine karşı işlem günlüğü yoktur. |
| 13 | Windows CI işi önceden eklenmişti. | `build.rs` çıktı dizinini Cargo'nun dizin yapısından bulur. Eksik sürücü dosyası derlemeyi durdurur. Windows hedefinde EXE ve iki yardımcı dosyanın aynı dizinde olduğu kontrol edildi. |

## Tekrarlanabilir kontroller

- `pwsh -NoProfile -File scripts/kapi.ps1` Linux üzerinde geçti. 88 istemci, 17 çekirdek, 5 sunucu birim testi ve 12 bütünleşme testi çalıştı. Biçim, Clippy ve modern-tara kontrolleri geçti.
- `cargo build --locked -p perde-client --target x86_64-pc-windows-gnu` ve aynı hedefte `cargo test --locked --no-run -p perde-client` ile Windows ikilileri üretildi. Çapraz derleme gerçek sürücü çalışmasını doğrulamaz.
- WinDivert için kilit dosyasında bulunan `windivert-sys 0.10.0` ve `windows 0.48.0` doğrudan kullanıldı. Böylece kapanışta aynı Rust nesnesine eşzamanlı değiştirilebilir referans oluşturma gereği kalktı.

## Saha kabulü

- [ ] Temiz Windows 11 oturumunda otomatik başlatma, yetki reddi, dolu dinleyici portu ve sürücü hatası denenmeli.
- [ ] Çift yığınlı bağlantıda her adres ailesi ayrı ölçülmeli. UDP 443 ürün kapsamı dışında.
- [ ] Kopma, elle kesme ve çıkıştan sonra üç profilin önceki değerleriyle eşleştiği denetlenmeli. Varsayılan çıkışın engellenmesi mevcut açık izin kurallarını kaldırmaz. Özel izinlerin bulunduğu bir makinede tam engelleme varsayılmamalı.
- [ ] Uzun süreli yük altında bellek, başarısız akış sayısı ve gecikme ölçülmeli. Gerçek çalışan dosyalarla güncelleme ve geri dönüş denenmeli.
- [ ] Mevcut sunucunun sürümü ve DNS ayarı ayrıca doğrulanmalı. Bu çalışmada canlı sunucuya bağlanılmadı.

## Ürün hedefi denetimi — 30 Aralık 2026 sonrası

`Perde-Amac-Denetimi.md` içindeki P0/P1 maddelerinin kapanışı (asistan, kullanıcı talimatı "bu hataların tümünü en son ve modern yöntemleri araştırarak çöz"):

| Öncelik | Denetim bulgusu | Yapılan ve doğrulama |
|---|---|---|
| P0 | Canlı sunucu eski (0.1.0), VPS kurulum adımı yok | Relay v0.1.5 VPS'e kuruldu (/healthz artık sürümü bildiriyor); `release.yml` içine `deploy` işi eklendi: imzalı manifest doğrulanır, relay VPS'e kopyalanır, kurulum betiği çalıştırılır ve `/healthz` yayımlanan sürümü döndürene kadar beklenir. |
| P0 | TCP DNS için ayar geçişi yok | `install-vps.sh` eski `perde.env` dosyasına 53 portunu ekler; VPS'te etkin değer `80,443,53` olarak doğrulandı. `--dns-test` komutu UDP ve TCP DNS'i ayrı ayrı sınar. |
| P0 | Çökmede koruma garantisi yok | `--bekci` gözcü süreci eklendi: istemci beklenmedik biçimde sonlanırsa ve kill switch açıksa varsayılan çıkış engelini yeniden uygular; temiz çıkışta ve kill switch kapalıyken hiçbir şey yapmaz. Normal çıkış önceki yerel politika değerlerini geri yükler. |
| P0 | "Bağlı" veri akışının kanıtı değil | `health.rs` sayaçları: web/DNS başarı, gönderim hatası, düşen DNS, son başarılı aktarım zamanı. Kalıcı hata (16 ardışık hata veya 500 düşen DNS) bağlantıyı hata durumuna geçirir; ana ekran ikinci satırı sayaçları gösterir. |
| P1 | HTTP/3 (UDP 443) kapsam dışı | Ürün kararı ADR-0007'de: QUIC tünelin taşıyamadığı protokol olarak Perde çalışırken `Perde QUIC Engeli` kuralıyla engellenir, tarayıcılar TCP üzerinden tünele devam eder. Ürün ve sürüm metinleri kapsamı açıkça belirtir. |
| P1 | Başlangıçta DNS boşluğu | Relay adı ilk bağlantıda DoH (1.1.1.1, IP ile TLS) üzerinden çözülür; bağlantı çözülen IP'ye kurulur. DoH başarısız olursa sistem çözümleyicisine düşülür. |
| P1 | Gizlilik tanımı net değil | Uçtan uca şifreleme eklendi (`perde-core/src/crypto.rs`: HKDF-SHA256 + ChaCha20-Poly1305, yön başına sayaç, başlık AAD). Cloudflare ve ağ yolu yalnız şifreli metin, boy ve zamanı görür; ISS yalnızca TLS 1.3 bağlantısını ve paket boyu/zamanını görür. ADR-0007 ve PRODUCT'ta belgelendi. |
| P1 | Yük sınırları ölçülmemiş | `--yuk <saniye>` komutu 4 eşzamanlı indirme + 4 DNS döngüsü çalıştırır; başarısızlık, p50/p95, RSS ve CPU süresini yazar. Sonuçlar STATUS günlüğündedir. |

# Perde 0.1.9 düzeltme kaydı

Sürüm: 0.1.9 (31 Aralık 2026). Aşağıdaki "Test sonucu" satırları yapılan denemeyi olduğu gibi yazar. Canlı deneme aynı gün gerçek bağlantıyla yapıldı, ölçümleri bölümün sonundadır.

## 1. Bağlantı hiç kurulamıyordu (kritik)

- **Sorun:** 0.1.8 kill switch açıkken hiçbir zaman bağlanamadı.
- **Kök neden:** `policy.ps1` geri döngü kuralına `::1` adresini yazıyordu. Windows Güvenlik Duvarı bu adresi kural adresi olarak kabul etmez. Betik ikinci kuralda duruyor, politika doğrulanamıyor ve `app.rs` bağlantıyı denemeden bırakıyordu. Güvenlik duvarı olay günlüğünde program kuralının birkaç saniyede bir silinip eklendiği, geri döngü kuralının ise hiç oluşmadığı görülür.
- **Yapılan değişiklik:** `::1` kaldırıldı. Betiğin hata nedeni `C:\ProgramData\Perde\policy-error.txt` dosyasına yazılır.
- **Etkilenen dosyalar:** `policy.ps1`, `killswitch.rs`
- **Test sonucu:** `windows_firewall_accepts_every_policy_address` adresleri Windows'un kendi güvenlik duvarı nesnesine sorar. Eski adresle kaldı, yenisiyle geçti. Önceki test `::1` adresinin varlığını şart koşuyordu, yani hatayı koruyordu.
- **Kalan riskler:** Ekranda görülen "Trafik yakalama başlatılamadı." satırının bu nedenden geldiği kanıtlanmadı; o satırı ikinci bir Perde kopyasının tuttuğu yerel bağlantı noktası da üretebilir (madde 3).

## 2. Tepsi menüsünde kapanma (kritik)

- **Sorun:** Simgeye sağ tıklayınca `RefCell already borrowed` hatasıyla uygulama kapanıyordu.
- **Kök neden:** `TrackPopupMenu` kendi ileti döngüsünü çalıştırır. Arayüz nesnesi ödünç alınmışken zamanlayıcı iletisi aynı nesneyi yeniden istiyordu.
- **Yapılan değişiklik:** Menü, gösterme, gizleme ve kapatma çağrıları arayüz ödünç alınmadan yapılır. Kaynaklar ileti döngüsünden sonra bir kez bırakılır.
- **Etkilenen dosyalar:** `ui.rs`
- **Test sonucu:** İç içe ileti testi geçti.
- **Kalan riskler:** Bilinen yok; canlı denemede menü açıkken uygulama yanıt vermeyi sürdürdü.

## 3. Yerel bağlantı noktası dolu olunca başlatılamama (yüksek)

- **Sorun:** 18080 doluysa veya Perde ikinci kez açılırsa yakalama başlamıyordu.
- **Kök neden:** Bağlantı noktası sabitti, tek kopya denetimi yoktu, ekrana neden yazılmıyordu.
- **Yapılan değişiklik:** Boş bağlantı noktasına geçiş, tek kopya denetimi, Windows hata kodu.
- **Etkilenen dosyalar:** `bridge.rs`, `capture.rs`, `app.rs`, `ui.rs`
- **Test sonucu:** Dolu bağlantı noktası ve süzgeç testleri geçti.
- **Kalan riskler:** Bilinen yok.

## 4. Çökme koruması ve HTTP/3 engeli hiç çalışmıyordu (yüksek)

- **Sorun:** Bu dosyanın 0.1.5 bölümü iki korumayı da tamamlanmış gösteriyordu.
- **Kök neden:** `watchdog::spawn` ve `set_quic_block(true)` hiçbir yerden çağrılmıyordu.
- **Yapılan değişiklik:** Gözcü uygulamayla birlikte başlar. HTTP/3 kuralı güvenlik duvarı politikasının parçasıdır.
- **Etkilenen dosyalar:** `watchdog.rs`, `app.rs`, `killswitch.rs`, `policy.ps1`
- **Test sonucu:** Karar tablosu ve gözcünün gerçekten başlatıldığını denetleyen test geçti.
- **Kalan riskler:** Gözcü de öldürülürse koruma uygulanamaz. Varsayılan engel, bilgisayarda zaten bulunan açık izin kurallarını durdurmaz; bu kurallara uyan trafik engel sırasında da çıkabilir. Canlı denemede engel varken web kesildi, DNS sorguları ise yanıt aldı.

## 5. Elle kesince internetin kapalı kalması (yüksek)

- **Sorun:** Madde 1 düzelince "Bağlantıyı kes" düğmesi bütün interneti kapatacaktı.
- **Kök neden:** Kural, isteyerek kesmeyi kopmadan ayırmıyordu.
- **Yapılan değişiklik:** ADR-0008. Düğme bağlantı istendiği sürece "Bağlantıyı kes" yazar.
- **Etkilenen dosyalar:** `killswitch.rs`, `app.rs`, `model.rs`, `ui.rs`
- **Test sonucu:** Karar tablosu ve düğme testleri geçti.
- **Kalan riskler:** Elle kesildiğinde trafik Perde'siz çıkar; bilinçli karardır.

## 6. Açılış görevi üç gün sonra Perde'yi kapatıyordu (yüksek)

- **Sorun:** Bilgisayar 72 saat açık kalınca Perde sonlandırılıyordu.
- **Kök neden:** Windows zamanlanmış görevlerinin varsayılan süre sınırı.
- **Yapılan değişiklik:** Görev süre sınırı olmadan kurulur, eski görev yenilenir.
- **Etkilenen dosyalar:** `autostart.rs`
- **Test sonucu:** Görev tanımı testleri geçti.
- **Kalan riskler:** Oturum açılışında gerçek başlatma denenmedi.

## 7. Aktarım kesilmesi ve yoğunlukta açılmayan sayfalar (yüksek)

- **Sorun:** Yavaş okunan büyük indirme kesiliyor, dolu gönderim sırasında DNS ve yeni sayfalar hata veriyordu.
- **Kök neden:** Akış başına ayrılan yer küçüktü ve dolu sıra hata sayılıyordu.
- **Yapılan değişiklik:** İstemcide 1024, sunucuda 128 çerçevelik yer; gönderim sırası boşalana kadar bekleme.
- **Etkilenen dosyalar:** `tunnel.rs`, `crates/perde-relay/src/server.rs`
- **Test sonucu:** `slow_reader_keeps_a_large_transfer` 64 çerçeveyle kaldı, 1024 ile geçti; `dns_waits_for_a_busy_send_queue` geçti.
- **Kalan riskler:** Protokolde akış denetimi yoktur. Daha da büyük ve çok yavaş okunan bir aktarım yine kesilebilir.

## 8. Bağımsız incelemenin bulduğu yarışlar (kritik)

- **Sorun:** Perde tam bağlanırken zorla kapatılırsa internet kalıcı olarak kapalı kalabilirdi. Başarısız bir geri alma da yeniden denenmiyordu.
- **Kök neden:** Eski sürecin güvenlik duvarı betiği sürerken gözcü ikincisini başlatıyor, ilk ayarın yedeği siliniyordu. Temiz çıkış işareti geri almadan önce yazılıyordu.
- **Yapılan değişiklik:** Betikler makine genelinde tek tek çalışır. Geri alma beş saniyede bir yeniden denenir. Çıkış yalnız geri alma başarılıysa temiz sayılır. Sunucu ayarı değişirken internet arada açılmaz. Kurulum, kullanıcı onayladıktan sonra Perde'yi durdurur ve interneti dosyaları kopyalamadan önce geri açar.
- **Etkilenen dosyalar:** `policy.ps1`, `app.rs`, `watchdog.rs`, `ui.rs`, `installer/perde.iss`
- **Test sonucu:** `overlapping_runs_keep_the_original_setting` kilitsiz betikle kaldı, kilitle geçti. Çağrı sırasını denetleyen dört yeni test geçti.
- **Kalan riskler:** Oturum kapanırken Windows geri alma betiğini yarıda kesebilir; Perde sonraki açılışta düzeltir.

## 9. Arayüz, güncelleme ve kurulum (orta)

- **Sorun:** Perde ile birlikte siyah bir konsol penceresi açılıyor, İngilizce hata metinleri görünüyor, Gezgin yeniden başlayınca simge kayboluyor, güncelleme iki açılış istiyor, kurulum ve kaldırma interneti kapalı bırakabiliyordu.
- **Kök neden:** Bu durumlar ele alınmamıştı.
- **Yapılan değişiklik:** Pencere programı olarak derleme, Türkçe hata metinleri, simgenin yeniden eklenmesi, güncellemeden sonra yeniden başlatma, `--geri-al` komutu, kurulum programında önce durdurma sonra geri alma.
- **Etkilenen dosyalar:** `text.rs`, `app.rs`, `ui.rs`, `main.rs`, `lib.rs`, `installer/perde.iss`
- **Test sonucu:** Metin testleri geçti, kurulum programı yerelde derlendi.
- **Kalan riskler:** Kurulum ve kaldırma gerçek bilgisayarda çalıştırılmadı.

## Açık kalanlar

- Güvenlik duvarı betiği yaklaşık iki saniye sürer ve bu sırada pencere yanıt vermez.
- İlk ad çözümlemesi güvenli yoldan yapılamazsa sistemin çözümleyicisi kullanılır.
- Ek başlık taşıyan IPv6 paketleri tünele alınmaz.
- Çökme veya kopma engeli sırasında DNS sorguları Windows'un kendi izin kuralıyla dışarı çıkabilir.

## Canlı deneme — 31 Aralık 2026

Yayın derlemesi kurulmadan, yönetici yetkisiyle ve gerçek sunucuya karşı çalıştırıldı.

| Deneme | Sonuç |
|---|---|
| Bağlanma | Dış adres 6 saniye içinde sunucunun adresi oldu |
| DNS | UDP ve TCP yanıt aldı |
| 50 MB indirme / 20 MB yükleme | Tamamlandı: 7,5 sn / 12,1 sn |
| Tepsi menüsü, pencere, ikinci kopya | Beklendiği gibi, kapanma yok |
| Tünelin koparılması | Web dışarı sızmadı, 12 saniyede yeniden bağlandı |
| Uygulamanın öldürülmesi | Web 6 saniye içinde engelli, yeniden açınca bağlandı |
| Elle kesme | İnternet normale döndü, kurallar kalktı |
| Menüden çıkış | Süreç, kural ve yedek kalmadı |

Denenmeyenler: kurulum programının kendisi, oturum açılışında otomatik başlatma, çalışan sürümün kendini güncellemesi, uzun süreli kullanım.

# Perde 0.1.10 düzeltme kaydı

Sürüm: 0.1.10 (31 Aralık 2026). Yöntem kararı: ADR-0009.

## 1. Engel sırasında DNS ve bazı programlar dışarı çıkabiliyordu (kritik)

- **Sorun:** 0.1.9 canlı denemesinde internet kesikken DNS sorguları yanıt aldı.
- **Kök neden:** Engel, Windows Güvenlik Duvarı'nın varsayılan çıkış ayarıydı. Kendi izin kuralı olan programlar bu ayarın dışında kalıyordu. DNS istemcisi ve bu bilgisayarda 60 kadar mağaza uygulaması bu durumdaydı.
- **Yapılan değişiklik:** Engel, Windows Filtre Platformu'nda Perde'ye ait ayrı bir katmanda kurulur. Bu katmandaki engeli başka izin kuralı aşamaz. Sistem DNS'i de kapandığı için sunucu adresi iki güvenli DNS hizmetine aynı anda sorulur.
- **Etkilenen dosyalar:** `wfp.rs` (yeni), `killswitch.rs`, `tunnel.rs`
- **Test sonucu:** Engelin karar tablosu, her kuralın Windows alanları ve iki DNS hizmetinin davranışı birim testlerinde geçti. Kuralların Windows tarafından kabulü yönetici yetkisi ister; CI'da sınanır. Canlı denemede, bütün programlara izin veren bir güvenlik duvarı kuralı varken Perde çökertildi: web isteği ve iki ayrı DNS sorgusu yanıt almadı, bilgisayarın kendi içindeki bağlantılar çalıştı.
- **Kalan riskler:** Sanal makine ve WSL trafiği ölçülmedi. Çökmeden sonra bilgisayar yeniden başlatılırsa Perde açılana kadar engel yoktur.

## 2. Pencere bağlanırken donuyordu (yüksek)

- **Sorun:** Bağlanma, kesme ve yeniden bağlanma sırasında pencere 4–5 saniye yanıt vermiyordu.
- **Kök neden:** Her ayar değişikliği arayüzü bekleterek bir PowerShell betiği çalıştırıyordu.
- **Yapılan değişiklik:** Kurallar doğrudan sistem çağrısıyla değişir, PowerShell çalışmaz. Eski sürümden kalan güvenlik duvarı ayarı varsa arka planda geri alınır. Geri alınamazsa pencerede yazar ve başarılana kadar yinelenir.
- **Etkilenen dosyalar:** `killswitch.rs`, `policy.ps1`, `app.rs`, `lib.rs`
- **Test sonucu:** Eski ayarın geri alınması sahte bir güvenlik duvarıyla, yineleme ayrı bir testle geçti. Canlı denemede eski sürümün engeli bilerek bırakıldı; Perde 3,9 saniyede bağlandı ve ayarı geri aldı. Pencerenin en uzun bekleyişi 272 ms oldu (0.1.9'da 4–5 saniye). Elle kesmek 0,3, yeniden bağlanmak 1,1 saniye sürdü.
- **Kalan riskler:** 0.1.10 engel sırasında çöker ve üzerine 0.1.9 kurulursa kurallar bilgisayar yeniden başlayana kadar kalır.

## 3. Programın kendi simgesi yoktu (düşük)

- **Sorun:** Görev çubuğunda ve dosyada genel Windows simgesi, tepside kaba bir çizim görünüyordu.
- **Kök neden:** Programa simge ve sürüm bilgisi hiç eklenmemişti.
- **Yapılan değişiklik:** Perde simgesi çizildi; programa, pencereye, tepsiye ve kurulum dosyasına eklendi. Dosya özelliklerinde ad ve sürüm yazar.
- **Etkilenen dosyalar:** `perde.ico` (yeni), `build.rs`, `tray.rs`, `ui.rs`, `perde.iss`
- **Test sonucu:** Üretilen programın içinde simge ve sürüm bilgisi testle bulundu; Windows simgeyi dosyadan okudu.
- **Kalan riskler:** Bilinen yok.

## Yayın hattı ve açık kalanlar

Canlı denemede tünel koparılınca bağlantı 9 saniyede geri geldi, bu sürede sızıntı olmadı. Büyük bir indirme sürerken bir web isteği 5,7 saniye bekledi. İkisi de `docs/HIZ-PLANI.md` kapsamındadır. Kurulum dosyasının kendisi ve oturum açılışında başlama denenmedi.

Sürüm derlemesi artık Windows testleri geçmeden başlamaz. Önceden yalnız Linux kapısı şart koşuluyordu.

# Perde 0.1.11 düzeltme kaydı

Sürüm: 0.1.11 (31 Aralık 2026). Yöntem kararı: ADR-0010. Ölçümler: `docs/HIZ-PLANI.md`.

## 1. Büyük aktarım sürerken her şey bekliyordu (yüksek)

- **Sorun:** İndirme sürerken küçük bir web isteği 3,6 saniye, yükleme sürerken 6,8 saniye bekliyordu.
- **Kök neden:** Tek bağlantıda sıra vardı ama sınır yoktu. İki uçtaki kuyruklar ve yoldaki tamponlar megabaytlarca veriyle doluyor, sonra gelen her istek bunun arkasında kalıyordu.
- **Yapılan değişiklik:** Alan uç ne kadar veri aldığını bildirir, gönderen uç yolda yalnız gereken kadar veri tutar. Bağlantı açma ve DNS öne geçer.
- **Etkilenen dosyalar:** `perde-core/src/flow.rs` (yeni), `frame.rs`, `server.rs`, `tunnel.rs`
- **Test sonucu:** 70 ms gidiş dönüşlü taklit hatta indirme sırasında 4586 ms'den 188 ms'ye, yükleme sırasında 8101 ms'den 238 ms'ye indi; hız değişmedi. Gecikmesi oynayan hatta ilk sürüm hızı düşürüyordu; oynamayı ölçen denetimle hız korundu.
- **Kalan riskler:** Gerçek bir kablosuz hatta denenmedi, yalnız taklit edildi.

## 2. Her yeni bağlantı bir gidiş dönüş boşa bekliyordu (orta)

- **Sorun:** Sayfa açılışındaki her yeni bağlantı 60–70 ms geç başlıyordu.
- **Kök neden:** İstemci, sunucunun hedefe ulaştığını duymadan veri yollamıyordu. Sunucu da erken gelen veriyi vazgeçme sayıyordu.
- **Yapılan değişiklik:** İlk veri hemen yollanır, sunucu hedefe bağlanınca iletir. Hedefe ulaşılamazsa bağlantı kapanır ve eskisi gibi hata sayılır.
- **Etkilenen dosyalar:** `tunnel.rs`, `bridge.rs`, `server.rs`
- **Test sonucu:** Taklit hatta 141 ms'den 79 ms'ye indi. Bağımsız inceleme, hızlı başlayan bir yüklemenin takıldığını buldu; hata testle yakalanıp düzeltildi.
- **Kalan riskler:** Bilinen yok.

## 3. DNS önbelleği az iş görüyordu (orta)

- **Sorun:** Önbellek her yeniden bağlanmada sıfırlanıyordu. "Kayıt yok" yanıtlarını ve ek bilgi (EDNS) taşıyan sorguları hiç saklamıyordu. Aynı anda gelen aynı sorgular ayrı ayrı soruluyordu.
- **Yapılan değişiklik:** Önbellek program açık kaldıkça korunur, bu yanıtları da alan adının izin verdiği süre kadar saklar. Süresi dolmak üzere olan kayıt, kullanılınca arka planda yenilenir. Aynı sorgular tek sorguda birleşir. Sunucu, kaybolan DNS paketini bir kez daha yollar.
- **Etkilenen dosyalar:** `bridge.rs`, `app.rs`, `relay.rs`
- **Test sonucu:** Gerçek sunucu koduyla yapılan testte üç aynı sorgu ve yeniden bağlanmadan sonraki dördüncüsü DNS sunucusuna tek kez gitti.
- **Kalan riskler:** Windows'un kendi DNS önbelleği de olduğu için günlük kullanımdaki kazanç ölçülmedi.

## 4. Yanlış yazılan seçenek programı açıyordu (orta)

- **Sorun:** Tanınmayan bir seçenekle çalıştırılan program normal açılıyor, yönetici yetkisi alıp bağlanıyor ve oturum açma görevini kendi yerine yönlendiriyordu.
- **Yapılan değişiklik:** Tanınmayan seçenekte program hata yazıp çıkar.
- **Etkilenen dosyalar:** `main.rs`
- **Test sonucu:** Derlenen programla denendi; çıkış kodu 2, pencere açılmadı.
- **Kalan riskler:** Bilinen yok.

# Perde 0.1.12 düzeltme kaydı

Sürüm: 0.1.12 (31 Aralık 2026). Yöntem kararı: ADR-0011.

## 1. Kopan bağlantı geç geri geliyordu (yüksek)

- **Sorun:** Sunucu bağlantıyı kapatınca Perde en az 5 saniye bekliyordu. Hat sessizce ölürse web 65 saniyeye kadar çalışmıyordu.
- **Kök neden:** Her denemeden önce sabit 5 saniye bekleniyordu. Sunucudan ses gelmediği ancak 65 saniye sonra kopma sayılıyordu; yoklama da 20 saniyede bir gidiyordu. Yeniden bağlanırken sunucunun adresi her seferinde yeniden soruluyordu.
- **Yapılan değişiklik:** Sessizlik kısa sürede yoklanır, yanıt gelmezse eski bağlantı kapatılmadan ikincisi kurulur ve önce yanıt veren kullanılır. Kopan bağlantıda ilk deneme hemen yapılır. Sunucunun son çalışan adresi hatırlanır; adresler birbirini beklemeden denenir.
- **Etkilenen dosyalar:** `standby.rs` (yeni), `tunnel.rs`, `app.rs`, `capture.rs`, `lib.rs`, `speed.rs`
- **Test sonucu:** Taklit hatta ölen bağlantı 1,7 saniyede yenisiyle değişti. İnternet 6 saniye kesilip geri gelince 1,5 saniyede bağlandı. Veriyi yalnız geciktiren 2,5 saniyelik duraklamada açık bağlantı kopmadı. Bağımsız inceleme, kill switch kuralı uygulanamazsa geçişte trafiğin kısa süre açıkta kaldığını buldu; artık bu durumda yakalama durdurulmuyor. Yakalama filtresi WinDivert'in kendi değerlendiricisiyle sınandı: yalnız sunucuya giden yol açık.
- **Kalan riskler:** Gerçek uyku ve kablosuz ağ değişimi denenmedi. Paketlerin kaybolduğu 1,5 saniyeden uzun kesintide yeni bağlantı öne geçebilir ve indirmeler kopabilir.

## 2. Her bağlantı kurulurken yarım saniye boşa gidiyordu (orta)

- **Sorun:** Sunucuya bağlanmak 750–950 ms sürüyordu.
- **Kök neden:** İlk paket 32 küçük parçaya bölünür ve parçalar arasında 1 ms beklenir. Kullanılan zamanlayıcı Windows'ta en az 15 ms beklettiği için toplam yarım saniyeye çıkıyordu.
- **Yapılan değişiklik:** Bekleme gerçekten 1 ms sürüyor. Parçaların boyu ve sayısı aynı.
- **Etkilenen dosyalar:** `wire.rs`
- **Test sonucu:** Gerçek sunucuda ilk bağlantı 388–404 ms, yeniden bağlanma 301–331 ms.
- **Kalan riskler:** Bilinen yok.

## 3. Bağlantı kopunca indirmeler takılı kalıyordu (yüksek)

- **Sorun:** Tünel değiştiğinde ya da koptuğunda veri bekleyen uygulama bunu duymuyor, kendi süresi dolana kadar bekliyordu (canlı denemede 60 saniye).
- **Kök neden:** Trafik yakalama, uygulama bağlantıları kapanmadan durduruluyordu; kapanış paketleri uygulamaya ulaşamıyordu. 0.1.11 ve öncesinde de böyleydi.
- **Yapılan değişiklik:** Önce köprüdeki bağlantılar kapatılır, kapanış paketleri geçtikten sonra yakalama durur.
- **Etkilenen dosyalar:** `app.rs`
- **Test sonucu:** Canlı denemede indirme kopmayı yaklaşık 2 saniyede öğrendi. Pencere en çok 62 ms bekledi.
- **Kalan riskler:** Bilinen yok.

## 0.1.12 canlı denemesi (31 Aralık 2026, yönetici yetkisiyle)

Gerçek hatta, paketler WinDivert ile düşürülerek: aniden kapanan bağlantı 0,9 saniyede, ölen hat 2,2–2,3 saniyede yenilendi; 8 saniyelik internet kesintisinde hat geri geldikten 1 saniye sonra bağlandı. 0,5 ve 1 saniyelik kayıpta indirme sürdü, 1,5 ve 2,5 saniyelikte koptu. Hiçbir adımda sızıntı yok. Menüden çıkış temiz.

## 0.1.13 güvenlik taraması (31 Aralık 2026)

Kod, kurulum dosyası ve sunucu hizmeti baştan sona incelendi; 160 bağımlılıkta bilinen açık yok (OSV).

| No | Sorun (önem) | Kök neden | Değişiklik | Doğrulama | Kalan risk |
|---|---|---|---|---|---|
| 1 | Yönetici yetkisi olmayan bir program yönetici olabilirdi (yüksek) | Kurulum kullanıcıya özel ya da seçilen klasöre yapılabiliyordu; oturum açma görevi o dosyayı yönetici olarak başlatıyordu | Kurulum yalnız yönetici + `Program Files`; başka yeri gösteren eski görev silinir ve kullanıcıya söylenir; kurulum görevi kurulu programa çevirir | `a_task_that_starts_a_replaceable_program_is_recognised`; yayım şartı: `kurulum-denemesi.ps1` | Eski kopya başka klasörde durur; elle açılırsa koruma güvencesi yoktur |
| 2 | Koruma dışarıdan kapatılabilir, trafik başka sunucuya yöneltilebilirdi (yüksek) | Durum dosyaları her programın yazabildiği `ProgramData` içindeydi; sunucu adresi ve koruma anahtarı yalnız `%APPDATA%` dosyasındaydı | Durum dosyaları ve ayarların bir kopyası program klasöründe (`settings.json`, anahtarsız); bağlantı noktası üzerinden yazılmaz | `a_changed_user_file_cannot_move_or_disarm_an_installed_perde`, `settings_are_not_written_through_a_link`; canlı deneme (aşağıda) | Yönetici yetkili program korumayı kapatabilir; kullanıcının programları Perde'nin bağlanmasını ya da açılmasını engelleyebilir (pencere bunu söyler) |
| 3 | Yönetici yetkisiyle yazılan güncelleme dosyaları yönlendirilebilirdi (orta) | Hazırlık klasörü `%LOCALAPPDATA%` içindeydi | `update.rs`: klasör programın yanında | Birim testleri | Bilinen yok |
| 4 | Aracı konumundaki biri şifreleme anahtarını yeniden kullandırabilirdi (yüksek) | Oturum anahtarı yalnız sunucunun rastgele değerinden türetiliyordu | Sunucu istemcinin rastgele değerini anahtarlara katar (0.1.13), istemci gönderir (0.1.14, ADR-0012) | `keys_include_the_client_nonce`, `a_relay_that_cannot_take_our_nonce_is_refused` | 0.1.13 ve öncesi istemciler eski biçimi kullanır |
| 5 | Anahtarsız biri sunucunun belleğini doldurabilirdi (orta) | Kimlik doğrulanmadan 64 MiB'lık ileti kabul ediliyordu; hizmetin bellek sınırı yoktu | `server.rs` ileti sınırı; hizmet dosyasında yetki ve bellek sınırı | `an_oversized_message_is_refused_at_once`; yayım şartı: gerçek systemd denemesi | Bağlantı sayısı sınırı yok |
| 6 | Yönetici yetkisiyle çağrılan araçların yolu kullanıcı değişkenlerine bağlıydı (orta) | PowerShell `SystemRoot`, `schtasks` yalın ad ile çağrılıyordu | `paths.rs`: yollar Windows'tan alınır | `windows_names_its_own_folders` | Bilinen yok |
| 7 | İndirilen denetim aracı doğrulanmıyordu (düşük) | CI yalnız adresten indiriyordu | SHA-256 sabitlendi | Yayın hattı | Bilinen yok |

Canlı deneme (31 Aralık 2026, yönetici yetkisiyle, taşınabilir kopya): bağlantı 1,3 saniyede kuruldu. Eski klasöre sahte durdurma işareti konup istemci öldürüldü; altı denemede sızıntı yok, web ve DNS kapalı kaldı. Elle kesme, yeniden bağlanma ve menüden çıkış temiz; oturum açma görevi ve güvenlik duvarı değişmedi.

0.1.14 yayımlanmadan önce aynı deneme yeni el sıkışmayla, canlıdaki 0.1.13 sunucusuna karşı yinelendi (1 Ocak 2027): bağlantı 1,1 saniyede kuruldu, sızıntı yok, çıkış temiz.

GitHub deposunda gizli anahtar taraması ve gönderim koruması açıldı (31 Aralık 2026).

# Perde 0.1.15 düzeltme kaydı

Sürüm: 0.1.15 (1 Ocak 2027).

## 1. Pencere eski bir çerçeve sayısı gösteriyordu (düşük)

- **Sorun:** Bağlıyken pencerenin ikinci satırındaki çerçeve sayısı pencere açık kaldıkça değişmiyordu; kurulumdan sonra "0 çerçeve" yazıyordu.
- **Kök neden:** Pencere yalnız bağlantı durumu değişince yeniden çiziliyor, sayı ise sürekli artıyor.
- **Yapılan değişiklik:** Sayı kaldırıldı. Satırda sunucu adı ve TLS sürümü kalır; sürüm "TLS 1.3" diye yazılır.
- **Etkilenen dosyalar:** `app.rs`
- **Test sonucu:** `the_connected_line_names_the_server_and_the_tls_version_only` eski kodla kaldı, yenisiyle geçti.
- **Kalan riskler:** Bilinen yok.

# Perde 0.1.16 düzeltme kaydı

Sürüm: 0.1.16 (1 Ocak 2027). Yöntem kararı: ADR-0013.

## 1. Yeni sürüm bir iki gün geç kuruluyordu (orta)

- **Sorun:** Perde yeni sürümü günde bir kez denetliyor, indirdiğini ancak bir sonraki açılışta kuruyordu.
- **Kök neden:** Güncelleme yalnız açılışta uygulanacak biçimde yazılmıştı.
- **Yapılan değişiklik:** Beş dakikada bir denetlenir, indirilen sürüm hemen kurulur ve Perde kendini yeniden başlatır. Koruma engeli yeni süreç bağlanana kadar kalır. Yeni süreç açılamazsa eski dosyalar geri konur, koruma kuralları yeniden yazılır ve eski sürüm sürer. Dosyaları değiştirmeyen bir sürüm yeniden başlatma istemez.
- **Etkilenen dosyalar:** `update.rs`, `app.rs`, `ui.rs`, `lib.rs`, `main.rs`, `handover.rs` (yeni), `killswitch.rs`, `tray.rs`
- **Test sonucu:** `a_new_release_is_noticed_within_minutes` ve `a_release_with_the_same_files_asks_for_no_restart` eski kodla kaldı, yenisiyle geçti. Devir sırasında engelin kalması, açılamayan sürümde engelin yeniden yazılması ve dosyaların geri konması ayrı testlerle geçti.
- **Kalan riskler:** Güncelleme anında bağlantı birkaç saniye kesilir; süren indirme ve görüşmeler kopabilir. Windows'un kurulu uygulamalar listesindeki sürüm numarası eski kalır.

# Perde 0.1.18 düzeltme kaydı

Sürüm: 0.1.18 (1 Ocak 2027).

## 1. Kurulum dosyası yükseltmede yarıda kalıyordu (yüksek)

- **Sorun:** Perde bağlandıktan sonra çalıştırılan kurulum "Erişim engellendi" hatasıyla duruyordu. 0.1.17 kurulurken gerçek bilgisayarda görüldü (çıkış kodu 5).
- **Kök neden:** Windows, Perde kapansa da `WinDivert64.sys` sürücüsünü yüklü ve dosyasını kilitli tutar. Kurulum, içeriği aynı olan bu dosyayı yine de değiştirmeye çalışıyordu. Yayın hattında tünel kurulmadığı için sürücü yüklenmiyor, hata görünmüyordu.
- **Yapılan değişiklik:** Kurulu sürücünün özeti paketteki dosyayla aynıysa dosyaya dokunulmaz.
- **Etkilenen dosyalar:** `installer/perde.iss`, `scripts/kurulum-denemesi.ps1`
- **Test sonucu:** Aynı kuralla derlenen küçük bir kurulumda kilitli dosya eski hâlde 5, yeni hâlde 0 koduyla bitti; farklı ve eksik dosya doğru kuruldu. `kurulum-denemesi.ps1` yükseltmeyi artık kilitli sürücü dosyasıyla yapar.
- **Kalan riskler:** İleride sürücünün kendisi değişirse dosya yine kilitli olabilir; o sürümde ayrıca ele alınmalıdır.

# Perde 0.1.19 düzeltme kaydı

Sürüm: 0.1.19 (1 Ocak 2027).

## 1. Sunucunun kapattığı bağlantılar takılıyordu (kritik)

- **Sorun:** Yanıttan hemen sonra kapanan bağlantılarda uygulama veriyi alamadan bekliyordu. Gerçek bilgisayarda `Connection: close` ile yapılan 80 istekten 50'si 5 saniyede yanıt almadı. `--hiz` ölçümü de bu yüzden ilk adımda takılıyordu.
- **Kök neden:** Köprü işini bitirince bağlantının adres kaydını hemen siliyordu. Son veri ve kapanış paketi o sırada hâlâ geri dönüş yolundaydı; kaydı bulamayınca özgün adresleri geri konmadan gidiyor, uygulama onları tanımıyordu.
- **Yapılan değişiklik:** Biten bağlantının kaydı 60 saniye daha durur. Aynı bağlantı noktası aynı adrese hemen yeniden kullanılabilir.
- **Etkilenen dosyalar:** `bridge.rs`
- **Test sonucu:** `a_finished_connection_stays_known_until_its_packets_are_through` ve `connections_that_are_over_make_room` geçti.
- **Kalan riskler:** Bilinen yok.

## 2. Paket başına gereksiz iş (düşük)

- **Sorun:** Her pakette bellek ayrılıyor, adres yazıya çevrilip geri okunuyor, veri birkaç kez kopyalanıyordu.
- **Yapılan değişiklik:** Paket okunduğu yerde işlenir, adres sayı olarak tutulur, şifreleme doğrudan iletinin içine yazar. İletinin biçimi değişmedi; eski sürümün ürettiği özetle sınanır.
- **Etkilenen dosyalar:** `capture.rs`, `bridge.rs`, `crypto.rs`, `frame.rs`, `tunnel.rs`
- **Test sonucu:** 1500 baytlık pakette giden yol 319 → 177 ns, dönen yol 234 → 131 ns; 32 KB çerçevenin şifrelenip açılması 62 → 54 µs (Linux, yayın derlemesi). `checksum_matches_the_definition` ve `sealed_bytes_stay_the_same` geçti.
- **Kalan riskler:** Bilinen yok. Kazanç işlemci yükündedir; 50 Mbit/s hatta indirme hızını değiştirmesi beklenmez.

# Perde 0.1.20 düzeltme kaydı

Sürüm: 0.1.20 (1 Ocak 2027). Ölçümler: `docs/HIZ-PLANI.md`.

## 1. Büyük aktarım küçük istekleri gereğinden uzun bekletiyordu (orta)

- **Sorun:** Aktarım sürerken DNS yanıtı 60 ms'den 180–190 ms'ye çıkıyordu; hattın kendisi bunun yaklaşık 30 ms'sini ekliyor.
- **Kök neden:** Akış denetimi kuyrukta 60 ms beklemeye izin veriyordu.
- **Yapılan değişiklik:** Sınır 40 ms oldu. 30 ms gerçek hatta daha iyiydi, ama gecikmesi 120 ms oynayan hattı sınayan testi geçemedi. Oynama payını 4 yerine 6 katına çıkarmak kazancın çoğunu geri aldı.
- **Etkilenen dosyalar:** `crates/perde-core/src/flow.rs`
- **Test sonucu:** Gerçek hatta 60 ms ile web 229, DNS 179 ms; 30 ms ile 194 ve 148 ms ölçüldü, hız aynı. 40 ms değeri gerçek hatta ayrıca ölçülmedi. 40 dalgalanma dizisiyle benzetimde hız: 80 ms oynamada en az %98, 120 ms oynamada ortanca %95, en kötü %71 (60 ms sınırında %93).
- **Kalan riskler:** Gecikmesi 120 ms oynayan çok bozuk bir hatta aktarım yavaşlayabilir.

## 2. Her bağlantıda sertifika yeniden gönderiliyordu (düşük)

- **Yapılan değişiklik:** TLS ayarı program boyunca ortak kullanılır; sunucu önceki oturumu tanır.
- **Etkilenen dosyalar:** `tunnel.rs`
- **Test sonucu:** Yeniden bağlanmada TLS adımı ortanca 130 → 119 ms (40'ar deneme).
- **Kalan riskler:** Bilinen yok.

# Perde 0.1.21 düzeltme kaydı

Sürüm: 0.1.21 (1 Ocak 2027). Yöntem kararı: ADR-0014.

## 1. DNS sorgularını Cloudflare görüyordu (orta)

- **Sorun:** Sunucu sorguları şifresiz olarak 1.1.1.1'e soruyordu.
- **Yapılan değişiklik:** Sunucuda Unbound, yalnız o çalışmıyorken Quad9 (TLS). İzleme adları engellenir.
- **Etkilenen dosyalar:** `relay.rs`, `server.rs`, `deploy/`
- **Test sonucu:** 60 adın hepsi hatasız çözüldü; ilk sorgu ortanca 35–40 ms, tekrar en çok 0,1 ms (1.1.1.1: 4–5 ms). Bozuk DNSSEC imzası reddedildi. CNAME ardına saklanan izleyiciler engellendi. `the_fallback_is_asked_only_while_the_resolver_is_not_running` geçti.
- **Kalan riskler:** Liste bir siteyi bozabilir. Alan adı sunucularına giden sorgular çoğunlukla şifresizdir.

## 2. Tünelin adı ağda okunabiliyordu (orta)

- **Sorun:** Ad yalnız küçük parçalara bölünüyordu; parçaları birleştiren bir aygıt okuyabilirdi.
- **Yapılan değişiklik:** Ad ECH ile şifrelenir.
- **Etkilenen dosyalar:** `tunnel.rs`
- **Test sonucu:** Gerçek hatta ilk pakette ad yok, yalnız `cloudflare-ech.com` var. Geçersiz anahtarda yenisi alındı, ECH kapatılınca eski yöntemle bağlanıldı. Bağlantı süresi 332–412 ms, program açıldıktan sonraki ilk bağlantı 626 ms.
- **Kalan riskler:** ECH kullanılamazsa ad eskisi gibi parçalı gider.

## Perde dışında yapılan

Tarayıcılar WebRTC ile ev adresini gösteriyordu; bu trafik (UDP) Perde'nin kapsamı dışında. Bilgisayarda Chrome'a `WebRtcIPHandling=disable_non_proxied_udp` ilkesi, Edge'e DNS dışındaki UDP'yi kapatan "Edge WebRTC ev adresi sizintisi" güvenlik duvarı kuralı eklendi. İki tarayıcıda da ev adresi artık görünmüyor. Tarayıcıdaki görüntülü görüşmeler bu yüzden TCP'ye düşer ya da kurulamaz. Diğer programların UDP trafiği doğrudan çıkmaya devam eder.

# Perde 0.1.22 düzeltme kaydı

Sürüm: 0.1.22 (1 Ocak 2027). Ayrıntı: ADR-0014, "0.1.22 ekleri".

## 1. Çözücü yeniden başlayınca ve kısa ömürlü adlarda yavaştı (orta)

- **Sorun:** 0.1.21 için yazılan 35–40 ms, önbelleği kısmen dolu çözücünün değeriydi. Yeni başlamış çözücüde ortanca 88 ms, en yavaş 350 ms ölçüldü.
- **Yapılan değişiklik:** 50 ms sınırı ve üç günlük yedek yanıt, hızlı sunucuların seçilmesi, yeniden başlamada korunan önbellek, üç saatte bir ısıtma.
- **Etkilenen dosyalar:** `deploy/`
- **Test sonucu:** Yan yana ölçüm `docs/HIZ-PLANI.md` içinde; 60 adda hata yok. Yeniden başlatmadan önce 27 ms süren ad, sonra 0 ms.
- **Kalan riskler:** Adresi yeni değişmiş bir site kısa süre eski adresle denenebilir. `cache-min-ttl` alan sahibinin istediğinden uzun saklar (en çok 2 dakika).

## 2. Google açılışta ev adresini ve tünelin adını görüyordu (düşük)

- **Sorun:** Tünelin adı her açılışta Cloudflare ile Google'a aynı anda soruluyordu.
- **Yapılan değişiklik:** Google yalnız Cloudflare 400 ms içinde yanıt vermezse sorulur.
- **Etkilenen dosyalar:** `tunnel.rs`
- **Test sonucu:** `the_second_dns_service_is_asked_only_when_the_first_is_late` geçti.
- **Kalan riskler:** Cloudflare yavaşsa Google yine sorulur; Cloudflare'e ulaşılamıyorsa açılış 0,4 saniye uzar.

## 3. Çözücünün yetkileri genişti (düşük)

- **Yapılan değişiklik:** Servis yalnız gereken klasörlere yazar, bellek dökümü almaz; ev ağı adresi döndüren adlar ayıklanır.
- **Test sonucu:** Çözücü kısıtlarla açıldı; 192.168.1.1 döndüren bir ad boş yanıt aldı, DNSSEC'i bozuk ad reddedildi.
