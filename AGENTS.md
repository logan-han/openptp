# OpenPTP

Tauri 2 app (Rust + React/TS) to move, cull and crop photos on any PTP/MTP camera on macOS and Linux. Read `docs/ARCHITECTURE.md` before changing anything.

## Commands

- Rust: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all`
- Frontend: `pnpm install`, `pnpm typecheck`, `pnpm test`, `pnpm build`, `pnpm e2e` (Playwright against the mock backend)
- App: `pnpm tauri dev`, `pnpm tauri build`
- Self-test of the real app (demo camera, temporary folders): `pnpm tauri build --debug --no-bundle`, then `OPENPTP_SELFTEST=target/selftest/report.json ./target/debug/openptp` (exit 0 = passed); on Linux in Docker: `scripts/linux-selftest.sh`
- Hardware check (read-only): `cargo run -p openptp-core --example probe`
- Cargo may not be on PATH in non-interactive shells: `export PATH="$HOME/.cargo/bin:$PATH"`.

## Conventions

- Australian English spelling in UI text, docs and comments (colour, licence, organise), to match the existing copy.
- Camera-neutral: UI copy, docs, demo content and behaviour never single out one brand. Device-specific facts go in device notes (in `docs/ARCHITECTURE.md` and next to the code that copes with them); handle a quirk by what the camera does, not by its model.
- `crates/openptp-core/src/model.rs` + `settings.rs` are the source of truth for types; keep `src/lib/types.ts` in sync.
- UI colours, spacing and type come from `src/styles/tokens.css` variables only.
- User-facing errors: plain sentences in `CoreError.message`, technical detail in `CoreError.detail`.
- Never delete from a camera before the local copy is verified (see "Data safety rules" in the architecture doc).
