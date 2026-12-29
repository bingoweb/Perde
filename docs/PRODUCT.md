# Perde — Ürün belgesi

> Bu belge ürünün neden var olduğunu ve neyi yapıp neyi yapmayacağını anlatır. Karar sahibi kullanıcıdır; belgeyi Claude yazar ve günceller. Kartlar bu belgeye dayanır, belgeyle çelişen kart yazılmaz.

## 1. Amaç

Taylan'ın evindeki MSI Windows 11 bilgisayarında çalışan Perde, internet sağlayıcısının derin paket incelemesiyle trafiği izlemesini ve engellemesini önler. Bilgisayardaki tüm uygulamaların web (TCP 80/443) ve DNS trafiği, VPS'te çalışan `perde-relay`e kurulan TLS 1.3 tünelinden geçer; ISS yalnızca VPS'e giden sıradan bir TLS bağlantısı görür. Tek kullanıcı içindir, tek tıkla bağlanır ve açılışta kendiliğinden devreye girer.

Tek paragraf: ürün hangi sorunu çözer, kimin için, neden şimdi?

## 2. Kullanıcılar ve durumlar

| Kullanıcı | Bağlam (nerede, hangi cihazda, ne kadar zamanı var) | Ulaşmak istediği sonuç |
|---|---|---|
| <kullanıcı türü> | <durum> | <sonuç> |

Her kullanıcı için tipik bir gün ya da senaryo yazılır; belirsiz "herkes" kullanıcı sayılmaz.

## 3. Başarı cümlesi

> <Ürün başarılı olduğunda kullanıcı şunu yapabiliyor olacak: …>

Tek cümle, ölçülebilir ya da gözle doğrulanabilir olmalıdır.

## 4. Olmazsa olmazlar

1. <Olmazsa ürünün anlamı kalmayan özellik ya da nitelik>
2. <…>

Her madde için kabul ölçütü ve ilgili kart numarası eklenir.

## 5. Bilinçli olarak yapılmayacaklar

- <Akla gelen ama bilerek dışarıda bırakılan özellik> — gerekçesi: <…>

Bu liste kapsamın kaymasını önler; buradaki bir şey için kart yazılmaz, istenirse önce bu belge değişir.

## 6. Veri ve gizlilik

- Hangi veriler toplanır, nerede saklanır, ne kadar süre tutulur?
- Kişisel veri var mı? Çocuklara ait veri var mı? (Varsa en aza indirme ilkesi ve yasal dayanak yazılır.)
- Gizli anahtarlar, kimlik bilgileri ve kullanıcı verisi depoya girmez.
- Üçüncü taraf hizmetlere giden veri: <hangi hizmet, hangi veri, neden>

## 7. Kısıtlar

- Platformlar ve cihazlar: <…>
- Başarım ve çevrimdışı çalışma: <…>
- Bütçe, lisans ve bağımlılık sınırları: <…>
- Erişilebilirlik ve dil: yalnızca doğru ve sade Türkçe; <ek gereksinimler>

## 8. Riskler ve varsayımlar

| Madde | Tür (risk / varsayım) | Doğru çıkmazsa ne olur? | Nasıl sınanır? |
|---|---|---|---|
| <…> | <…> | <…> | <…> |
