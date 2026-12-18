# tgram

## Set up for a user

1. From this source checkout, run `rustc --version` and `cargo --version`.
   Use current stable Rust with a native C toolchain for bundled SQLite.
   If missing, use the official instructions at https://rustup.rs/ and the
   platform prerequisites at https://www.rust-lang.org/tools/install.
2. Run `cargo install --locked --path .`. Ensure Cargo's bin directory is on
   PATH. Check `tgram --version`, then `tgram send me test --dry-run --json`.
   Expect `ok:true`, `delivery:"not_started"` and `resolved:false`.
3. Ask the account holder: "Create your own app at https://my.telegram.org/apps.
   Set TG_API_ID and TG_API_HASH locally. Run tgram login in your terminal.
   Enter the phone, code and two-step password there, not in chat."
   For another account, use `--profile NAME` on login and every later call.
4. Run `tgram --read-only whoami --json` only with the user's agreement.
   Success is `ok:true` and an account object. Do not paste the identity into logs.
5. If a profile is missing, check the profile name, configuration path and
   Cargo bin directory before asking the user to log in again. If busy, let
   the other command finish. For flood waits, stop until retry_after elapses.
   Never reuse a session from another client or ask for a code or password.

## Working in this repository

- `src/cli.rs` owns validation and write classification. `src/config.rs` owns
  private files, watcher locks and cooldowns. `src/session.rs` wraps SQLite session
  access and the watcher's in-memory overlay. `src/peer.rs` resolves peers and applies policy.
- `src/network.rs` pages history for `src/read.rs`, `src/watch.rs` and sync.
  `src/qr.rs` is terminal-only. `src/video.rs` parses MP4 headers.
  `src/browse.rs` implements detail queries. `src/send.rs` handles
  mutations. `src/archive.rs` owns local snapshots and substring search.
- `src/insights.rs` covers archive analysis and retention. `src/manage.rs` owns
  folders, stickers and moderation. `src/ui.rs` reuses the reply policy and receipts.
- `src/mcp.rs` exposes a fixed set of reads and a preview. Never map arbitrary
  client input to general argv, shell commands, file paths or profile selection.
- Run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`,
  `cargo test --locked` and `cargo build --release --locked`.
- Use synthetic fixtures only. Do not make live requests in tests. No real
  credentials, contact details, messages, session databases or local exports.
- Do not send just to test installation. Never retry an uncertain write.
  Preserve the original receipt and compare its IDs in the correct chat.

## Code Review Rules

Flag any path that can select the wrong chat, disclose login messages, bypass
read-only or peer rules, retry a write, lose partial receipts, skip messages
after a gap, or overwrite a download. Check stdout as a machine interface.
Give a minimal reproduction with fake data, the result and the expected result.
