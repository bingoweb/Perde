//! Administrator elevation on manual start: WinDivert and firewall rules need
//! Administrator rights, so a non-elevated GUI start relaunches itself once with
//! the `runas` verb (UAC prompt).

/// Marker argument passed to the elevated copy so it never relaunches again.
pub const ELEVATED_FLAG: &str = "--elevated";

/// True when the current process has administrator rights.
#[must_use]
#[cfg(windows)]
pub fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

/// Non-Windows stub: never claims admin rights.
#[must_use]
#[cfg(not(windows))]
pub fn is_admin() -> bool {
    false
}

/// Relaunch only when the process is not elevated and was not already relaunched.
#[must_use]
pub fn should_elevate(admin: bool, elevated_flag: bool) -> bool {
    !admin && !elevated_flag
}

/// Arguments for the elevated copy: the program arguments without the marker,
/// then the marker once at the end.
#[must_use]
pub fn elevated_args(args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = args
        .iter()
        .filter(|arg| arg.as_str() != ELEVATED_FLAG)
        .cloned()
        .collect();
    out.push(ELEVATED_FLAG.to_owned());
    out
}

/// Command-line parameter string for ShellExecuteW.
#[must_use]
pub fn elevated_params(args: &[String]) -> String {
    elevated_args(args)
        .iter()
        .map(|arg| {
            if arg.contains(' ') {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Start a new copy of the current executable with the `runas` verb.
/// Returns true when Windows accepted the request (the user may still cancel UAC
/// in the new process; this one must exit right after).
#[must_use]
#[cfg(windows)]
pub fn relaunch_elevated(args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let params = elevated_params(args);
    let params_w = wide(&params);
    let result = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params_w.as_ptr(),
            std::ptr::null(),
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    (result as isize) > 32
}

/// Non-Windows stub: nothing to elevate.
#[must_use]
#[cfg(not(windows))]
pub fn relaunch_elevated(_args: &[String]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn elevates_only_when_not_admin_and_not_already_relaunched() {
        assert!(should_elevate(false, false));
        assert!(!should_elevate(true, false));
        assert!(!should_elevate(false, true));
        assert!(!should_elevate(true, true));
    }

    #[test]
    fn elevated_args_add_the_marker_once_and_keep_order() {
        assert_eq!(elevated_args(&[]), vec!["--elevated".to_owned()]);
        assert_eq!(
            elevated_args(&args(&["--elevated"])),
            vec!["--elevated".to_owned()]
        );
        assert_eq!(
            elevated_args(&args(&["a", "--elevated", "b"])),
            vec!["a".to_owned(), "b".to_owned(), "--elevated".to_owned()]
        );
    }

    #[test]
    fn params_quote_arguments_with_spaces() {
        assert_eq!(elevated_params(&[]), "--elevated");
        assert_eq!(
            elevated_params(&args(&["--duman", "10", "C:\\x y\\config.json"])),
            "--duman 10 \"C:\\x y\\config.json\" --elevated"
        );
        assert_eq!(ELEVATED_FLAG, "--elevated");
    }
}
