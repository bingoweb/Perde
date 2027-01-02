//! Which program a connection belongs to, asked of Windows (docs/adr/0018).

use std::net::IpAddr;

/// One connection as the program sees it: its own port and the address it wanted.
pub type Ends = (u16, IpAddr);

#[cfg(windows)]
pub use platform::Programs;

/// Only Windows knows; elsewhere the library is built for its tests.
#[cfg(not(windows))]
#[derive(Debug, Default)]
pub struct Programs {}

#[cfg(not(windows))]
impl Programs {
    pub fn names(&mut self, wanted: &[Ends]) -> Vec<Option<String>> {
        vec![None; wanted.len()]
    }
}

/// A name fit to be shown, from what the program says about itself.
#[cfg_attr(not(windows), allow(dead_code))]
fn shown_name(described: Option<&str>, path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let file = file
        .rsplit_once('.')
        .filter(|(_, end)| end.eq_ignore_ascii_case("exe"))
        .map_or(file, |(stem, _)| stem);
    // Services have no name of their own there: many share one host.
    if file.eq_ignore_ascii_case("svchost") {
        return crate::text::WINDOWS.to_owned();
    }
    let described: String = described
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    let described = described.trim();
    if described.is_empty() {
        file.to_owned()
    } else {
        described.to_owned()
    }
}

#[cfg(windows)]
mod platform {
    use super::{Ends, shown_name};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
        TCP_TABLE_OWNER_PID_CONNECTIONS,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    /// The process of Windows itself; it has no file.
    const SYSTEM: u32 = 4;

    /// Names of programs by their file, which does not change while it runs.
    #[derive(Debug, Default)]
    pub struct Programs {
        names: HashMap<String, String>,
    }

    impl Programs {
        /// The program of each connection; None where it is already gone.
        pub fn names(&mut self, wanted: &[Ends]) -> Vec<Option<String>> {
            let owners = owners();
            wanted
                .iter()
                .map(|ends| self.name(*owners.get(ends)?))
                .collect()
        }

        fn name(&mut self, process: u32) -> Option<String> {
            match process {
                0 => return None,
                SYSTEM => return Some(crate::text::WINDOWS.to_owned()),
                _ => {}
            }
            let path = file_of(process)?;
            if let Some(name) = self.names.get(&path) {
                return Some(name.clone());
            }
            let name = shown_name(description(&path).as_deref(), &path);
            self.names.insert(path, name.clone());
            Some(name)
        }
    }

    /// The rows of one table of Windows, each as `T`.
    fn rows<T: Copy>(family: u16) -> Vec<T> {
        let mut buffer = Vec::<u64>::new();
        // The table may grow between the question for its size and the one for itself.
        for _ in 0..4 {
            let mut size = (buffer.len() * 8) as u32;
            let result = unsafe {
                GetExtendedTcpTable(
                    buffer.as_mut_ptr().cast::<c_void>(),
                    &raw mut size,
                    0,
                    family.into(),
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            };
            if result == NO_ERROR && !buffer.is_empty() {
                let bytes = buffer.as_ptr().cast::<u8>();
                let count = unsafe { bytes.cast::<u32>().read() } as usize;
                let room = (buffer.len() * 8 - 4) / size_of::<T>();
                let first = unsafe { bytes.add(4) }.cast::<T>();
                return (0..count.min(room))
                    .map(|at| unsafe { first.add(at).read_unaligned() })
                    .collect();
            }
            if result != ERROR_INSUFFICIENT_BUFFER {
                break;
            }
            buffer.resize(size as usize / 8 + 64, 0);
        }
        Vec::new()
    }

    /// The process of every connection. Ports stand there in network order.
    fn owners() -> HashMap<Ends, u32> {
        let port = |raw: u32| u16::from_be(raw as u16);
        let four = rows::<MIB_TCPROW_OWNER_PID>(AF_INET)
            .into_iter()
            .map(|row| {
                let ip = Ipv4Addr::from(row.dwRemoteAddr.to_ne_bytes());
                ((port(row.dwLocalPort), IpAddr::from(ip)), row.dwOwningPid)
            });
        let six = rows::<MIB_TCP6ROW_OWNER_PID>(AF_INET6)
            .into_iter()
            .map(|row| {
                let ip = Ipv6Addr::from(row.ucRemoteAddr).to_canonical();
                ((port(row.dwLocalPort), ip), row.dwOwningPid)
            });
        // A connection that is only waiting to be forgotten has no process any more.
        four.chain(six)
            .filter(|(_, process)| *process != 0)
            .collect()
    }

    fn file_of(process: u32) -> Option<String> {
        let mut path = [0u16; 1_024];
        let mut len = path.len() as u32;
        let done = unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
            if handle.is_null() {
                return None;
            }
            let done = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &raw mut len);
            CloseHandle(handle);
            done
        };
        (done != 0).then(|| String::from_utf16_lossy(&path[..len as usize]))
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// One value of a version block, and how long it is in units of its kind.
    fn value(block: &[u8], name: &str) -> Option<(*const c_void, usize)> {
        let (mut at, mut len) = (null_mut(), 0);
        let found = unsafe {
            VerQueryValueW(
                block.as_ptr().cast(),
                wide(name).as_ptr(),
                &raw mut at,
                &raw mut len,
            )
        };
        (found != 0 && !at.is_null() && len > 0).then_some((at.cast_const(), len as usize))
    }

    /// What the program calls itself: "Google Chrome" for chrome.exe.
    fn description(path: &str) -> Option<String> {
        let path = wide(path);
        let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        let read =
            unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) };
        if read == 0 {
            return None;
        }
        let (language, _) =
            value(&block, r"\VarFileInfo\Translation").filter(|(_, len)| *len >= 4)?;
        let [language, page] = unsafe { language.cast::<[u16; 2]>().read_unaligned() };
        let name = format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription");
        let (text, len) = value(&block, &name)?;
        let text: Vec<u16> = (0..len)
            .map(|at| unsafe { text.cast::<u16>().add(at).read_unaligned() })
            .take_while(|unit| *unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&text))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::net::{TcpListener, TcpStream};

        #[test]
        fn the_program_of_a_connection_is_found() {
            let mut programs = Programs::default();
            for address in ["127.0.0.1:0", "[::1]:0"] {
                let Ok(listener) = TcpListener::bind(address) else {
                    continue;
                };
                let here = listener.local_addr().unwrap();
                let stream = TcpStream::connect(here).unwrap();
                let ends = (stream.local_addr().unwrap().port(), here.ip());
                let names = programs.names(&[ends, (1, here.ip())]);
                let name = names[0].as_deref().expect("this program");
                assert!(name.starts_with("perde_client"), "{name}");
                assert_eq!(names[1], None);
            }
        }

        #[test]
        fn windows_programs_say_what_they_are() {
            let root = std::env::var("SystemRoot").unwrap();
            let found = description(&format!(r"{root}\explorer.exe")).expect("a description");
            assert!(!found.trim().is_empty());
            assert_eq!(description(r"C:\there\is\none.exe"), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_shown_by_its_own_name() {
        let chrome = r"C:\Program Files\Google\Chrome\chrome.exe";
        assert_eq!(shown_name(Some("Google Chrome"), chrome), "Google Chrome");
        assert_eq!(shown_name(Some("  \r\n"), chrome), "chrome");
        assert_eq!(shown_name(None, r"D:\oyun\Launcher.EXE"), "Launcher");
        assert_eq!(shown_name(None, "odd"), "odd");
        let service = r"C:\Windows\System32\svchost.exe";
        let host = "Host Process for Windows Services";
        assert_eq!(shown_name(Some(host), service), crate::text::WINDOWS);
        assert_eq!(shown_name(Some(&"x".repeat(200)), chrome).len(), 60);
    }
}
