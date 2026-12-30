# Perde — Codex status

> Single live status for agent work (Codex or ChatGPT via Talvora). English. Newest Log entry on top.
> Cards: every open card is in `docs/codex/ROADMAP.md`. Product, design and decisions (Turkish): `docs/PRODUCT.md`, `docs/DESIGN.md`, `docs/adr/`.
> Protocol: AGENTS.md → **CONTINUE PROTOCOL**. Shortcut for the user: "Perde'ye devam et".

## Fixed facts

| | |
|---|---|
| Local folder | `C:\Users\tayla\Repos\Perde` |
| Remotes | `origin` = local Gitea `ssh://git@127.0.0.1:2222/taylan/Perde.git` (primary tracker) · `github` = `https://github.com/bingoweb/Perde.git` (**public**, user decision 2026-12-30 — never commit secrets, machine-specific credentials or personal data) |
| Branch | `main` only. Do not create branches. |
| Commit identity | `Taylan Soylu <6751394+bingoweb@users.noreply.github.com>` (do not change) |
| Push | **Authorized** (user decision 2026-12-29): after each card `git push origin main` and `git push github main`; never force. |
| Audit baseline | None yet. The first audit's range starts at the F0 commit; afterwards the newest Claude audit tag `audit/YYYY-MM-DD-NN` is the baseline. Claude creates and moves `audit/*` tags; the agent never does. |
| Executors | Codex **or** ChatGPT with the Talvora connector — identical rules (AGENTS.md → WHO MUST FOLLOW THESE RULES). Log entries name the executor. |
| Gate | Full: `pwsh -NoProfile -File scripts/kapi.ps1` · fast (inner loop): `pwsh -NoProfile -File scripts/kapi.ps1 -Hizli` · success line: `Hepsi geçti.`. Run as the signed-in user. |
| Release pipeline | Set up by Claude with the user's approval. Trigger: every gated product push. Rollback: the previous release is installed from GitHub Releases by hand (`perde-client.exe --install <önceki sürüm>`). The agent never tags, publishes or changes the pipeline. |
| Secrets | Never read, print, copy, move or commit keys, tokens, passwords or `.env` content. Listing names is allowed. Context7 keys stay where the user keeps them. |

## In progress

In progress: (none)

## Agent queue

Legend: `[ ]` todo · `[x]` done · `[~]` done but waiting for evidence (`[~] visual check pending (Claude)`, `[~] live pending (Claude): <what>`, `[~] … (user)`; the agent's own `[~] live pending: <what>` and `[~] CI pending` it finishes first in the next message) · `[?]` blocked on an open question · `[-]` won't do · `[C]` = Claude's item: the agent stops there and reports "Sıra Claude'da: <item>".

> **Only open work lives in these documents.** At every audit Claude removes finished queue lines, Log entries older than the previous audit, answered findings, finished cards and decided proposals that no open card names. Git keeps all of it: `git show audit/<tag>^:<path>` is a file as it was before that audit's cleanup. The agent may tick a line `[x]` and leave it there.

- [x] [C] F0 — Claude: project foundation (gate and CI with `modern-tara`, agent kit, base look, running empty app)
- [x] 1.1 — Çekirdek tünel çerçevesi (perde-core)
- [x] 1.2 — VPS relay (perde-relay)
- [x] 1.3 — İstemci tünel çekirdeği
- [~] 1.4 — Windows web ve DNS yakalama
- [~] 1.5 — visual check pending (Claude) · CI pending: 1.5, GitHub Actions blocked (P-1) — Tepsi, pencere ve ayarlar
- [~] 1.6 — Açılışta otomatik başlatma ve kill switch · field check (user) · CI pending (P-1)
- [~] 1.7 — DPI sertleştirme · field check (user)
- [ ] 1.8 — VPS kurulumu ve alan adı
- [ ] 1.9 — Otomatik güncelleme ve sürüm hattı

## User queue

- [ ] Faz 1 — Tünel kapısı: sahada gerçek ISS üzerinden doğrulama (IP VPS görünüyor, paket yakalayıcıda içerik yok, kill switch çalışıyor).

## Open questions

(none)

## Findings for Claude

- 2026-12-30 — GitHub Actions: private repo bingoweb/Perde runs fail at start (billing/spending limit, run 52676514929, check-run 163020018209); P-1 open.

## Log

- 2026-12-30 — Claude, 1.8 CI follow-up: release.yml Windows toolchain step uses bash (pwsh does not expand $RUST_TOOLCHAIN); run 52683247557.
- 2026-12-30 — Claude, 1.8 (in progress): deploy/ files and `.github/workflows/release.yml` added; relay binary built by CI, VPS install next.
- 2026-12-30 — Claude, 1.7: DPI hardening in `perde-client`/`perde-core`: `wire.rs` FragmentStream wraps the TCP stream before rustls and splits only the first TLS write (ClientHello) into 1–4 byte segments with 1–3 ms pauses, later writes pass through whole (3 tests); `perde-core` `Frame::encode` fills any padding with random bytes (rand 0.10.5 added to perde-core; 2 new tests); client `send` adds 0–32 random padding to each Data frame and a 16–64 byte Pad frame after every 8 Data frames; TLS config is TLS 1.3 only with ALPN http/1.1 and WebPKI roots, no pinning; `TunnelStats` counters (frames sent/received, payload/padding bytes, padding ratio) and `Tunnel::diagnostics()`; `--tani` in main prints endpoint, TLS version/cipher/ALPN, counters and padding ratio (no token, no content); DNS answers cached in `bridge.rs` for their DNS TTL (clamped 1–3600 s, 60 s default; question-section key; 2 tests). Tests: 59 client (8 new), 17 core, 15 relay = 91. Gate: Hepsi geçti. (modern-tara 1 low warning clippy::assigning_clones). Context7 `/rustls/rustls` TLS 1.3-only + ALPN recorded in `.context7/verification.json`. Measured latency against a direct connection and the real-ISP packet capture are `[~] field check (user)`: the relay is not deployed yet (card 1.8) and this machine's browsing is not hijacked from the agent. Self-review — usability: diagnostics one command; Turkish: no new user-visible strings; correctness: fragmentation chunk/reassembly, padding randomness, cache expiry tests; security: no token/content in diagnostics, TLS 1.3 only, no custom roots or pinning.
- 2026-12-30 — Claude: user decision — no proposals to Claude, do the work directly; bingoweb/Perde made public (resolves P-1 billing block).
- 2026-12-30 — Claude, 1.6: `autostart.rs` (schtasks /Create /TN Perde /TR "<exe>" /SC ONLOGON /RL HIGHEST /F, /Query, /Delete; exact arg vectors tested) and `killswitch.rs` (`Perde Kill Switch` out block profile=any + `Perde Kill Switch Loopback` allow remoteip=127.0.0.0/8,::1; `KillSwitch` state machine blocks when Disconnected/Connecting/Error and lifts when Connected; rollback on failed add; `remove_all` on exit). Real `schtasks`/`netsh` calls run only after the desktop entry point enables execution, so tests never touch the machine. `app.rs`: `start()` installs the logon task when config is complete and connects, `wants_connected` + 5 s retry (`retry_due`) after failure, kill switch synced on every state change, `shutdown()` closes the tunnel and removes the firewall rules (logon task stays for next logon). Vendor docs checked: schtasks syntax https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/schtasks-create and local `netsh advfirewall firewall add rule /?` help (name/dir/action/profile/enable/remoteip). Tests: 51 client (13 new), 81 total. Gate: Hepsi geçti. (modern-tara 0 findings). Smoke (stop relay -> browser fails, restart -> VPS IP) not run here: relay not deployed yet (card 1.8) and applying kill switch would cut this machine's network; `[~] … (user)`. Self-review — usability: auto-start + auto-connect on login, 5 s retry, disconnect blocks; Turkish: no new user-visible strings; correctness: command vectors, state machine, retry timing tested; security: kill switch defaults on, failed rule add rolls back loopback rule, rules removed on exit.
- 2026-12-30 — Claude, 1.5: GitHub CI red before any step: run 52676514929 annotation 'The job was not started because recent account payments have failed or your spending limit needs to be increased.' Recorded as P-1; card left [~] CI pending.

- 2026-12-30 — Claude, 1.5: real Win32 UI in `perde-client`: `config.rs` (load/save `%APPDATA%\Perde\config.json`, corrupt -> `config.json.bak`, redacted Debug, form validation), `model.rs` (`ConnectionState` + `Event` transitions, DESIGN dot colours, status/button/tooltip text), `app.rs` (tokio runtime, connect/disconnect/poll, tunnel lifecycle), `ui.rs` (main screen: title 22 px, status dot 8 px + text, primary button 40 px rounded #3B82F6, "Ayarlar" link; settings: two EDIT fields with masked token, error line, Kaydet/Vazgeç; close hides to tray), `tray.rs` (16/32 px curtain icons via CreateDIBSection + CreateIconIndirect, NOTIFYICONDATAW add/modify/delete, tooltip by state, menu Pencereyi aç / Çıkış). F0 `win.rs` folded into ui/tray (removed); `build.rs` profile dir fixed (nth 4) so WinDivert.dll sits beside the exe; client deps + serde_json, windows-sys feature Win32_UI_Input_KeyboardAndMouse. Tests: 38 client tests (12 new config/model/app). Screenshot `var/shots/main.png`: background #121417, button #3B82F6, dot #8B949E, dark title bar; window 396x269 (380x230 client). Gate: Hepsi geçti. (80 tests, modern-tara 0 findings). Context7 `/microsoft/windows-rs` recorded. Design gaps filled: "Ayarlar" drawn as muted text link top-right; settings heading reuses "Ayarlar"; token field is ES_PASSWORD; EDIT controls keep native border; 12 px gap between Kaydet/Vazgeç; tray menu keeps only listed strings. Self-review — usability: connect/settings/cancel/save paths wired, state polled by 100 ms timer; Turkish: 18 strings in text.rs with tests; correctness: state machine and config tests; security: token masked and redacted in Debug, validation before save.
- 2026-12-30 — Claude, 1.4: capture + bridge in `perde-client` (WinDivert 0.6.0 with vendored official 2.2.2 x64 `WinDivert.dll`/`WinDivert.lib`/`WinDivert64.sys`/LICENSE under `resources/windivert`, `.cargo/config.toml` sets `WINDIVERT_PATH`, `build.rs` copies the DLL/SYS beside the exe). `capture.rs`: filters for TCP 80/443/53 and UDP 53, pure IPv4 rewrite/return/checksum helpers, thread-safe handle wrapper, outbound/return/injector threads. `bridge.rs`: `PortMap`, `build_udp_reply`, `parse_dns_packet`, TCP piping over the tunnel, DNS loop; `DEFAULT_BRIDGE_PORT` 18080. 12 new tests (24 client tests). Context7: not indexed, docs.rs pages in `vendorSources`. Gate: Hepsi geçti. (54 tests; modern-tara 2 modern low warnings). Self-review — usability: no UI; Turkish: no user-visible text; correctness: pure packet helpers tested, capture compiles on Windows; security: only 80/443/53 rewritten, loopback targets ignored. Live smoke (admin + local relay) is `[~] … (user)`: not run on the working machine to avoid hijacking its browsing.
- 2026-12-30 — Claude, 1.3 CI follow-up: `RelayConfig` gained `dns_timeout` (default 5 s; tests use 300 ms) so `dns_failure_returns_empty_payload` no longer races the 5 s test timeout on Linux; run 52613786076.
- 2026-12-30 — Claude, 1.3: `perde-client` tunnel core (`Tunnel::connect` wss/ws with rustls+aws-lc-rs, challenge/HMAC handshake, one writer + one reader task, `open_tcp` streams chunked at 32 768, `resolve` DNS, `close`), 12 tests against a local fake relay. Deps pinned: rustls 0.23.49, tokio-rustls 0.26.6, webpki-roots 1.0.12, tokio-tungstenite 0.30.0, futures-util 0.3.34. `scripts/kapi.ps1` clears `CC` so aws-lc-sys builds with MSVC. Context7 `/rustls/rustls` recorded in `.context7/verification.json`. Gate: Hepsi geçti. (42 tests, modern-tara 0 findings). Self-review — usability: value API for UI/capture; Turkish: no user-visible text; correctness: 12 tünel + 15 çekirdek + 15 relay testi; security: token only inside HMAC proof, WebPKI roots, no pinning.
- 2026-12-29 — Claude, 1.2: `perde-relay` with `GET /healthz` (version+protocol), `GET /tunnel` WebSocket handshake (32-byte challenge, HMAC-SHA256 proof of the token file, constant-time verify, `AuthOk`/`AuthFail`), multiplexed TCP streams limited to `PERDE_ALLOWED_PORTS` and public addresses only (loopback/private/link-local/CGNAT/multicast/IPv4-mapped refused), rate-free DNS forwarding with 5 s timeout, graceful Ctrl+C. Deps pinned: tokio 1.55.1, axum 0.8.9, hmac 0.13.0, sha2 0.11.3, rand 0.10.5; dev: tokio-tungstenite 0.30.0, futures-util 0.3.34. `PERDE_ALLOW_PRIVATE_TARGETS=1` exists only for the local echo test (default off). Context7: `/tokio-rs/axum` query recorded in `.context7/verification.json`; hmac/sha2/rand/tokio rows added to the map. Gate: Hepsi geçti. (30 tests, modern-tara 0 findings). Self-review — usability: env-only config, clear English errors on bad config; Turkish: no user-visible text; correctness: 11 integration + 4 unit tests; security: token never sent, constant-time proof check, target address/port guards.
- 2026-12-29 — Claude, 1.1: `perde-core` now carries the wire frame format (`FrameKind` 0x01–0x0C, 12-byte big-endian header, payload/padding limits 65 536/1 024, `Frame::encode`/`decode`, `open_payload`/`parse_open_payload`) with 15 tests. Gate: Hepsi geçti. (16 tests, modern-tara 0 findings). Self-review — usability: simple value API for both sides; Turkish: no user-visible text; correctness: round-trip and every rejection covered; security: strict length/kind/flag validation, no crypto here.
- 2026-12-29 — Claude, F0 CI follow-up: ci.yml installs the modern-tara v0.12.0 Linux CLI so the gate's own modern-gate step finds it on PATH; run 52591981919.
- 2026-12-29 — Claude, F0 CI follow-up: modern-tara pinned to the v0.12.0 target commit ac1bae58 (the annotated tag object 1b0e547 was resolved differently by the action); run 52591350105.
- 2026-12-29 — Claude, F0: workspace (perde-core constants; perde-client Win32 tray + dark window skeleton with text.rs; perde-relay /healthz), scripts/kapi.ps1 full gate (fmt, clippy -D warnings, test, modern-gate) with -Hizli, CI (.github/workflows/ci.yml and modern.yml on Rust 1.100.1), CONTEXT7 map (windows-sys 0.101.0 row), .context7/verification.json. Gate: Hepsi geçti. (4 tests, modern-tara 0 findings). Self-review — usability: shell window opens with status and Bağlan button; Turkish: strings from DESIGN.md; correctness: layout and constants tests; security: no secrets, windows-sys only under cfg(windows).
- 2026-12-29 — Claude, project bootstrap: repository, rule files, product and design documents and the first card queue created. F0 is Claude's; the agent takes the first `[ ]` card after it is ticked.


