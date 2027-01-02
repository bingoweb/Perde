// Every text of the screen. The rest of the program keeps its own in src/text.rs.
export const TEXT = {
  nav: { protection: 'Koruma', sides: 'Görünen', activity: 'Etkinlik', settings: 'Ayarlar' },
  state: {
    on: ['İnternetin korunuyor', 'İnternet sağlayıcın girdiğin siteleri göremiyor.', 'Korumayı kapat'],
    wait: ['Koruma açılıyor', 'Birkaç saniye sürer.', 'Vazgeç'],
    lost: ['Bağlantı koptu', 'Güvenliğin için internet durduruldu. Perde yeniden bağlanıyor.', 'Korumayı kapat'],
    off: ['Korunmuyorsun', 'İnternet sağlayıcın girdiğin siteleri görebilir.', 'Korumayı aç'],
  },
  lostOpen: 'İnternet açık ama korunmuyor. Perde yeniden bağlanıyor.',
  home: 'Sen',
  server: 'Perde sunucun',
  place: 'İnternetteki konumun',
  ownPlace: 'Kendi konumun',
  since: 'Kesintisiz koruma',
  underMinute: '1 dakikadan az',
  hour: 'sa',
  minute: 'dk',
  day: 'gün',
  second: 'sn',
  speed: 'İnternet kullanımı, son 1 dakika',
  down: 'İndirme',
  up: 'Yükleme',
  minuteAgo: '1 dakika önce',
  now: 'Şimdi',
  today: 'Bugün',
  downloaded: 'İndirilen',
  uploaded: 'Gönderilen',
  blocked: 'Engellenen izleyici',
  last24: 'Son 24 saatteki koruma',
  legend: { on: 'Korundu', lost: 'Kopma oldu', off: 'Kapalıydı', none: 'Kayıt yok' },
  sides: {
    title: 'Sağlayıcının gözünden',
    meaning: 'Aynı trafik, iki bakış. İkisi de şu anda bilgisayarından ölçülüyor, hiçbir yere kaydedilmiyor.',
    seen: 'Sağlayıcın bunu görüyor',
    real: 'Aslında olan bu',
    names: 'Gördüğü site adı',
    peers: 'Gördüğü adres',
    sites: 'Bağlanılan site',
    links: 'Açık bağlantı',
    sample: 'Yakaladığı veri',
    tunnel: 'Perde tüneli',
    outside: 'Perde’nin taşımadığı program',
    direct: 'doğrudan bağlantı',
    open: 'adı açıkta',
    unnamed: 'Adı bilinmeyen bağlantı',
    quiet: 'Şu anda veri akmıyor. Bir site aç, burada belirsin.',
    off: 'Koruma kapalı. Perde trafiğini taşımadığı için burası boş; soldaki her şey açıkta.',
    failed: 'Ağ kartı dinlenemedi. Perde’yi yeniden başlatmayı dene.',
    axis: 'Son 30 saniye. Çizginin üstü indirme, altı yükleme.',
  },
  activity: 'Son 7 gün',
  weekData: 'Kullanılan internet, GB',
  noDay: '–',
  events: 'Son olanlar',
  noEvents: 'Henüz kayıt yok.',
  event: {
    on: () => 'Koruma açıldı.',
    off: () => 'Korumayı kapattın.',
    lost: () => 'Bağlantı koptu.',
    back: (note) => `Bağlantı ${duration(Number(note))} sonra geri geldi.`,
    updated: (note) => `Perde ${note} sürümüne güncellendi.`,
  },
  settings: 'Ayarlar',
  kill: ['Bağlantı koparsa interneti durdur', 'Koruma geri gelene kadar hiçbir şey açıkta gönderilmez.'],
  auto: ['Windows açılınca başlat', 'Perde kendiliğinden bağlanır.'],
  form: ['Sunucu bilgileri', 'Günlük kullanımda değiştirmen gerekmez.', 'Aç'],
  version: (number) => `Perde ${number}. Yeni sürümler kendiliğinden kurulur.`,
  sources: 'Dünya ve gece ışıkları: NASA. Sınırlar: Natural Earth.',
  clouds: (time) => `Bulutlar EUMETSAT verisinden düzenlendi, alındığı saat: ${time}.`,
};

/** "3 sa 12 dk": no more than two units. */
export function duration(seconds) {
  const s = Math.max(0, Math.floor(seconds));
  if (s < 60) return `${s} ${TEXT.second}`;
  const minutes = Math.floor(s / 60);
  if (minutes < 60) return `${minutes} ${TEXT.minute}`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} ${TEXT.hour} ${minutes % 60} ${TEXT.minute}`;
  return `${Math.floor(hours / 24)} ${TEXT.day} ${hours % 24} ${TEXT.hour}`;
}
