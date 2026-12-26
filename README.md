# pyirsdk-rs

[![CI](https://github.com/Rotograph/pyirsdk-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/Rotograph/pyirsdk-rs/actions/workflows/ci.yml)

Pure Rust port of [kutu/pyirsdk](https://github.com/kutu/pyirsdk) (MIT, pinned reference commit `ff61356973467f4bc0b911813c689cdfaef43293`) for reading iRacing live telemetry (Windows shared memory) and offline `.ibt` telemetry files (cross-platform), verified differentially against Python with [erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything) (`v6.4.0`).

Requires Rust `1.88+` (Edition 2024). See [`CHANGELOG.md`](CHANGELOG.md), [`CONTRIBUTING.md`](CONTRIBUTING.md), and [`SECURITY.md`](SECURITY.md) for release notes, contributor checks, and security reporting.

## Installation

Add `pyirsdk` from GitHub pinned to a release tag in `Cargo.toml`:

```toml
[dependencies]
pyirsdk = { git = "https://github.com/Rotograph/pyirsdk-rs", tag = "v0.1.0" }
```

## Architecture & Safety

- All portable modules (`broadcast`, `constants`, `error`, `header`, `ibt`, `irsdk`, `value`, `yaml_parser`) carry `#[forbid(unsafe_code)]`, bounded parsing with zero panics or unbounded allocations on malformed or truncated input, and minimal dependencies (`yaml-rust2` without default features; `windows-sys` on Windows only).
- Crate-level clippy lints deny `unwrap_used`, `expect_used`, `panic`, and `todo` (tests exempt via `clippy.toml`).
- Live Windows shared-memory, event, and window-message FFI is isolated inside `#[cfg(windows)] mod win32` (`src/win32.rs`), using RAII handles (`Drop`), volatile reads (`std::ptr::read_volatile`) to avoid aliasing concurrently-written cross-process memory, and a `tick_count`/`tick_count_begin` torn-read retry loop. Every `unsafe` block carries a `// SAFETY:` justification.
- On Windows, `IrSdk` is `!Send` and `!Sync` because it owns raw Win32 handles and memory-mapped views.

## Usage

### Offline `.ibt` reading (cross-platform)

```rust,no_run
use pyirsdk::{Ibt, Result};

fn main() -> Result<()> {
    let ibt = Ibt::open("telemetry.ibt")?;

    let header = ibt.header();
    let disk_header = ibt.disk_header();
    println!(
        "tick_rate={}Hz, laps={}, records={}",
        header.tick_rate,
        disk_header.session_lap_count,
        ibt.record_count(),
    );

    let first_speed = ibt.get(0, "Speed")?;
    let latest_speed = ibt.get_latest("Speed")?;
    let all_speeds = ibt.get_all("Speed")?;
    let weekend_info = ibt.session_info("WeekendInfo")?;

    println!("{first_speed:?} | {latest_speed:?} | {:?}", all_speeds.map(|v| v.len()));
    println!("{weekend_info:?}");
    Ok(())
}
```

### Live Windows telemetry & broadcast commands

```rust,no_run
#[cfg(windows)]
fn main() -> pyirsdk::Result<()> {
    use pyirsdk::IrSdk;

    let mut ir = IrSdk::new();
    if ir.startup()? && ir.is_connected() {
        ir.freeze_var_buffer_latest()?;
        let speed = ir.get_var("Speed")?;
        let weekend_info = ir.get_session_info("WeekendInfo")?;
        println!("speed={speed:?}, weekend_info={weekend_info:?}");

        ir.cam_switch_pos(1, 0, 0)?;
        ir.shutdown();
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
```

### Cross-platform snapshot mode

`IrSdk` can also read dumped shared-memory files or in-memory byte buffers on any platform with `#[forbid(unsafe_code)]`:

```rust,no_run
use pyirsdk::{IrSdk, Result};

fn main() -> Result<()> {
    let mut ir = IrSdk::new();
    if ir.startup_from_file("snapshot.bin", None)? {
        let speed = ir.get_var("Speed")?;
        println!("speed={speed:?}");
    }

    let raw_bytes: Vec<u8> = std::fs::read("snapshot.bin")?;
    if ir.startup_from_bytes(raw_bytes)? {
        let session_time = ir.get_var("SessionTime")?;
        println!("session_time={session_time:?}");
    }
    Ok(())
}
```

## Parity & Verification (`rust-anything v6.4.0`)

### Committed vs. locally generated verification files

- **Committed in this repository**: `harness/pyirsdk_oracle.py` (9-export Python oracle calling upstream `kutu/pyirsdk`, including `_broadcast_msg`, `is_session_info_utf8`, `parse_to`, `IBT`, `IRSDK`, and `_parse_yaml`) and `harness/generate_cases.py` (synthetic binary `.ibt`, multi-buffer snapshot, YAML 1.1 scalar, duplicate-key, scientific-notation `parse_to`, and corrupt-input case generator).
- **Generated locally and gitignored** (never committed): `upstream/pyirsdk/` (read-only upstream checkout), `.venv/` (Python environment with PyYAML), `harness/cases.jsonl` (generated JSONL inputs), and `harness/pyirsdk_bridge/` (local `rust-anything` PyO3 bridge crate, recordings, and size-budget decision notes). Reproducing the exact `rust-anything` numbers below requires scaffolding that local bridge crate against `harness/pyirsdk_oracle.py`.

### Reproducing verification locally

1. Run the Rust quality, packaging, advisory/license, and test suite:

   ```sh
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   cargo test --release
   cargo test --doc
   cargo package --list
   cargo publish --dry-run
   cargo deny check advisories licenses bans sources
   ```

2. Clone the pinned upstream reference and generate the synthetic differential cases:

   ```sh
   git clone https://github.com/kutu/pyirsdk.git upstream/pyirsdk
   git -C upstream/pyirsdk checkout ff61356973467f4bc0b911813c689cdfaef43293
   python -m venv .venv
   # Activate .venv and install PyYAML (e.g. pip install pyyaml)
   python harness/generate_cases.py
   ```

3. Scaffold or refresh a local `rust-anything` bridge against `harness/pyirsdk_oracle.py` wired to the root `pyirsdk` crate, then run:

   ```sh
   rust-anything record --no-messages --inputs harness/cases.jsonl harness/pyirsdk_bridge
   rust-anything build harness/pyirsdk_bridge
   rust-anything diff harness/pyirsdk_bridge
   rust-anything fuzz harness/pyirsdk_bridge
   rust-anything gate harness/pyirsdk_bridge
   rust-anything coverage harness/pyirsdk_bridge
   rust-anything confidence harness/pyirsdk_bridge
   ```

### Verified results

- **Rust suite**: 10 unit tests + 15 integration tests (`tests/synthetic_ibt.rs`) + 1 doc-test pass in both debug and `--release` builds (0 failures); `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (verified on both Windows and Linux), `cargo test --doc`, `cargo package --list`, `cargo publish --dry-run`, and `cargo deny check advisories licenses bans sources` pass cleanly with zero warnings.
- **Cross-platform CI**: GitHub Actions (`.github/workflows/ci.yml`) runs formatting, clippy, debug/release tests, doc-tests, and `cargo package --list` on both `ubuntu-latest` and `windows-latest`, and `cargo-deny` (`advisories`, `licenses`, `bans`, `sources`) on `ubuntu-latest`.
- **`rust-anything diff`**: 3,221 / 3,221 recorded cases match (exact comparison across all 9 exports, 98% line coverage: 384 / 391 lines of `harness/pyirsdk_oracle.py`).
- **`rust-anything fuzz`**: 2,494 / 2,494 fresh cases match (seed `795976572`).
- **`rust-anything gate`**: passed across all checks (`fmt`, `clippy`, `cargo test`, `unsafe`, `lockfile`, `advisories`, `ported`, `size` at 9.6x with a local size-budget waiver for wrapping the 855-line upstream SDK in a 431-line oracle, `literals`, `runtime`, `spawns`, `tests`, `error cases`, `panics`, `build`, `recording`, `coverage`, `api`, `behavior`, `canary` 64 / 64 across 8 exports, and `held-out` 1,076 / 1,076 fresh/boundary/perturbed inputs on seed `100018770` plus 3,221 / 3,221 full replay consistency).
- **`rust-anything coverage`**: 3,221 recorded cases across 9 exports (`pad_car_num_py`: 282, `pack_broadcast`: 450, `is_session_info_utf8_hex`: 294, `parse_header_hex`: 297, `parse_disk_sub_header_hex`: 279, `read_ibt_hex`: 446, `read_irsdk_snapshot_hex`: 439, `parse_yaml_section_hex`: 435, `parse_to_hex`: 299).
- **`rust-anything confidence`**: 3,221 / 3,221 exact match, 0 accepted diffs, 0 failed; `review` status only due to 849 unchecked Python exception message texts (exception classes matched).

## Intentional Differences from `kutu/pyirsdk`

- **Typed `Result` on corrupt inputs**: returns `Result<T, Error>` on truncated, out-of-bounds, or corrupt `.ibt` / header / variable data instead of crashing with `struct.error` or `IndexError`, validates `VarHeader` entries eagerly on startup/open, and rejects `buf_len == 0` when `session_record_count > 0` or pre-allocation sizes exceed the input buffer.
- **`IBT.get` bounds fix**: rejects out-of-range sample indices cleanly (upstream Python wrote `0 > index >= session_record_count`, which never triggered for non-negative `session_record_count`).
- **`IncidentFlags` mask fix**: `IncidentFlags::REP_MASK` (`0x00FF`) and `IncidentFlags::PEN_MASK` (`0xFF00`) are `u32` constants (upstream Python had trailing commas producing 1-tuples).
- **`get_session_info_update_by_key` missing-key fix**: returns `None` for missing YAML sections instead of raising `KeyError: 'update'`.
- **Literal YAML section lookup**: uses literal byte subslice matching for `\n{key}:\n` ... `\n\n` instead of unescaped `re.compile` (avoiding `re.PatternError` or regex injection when a key contains regex metacharacters).
- **Enum / flag naming**: fixes `TrkLoc::ApproachingPits` spelling (upstream: `aproaching_pits`) and provides both `Flags::SERVICIBLE` and `Flags::SERVICEABLE`.
- **RAII handle cleanup**: closes Win32 event handles via `CloseHandle` on `Drop` (upstream Python did not close the handle returned by `OpenEventW`).
- **Bounded iterative YAML parsing**: parses YAML iteratively via `yaml-rust2`'s event parser with PyYAML 1.1 scalar resolution (`yes`/`no`/`on`/`off`, octal/hex integers, `.inf`/`.nan`, timestamps kept as strings, last-key-wins on duplicate keys) plus safety bounds: nesting depth limit of 64, node limit of 100,000, YAML alias rejection (preventing alias bombs), unhashable map/sequence mapping key rejection (matching PyYAML and preventing exponential key formatting), and integers outside signed `i64` range kept as strings. Minor non-iRacing YAML edge cases differ from PyYAML 1.1 (merge keys `<<`, explicit tags such as `!!float 1`, bare `!`, underscore-suffixed `0_`, `.0` trimmed on float mapping keys, unknown tags, and trailing newline on EOF block scalars).
- **`parse_to` decoding, formatting, and line endings**: formats telemetry values to match Python `repr` output (`b'A'`, `True`/`False`, `[...]`, shortest round-half-to-even floats with `.0` on whole numbers, scientific notation below `1e-4` and at or above `1e16`, `nan`/`inf`/`-inf`/`-0.0`), decodes undefined CP1252 or invalid UTF-8 session-info bytes lossily with `U+FFFD` instead of failing with `UnicodeDecodeError`, and writes `\n` line endings (whereas upstream Python writes `\r\n` on Windows text mode).
- **`parse_yaml_async` omitted**: session-info YAML parsing and caching are synchronous only.
- **Rust helper methods added**: `Ibt::session_info_all`, `Ibt::session_info_raw`, and `IrSdk::parse_to_string` are provided for convenience without requiring temporary files.
- **Thread-safety marker on Windows**: `IrSdk` is `!Send` and `!Sync` on Windows due to owned raw Win32 handles/views.

## What Remains Untested

- **Live iRacing simulator connection & broadcasts** (`IrSdk::startup`, `Local\IRSDKMemMapFileName`, `Local\IRSDKDataValidEvent`, `http://127.0.0.1:32034/get_sim_status` against live iRacing, torn-read contention under live writes, dynamic live `var_headers` layout refreshes, and Win32 `IRSDK_BROADCASTMSG` delivery): **not tested** against a running iRacing instance (compiled and checked with `cargo check --all-targets` and `cargo clippy --all-targets -- -D warnings` on Windows; payload packing, car-number padding, HTTP status parsing, and frozen-layout isolation are unit- and differentially tested).

## Credits & License

- Ported from [kutu/pyirsdk](https://github.com/kutu/pyirsdk) (MIT License, Copyright (c) 2014 Mihail Latyshov).
- Differential parity verified with [erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything).
- Licensed under the MIT License (see `LICENSE`).
