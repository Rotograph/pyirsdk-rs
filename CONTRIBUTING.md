# Contributing

Contributions are welcome. Keep changes focused, minimal, and consistent with the existing code style and lint rules.

## Local Checks

Run the full check suite before opening a pull request:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test --release
cargo test --doc
cargo package --list
cargo deny check advisories licenses bans sources
```

Clippy denies `unwrap_used`, `expect_used`, `panic`, and `todo` in library code. Tests are allowed to use `unwrap`, `expect`, and `panic` via `clippy.toml`.

## Differential Parity Verification

Behavioral parity is verified against upstream `kutu/pyirsdk` at pinned commit `ff61356973467f4bc0b911813c689cdfaef43293` using `rust-anything` and the harness in `harness/`:

- `harness/generate_cases.py` generates synthetic `.ibt`, multi-buffer snapshot, YAML, and broadcast cases.
- `harness/pyirsdk_oracle.py` runs the pinned Python oracle.
- Run differential checks with `rust-anything diff` after changing parsing, formatting, or telemetry decoding behavior.

## Platform Scope

- Windows live shared-memory and broadcast support lives under `#[cfg(windows)]` in `src/win32.rs`.
- The portable core (`.ibt` reading, binary header parsing, YAML session info parsing, and snapshot reading) compiles across platforms with `#[forbid(unsafe_code)]`.

Keep any new `unsafe` code strictly confined to `src/win32.rs` with clear safety comments.

## Licensing

By contributing, you agree that your contributions are licensed under the MIT License (see `LICENSE`).
