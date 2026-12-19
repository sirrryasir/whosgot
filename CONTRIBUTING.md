# Contributing to whosgot

## Setup

You need a stable Rust toolchain (the minimum supported version is the `rust-version` in `Cargo.toml`). Clone the repository and run the gate once:

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

All three must pass before every commit. CI runs the same gate on Linux, macOS and Windows.

## Layout

| Path | What it holds |
|---|---|
| `crates/whosgot-core` | The model, enrichers, rules, stop planning, JSON schema. No OS calls and no async runtime. |
| `crates/whosgot-sys` | OS probes and actuators (Linux, macOS, Windows). |
| `crates/whosgot-containers` | Docker and Podman through the engine API. |
| `crates/whosgot-tui`, `crates/whosgot-mcp` | The terminal UI and the MCP server. They depend on core only. |
| `crates/whosgot` | The binary and CLI. The only crate that depends on `sys` and `containers`. |
| `crates/whosgot-core/rules/` | Built-in framework, origin and protected-process rules, as TOML. |
| `fixtures/scenarios/` | Recorded machine states for the fake probe. `fixtures/golden/` holds the expected JSON for each. |
| `schema/` | The generated JSON Schema. Regenerate it with `cargo xtask schema`. |
| `testbed/` | A small program the real-OS tests spawn as a listener. |

## Rules for code

- No `unwrap()` or `expect()` in runtime code. Libraries use `thiserror`; the binary uses `anyhow`.
- Data the OS refuses to give is `None` plus an entry in `restricted.missing`, never an error.
- Never store or print environment variable values. Command lines are redacted by default.
- The JSON schema is additive only: add fields, never rename or remove them.
- Code that decides whether a process may be stopped is the most important code in the project. Any change there needs a test in the `stop_*` tests.
- User-facing text uses plain language. No emoji and no em dashes.

## Tests

Test at the seams. The `Probe` and `Actuator` traits have fakes, and scenarios in `fixtures/scenarios/` describe whole machines. Do not test private internals.

- To add a scenario, write a `.toml` file in `fixtures/scenarios/`, add its name to `SCENARIOS` and a `golden_*` test in `crates/whosgot-core/tests/golden.rs`, then run the tests.
- Snapshots use `insta`. When one changes, read the diff with `cargo insta review` and accept it only if the change is intended. If you change a type that appears in the schema, run `cargo xtask schema` too.
- Real-OS tests spawn listeners and signal processes: `cargo test -p whosgot-sys --features real-os`.
- Docker tests need a running engine: `cargo test -p whosgot-containers --features real-docker`.
- Rust code for another OS can be checked on your machine with `cargo check --workspace --exclude whosgot --target x86_64-pc-windows-msvc` (and `aarch64-apple-darwin`) after `rustup target add`. The `whosgot` binary crate needs the target's C toolchain for `ring`, so CI builds it natively on each OS instead.

## Releases

Releases are built by [dist](https://github.com/axodotdev/cargo-dist) from a version tag. The configuration is in `dist-workspace.toml`; after changing it, run `dist generate` to refresh `.github/workflows/release.yml`. Package manager templates are in `packaging/`.

`whosgot` and the library crates it needs go to crates.io together: `cargo publish --workspace --dry-run` checks all of them, and CI builds each one from its package. `testbed`, `xtask` and `fuzz` stay unpublished. A file that a crate reads at build time must be inside that crate's directory, or the published crate does not build. The version is in the root `Cargo.toml`, once for the workspace and once next to each `whosgot-*` dependency.

`cargo xtask notices` prints the licences of every library in the binaries; the release adds that file to the archives.

## Security problems

Do not open an issue or pull request for one. See [SECURITY.md](SECURITY.md).

## Commits

Use conventional commit messages (`feat(core): ...`, `fix(tui): ...`, `docs: ...`). Keep each commit passing the gate.
