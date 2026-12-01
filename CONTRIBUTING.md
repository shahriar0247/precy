# Contributing to Precy

Precy is an MIT-licensed desktop KVM in active development. The most useful contributions improve everyday reliability, platform coverage, and measured video performance.

## Before you start

Check the [roadmap](ROADMAP.md), [current evidence](VERIFICATION.md), and [open issues](https://github.com/shahriar0247/precy/issues). Describe the user-visible problem and the platform involved. For larger changes, open a feature proposal first so we can agree on scope.

## Build and run

Follow the platform dependencies in the [README](README.md#install-from-source), then:

```sh
cargo test --locked
npm ci --prefix desktop
npm test --prefix desktop
npm run build --prefix desktop
cargo build --locked --release --manifest-path desktop/src-tauri/Cargo.toml
```

The desktop links the Rust engine into the same process. Do not start a second engine against the same settings while an instance is running. Use an isolated `PRECY_CONFIG` file for experiments, and never commit personal settings or pairing keys.

## Validate the behavior you change

- State which operating system, desktop session, hardware, and permissions you tested.
- Exercise the feature through its normal UI where possible. A passing build does not prove input injection, capture permissions, or shutdown works.
- Record implemented, automated-tested, live-tested, and unverified states separately.
- Input changes need held-key/button release, disconnect recovery, and emergency-return coverage. Preserve physical input on both computers.
- Video changes need real decode/presentation checks. Report resolution, requested and presented fps, capture-to-presentation estimates, and clock uncertainty. Keep input RTT separate from video latency.
- File changes need cancellation, interruption, integrity verification, and safe destination handling.
- Prefer focused regression tests over tests that repeat an implementation.

Useful native checks include `precy-desktop --ui-check`, `--video-check HOST`, and `--feed-check HOST`. They open real windows, change test sessions, and close the test app afterward. Run them only when it is appropriate to interrupt the current session. See [VERIFICATION.md](VERIFICATION.md) for fixture scripts and evidence.

## Before a pull request

```sh
cargo fmt -- --check
cargo fmt --manifest-path desktop/src-tauri/Cargo.toml -- --check
npx --prefix desktop prettier --check desktop/src
python3 scripts/check-docs.py
```

Explain the problem, the resulting behavior, relevant validation, and any unsupported platform paths. Include current screenshots for visual changes; see [the screenshot guide](docs/SCREENSHOTS.md). Keep changes focused and preserve user settings and unknown configuration fields.

## Privacy and review

Never add typed-input, clipboard-content, pairing-secret, or file-content logging. Diagnostic events should contain bounded operational metadata. Review screenshots and logs before posting them. Report vulnerabilities through [SECURITY.md](SECURITY.md), not a public bug report containing secrets.

Treat other contributors respectfully. We welcome reproducible bug reports, platform testing, accessibility improvements, documentation, and careful reviews as well as code.
