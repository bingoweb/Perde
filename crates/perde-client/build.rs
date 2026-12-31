//! Build script: copy the vendored WinDivert binaries beside the built binary and
//! give the program its icon and version information.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=resources/windivert/WinDivert.dll");
    println!("cargo:rerun-if-changed=resources/windivert/WinDivert64.sys");
    println!("cargo:rerun-if-changed=resources/perde.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let resources =
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default()).join("resources");
    let out = PathBuf::from(&out_dir);
    let profile_dir = out
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .map_or_else(|| out.clone(), Path::to_path_buf);
    for name in ["WinDivert.dll", "WinDivert64.sys"] {
        let source = resources.join("windivert").join(name);
        std::fs::copy(&source, profile_dir.join(name))
            .unwrap_or_else(|err| panic!("cannot copy {name} beside the binary: {err}"));
    }
    // The MSVC linker takes a compiled resource file as it is.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let icon = std::fs::read(resources.join("perde.ico")).expect("perde.ico");
        let file = out.join("perde.res");
        std::fs::write(&file, resource_file(&icon, env!("CARGO_PKG_VERSION")))
            .expect("write perde.res");
        println!("cargo:rustc-link-arg-bins={}", file.display());
    }
}

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const TURKISH: u16 = 0x041F;
const UNICODE: u16 = 1200;

fn push16(out: &mut Vec<u8>, values: &[u16]) {
    out.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

fn push32(out: &mut Vec<u8>, values: &[u32]) {
    out.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

fn align(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

/// Append one entry of a compiled resource file (.res).
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    push32(out, &[data.len() as u32, 32]);
    push16(out, &[0xFFFF, kind, 0xFFFF, id]);
    push32(out, &[0]);
    push16(out, &[0, if kind == 0 { 0 } else { TURKISH }]);
    push32(out, &[0, 0]);
    out.extend_from_slice(data);
    align(out);
}

fn resource_file(ico: &[u8], version: &str) -> Vec<u8> {
    let mut out = Vec::new();
    resource(&mut out, 0, 0, &[]);
    // An .ico directory entry ends with a file offset, a resource one with an id.
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    for id in 1..=count {
        let entry = &ico[6 + 16 * usize::from(id - 1)..][..16];
        let field =
            |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().expect("four bytes"));
        let image = &ico[field(12) as usize..][..field(8) as usize];
        resource(&mut out, RT_ICON, id, image);
        group.extend_from_slice(&entry[..12]);
        push16(&mut group, &[id]);
    }
    resource(&mut out, RT_GROUP_ICON, 1, &group);
    resource(&mut out, RT_VERSION, 1, &version_info(version));
    out
}

/// One node of the version tree: length, value length, type, key, value, children.
fn node(key: &str, text: bool, value_len: usize, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    push16(&mut out, &[0, value_len as u16, u16::from(text)]);
    push16(&mut out, &wide(key));
    align(&mut out);
    out.extend_from_slice(value);
    for child in children {
        align(&mut out);
        out.extend_from_slice(child);
    }
    let len = out.len() as u16;
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn version_info(version: &str) -> Vec<u8> {
    let mut parts = version
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let (high, low) = (next() << 16 | next(), next() << 16);
    let mut fixed = Vec::new();
    // Signature, structure version, file and product version, mask, flags, NT, program.
    push32(
        &mut fixed,
        &[
            0xFEEF_04BD,
            0x1_0000,
            high,
            low,
            high,
            low,
            0x3F,
            0,
            0x4_0004,
            1,
            0,
            0,
            0,
        ],
    );
    let strings = [
        ("CompanyName", "Taylan Soylu"),
        ("FileDescription", "Perde"),
        ("FileVersion", version),
        ("InternalName", "perde-client"),
        ("OriginalFilename", "perde-client.exe"),
        ("ProductName", "Perde"),
        ("ProductVersion", version),
    ]
    .map(|(key, value)| {
        let value = wide(value);
        let mut bytes = Vec::new();
        push16(&mut bytes, &value);
        node(key, true, value.len(), &bytes, &[])
    });
    let table = node(
        &format!("{TURKISH:04x}{UNICODE:04x}"),
        true,
        0,
        &[],
        &strings,
    );
    let mut translation = Vec::new();
    push16(&mut translation, &[TURKISH, UNICODE]);
    node(
        "VS_VERSION_INFO",
        false,
        fixed.len(),
        &fixed,
        &[
            node("StringFileInfo", true, 0, &[], &[table]),
            node(
                "VarFileInfo",
                true,
                0,
                &[],
                &[node("Translation", false, 4, &translation, &[])],
            ),
        ],
    )
}
