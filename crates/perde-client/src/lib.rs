//! Perde Windows client library.

pub mod app;
pub mod auth;
pub mod autostart;
pub mod bridge;
pub mod capture;
pub mod config;
pub mod killswitch;
pub mod model;
pub mod text;
pub mod tunnel;

#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod ui;

/// Client-area width of the main window in logical pixels (docs/DESIGN.md).
pub const WINDOW_WIDTH: i32 = 380;
/// Client-area height of the main window in logical pixels (docs/DESIGN.md).
pub const WINDOW_HEIGHT: i32 = 230;
/// Horizontal padding of the content.
pub const MARGIN: i32 = 24;
/// Height of the primary button.
pub const BUTTON_HEIGHT: i32 = 40;

/// Start the desktop application and block until it exits.
#[cfg(windows)]
pub fn run() {
    ui::run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_constants_follow_design() {
        assert_eq!((WINDOW_WIDTH, WINDOW_HEIGHT), (380, 230));
        assert_eq!(MARGIN, 24);
        assert_eq!(BUTTON_HEIGHT, 40);
        let width = WINDOW_WIDTH;
        let height = WINDOW_HEIGHT;
        let margin = MARGIN;
        let button = BUTTON_HEIGHT;
        assert!(width > 2 * margin);
        assert!(height > button + 2 * margin);
    }
}
