# Contributing to DeepRust

Thank you for your interest in **DeepRust**! Contributions of all kinds are welcome — especially **hardware compatibility reports** for DeepCool Digital devices that haven't been confirmed yet.

## Hardware Verification Reports

Currently, only **CH270-DIGITAL (`3633:0016`)** is confirmed working on physical hardware. If you own another DeepCool Digital case, air cooler, or AIO cooler (`CH170`, `CH160`, `CH690`, `CH760`, `CH560`, `CH360`, `MORPHEUS`, `AK400`, `AK500`, `AK620`, `LD-Series`, `LQ-Series`, `LS-SE`):

1. Close the official DeepCool app (on Windows) or install `packaging/70-deeprust.rules` (on Linux).
2. Run:
   ```bash
   deeprustd --list
   deeprustd --status
   ```
3. Run `deeprust-gui` or `deeprustd --mode cpu` and observe what appears on the physical display.
4. Open a [Device Compatibility Report](https://github.com/Web-Zhaba/DeepRust/issues/new?template=device-report.yml) with the output and a brief note (or photo) of what worked and what didn't.

## Development Setup

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace --release
```

### Design Principles

- **Zero external crates** in `deeprust-core` and `deeprustd`.
- **Minimal dependencies** in `deeprust-gui` (software rendering only — no Electron, WebView, or GPU drivers).
- **Clean-room MIT code**: never commit proprietary binaries, `.asar`, `.dll`, `.exe`, fonts, or GPL-licensed source code.

## Pull Requests

1. Fork the repository and create a branch from `main`.
2. Keep changes focused and run `cargo test --workspace` (and `clippy` on Linux if available).
3. Describe the change and any hardware/OS you tested it on.
