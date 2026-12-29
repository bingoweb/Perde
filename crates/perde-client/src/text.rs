//! Every user-visible string of the client lives here (Turkish, copied from the card).

/// Product name shown in the title bar and tray tooltip.
pub const APP_NAME: &str = perde_core::APP_NAME;

/// Status shown while the tunnel is not connected.
pub const STATUS_DISCONNECTED: &str = "Bağlı değil";

/// Primary button label.
pub const BUTTON_CONNECT: &str = "Bağlan";

/// Tray menu item that opens the window.
pub const TRAY_SHOW: &str = "Pencereyi aç";

/// Tray menu item that exits the application.
pub const TRAY_EXIT: &str = "Çıkış";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_turkish_and_not_empty() {
        assert_eq!(APP_NAME, "Perde");
        assert_eq!(STATUS_DISCONNECTED, "Bağlı değil");
        assert_eq!(BUTTON_CONNECT, "Bağlan");
        assert!(!TRAY_SHOW.is_empty() && !TRAY_EXIT.is_empty());
    }
}
