# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| `0.1.x` | Yes       |

## Reporting a Vulnerability

Please report security vulnerabilities privately through GitHub Security Advisories:

https://github.com/Rotograph/pyirsdk-rs/security/advisories/new

Do not open public issues for suspected security vulnerabilities. Include a clear description of the issue, steps to reproduce, and any minimal input sample if applicable.

## Scope

In scope:

- Parsing untrusted or malformed `.ibt` files and snapshot images (bounds checks, integer overflow, panics, excessive memory allocation).
- YAML session info decoding and parsing (encoding conversion, nesting depth, alias expansion, node limits).
- The Windows shared-memory and broadcast FFI boundary (`src/win32.rs`).
