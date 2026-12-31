//! The built program itself: what Windows shows and how it starts.
#![cfg(all(windows, target_env = "msvc"))]

/// It must not open the window, ask for rights or connect.
#[test]
fn an_unknown_option_is_refused() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_perde-client"))
        .arg("--yok-boyle")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--yok-boyle"));
}

#[test]
fn program_has_a_name_an_icon_and_no_console() {
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_perde-client")).unwrap();
    let contains = |text: &str| {
        let needle: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        bytes.windows(needle.len()).any(|part| part == needle)
    };
    assert!(contains("VS_VERSION_INFO"));
    assert!(contains(env!("CARGO_PKG_VERSION")));
    // The largest image of the icon is embedded byte for byte.
    let icon = include_bytes!("../resources/perde.ico");
    let image = &icon[icon.len() - 4096..];
    assert!(bytes.windows(image.len()).any(|part| part == image));
    // Subsystem 2 in the PE header is a window program, 3 a console program.
    let pe = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
    assert_eq!(bytes[pe + 92], 2);
}
