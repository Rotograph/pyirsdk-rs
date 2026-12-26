# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.1] - 2026-12-26

Documentation and packaging only. The library code is the same as in 0.1.0.

### Changed

- docs.rs opens on the Windows build (`x86_64-pc-windows-msvc`), so the live telemetry methods of `IrSdk` are visible by default.
- `README.md` installs `pyirsdk` from crates.io instead of a git tag, and notes that 2 of the 10 unit tests are Windows-only.
- The CI and release workflows use `actions/checkout` 7.0.1.

## [0.1.0] - 2026-12-26

### Added

- Initial pure Rust port of `kutu/pyirsdk` (pinned reference commit `ff61356973467f4bc0b911813c689cdfaef43293`, MIT license).
- Cross-platform portable core (`#[forbid(unsafe_code)]`) for offline `.ibt` telemetry reading (`Ibt`), binary headers (`Header`, `VarBuffer`, `VarHeader`, `DiskSubHeader`), telemetry variable decoding (all 6 types, scalar and array), constants/bitflags, broadcast payload packing (`BroadcastPayload`, `pad_car_num`), snapshot-backed `IrSdk`, and bounded iterative YAML/CP1252 session-info parsing.
- Isolated Windows live-sim FFI boundary (`#[cfg(windows)]` in `src/win32.rs`) with RAII handle cleanup (`Drop`), volatile shared-memory reads, `tick_count`/`tick_count_begin` torn-read retry loop, dynamic header layout refresh, bounded HTTP sim-status check, and broadcast message delivery.
- Helper methods `Ibt::session_info_all`, `Ibt::session_info_raw`, and `IrSdk::parse_to_string`.
- Differential parity harness (`harness/pyirsdk_oracle.py`, `harness/generate_cases.py`) verified with `erkamyaman/rust-anything` (`v6.4.0`): 3,221/3,221 exact matches across 9 exports (98% oracle line coverage), 2,494/2,494 fuzz cases, and 1,076/1,076 held-out gate inputs.
- Repository CI (`ubuntu-latest` and `windows-latest` test matrix plus `ubuntu-latest` `cargo-deny` advisory/license check), Dependabot configuration, `CONTRIBUTING.md`, and `SECURITY.md`.

### Intentional Differences from `kutu/pyirsdk`

- Returns typed `Result<T, Error>` on malformed, truncated, or out-of-bounds inputs instead of crashing, validates `VarHeader` entries eagerly, and rejects `buf_len == 0` with `session_record_count > 0`.
- Fixes upstream `IBT.get` bounds check, `IncidentFlags` mask constants, `get_session_info_update_by_key` missing-key handling, `TrkLoc::ApproachingPits` spelling, and Win32 event handle cleanup on `Drop`.
- Uses literal byte subslice matching for YAML sections (avoiding unescaped regex interpolation), bounded iterative YAML parsing (depth limit 64, node limit 100,000, alias rejection, unhashable map/sequence key rejection, >`i64` ints kept as strings), and lossy CP1252/UTF-8 decoding plus `\n` line endings in `parse_to`.
- Omits `parse_yaml_async`; `IrSdk` is `!Send` and `!Sync` on Windows.

### Not Tested

- Live iRacing simulator shared-memory connection, torn-read contention under live writes, dynamic live header layout refresh, and Win32 `IRSDK_BROADCASTMSG` delivery against a running iRacing instance are **not tested**.
