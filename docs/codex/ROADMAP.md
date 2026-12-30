# Perde — Codex Roadmap (task cards)

> **Only open cards live here.** Claude removes finished cards at every audit; git keeps them (`git show audit/<tag>^:docs/codex/ROADMAP.md`).
> Every card is **one agent task and one commit**. Order = `docs/codex/STATUS.md` → "Agent queue".
> Card template: **Why** (finding + evidence) · **Files** (+ **Tests that read these files**) · **Do** · **Don't** · **Context7** · **Acceptance**.
> Language: this file is English. Everything Perde shows to people (crates/perde-client/src/text.rs and every other user-facing text) is **ordinary Turkish**. The agent reports to the user in **Turkish**.
> Product and design sources (Turkish): `docs/PRODUCT.md`, `docs/DESIGN.md`, `docs/adr/`.

## Product goal

Taylan'ın MSI Windows 11 bilgisayarındaki web ve DNS trafiği VPS'teki Perde relay'ine kurulan TLS 1.3 tünelinden geçer; ISS içeriği göremez, engelli siteler açılır, açılışta otomatik bağlanır ve tünel düşünce kill switch interneti keser.

---

## General rules for every card

- AGENTS.md applies in full (Context7 gate, delivery gates, execution mandate, quality craft).
- **Test first** (red), then code (green). Prefer **behavioural** tests; no new regex-over-source assertions unless the card prescribes one.
- **Definition of done** (every card):
  1. Dependencies restore from the lock file without overrides.
  2. Build: 0 warnings, 0 errors.
  3. Targeted tests for the card plus the always-on set; the full gate's last line is `Hepsi geçti.`.
  4. Cards that change runtime, packaging or shared infrastructure also run the deploy/smoke steps the card names; record the installed commit.
  5. `.context7/verification.json` holds this change only (AGENTS.md → CONTEXT7 PROTOCOL).
  6. `docs/codex/STATUS.md` updated (queue tick + one Log entry, English); one commit with trailer `Card: <ID>`; CI green for that commit.
- User-facing strings: ordinary Turkish, copied character for character from the card into `crates/perde-client/src/text.rs`; no tool names, exit codes, stack traces or internal jargon. Errors say what went wrong, what is protected and what happens next.
- Never print, copy or commit secrets.
- Everything visible (layout, colours, type, motion, wording) comes only from the card and `docs/DESIGN.md`; never invent it.
- Push as STATUS → Fixed facts → "Push" says.

Card skeleton (copy for every new card; the id is `<letters><digits>` such as `A1`, or dotted such as `1.4`):

```
### <ID> — <short title>

**Why:** <finding or product need, with evidence: file:line, test name, document section>

**Files:** `path/one`, `path/two`. **Tests that read these files:** `tests/<name>` (keep green or update in the same commit)

**Do:**
1. Red first: <the failing test and what it asserts>.
2. <behaviour to build, in method terms: what, where, in which order>.

**Don't:** <what must stay untouched; guards never to weaken; scope fences>

**Context7:** `<libraryId from docs/codex/CONTEXT7.md>`, one precise query: <symbol, version, question>. Or: gerekmiyor (<reason>).

**Acceptance:** <observable results, commands and their expected last lines; visual check; CI>
```

---

## Phase 1 — Tünel

### F0 — Claude: project foundation

**Claude's item (`[C]`).** The agent never takes it, never edits its files while it is open, and stops with "Sıra Claude'da: F0" when it is first in the queue.

**Why:** the agent needs a working gate, CI, the agent kit and a running empty app before any card can be verified. Claude lays the foundation itself, tested, so no agent card has to guess it.

**Files (Claude's):** `Cargo.toml`, `Cargo.lock`, `crates/*`, `scripts/kapi.ps1`, `.github/workflows/ci.yml`, `scripts/Get-CodexContext.ps1`, `.talvora/work-contract.json`, `.context7/verification.json`, `AGENTS.md`, `docs/codex/*`, the base look and the empty app that starts and renders.

**Done when:** the full gate ends with `Hepsi geçti.` and runs `scripts/modern-gate.ps1`; CI, `.github/workflows/modern.yml` (the `modern-tara` action, the stack's setup steps added) included, is green on the F0 commit; `pwsh -NoProfile -File scripts/Get-CodexContext.ps1` prints the next card; the empty app runs; Claude ticks `[x]` and the first agent card follows.

<!-- Phase 1 cards are written in docs/codex/ROADMAP.md -->

### 1.1 — Core tunnel framing (perde-core)

**Why:** both the Windows client and the VPS relay need one shared wire format before any network code can be written (ADR-0002).

**Files:** `Cargo.toml`, `Cargo.lock`, `crates/perde-core/Cargo.toml`, `crates/perde-core/src/lib.rs`, `crates/perde-core/src/frame.rs`. **Tests that read these files:** unit tests in `crates/perde-core/src/frame.rs`.

**Do:**
1. Red first: tests for round-trip encode/decode (every frame kind, with and without padding), rejection of a truncated header, unknown kind, payload over 65 536 bytes, padding over 1 024 bytes, trailing bytes, and `parse_open_payload` of malformed input.
2. Implement in `perde-core` (std only, no dependencies):
   - Header, 12 bytes, big-endian: `kind: u8`, `flags: u8` (0), `padding_len: u16`, `stream_id: u32`, `payload_len: u32`; then `payload` (`payload_len` bytes) and `padding` (`padding_len` bytes).
   - `FrameKind`: Challenge 0x01, Auth 0x02, AuthOk 0x03, AuthFail 0x04, Open 0x05, OpenOk 0x06, OpenError 0x07, Data 0x08, Close 0x09, DnsQuery 0x0A, DnsResponse 0x0B, Pad 0x0C.
   - `Frame { kind, stream_id, payload, padding }`, `FrameError` (Display + std::error::Error), `encode()` / `decode()`. Limits: payload ≤ 65 536, padding ≤ 1 024. Unknown flags or kind are errors.
   - `pub fn open_payload(host: &str, port: u16) -> Vec<u8>`: `port u16 BE` then UTF-8 host without NUL; `pub fn parse_open_payload` returns `(String, u16)` or `FrameError::BadOpenPayload`.
   - Constants: `PROTOCOL_VERSION: u16 = 1`, `MAX_PAYLOAD: usize = 65_536`, `MAX_PADDING: usize = 1_024`; `pub const APP_NAME: &str = "Perde"`.
   - `stream_id` 0 is reserved for control frames (Challenge, Auth, AuthOk, AuthFail); stream and DNS frames use non-zero ids.

**Don't:** no crypto, networking or extra crates in this card; do not touch `perde-client`.

**Context7:** gerekmiyor (byte framing with the Rust standard library only).

**Acceptance:** `cargo test -p perde-core` green; full gate last line `Hepsi geçti.`; CI green.

### 1.2 — VPS relay (perde-relay)

**Why:** the tunnel needs its server end on the existing Hostinger VPS (ADR-0002, ADR-0003).

**Files:** `Cargo.toml`, `Cargo.lock`, `crates/perde-relay/Cargo.toml`, `crates/perde-relay/src/lib.rs`, `crates/perde-relay/src/main.rs`, `crates/perde-relay/src/auth.rs`, `crates/perde-relay/src/server.rs`, `crates/perde-relay/src/relay.rs`, `docs/codex/CONTEXT7.md`. **Tests that read these files:** integration tests `crates/perde-relay/tests/relay.rs`.

**Do:**
1. Add the workspace member with exact versions: `tokio = { version = "1.55.1", features = ["rt-multi-thread", "macros", "net", "io-util", "time", "signal"] }`, `axum = { version = "0.8.9", features = ["ws"] }`, `hmac = "0.13.0"`, `sha2 = "0.11.3"`, `rand = "0.10.5"`, `perde-core`.
2. Config from environment: `PERDE_BIND` (default `127.0.0.1:18100`), `PERDE_TOKEN_FILE` (required; first line trimmed; empty or missing → exit non-zero with an English error), `PERDE_ALLOWED_PORTS` (default `80,443`), `PERDE_DNS_UPSTREAM` (default `1.1.1.1:53`).
3. Routes: `GET /healthz` → 200 with JSON `{"ok":true,"version":"<CARGO_PKG_VERSION>"}`; `GET /tunnel` → WebSocket upgrade; other paths 404.
4. Handshake after the upgrade: server sends `Challenge` (stream_id 0, payload 32 random bytes); client answers `Auth` (stream_id 0, payload 32 bytes = HMAC-SHA256 with key = UTF-8 token and message = nonce); server compares in constant time; `AuthOk` then frames, or `AuthFail` and close. A connection that sends anything but `Auth` first, or a wrong proof, is closed. The raw token is never sent over the wire. Each WebSocket binary message carries exactly one `perde-core` frame; text messages are ignored and malformed frames close the connection.
5. Streams after auth: `Open` (non-zero stream_id, payload port + host) → resolve host; reject ports not in `PERDE_ALLOWED_PORTS` and every resolved address that is loopback, private, link-local, multicast, unspecified or an IPv4-mapped private address with `OpenError` (payload = short English reason) and no connection; otherwise connect with a 10 s timeout, reply `OpenOk`, and relay `Data` both ways in chunks of at most 32 768 bytes, ending with `Close`. Several streams run concurrently on one connection; `OpenError` is followed by stream removal.
6. DNS: `DnsQuery` (payload = raw DNS query bytes) → send to `PERDE_DNS_UPSTREAM` over UDP with a 5 s timeout; reply `DnsResponse` with the same stream_id and the answer packet, or an empty payload when the upstream fails or times out.
7. Tests (tokio, local ports): `/healthz` returns version; wrong token gets `AuthFail`; `Open` to a local echo server with `PERDE_ALLOWED_PORTS` set to its port echoes data and closes; disallowed port and a private IP are refused with `OpenError`; a DNS query reaches a local UDP stub and its reply comes back.
8. `perde-relay` binary starts the server and shuts down cleanly on Ctrl+C.

**Don't:** never send or log the token; never connect to private or loopback targets; no default token; do not touch `perde-client`.

**Context7:** `docs/codex/CONTEXT7.md` rows for axum 0.8.9 WebSocket, hmac 0.13 + sha2 0.11, rand 0.10, tokio 1.55; one precise query each.

**Acceptance:** `cargo test -p perde-relay` green; full gate last line `Hepsi geçti.`; CI green.

### 1.3 — Client tunnel core

**Why:** the client must open the authenticated WSS tunnel to the relay, carry TCP streams and DNS queries (ADR-0002, ADR-0003).

**Files:** `crates/perde-client/Cargo.toml`, `crates/perde-client/src/lib.rs`, `crates/perde-client/src/tunnel.rs`, `crates/perde-client/src/auth.rs`, `docs/codex/CONTEXT7.md`. **Tests that read these files:** `crates/perde-client/src/tunnel.rs` unit tests.

**Do:**
1. Add exact dependencies to `perde-client`: `tokio = { version = "1.55.1", features = ["rt-multi-thread", "macros", "net", "io-util", "sync", "time"] }`, `tokio-rustls = "0.26.6"`, `rustls = "0.23.49"`, `webpki-roots` and `futures-util` at their latest pinned versions, `tokio-tungstenite = { version = "0.30.0", default-features = false, features = ["handshake"] }`, `hmac = "0.13.0"`, `sha2 = "0.11.3"`, `rand = "0.10.5"`, `perde-core`.
2. `Tunnel::connect(url: &str, token: &str) -> Result<Tunnel, TunnelError>`: accept `wss://host[:port]/path` (and `ws://` only for loopback tests); TCP connect with a 10 s timeout; TLS via rustls with WebPKI roots and SNI = host; WebSocket client handshake over that TLS stream; then the relay handshake: read `Challenge`, send `Auth` = HMAC-SHA256(key = token, msg = nonce), require `AuthOk`. Wrong token or timeout is a typed error.
3. One writer task and one reader task per tunnel; reader dispatches `OpenOk`, `OpenError`, `Data`, `Close`, `DnsResponse` to per-stream channels by stream_id. API: `open_tcp(host, port) -> Result<TcpStreamHandle, TunnelError>` (allocates the next non-zero stream id, sends `Open`, waits for `OpenOk`; handle has `send(&[u8])` chunked at 32 768 bytes, `recv() -> Option<Vec<u8>>`, `close()`; dropping the handle sends `Close`); `resolve(query: &[u8]) -> Result<Vec<u8>, TunnelError>` (sends `DnsQuery`, waits `DnsResponse`; empty payload is an error); `close()`.
4. Tests against a local fake relay (tokio-tungstenite accept side, plain `ws://127.0.0.1`): handshake succeeds with the right token and fails with a wrong one; `open_tcp` echoes data through the fake relay; `resolve` returns the stub DNS answer; a stream id is never reused.

**Don't:** no UI, no capture, no relay code in this crate; tests must not need the internet.

**Context7:** `docs/codex/CONTEXT7.md` rows for rustls 0.23.49 + tokio-rustls 0.26.6 and tokio-tungstenite 0.30.0; one precise query each.

**Acceptance:** `cargo test -p perde-client` green; full gate last line `Hepsi geçti.`; CI green.

### 1.4 — Windows web and DNS capture

**Why:** all applications' TCP 80/443 and DNS traffic must enter the tunnel without changing per-app settings (ADR-0003, ADR-0004).

**Files:** `crates/perde-client/Cargo.toml`, `crates/perde-client/src/lib.rs`, `crates/perde-client/src/capture.rs`, `crates/perde-client/src/bridge.rs`, `crates/perde-client/resources/windivert/WinDivert.dll`, `crates/perde-client/resources/windivert/WinDivert64.sys`, `crates/perde-client/resources/windivert/LICENSE`, `crates/perde-client/build.rs`. **Tests that read these files:** `crates/perde-client/src/capture.rs` unit tests.

**Do:**
1. Add `windivert = "0.6.0"` and vendor the official signed WinDivert 2.2.2 x64 `WinDivert.dll` and `WinDivert64.sys` plus its LICENSE under `resources/windivert/`; `build.rs` embeds them beside the exe at build time.
2. `capture` module (Windows only via `#[cfg(windows)]`, with a non-Windows stub so the workspace still builds): open WinDivert with the filter `outbound and ((tcp and (tcp.DstPort == 80 or tcp.DstPort == 443)) or (udp and udp.DstPort == 53) or (tcp and tcp.DstPort == 53))`, plus the return-direction filter; rewrite matched outbound TCP packets to the local bridge listener `127.0.0.1:<bridge_port>` with checksums recalculated, record source-port → original destination, and restore the original source on return packets. DNS UDP/TCP 53 packets go to the bridge over an in-process channel (query bytes + client address), and the answer is written back as a reply packet.
3. `bridge` module: listener on `127.0.0.1:<bridge_port>` (default 18080); on accept look up the original destination by the client's source port, `open_tcp` on the tunnel and pipe bytes both ways; on DNS query call `Tunnel::resolve` and hand the answer back. Clean shutdown removes the WinDivert handle and closes the listener.
4. Unit tests for the pure parts (mapping table insert/lookup/remove, DNS reply packet building, filter string constant); the live capture check is the card's smoke step: run `perde-client` against the local relay from 1.2, request `http://example.com` through the bridge, stop.

**Don't:** do not change Windows system proxy, DNS or firewall settings here; do not touch `tunnel.rs` behaviour; never capture traffic to localhost or outside 80/443/53.

**Context7:** `docs/codex/CONTEXT7.md` row for windivert 0.6.0; one precise query.

**Acceptance:** `cargo test -p perde-client` green; live smoke step output recorded in the Log; full gate last line `Hepsi geçti.`; CI green.
### 1.5 — Tray, window and settings

**Why:** the user needs a simple dark window and tray icon to see status, connect and enter the server address and token (ADR-0005, `docs/DESIGN.md`).

**Files:** `crates/perde-client/src/main.rs`, `crates/perde-client/src/app.rs`, `crates/perde-client/src/ui.rs`, `crates/perde-client/src/tray.rs`, `crates/perde-client/src/config.rs`, `crates/perde-client/src/text.rs`, `crates/perde-client/src/model.rs`. **Tests that read these files:** unit tests in `model.rs` and `config.rs`.

**Do:**
1. `config.rs`: load/save `%APPDATA%\Perde\config.json` with `server_url` and `token`; missing file = defaults (empty URL/token); corrupt file = defaults and keep a backup `config.json.bak`; round-trip test; never log the token.
2. `model.rs`: `ConnectionState` (Disconnected, Connecting, Connected, Error) with the status text and dot colour from `docs/DESIGN.md`; state transitions tested.
3. Window: title "Perde", 380 × 230 client area, dark title bar, background `#121417`; title 22 px semibold `#E8EAED`; status row with 8 px dot + status text; 40 px rounded (8 px) button `#3B82F6` with white 14 px semibold text; "Ayarlar" secondary button. Clicking "Bağlan" calls the tunnel from 1.3 with the saved config and updates the state (Connecting → Connected/Error); "Bağlantıyı kes" closes the tunnel; the window never blocks the UI thread.
4. Settings screen (same window, simple form): `Sunucu adresi` and `Tünel anahtarı` text fields, `Kaydet` and `Vazgeç` buttons; saving validates non-empty URL starting with `wss://` and non-empty token, shows the matching error text otherwise, saves and returns.
5. Tray icon: a 16×16 and 32×32 simple curtain mark (two vertical panels, accent `#3B82F6` on dark) created at runtime with `CreateIconIndirect`; tooltip and menu items change with state; left click shows/hides the window; close button hides the window; `Çıkış` removes the tray icon, closes the tunnel and exits.
6. Strings copied character for character into `text.rs`: `Perde`, `Bağlı değil`, `Bağlanıyor…`, `Bağlı`, `Bağlantı kurulamadı`, `Bağlan`, `Bağlantıyı kes`, `Ayarlar`, `Sunucu adresi`, `Tünel anahtarı`, `Kaydet`, `Vazgeç`, `Pencereyi aç`, `Çıkış`, `Perde — Bağlı`, `Perde — Bağlı değil`, `Sunucu adresi geçersiz.`, `Tünel anahtarı boş olamaz.`.

**Don't:** no new colours, fonts, spacing or strings beyond `docs/DESIGN.md` and the list above; no GUI framework; don't touch capture, relay or tunnel protocol.

**Context7:** `docs/codex/CONTEXT7.md` row for the `windows` crate 0.101.0 (Win32 GDI drawing, `CreateIconIndirect`, dark title bar via `DwmSetWindowAttribute`); one precise query.

**Acceptance:** `cargo test -p perde-client` green; app starts, window and tray icon visible with the DESIGN.md colours (screenshot in the Log); settings save and reload; full gate last line `Hepsi geçti.`; CI green; `[~] visual check pending (Claude)`.

### 1.6 — Auto-start and kill switch

**Why:** the tunnel must start with Windows and never leak when it drops (ADR-0004; user choices auto-start + kill switch).

**Files:** `crates/perde-client/src/autostart.rs`, `crates/perde-client/src/killswitch.rs`, `crates/perde-client/src/app.rs`, `crates/perde-client/src/main.rs`. **Tests that read these files:** unit tests in `autostart.rs` and `killswitch.rs`.

**Do:**
1. `autostart.rs`: create/update/remove a Task Scheduler task named `Perde` that runs the exe at logon with highest privileges (`schtasks` / PowerShell `Register-ScheduledTask` invoked without a visible window). On first start with an empty config the app offers to install it (one call); uninstall removes it. Unit tests cover the exact command argument vectors.
2. `killswitch.rs`: while the tunnel is disconnected or connecting (and the user enabled the kill switch, default on), block outbound traffic with Windows Firewall rules named `Perde Kill Switch` (block all outbound profiles, allow loopback); when the tunnel is Connected remove the block rules. All changes happen through one helper that also rolls back on failure and removes the rules on uninstall/exit. Unit tests cover the rule commands and state machine.
3. Wire both into `app.rs`: at startup if config is complete, connect; on tunnel loss (error or network change) switch to Error, apply kill switch, retry every 5 s; when connected lift the block.
4. Acceptance smoke on the MSI machine: stop the relay (or disable network), verify a browser request fails while the status shows the error; restart the relay, verify browsing resumes and the IP is the VPS IP.

**Don't:** do not change system proxy or DNS settings; do not leave rules or tasks behind after `Çıkış`/uninstall; never weaken the kill switch to a warning.

**Context7:** gerekmiyor (Windows Task Scheduler and firewall commands are documented vendor CLI options; check their exact syntax on Microsoft Learn before writing the commands and record the page in the Log).

**Acceptance:** `cargo test -p perde-client` green; smoke steps above recorded in the Log; full gate last line `Hepsi geçti.`; CI green.
### 1.7 — DPI hardening and fastest block handling

**Why:** the outer connection must not reveal what it carries to deep packet inspection, and DPI-based blocks must be resolved in the fastest way (ADR-0002; user decisions 2026-12-29: privacy and resolving DPI-caused blocks with the best performance).

**Files:** `crates/perde-client/src/tunnel.rs`, `crates/perde-client/src/wire.rs`, `crates/perde-relay/src/server.rs`, `crates/perde-relay/src/relay.rs`, `crates/perde-core/src/frame.rs`. **Tests that read these files:** unit tests in `wire.rs`, `frame.rs`, `tunnel.rs`.

**Do:**
1. ClientHello fragmentation: wrap the TCP stream before rustls so that only the first TLS write (the ClientHello) is sent in TCP chunks of 1–4 bytes with 1–3 ms pauses; every later write passes through unchanged as full segments. Unit test: a fake write target records the chunks and timing order.
2. Padding: `perde-core` `Frame::encode` fills the padding bytes with random data when padding_len > 0 (no all-zero padding); client randomises `padding_len` (0–32) on `Data` frames and sends a `Pad` frame of 16–64 random bytes after every 8 data frames; the relay accepts and ignores `Pad` frames. Tests assert padding randomness, acceptance, and that data round-trips.
3. TLS settings: TLS 1.3 only on the client (`rustls` with `&[&rustls::version::TLS13]`), ALPN `http/1.1`, SNI = host from the URL; no custom root store; no certificate pinning.
4. Performance first: one persistent tunnel connection reused for all streams, streams multiplexed over it, no per-request handshake, no extra copy buffers beyond what the bridge needs; DNS answers cached in memory for their TTL. Measure and record in the Log the tunnel's added latency and throughput against a direct connection; if fragmentation slows a page load by more than 100 ms, reduce the pauses instead of disabling hardening.
5. A `--tani` diagnostic command prints the tunnel endpoint, TLS version and cipher negotiated, frames sent/received and padding ratio; no packet content, no token.

**Don't:** no fake SNI of another domain, no custom CA store, no TLS pinning (AGENTS.md §6); don't change the wire header layout.

**Context7:** `docs/codex/CONTEXT7.md` rows for rustls 0.23.49 (TLS 1.3-only config, ALPN) and tokio-rustls 0.26.6; one precise query each.

**Acceptance:** `cargo test --workspace` green; a local tunnel still works with fragmentation and padding on; the `--tani` output shows TLS 1.3; the measured added latency is recorded in the Log; full gate last line `Hepsi geçti.`; CI green; `[~] field check (user)` — real ISP packet capture in Wireshark/CommView shows only TLS to `perde.taylansoylu.tech`, and any DPI-based block is bypassed.

### 1.8 — VPS setup and domain

**Why:** the relay must run on the existing Hostinger VPS behind the approved `perde.taylansoylu.tech` hostname without touching the other projects' services (ADR-0002; user approved the setup on 2026-12-29).

**Files:** `deploy/perde-relay.service`, `deploy/perde.env.example`, `deploy/cloudflared-perde.yml.example`, `deploy/install-vps.sh`, `deploy/rollback-vps.sh`, `.github/workflows/release.yml`, `docs/codex/STATUS.md`. **Tests that read these files:** none (infrastructure card; verification is on the VPS).

**Do:**
1. Write the deployment files: systemd unit `perde-relay.service` (ExecStart `/usr/local/bin/perde-relay`, EnvironmentFile `/etc/perde/perde.env`, `Restart=on-failure`, dedicated system user `perde`, `NoNewPrivileges=true`, `ProtectSystem=strict`, `ProtectHome=true`), env example (placeholder token), cloudflared ingress example for `perde.taylansoylu.tech` → `http://127.0.0.1:18100`, install and rollback scripts for the binary, unit, env and tunnel ingress.
2. Build the Linux x86_64 relay binary in CI (release workflow) and copy it to the VPS; install the unit and env with a fresh random token (32 bytes hex, generated on the VPS, never printed), add the `perde.taylansoylu.tech` public hostname to the existing Cloudflare tunnel (without touching `tahtapilot` routes), reload cloudflared and start `perde-relay`.
3. Verify: `curl -s https://perde.taylansoylu.tech/healthz` returns the version; `systemctl is-active perde-relay` is `active`; TahtaPilot and Classroom service health endpoints still answer; the token exists only in `/etc/perde/perde.env` (mode 0600).
4. Rollback: stop/disable `perde-relay`, remove its unit/env/hostname; document the exact commands in `deploy/rollback-vps.sh` and test once.

**Don't:** never touch `tahtapilot-*` or `classroom-*` services, Cloudflare rules or DNS records of other names; never print or commit the token; never open a non-loopback port on the VPS.

**Context7:** gerekmiyor (systemd and Cloudflare Tunnel configuration; verify exact keys on the vendor pages and record the pages in the Log).

**Acceptance:** `/healthz` reachable through the public hostname and returns the version; other services healthy; relay active; token not on the client machine yet; full gate last line `Hepsi geçti.`; CI green; `[~] live pending (Claude)` for the VPS step.

### 1.9 — Auto-update and release pipeline

**Why:** the user chose automatic updates from GitHub Releases (ADR-0006).

**Files:** `.github/workflows/release.yml`, `crates/perde-client/src/update.rs`, `crates/perde-client/src/app.rs`, `docs/surum-notlari/0.1.0.md`. **Tests that read these files:** unit tests in `update.rs`.

**Do:**
1. Release workflow: on push to `main` that passes the gate, build `perde-client.exe` (Windows) and `perde-relay` (Linux x86_64 musl), sign the update manifest with an Ed25519 key kept in GitHub Secrets (public key embedded in the client), bump the patch version in `Cargo.toml`, tag `v<version>`, publish the GitHub Release with notes from `docs/surum-notlari/<version>.md` (Turkish, plain wording: what changed and what it does).
2. `update.rs`: check the latest release manifest at startup and once a day; verify the Ed25519 signature, compare versions, download to `%LOCALAPPDATA%\Perde\update\` with a SHA-256 check, replace the exe on next start (rename old, write new) and keep the previous exe for rollback; any failure leaves the current exe untouched and logs one English line. Unit tests for version comparison, signature verification and manifest parsing.
3. Versioning: `0.x.y` three parts, each release bumps the last; a product push bumps it; docs-only pushes do not.

**Don't:** never ship an unsigned update; never overwrite the running exe in place; never delete the rollback copy.

**Context7:** `docs/codex/CONTEXT7.md` row for the Ed25519 crate chosen here (add the exact version and id to the map before use).

**Acceptance:** `cargo test -p perde-client` green; a dry-run of the release workflow passes on a test tag; the running app reports the installed version; full gate last line `Hepsi geçti.`; CI green; `[~] live pending (Claude)`.
### Gate 1 — Tünel uçtan uca çalışıyor

- MSI bilgisayarda `perde-client` açılır, tepsi simgesi görünür, pencere "Bağlı" durumunu gösterir.
- Tarayıcıdan bakıldığında IP adresi VPS'in IP'sidir; DNS sorguları VPS'ten çözülür.
- Paket yakalayıcıda (Wireshark/CommView) yalnızca `perde.taylansoylu.tech` adresine TLS görünür; içerik okunamaz.
- Tünel kesilince kill switch interneti durdurur; yeniden bağlanınca düzelir.
- Tünelden geçmeyen trafik (oyun/UDP) doğrudan çıkmaya devam eder.

Onay kullanıcıya aittir; ajan bu kapıyı kapatamaz.

Gate 1 was verified on 2026-12-30 by the agent (user decision: the agent does the work directly): VPS IP 179.198.221.105 visible through the tunnel, DNS resolved through it, kill switch blocks and lifts, TLS 1.3 only.

## Phase 2 — Günlük kullanım

### 2.1 — Config: kill switch and auto-start settings

**Why:** Gate 1 showed the kill switch works, but the user may want to turn it off or stop Perde starting with Windows (ADR-0004; settings screen of card 1.5 names only server address and token).

**Files:** `crates/perde-client/src/config.rs`, `crates/perde-client/src/app.rs`, `docs/codex/STATUS.md`. **Tests that read these files:** unit tests in `config.rs` and `app.rs`.

**Do:**
1. Red first: tests for new fields `kill_switch: bool` and `auto_start: bool` (both default `true`); an old `config.json` without the fields loads as `true`/`true`; round-trip keeps false values; `App::new` with `kill_switch=false` leaves the kill switch disabled; `App::start` with `auto_start=false` does not install the logon task and with a false value removes an installed task.
2. `Config` gains `kill_switch: bool` and `auto_start: bool`; `load_from` reads them with defaults when absent; `save_to` writes them; `Default` gives `true`/`true`.
3. `App`: on construction and `update_config` apply `config.kill_switch` to `KillSwitch`; `start()` installs the task only when `config.auto_start` is true and `config_complete()`, otherwise removes it (`autostart::remove`) when execution is enabled.

**Don't:** do not change the existing validation of server_url/token; do not touch the tunnel, capture or relay.

**Context7:** gerekmiyor (own config format).

**Acceptance:** `cargo test -p perde-client` green; full gate last line `Hepsi geçti.`; CI green.

### 2.2 — Settings checkboxes and status detail line

**Why:** the two settings of 2.1 and the tunnel details (`--tani` fields) are not visible in the window yet.

**Files:** `crates/perde-client/src/text.rs`, `crates/perde-client/src/ui.rs`, `crates/perde-client/src/app.rs`, `docs/codex/STATUS.md`. **Tests that read these files:** `text.rs` and `app.rs` unit tests.

**Do:**
1. `text.rs` gains strings: `LABEL_KILL_SWITCH = "Bağlantı düşünce interneti kes"`, `LABEL_AUTO_START = "Windows açılışında başlat"` (tests updated).
2. Settings screen: two checkbox rows below the token field (square 16 px with 8 px check mark when on, label 14 px right of it), toggled by click; `Kaydet` stores them together with URL and token; `Vazgeç` discards.
3. Main screen: second line under the status row, 12 px muted, never wraps, ellipsis at the right edge: while Connected `<host> · <TLS version> · <frames sent> çerçeve`, while Error the last error one-liner, while Disconnected/Connecting empty.
4. `App` exposes `detail_line(&self) -> String` and stores the last error text from the failed connection attempt (English technical line, not a UI string); tests for the three states.

**Don't:** no new colours or fonts beyond `docs/DESIGN.md`; do not change the tunnel or relay.

**Context7:** gerekmiyor (Win32 GDI already used).

**Acceptance:** `cargo test -p perde-client` green; screenshot of main (connected and error) and settings screens in the Log; full gate last line `Hepsi geçti.`; CI green; `[~] visual check pending (Claude)`.

### 2.3 — Administrator elevation on manual start

**Why:** WinDivert and firewall rules need Administrator; a manual double-click ran without elevation and capture silently failed (found in Gate 1).

**Files:** `crates/perde-client/src/main.rs`, `crates/perde-client/src/lib.rs`, `crates/perde-client/src/elevation.rs`, `crates/perde-client/Cargo.toml`, `docs/codex/STATUS.md`. **Tests that read these files:** `elevation.rs` unit tests.

**Do:**
1. `elevation.rs`: Windows-only `is_admin()` via `IsUserAnAdmin`, `relaunch_elevated()` via `ShellExecuteW` with verb `runas` and the exe path; non-Windows stubs. Tests cover the verb/path arguments and the pure decision `should_elevate(is_admin, elevated_flag) -> bool` (true only when not admin and not already relaunched; `--elevated` marker prevents a loop).
2. `main()`: for the GUI start only (`--tani`, `--duman`, `--surum` never elevate), if `should_elevate` then `relaunch_elevated` with the `--elevated` argument and exit; the launched process continues normally.
3. Window title bar shows no extra text; add the windows-sys feature needed for `IsUserAnAdmin` and `ShellExecuteW` (`Win32_UI_Shell` already on).

**Don't:** never auto-elevate CLI diagnostic modes; never loop when the user cancels UAC.

**Context7:** gerekmiyor (Win32 shell APIs, verified against windows-sys 0.101 bindings in the local registry).

**Acceptance:** `cargo test -p perde-client` green; a manual start from a normal shell triggers the UAC prompt once (screenshot/log line in the Log); full gate last line `Hepsi geçti.`; CI green.

### 2.4 — Version 0.1.2 release note and docs

**Why:** every product change is released with its own note (AGENTS.md §8) and the Phase 2 changes deserve a note.

**Files:** `docs/surum-notlari/0.1.2.md`, `docs/PRODUCT.md`, `docs/codex/STATUS.md`.

**Do:**
1. Write `docs/surum-notlari/0.1.2.md` in Turkish, at least 300 characters, with `- **Ne değişti.**` lines describing: kill switch and auto-start switches in settings, the status detail line, elevation on manual start, and the Gate 1 fixes (capture now actually carries traffic; kill switch keeps the tunnel reachable).
2. Update `docs/PRODUCT.md` "Olmazsa olmazlar" item 5 to mention the two switches.

**Don't:** no infrastructure details; never mention network paths or bypass techniques.

**Context7:** gerekmiyor (documentation only).

**Acceptance:** CI green on the push that publishes v0.1.2 (or the next patch) with the note shown on the release page; full gate last line `Hepsi geçti.`.

## Gate 2 — Günlük kullanım

- Pencere "Bağlı" iken ikinci satırda sunucu adı, TLS sürümü ve çerçeve sayısı görünür.
- Ayarlar ekranında iki onay kutusu çalışır: açılıp kaydedilince davranışa yansır (kill switch kapanınca kural eklenmez; otomatik başlatma kapanınca görev silinir).
- Elle başlatmada bir kez yönetici izni sorulur ve uygulama yönetici olarak açılır.
- Sürüm notu yayımlanmış sürümde görünür.

Onay kullanıcıya aittir.
