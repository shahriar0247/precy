# Changelog

Precy is currently a development release. Entries describe the repository state; they do not imply a signed, stable binary release.

## 0.2 development checkpoint — 2026-12-01

### Desktop and daily use

- React/Vite desktop interface in Tauri, connected to the real Rust engine.
- Computers, display layout, dedicated Video feed, Files, and Settings pages.
- Visible OS permission state, request controls, app icons, and platform tray integration.
- Single-process desktop engine lifecycle, reconnect recovery, held-input cleanup, and emergency return.
- Shortcut profiles and individual overrides, including portable media-key mappings.

### Sharing and video

- Authenticated encrypted input, direct file transfer, and native H.264 display streaming.
- File progress, cancellation, resume, integrity verification, and safe publication.
- Viewer-side quality presets, frame-rate and bitrate requests, and macOS source-side scaling within the source's sharing grant.
- Fullscreen and a separate fullscreen feed window; fit and 1:1 presentation.
- View-only video that keeps normal edge input independent.
- Timestamped MKV recording of the received H.264 stream without re-encoding.
- Experimental WebGL presentation, with Canvas as the tested default.
- Optional platform virtual-display integration with explicit capability and provider requirements.

### Engineering

- Authenticated local IPC and MCP controlling the running app.
- Bounded structured diagnostics and crash-location reporting without sensitive payload logging.
- Native UI, input, file recovery, streaming, and lifecycle fixtures; three-platform build workflow.
- Repeatable local macOS signing helpers to preserve application identity across updates.

### Current limits

Native Windows runtime validation, broader physical acceptance, background recording, virtual-display provider coverage, and sustained high-refresh video performance still need work. The current build does not achieve native 144 Hz or 1 ms video latency. See [measured results](VERIFICATION.md#motion-benchmarks-and-limits) and [what is left](README.md#what-is-left).
