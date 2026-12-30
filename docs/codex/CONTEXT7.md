# Context7 map — Perde

Maintained by Claude (CONTEXT7 PROTOCOL in AGENTS.md). Every id below was checked against Context7 on 2026-12-30. Use the id exactly as written; do not call `resolve-library-id` for these. **Gap** = the pinned version is newer than the newest version Context7 has indexed: use the id for long-stable APIs and confirm changes in the Official link. Versions come from the project's lock and manifest files.

| Area | Pinned | Context7 id | Official (vendorSources) |
|---|---|---|---|
| Windows packet capture | `windivert` 0.6.0 (vendored WinDivert 2.2.2) | **not in Context7** (tried `/rust-windivert/windivert` → 404); vendor docs only | https://docs.rs/windivert/0.6.0/windivert/ — https://docs.rs/windivert-sys/0.10.0/windivert_sys/ |
| WebSocket server (relay) | `axum` 0.8.9 | `/tokio-rs/axum` | https://docs.rs/axum/0.8.9/axum/extract/ws/index.html |
| TLS client | `rustls` 0.23.49, `tokio-rustls` 0.26.6 | `/rustls/rustls` | https://docs.rs/rustls/0.23.49/rustls/ |
| WebSocket client | `tokio-tungstenite` 0.30.0 | not looked up yet | https://docs.rs/tokio-tungstenite/0.30.0/tokio_tungstenite/ |
| HMAC proof | `hmac` 0.13.0, `sha2` 0.11.3 | not indexed under the tried id `/rustcrypto/mac`; use the vendor docs | https://docs.rs/hmac/0.13.0/hmac/ |
| Random nonces | `rand` 0.10.5 | not looked up yet | https://docs.rs/rand/0.10.5/rand/ |
| Async runtime | `tokio` 1.55.1 | not looked up yet | https://docs.rs/tokio/1.55.1/tokio/ |
| Update signature | `ed25519-dalek` 3.0.0 | `/dalek-cryptography/curve25519-dalek` (ed25519-dalek README) | https://docs.rs/ed25519-dalek/3.0.0/ed25519_dalek/ |
| HTTP client (update) | `ureq` 3.6.1 | not looked up; vendor docs | https://docs.rs/ureq/3.6.1/ureq/ |
| Win32 API (`windows-sys`) | `windows-sys` 0.101.0 | `/microsoft/windows-rs` | https://microsoft.github.io/windows-docs-rs/ |
| Rust standard library | `rustc` 1.100.1 | `/websites/doc_rust-lang_stable_std` | https://doc.rust-lang.org/std/ |
| Context7 itself | only through `talvora_context7_docs {libraryId, query}`, which records every query | `/upstash/context7` | https://context7.com/docs |

Cards 1.4–1.9 add the rows for their crates (windivert, Ed25519) before using them.
