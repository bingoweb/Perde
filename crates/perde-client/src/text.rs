//! Every user-visible string of the client lives here (Turkish, copied from the card).

/// Product name shown in the title bar and tray tooltip.
pub const APP_NAME: &str = perde_core::APP_NAME;

/// Windows itself and its services, in the list of programs.
pub const WINDOWS: &str = "Windows";

/// Title of the notice about the quota of the server.
pub const QUOTA_TITLE: &str = "Sunucu kotası azalıyor";

/// What the notice says.
#[must_use]
pub fn quota_notice(percent: u64) -> String {
    if percent >= 100 {
        "Sunucunun aylık kotası doldu. İnternetin ay sonuna kadar yavaşlayabilir.".to_owned()
    } else {
        format!("Sunucunun aylık kotasının %{percent} kadarı kullanıldı.")
    }
}

/// Status shown while the tunnel is not connected.
pub const STATUS_DISCONNECTED: &str = "Bağlı değil";

/// Status shown while the tunnel is being established.
pub const STATUS_CONNECTING: &str = "Bağlanıyor…";

/// Status shown while the tunnel is connected.
pub const STATUS_CONNECTED: &str = "Bağlı";

/// Status shown when the tunnel could not be established.
pub const STATUS_ERROR: &str = "Bağlantı kurulamadı";

/// Primary button label while disconnected.
pub const BUTTON_CONNECT: &str = "Bağlan";

/// Primary button label while connected.
pub const BUTTON_DISCONNECT: &str = "Bağlantıyı kes";

/// Secondary button label that opens the settings screen.
pub const BUTTON_SETTINGS: &str = "Ayarlar";

/// Settings label for the tunnel server address field.
pub const LABEL_SERVER_URL: &str = "Sunucu adresi";

/// Settings label for the tunnel token field.
pub const LABEL_TOKEN: &str = "Tünel anahtarı";

/// Settings button that saves the form.
pub const BUTTON_SAVE: &str = "Kaydet";

/// Settings button that leaves the form without saving.
pub const BUTTON_CANCEL: &str = "Vazgeç";

/// Tray menu item that opens the window.
pub const TRAY_SHOW: &str = "Pencereyi aç";

/// Tray menu item that exits the application.
pub const TRAY_EXIT: &str = "Çıkış";

/// Tray tooltip while the tunnel is connected.
pub const TOOLTIP_CONNECTED: &str = "Perde — Bağlı";

/// Tray tooltip while the tunnel is not connected.
pub const TOOLTIP_DISCONNECTED: &str = "Perde — Bağlı değil";

/// Settings checkbox: block outbound traffic while the tunnel is down.
pub const LABEL_KILL_SWITCH: &str = "Bağlantı düşünce interneti kes";

/// Settings checkbox: start Perde with Windows at logon.
pub const LABEL_AUTO_START: &str = "Windows açılışında başlat";

/// Validation error for the server address field.
pub const ERROR_SERVER_URL: &str = "Sunucu adresi geçersiz.";

/// Validation error for the token field.
pub const ERROR_TOKEN_EMPTY: &str = "Tünel anahtarı boş olamaz.";

pub const ERROR_SAVE: &str = "Ayarlar kaydedilemedi.";
pub const ERROR_STARTUP: &str = "Otomatik başlatma ayarı uygulanamadı.";
/// Shown when the program does not run from where it was installed.
pub const ERROR_STARTUP_PORTABLE: &str = "Otomatik başlatma yalnız kurulu Perde'de açılabilir.";
pub const ERROR_STARTUP_MOVED: &str =
    "Perde bu klasörden kendiliğinden açılamaz. Güncel kurulum dosyasıyla Perde'yi yeniden kur.";
pub const ERROR_ALREADY_RUNNING: &str =
    "Perde açılamadı: başka bir kopyası yanıt vermiyor. Bilgisayarı yeniden başlatıp dene.";
pub const ERROR_POLICY: &str = "Güvenlik duvarı ayarları doğrulanamadı.";
pub const ERROR_CAPTURE: &str = "Trafik yakalama başlatılamadı.";
/// The local bridge port could not be opened.
pub const ERROR_BRIDGE: &str = "Yerel köprü açılamadı";
/// The WinDivert driver could not be opened.
pub const ERROR_WINDIVERT: &str = "WinDivert başlatılamadı";
pub const ERROR_LOST: &str = "Bağlantı kesildi. Yeniden deneniyor.";
/// Connected, but packets stopped moving.
pub const ERROR_TRAFFIC: &str = "Trafik aktarımı durdu. Yeniden deneniyor.";
/// The settings form was never filled in.
pub const ERROR_CONFIG: &str = "Ayarlar'dan sunucu adresini ve anahtarı gir.";
/// The relay could not be reached at all.
pub const ERROR_UNREACHABLE: &str = "Sunucuya ulaşılamadı. İnternetini denetle.";
/// The encrypted connection was refused or tampered with.
pub const ERROR_TLS: &str = "Sunucuyla güvenli bağlantı kurulamadı.";
/// The relay refused the token.
pub const ERROR_AUTH: &str = "Tünel anahtarı kabul edilmedi. Ayarlar'dan düzelt.";
/// The relay answered with something this version does not understand.
pub const ERROR_PROTOCOL: &str = "Sunucudan beklenmeyen bir yanıt geldi.";
pub const ERROR_UPDATE: &str = "Güncelleme uygulanamadı.";
/// Asked by the program itself before a protection is switched off on the screen.
pub const CONFIRM_KILL_SWITCH: &str =
    "Bağlantı koparsa internet açık kalacak ve korunmayacak. Bu korumayı kapatmak istiyor musun?";
pub const CONFIRM_AUTO_START: &str =
    "Perde, Windows açılınca kendiliğinden başlamayacak. Kapatmak istiyor musun?";

/// A short error line with the operating system's error code.
#[must_use]
pub fn with_os_code(message: &str, code: Option<i32>) -> String {
    match code {
        Some(code) => format!("{message} (hata kodu {code})."),
        None => format!("{message}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_lines_carry_the_os_code() {
        assert_eq!(
            with_os_code(ERROR_WINDIVERT, Some(5)),
            "WinDivert başlatılamadı (hata kodu 5)."
        );
        assert_eq!(
            with_os_code(ERROR_BRIDGE, Some(10013)),
            "Yerel köprü açılamadı (hata kodu 10013)."
        );
        assert_eq!(with_os_code(ERROR_BRIDGE, None), "Yerel köprü açılamadı.");
    }

    #[test]
    fn strings_are_turkish_and_not_empty() {
        assert_eq!(APP_NAME, "Perde");
        assert_eq!(STATUS_DISCONNECTED, "Bağlı değil");
        assert_eq!(STATUS_CONNECTING, "Bağlanıyor…");
        assert_eq!(STATUS_CONNECTED, "Bağlı");
        assert_eq!(STATUS_ERROR, "Bağlantı kurulamadı");
        assert_eq!(BUTTON_CONNECT, "Bağlan");
        assert_eq!(BUTTON_DISCONNECT, "Bağlantıyı kes");
        assert_eq!(BUTTON_SETTINGS, "Ayarlar");
        assert_eq!(LABEL_SERVER_URL, "Sunucu adresi");
        assert_eq!(LABEL_TOKEN, "Tünel anahtarı");
        assert_eq!(BUTTON_SAVE, "Kaydet");
        assert_eq!(BUTTON_CANCEL, "Vazgeç");
        assert_eq!(TRAY_SHOW, "Pencereyi aç");
        assert_eq!(TRAY_EXIT, "Çıkış");
        assert_eq!(TOOLTIP_CONNECTED, "Perde — Bağlı");
        assert_eq!(TOOLTIP_DISCONNECTED, "Perde — Bağlı değil");
        assert_eq!(LABEL_KILL_SWITCH, "Bağlantı düşünce interneti kes");
        assert_eq!(LABEL_AUTO_START, "Windows açılışında başlat");
        assert_eq!(ERROR_SERVER_URL, "Sunucu adresi geçersiz.");
        assert_eq!(ERROR_TOKEN_EMPTY, "Tünel anahtarı boş olamaz.");
    }
}
