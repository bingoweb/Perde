//! The program's side of the screen (docs/adr/0015). The screen is a process of its
//! own with the rights of an ordinary program. It is told what to show over a pipe
//! and may ask for a few things; nothing secret is ever sent to it.

use crate::app::App;
use crate::model::ConnectionState;
use serde_json::{Value, json};

/// Starts this program as the screen; the name of the pipe follows.
pub const SCREEN_FLAG: &str = "--ekran";

/// What the screen may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// The page is there and wants everything.
    Hello,
    Toggle,
    KillSwitch(bool),
    AutoStart(bool),
    /// Hide the amount and timing of the traffic.
    Shape(bool),
    /// The page with both sides is open, or no longer.
    Compare(bool),
    /// The same for the map.
    Map(bool),
    /// Open the form with the server address and the token, which the screen never sees.
    Server,
}

/// Understand one line from the screen; anything else is ignored.
#[must_use]
pub fn parse(line: &str) -> Option<Command> {
    let value: Value = serde_json::from_str(line).ok()?;
    let on = || value.get("on")?.as_bool();
    Some(match value.get("c")?.as_str()? {
        "hello" => Command::Hello,
        "toggle" => Command::Toggle,
        "kill" => Command::KillSwitch(on()?),
        "auto" => Command::AutoStart(on()?),
        "shape" => Command::Shape(on()?),
        "compare" => Command::Compare(on()?),
        "map" => Command::Map(on()?),
        "server" => Command::Server,
        _ => return None,
    })
}

fn state_name(app: &App) -> &'static str {
    match app.state() {
        ConnectionState::Connected => "on",
        _ if !app.wants_connection() => "off",
        _ if app.trying_again() => "lost",
        _ => "wait",
    }
}

/// The message of every second.
#[must_use]
pub fn live(app: &App) -> String {
    let mut message = app.history().live();
    message["t"] = json!("live");
    message["now"] = json!(crate::history::unix_now());
    message["state"] = json!(state_name(app));
    message["problem"] = json!(app.problem());
    message["kill"] = json!(app.config().kill_switch);
    message["auto"] = json!(app.config().auto_start);
    message["shape"] = json!(app.config().shape);
    message["quota"] = app.quota().message();
    message.to_string()
}

/// Everything, for a page that has just opened or after something rare changed.
#[must_use]
pub fn all(app: &App) -> String {
    let mut message = app.history().all();
    message["t"] = json!("all");
    message["version"] = json!(env!("CARGO_PKG_VERSION"));
    message["places"] = app.config().places.clone();
    message.to_string()
}

#[cfg(windows)]
mod platform {
    use super::{Command, SCREEN_FLAG, parse};
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree, WAIT_TIMEOUT};
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::{
        DuplicateTokenEx, GetTokenInformation, SECURITY_ATTRIBUTES, SecurityImpersonation,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
        TokenPrimary,
    };
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
    use windows_sys::Win32::System::Threading::{
        CreateProcessWithTokenW, GetExitCodeProcess, OpenProcess, OpenProcessToken,
        PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW, TerminateProcess,
        WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, GetShellWindow, GetWindowThreadProcessId,
    };

    /// Time the screen gets to report after its start.
    const CONNECT: Duration = Duration::from_secs(20);
    /// Time until its page must have shown itself.
    const READY: Duration = Duration::from_secs(30);
    /// Longest line the screen may send.
    const LINE: usize = 256;
    /// Messages kept for a screen that does not read.
    const QUEUE: usize = 16;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: this value owns the handle.
            unsafe { CloseHandle(self.0) };
        }
    }

    // SAFETY: a kernel handle may be used from every thread.
    unsafe impl Send for Handle {}

    /// How a screen ended.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum End {
        /// The user closed it.
        Closed,
        /// It never came up: there is no use in trying again.
        NeverReady,
        Crashed,
    }

    /// A running screen. Dropping it closes the pipe, and with it the screen.
    pub struct Panel {
        process: Handle,
        pid: u32,
        out: tokio::sync::mpsc::Sender<String>,
        commands: Receiver<Command>,
        ready: bool,
        started: std::time::Instant,
    }

    impl Panel {
        #[must_use]
        pub fn open(runtime: &tokio::runtime::Handle) -> Option<Self> {
            let name = pipe_name();
            let server = {
                let _inside = runtime.enter();
                create_pipe(&name)?
            };
            let (process, pid) = start(&name)?;
            let (out, queue) = tokio::sync::mpsc::channel(QUEUE);
            let (tx, commands) = channel();
            runtime.spawn(talk(server, pid, queue, tx));
            Some(Self {
                process,
                pid,
                out,
                commands,
                ready: false,
                started: std::time::Instant::now(),
            })
        }

        /// Requests since the last call.
        pub fn commands(&mut self) -> Vec<Command> {
            let commands: Vec<_> = self.commands.try_iter().collect();
            self.ready |= commands.contains(&Command::Hello);
            commands
        }

        /// None while it runs.
        #[must_use]
        pub fn ended(&self) -> Option<End> {
            // SAFETY: the handle stays open as long as this value.
            unsafe {
                if WaitForSingleObject(self.process.0, 0) == WAIT_TIMEOUT {
                    if self.ready || self.started.elapsed() < READY {
                        return None;
                    }
                    TerminateProcess(self.process.0, 1);
                    return Some(End::NeverReady);
                }
                let mut code = 1;
                GetExitCodeProcess(self.process.0, &raw mut code);
                Some(match (self.ready, code) {
                    (false, _) => End::NeverReady,
                    (true, 0) => End::Closed,
                    _ => End::Crashed,
                })
            }
        }

        /// A screen that does not read misses messages; the next one holds everything.
        pub fn send(&self, message: String) {
            let _ = self.out.try_send(message);
        }

        /// Bring the screen to the front.
        pub fn show(&self) {
            // SAFETY: no pointers.
            unsafe { AllowSetForegroundWindow(self.pid) };
            self.send(r#"{"t":"show"}"#.to_owned());
        }
    }

    fn pipe_name() -> String {
        let secret: [u8; 16] = rand::random();
        let secret: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
        format!(r"\\.\pipe\perde-{secret}")
    }

    /// The pipe takes one client, from this computer only.
    fn create_pipe(name: &str) -> Option<NamedPipeServer> {
        // System and administrators, and read and write for people signed in here; the
        // label lets a program without administrator rights write.
        let rules = wide("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)");
        let mut descriptor: *mut c_void = null_mut();
        // SAFETY: the descriptor is allocated by the first call and freed after its use.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rules.as_ptr(),
                1,
                &raw mut descriptor,
                null_mut(),
            ) == 0
            {
                return None;
            }
            let mut attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let server = ServerOptions::new()
                .first_pipe_instance(true)
                .max_instances(1)
                .create_with_security_attributes_raw(name, (&raw mut attributes).cast());
            LocalFree(descriptor);
            server.ok()
        }
    }

    async fn talk(
        mut server: NamedPipeServer,
        pid: u32,
        mut queue: tokio::sync::mpsc::Receiver<String>,
        tx: Sender<Command>,
    ) {
        if !matches!(
            tokio::time::timeout(CONNECT, server.connect()).await,
            Ok(Ok(()))
        ) || client_of(&server) != Some(pid)
        {
            return;
        }
        let (mut reader, mut writer) = tokio::io::split(&mut server);
        let mut line = Vec::new();
        let mut chunk = [0; LINE];
        loop {
            tokio::select! {
                message = queue.recv() => {
                    let Some(mut message) = message else { return };
                    message.push('\n');
                    if writer.write_all(message.as_bytes()).await.is_err() { return }
                }
                read = reader.read(&mut chunk) => {
                    let Ok(read @ 1..) = read else { return };
                    line.extend_from_slice(&chunk[..read]);
                    while let Some(end) = line.iter().position(|byte| *byte == b'\n') {
                        let text: Vec<u8> = line.drain(..=end).collect();
                        if let Some(command) = std::str::from_utf8(&text).ok().and_then(parse)
                            && tx.send(command).is_err() { return }
                    }
                    if line.len() > LINE { return }
                }
            }
        }
    }

    fn client_of(server: &NamedPipeServer) -> Option<u32> {
        let mut pid = 0;
        // SAFETY: the pipe is open.
        let known =
            unsafe { GetNamedPipeClientProcessId(server.as_raw_handle(), &raw mut pid) } != 0;
        known.then_some(pid)
    }

    /// Start the screen with the rights of Explorer, which runs as the user without
    /// administrator rights.
    fn start(pipe: &str) -> Option<(Handle, u32)> {
        let exe = std::env::current_exe().ok()?;
        let program = wide(&exe.to_string_lossy());
        let mut line = wide(&format!("\"{}\" {SCREEN_FLAG} {pipe}", exe.display()));
        let folder = wide(&exe.parent()?.to_string_lossy());
        let token = user_token()?;
        // SAFETY: every string is NUL-terminated and outlives the call; the handles
        // that come back are owned from here on.
        unsafe {
            let mut startup: STARTUPINFOW = zeroed();
            startup.cb = size_of::<STARTUPINFOW>() as u32;
            let mut process: PROCESS_INFORMATION = zeroed();
            if CreateProcessWithTokenW(
                token.0,
                0,
                program.as_ptr(),
                line.as_mut_ptr(),
                0,
                null(),
                folder.as_ptr(),
                &raw const startup,
                &raw mut process,
            ) == 0
            {
                return None;
            }
            CloseHandle(process.hThread);
            AllowSetForegroundWindow(process.dwProcessId);
            Some((Handle(process.hProcess), process.dwProcessId))
        }
    }

    /// Explorer's token, as long as it really lacks administrator rights.
    fn user_token() -> Option<Handle> {
        // SAFETY: each handle is checked before its use and closed by its owner.
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(GetShellWindow(), &raw mut pid);
            if pid == 0 {
                return None;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let process = Handle(process);
            let mut token = null_mut();
            if OpenProcessToken(process.0, TOKEN_DUPLICATE | TOKEN_QUERY, &raw mut token) == 0 {
                return None;
            }
            let token = Handle(token);
            let mut elevation: TOKEN_ELEVATION = zeroed();
            let mut length = 0;
            if GetTokenInformation(
                token.0,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &raw mut length,
            ) == 0
                || elevation.TokenIsElevated != 0
            {
                return None;
            }
            let mut primary = null_mut();
            // The four rights CreateProcessWithTokenW needs, with the two to adjust it.
            let rights = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | 0x0080 | 0x0100;
            (DuplicateTokenEx(
                token.0,
                rights,
                null(),
                SecurityImpersonation,
                TokenPrimary,
                &raw mut primary,
            ) != 0)
                .then(|| Handle(primary))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tokio::net::windows::named_pipe::ClientOptions;

        /// Talk to the program's side as the client `pid` claims to be.
        async fn session(pid: u32, lines: &str) -> (Vec<Command>, String) {
            let name = pipe_name();
            let server = create_pipe(&name).expect("pipe");
            let (out, queue) = tokio::sync::mpsc::channel(QUEUE);
            let (tx, commands) = channel();
            let talk = tokio::spawn(talk(server, pid, queue, tx));
            let mut client = ClientOptions::new().open(&name).expect("client");
            out.send("{\"t\":\"all\"}".to_owned()).await.unwrap();
            let _ = client.write_all(lines.as_bytes()).await;
            let mut first = vec![0; 64];
            let read = tokio::time::timeout(Duration::from_secs(5), client.read(&mut first))
                .await
                .expect("an answer or the end")
                .unwrap_or(0);
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop(client);
            drop(out);
            let _ = tokio::time::timeout(Duration::from_secs(5), talk).await;
            let text = String::from_utf8_lossy(&first[..read]).into_owned();
            (commands.try_iter().collect(), text)
        }

        #[tokio::test]
        async fn the_screen_is_heard_and_told() {
            let lines = "{\"c\":\"hello\"}\nnonsense\n{\"c\":\"kill\",\"on\":false}\n";
            let (commands, text) = session(std::process::id(), lines).await;
            assert_eq!(commands, [Command::Hello, Command::KillSwitch(false)]);
            assert_eq!(text, "{\"t\":\"all\"}\n");
        }

        #[tokio::test]
        async fn another_program_on_the_pipe_is_neither_heard_nor_told() {
            let (commands, text) = session(std::process::id() + 1, "{\"c\":\"toggle\"}\n").await;
            assert!(commands.is_empty());
            assert!(text.is_empty());
        }

        #[tokio::test]
        async fn an_endless_line_ends_the_talk() {
            let long = "x".repeat(LINE * 3);
            let (commands, _) = session(std::process::id(), &long).await;
            assert!(commands.is_empty());
        }
    }
}

#[cfg(windows)]
pub use platform::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn only_known_requests_are_understood() {
        let cases = [
            (r#"{"c":"hello"}"#, Some(Command::Hello)),
            (r#"{"c":"toggle"}"#, Some(Command::Toggle)),
            (r#"{"c":"kill","on":true}"#, Some(Command::KillSwitch(true))),
            (
                r#"{"c":"auto","on":false}"#,
                Some(Command::AutoStart(false)),
            ),
            (r#"{"c":"compare","on":true}"#, Some(Command::Compare(true))),
            (r#"{"c":"map","on":false}"#, Some(Command::Map(false))),
            (r#"{"c":"shape","on":true}"#, Some(Command::Shape(true))),
            (r#"{"c":"server"}"#, Some(Command::Server)),
            (r#"{"c":"kill"}"#, None),
            (r#"{"c":"kill","on":"no"}"#, None),
            (r#"{"c":"run","on":true}"#, None),
            ("toggle", None),
            ("", None),
        ];
        for (line, expected) in cases {
            assert_eq!(parse(line), expected, "{line}");
        }
    }

    #[test]
    fn the_screen_is_never_told_the_token_or_the_address() {
        let app = App::new(Config {
            server_url: "wss://relay.example/tunnel".to_owned(),
            token: "very-secret".to_owned(),
            ..Config::default()
        });
        let text = live(&app) + &all(&app);
        assert!(!text.contains("very-secret") && !text.contains("relay.example"));
        let value: Value = serde_json::from_str(&live(&app)).unwrap();
        assert_eq!(value["state"], "off");
        assert_eq!(value["kill"], true);
    }
}
