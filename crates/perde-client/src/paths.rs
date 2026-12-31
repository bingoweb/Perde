//! Folders a program with administrator rights may trust. Environment variables
//! are not used for them: a user's own variables reach elevated processes too.

use std::path::{Path, PathBuf};

/// Folder of this program. Once installed, only administrators may write there.
#[must_use]
pub fn program_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| std::env::temp_dir().join("Perde"))
}

/// The program's folder when it is installed under Program Files; None for a copy
/// that any program of the user could replace.
#[must_use]
pub fn installed_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    lies_under(&exe, &program_files()?).then(program_dir)
}

/// Windows' own program folder (System32).
#[cfg(windows)]
#[must_use]
pub fn system_dir() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer is as long as stated.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    std::ffi::OsString::from_wide(&buffer[..length]).into()
}

#[cfg(not(windows))]
#[must_use]
pub fn system_dir() -> PathBuf {
    PathBuf::new()
}

/// The machine's Program Files folder.
#[cfg(windows)]
#[must_use]
pub fn program_files() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};
    let mut text = std::ptr::null_mut();
    // SAFETY: text receives an allocation that is freed below, also on failure.
    let code = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_ProgramFiles,
            0,
            std::ptr::null_mut(),
            &raw mut text,
        )
    };
    let folder = (code == 0 && !text.is_null()).then(|| {
        let mut length = 0;
        // SAFETY: the text is NUL-terminated.
        unsafe {
            while *text.add(length) != 0 {
                length += 1;
            }
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
                text, length,
            )))
        }
    });
    // SAFETY: allocated by the call above, freed once; null is allowed.
    unsafe { CoTaskMemFree(text.cast()) };
    folder
}

#[cfg(not(windows))]
#[must_use]
pub fn program_files() -> Option<PathBuf> {
    None
}

/// True when `path` lies inside `folder`; letter case does not matter.
#[must_use]
pub fn lies_under(path: &Path, folder: &Path) -> bool {
    let parts = |path: &Path| {
        path.to_string_lossy()
            .to_lowercase()
            .split(['\\', '/'])
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (path, folder) = (parts(path), parts(folder));
    path.len() > folder.len() && path.starts_with(&folder) && !path.iter().any(|part| part == "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_inside_the_folder_lies_under_it() {
        let folder = Path::new(r"C:\Program Files");
        let under = |path: &str| lies_under(Path::new(path), folder);
        assert!(under(r"C:\Program Files\Perde\perde-client.exe"));
        assert!(under(r"c:\program files\Perde\perde-client.exe"));
        assert!(!under(r"C:\Program Files (x86)\Perde\perde-client.exe"));
        assert!(!under(r"C:\Program Files"));
        assert!(!under(r"C:\Users\a\Downloads\perde-client.exe"));
        assert!(!under(r"C:\Program Files\..\Users\a\perde-client.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_its_own_folders() {
        assert!(system_dir().join("schtasks.exe").is_file());
        assert!(program_files().is_some_and(|folder| folder.is_dir()));
    }
}
