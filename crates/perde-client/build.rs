//! Build script: copy the vendored WinDivert binaries beside the built binary.

fn main() {
    println!("cargo:rerun-if-changed=resources/windivert/WinDivert.dll");
    println!("cargo:rerun-if-changed=resources/windivert/WinDivert64.sys");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let resources = std::path::Path::new(&manifest_dir)
        .join("resources")
        .join("windivert");
    let out = std::path::PathBuf::from(&out_dir);
    let profile_dir = out
        .ancestors()
        .nth(3)
        .map(std::path::Path::to_path_buf)
        .unwrap_or(out);
    for name in ["WinDivert.dll", "WinDivert64.sys"] {
        let source = resources.join(name);
        if source.exists() {
            let target = profile_dir.join(name);
            if let Err(err) = std::fs::copy(&source, &target) {
                println!("cargo:warning=cannot copy {name} beside the binary: {err}");
            }
        }
    }
}
