# pyirsdk-rs

Pure Rust port of [kutu/pyirsdk](https://github.com/kutu/pyirsdk) (MIT, pinned reference commit `ff61356973467f4bc0b911813c689cdfaef43293`) for reading iRacing live telemetry (Windows shared memory) and offline `.ibt` telemetry files (cross-platform), verified differentially against Python with [erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything) (`v6.4.0`).

## Architecture & Safety

- All portable modules (`broadcast`, `constants`, `error`, `header`, `ibt`, `irsdk`, `value`, `yaml_parser`) carry `#[forbid(unsafe_code)]`, zero panics on malformed or truncated input, and minimal dependencies (`yaml-rust2` without default features; `windows-sys` on Windows only).
- Crate-level clippy lints deny `unwrap_used`, `panic`, and `todo`.
- Live Windows shared-memory, event, and window-message FFI is isolated inside `#[cfg(windows)] mod win32` (`src/win32.rs`), using RAII handles (`Drop`), volatile reads (`std::ptr::read_volatile`) to avoid aliasing concurrently-written cross-process memory, and a `tick_count`/`tick_count_begin` torn-read retry loop. Every `unsafe` block carries a `// SAFETY:` justification.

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

`IrSdk` can also read dumped shared-memory files or in-memory byte buffers on any platform with `#![forbid(unsafe_code)]`:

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

Differential verification uses a reproducible harness in `harness/pyirsdk_oracle.py` and `harness/generate_cases.py` with synthetic binary `.ibt` and snapshot fixtures. Upstream `kutu/pyirsdk` is cloned locally into gitignored `upstream/pyirsdk` and never vendored.

Verified results:

- Rust tests: 4 unit tests + 9 integration tests (`tests/synthetic_ibt.rs`), 0 failures; `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass cleanly.
- `rust-anything diff`: 2,975 / 2,975 recorded cases match (exact comparison, 8 exports, 97% line coverage of the Python oracle).
- `rust-anything fuzz`: 2,341 / 2,341 fresh cases match (seed `75963694`).
- `rust-anything gate`: passed across all checks (`fmt`, `clippy`, `cargo test`, `unsafe`, `lockfile`, `advisories`, `ported`, `size` at 10.4x under ADR-001 up to 12x, `literals`, `runtime`, `spawns`, `tests`, `panics`, `recording`, `coverage`, `api`, `behavior`, `canary` 56/56, and `held-out` 912/912 on seed `186856095` plus 975/975 on replayed seed `250254643`).
- `rust-anything confidence`: 2,975/2,975 exact match, 0 accepted diffs, 0 failed, `review` status only due to 865 unchecked Python error message texts (error classes matched).

## Intentional Differences from `kutu/pyirsdk`

- Returns typed `Result<T, Error>` on truncated, out-of-bounds, or corrupt `.ibt` / header / variable data instead of crashing with `struct.error` or `IndexError`, and validates all `VarHeader` entries eagerly on startup/open.
- Fixes `IBT.get` bounds check (upstream Python wrote `0 > index >= session_record_count`, which never triggered for non-negative `session_record_count`).
- Fixes `IncidentFlags::REP_MASK` (`0x00FF`) and `IncidentFlags::PEN_MASK` (`0xFF00`) as `u32` constants (upstream Python had trailing commas producing 1-tuples).
- Fixes `IRSDK.get_session_info_update_by_key` returning `None` for missing YAML sections instead of raising `KeyError: 'update'`.
- Uses literal byte subslice matching for YAML section lookup instead of unescaped `re.compile` (avoiding `re.PatternError` or regex injection when a key contains metacharacters).
- Fixes `TrkLoc::ApproachingPits` spelling (upstream: `aproaching_pits`) and provides both `Flags::SERVICIBLE` and `Flags::SERVICEABLE`.
- Closes Win32 event handles via `Drop` (upstream Python did not call `CloseHandle` on `OpenEventW`).
- Uses YAML 1.2 parsing (`yaml-rust2`, keeping timestamps as strings like `CustomYamlSafeLoader`) after applying `pyirsdk`'s CP1252 `YAML_TRANSLATER`, non-printable stripping, and quote/comma escaping.

## What Remains Untested

- Live iRacing simulator connection (`IrSdk::startup`, `Local\IRSDKMemMapFileName`, `Local\IRSDKDataValidEvent`, `http://127.0.0.1:32034/get_sim_status`, torn-read contention under live writes, and Win32 `IRSDK_BROADCASTMSG` delivery): **not tested** against a running iRacing instance (compiled and checked with `cargo check --all-targets` and `cargo clippy --all-targets -- -D warnings` on Windows; payload packing and car-number padding are unit- and differentially tested).
- Non-Windows (`#[cfg(not(windows))]`) compilation: verified via `#[cfg(windows)]` module gating, **not tested** on a Linux/macOS host in this environment.

## License

MIT, preserving the upstream `kutu/pyirsdk` copyright notice.
