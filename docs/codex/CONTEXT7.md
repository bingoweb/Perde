# Context7 map — Perde

Maintained by Claude (CONTEXT7 PROTOCOL in AGENTS.md). Every id below was checked against Context7 on 2026-12-29. Use the id exactly as written; do not call `resolve-library-id` for these. **Gap** = the pinned version is newer than the newest version Context7 has indexed: use the id for long-stable APIs and confirm changes in the Official link. Versions come from the project's lock and manifest files.

| Area | Pinned | Context7 id | Official (vendorSources) |
|---|---|---|---|
| Win32 API (`windows-sys`) | `windows-sys` 0.101.0 | `/microsoft/windows-rs` | https://microsoft.github.io/windows-docs-rs/ |
| Rust standard library | `rustc` 1.100.1 | `/websites/doc_rust-lang_stable_std` | https://doc.rust-lang.org/std/ |
| Context7 itself | only through `talvora_context7_docs {libraryId, query}`, which records every query | `/upstash/context7` | https://context7.com/docs |

Cards 1.2–1.9 add the rows for their crates (axum, tokio, rustls, tokio-tungstenite, hmac, sha2, rand, windivert) before using them.
