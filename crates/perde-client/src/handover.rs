//! Starting the Perde that takes over after an update, and hearing from it.

#[cfg(windows)]
mod platform {
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr::null;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, OpenEventW, ResetEvent, SetEvent, WaitForMultipleObjects,
    };

    /// Set by the successor once its watchdog runs and its filters are in place.
    const READY_EVENT: &str = "Local\\PerdeSuccessorReady";
    /// A successor that still runs this long after its start is trusted without word.
    const READY_WAIT: Duration = Duration::from_secs(20);

    /// Start `exe` and wait until it has taken over. False when it ended first.
    #[must_use]
    pub fn start_successor(exe: &Path, args: &[&str]) -> bool {
        start_and_wait(exe, args, READY_EVENT, READY_WAIT)
    }

    /// Tell a waiting predecessor, if there is one, that this process has taken over.
    pub fn announce_ready() {
        announce(READY_EVENT);
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn start_and_wait(exe: &Path, args: &[&str], name: &str, wait: Duration) -> bool {
        let name = wide(name);
        // SAFETY: the name is NUL-terminated and outlives the call.
        let event = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
        if event.is_null() {
            return false;
        }
        // SAFETY: the handle is open.
        unsafe { ResetEvent(event) };
        let took_over = std::process::Command::new(exe)
            .args(args)
            .spawn()
            .is_ok_and(|mut child| {
                let handles: [HANDLE; 2] = [event, child.as_raw_handle()];
                let millis = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1);
                // SAFETY: both handles stay open during the call.
                let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, millis) };
                woke == WAIT_OBJECT_0 || matches!(child.try_wait(), Ok(None))
            });
        // SAFETY: created above, closed once.
        unsafe { CloseHandle(event) };
        took_over
    }

    fn announce(name: &str) {
        let name = wide(name);
        // SAFETY: the name is NUL-terminated; a missing event gives a null handle,
        // which is not used.
        unsafe {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if !event.is_null() {
                SetEvent(event);
                CloseHandle(event);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn program(name: &str) -> std::path::PathBuf {
            crate::paths::system_dir().join(name)
        }

        fn event(test: &str) -> String {
            format!("Local\\PerdeTest-{test}-{}", std::process::id())
        }

        #[test]
        fn a_successor_that_ends_at_once_is_not_trusted() {
            let cmd = program("cmd.exe");
            let args = ["/c", "exit 1"];
            assert!(!start_and_wait(
                &cmd,
                &args,
                &event("ends"),
                Duration::from_secs(30)
            ));
        }

        #[test]
        fn a_successor_that_stays_is_trusted_without_word() {
            let ping = program("ping.exe");
            let args = ["-n", "3", "127.0.0.1"];
            assert!(start_and_wait(
                &ping,
                &args,
                &event("stays"),
                Duration::from_millis(200)
            ));
        }

        #[test]
        fn a_successor_that_says_it_is_ready_is_not_waited_for() {
            let name = event("ready");
            let told = name.clone();
            let teller = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                announce(&told);
            });
            let started = std::time::Instant::now();
            // Lives a little longer than the bound below, then ends by itself.
            let args = ["-n", "13", "127.0.0.1"];
            assert!(start_and_wait(
                &program("ping.exe"),
                &args,
                &name,
                Duration::from_secs(60)
            ));
            assert!(started.elapsed() < Duration::from_secs(10));
            teller.join().unwrap();
        }
    }
}
#[cfg(windows)]
pub use platform::*;
