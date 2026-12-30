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
