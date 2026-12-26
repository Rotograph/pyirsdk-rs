# pyirsdk-rs

Pure Rust port of [kutu/pyirsdk](https://github.com/kutu/pyirsdk) (MIT, pinned reference commit `ff61356973467f4bc0b911813c689cdfaef43293`), built and differentially verified with [erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything) (`v6.4.0`).

## Scope

- Binary structs: `Header`, `VarBuffer`, `VarHeader`, `DiskSubHeader`
- Status, warning, flag, camera, pit, session, wetness, incident, and command constants/bitflags matching `irsdk.py`
- Offline `.ibt` telemetry reader (`IBT` parity)
- Session YAML parser matching `CustomYamlSafeLoader` (cp1252 decoding and control-character stripping, plus quoted string handling)
- Live Windows shared-memory reader and broadcast message sender (`IRSDK` parity, gated behind `#[cfg(windows)]` with a minimal, documented `unsafe` boundary)
- Optional PyO3 bridge crate only while running `rust-anything` differential checks, or if Python callers are needed later

## Workflow

See [PROMPT.md](PROMPT.md) for the step-by-step porting prompt using `rust-anything`.

## License

MIT. Preserves the upstream copyright notice from `kutu/pyirsdk`.
