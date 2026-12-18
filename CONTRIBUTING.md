# Contributing to tgram

## Before you start

Open an issue before making a large change. Explain the command you want
to type and what you expect to see. Use a made-up chat and sample text.
Report security concerns privately as described in [SECURITY.md](SECURITY.md).
Never attach an account session, raw update, config file or real archive.

## Set up

Use current stable Rust, Cargo and a C compiler for SQLite. From a checkout:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

Preview a message with `cargo run --locked -- send me hello --dry-run`.
No API credentials are necessary. Keep automated tests offline.

## Send a patch

- Keep the command contract and help text in sync.
- For a behavior change, add a focused offline test.
- Include a changelog entry and update both READMEs.
- List the platforms you ran and those you did not.
- Keep private values out of terminal captures and examples.
- For write paths, explain what happens on interruption after dispatch.
- For archive changes, demonstrate that existing snapshots still open.
- Review [AGENTS.md](AGENTS.md) for the expected safety checks.
