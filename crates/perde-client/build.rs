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
        .find(|path| path.file_name().is_some_and(|name| name == "build"))
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf)
        .unwrap_or(out);
    for name in ["WinDivert.dll", "WinDivert64.sys"] {
        let source = resources.join(name);
        let target = profile_dir.join(name);
        std::fs::copy(&source, &target)
            .unwrap_or_else(|err| panic!("cannot copy {name} beside the binary: {err}"));
    }
}
