# Where Precy goes next

Precy 0.2 is a development checkpoint, not a completed reliability or high-performance release. This roadmap separates shipped foundations from work that still needs engineering and evidence. It is product direction, without promised delivery dates.

## Foundations in place

- [x] One Rust engine behind the React/Tauri desktop and authenticated local MCP.
- [x] Encrypted input sessions, reconnect handling, emergency return, and held-input cleanup tests.
- [x] Display layout editing and visible platform permission controls.
- [x] Direct encrypted files with progress, cancellation, integrity verification, and interrupted-transfer recovery tests.
- [x] Native H.264 capture and real Linux↔Mac decode/presentation evidence.
- [x] Host-side stream quality requests, fullscreen and detached feed windows, and native MKV recording.
- [x] Bounded structured diagnostics, native fixtures, platform build jobs, and a public verification record.

These checkmarks mean the foundations exist; they do not erase the coverage gaps below. [See the evidence](VERIFICATION.md).

## 1. Trust every crossing

Make daily connection and recovery boring, measurable, and repeatable.

- [ ] Run longer physical-input sessions in both host/client directions on Linux, macOS, and Windows.
- [ ] Cover denied and revoked permissions, screen changes, negative coordinates, sleep/wake, packet loss, and repeated role changes in a repeatable two-machine lab.
- [ ] Complete Windows native acceptance for hooks, injection, capture, tray behavior, and packaging.
- [ ] Validate physical media, brightness, function keys, and individual shortcut overrides across platforms.
- [ ] Improve first-run pairing and trusted-device identity beyond a shared pairing key.

## 2. Make the feed feel local

Profile the pipeline before promising a refresh rate.

- [ ] Isolate capture, encode, transport, decode, presentation, and physical scanout costs at each resolution.
- [ ] Reduce copies and queueing; investigate a native GPU viewer where the system webview limits throughput.
- [ ] Adapt stream quality to measured network and decode capacity.
- [ ] Validate sustained high-refresh modes on hardware that can actually capture and present them.
- [ ] Exercise background/minimized recording, save-picker workflows, long recordings, and disk-pressure recovery.
- [ ] Expand source-side scaling and validate hardware codec paths across platforms.

The latest LAN motion results and their limits are [recorded here](VERIFICATION.md#motion-benchmarks-and-limits). A 144 Hz refresh interval is about 6.94 ms. Input RTT and full video latency are different measurements; a frame-rate setting is not a performance result.

## 3. One workspace across machines

- [ ] Finish virtual-display lifecycle and crash-cleanup coverage for Linux and Windows providers, plus selectable pixel-exact Mac modes.
- [ ] Validate expanded monitor mapping and legacy focus-control IPC; keep the normal video feed view-only by default.
- [ ] Grow Files into a queue with folders and richer recovery.
- [ ] Verify the new opt-in encrypted text/file clipboard sharing on physical Linux/macOS/Windows peers, including permission revocation and reconnects.
- [ ] Add a content-free diagnostic export and clearer actionable connection health.

Pick a concrete workflow and help verify it. [Contributing](CONTRIBUTING.md) explains how to propose, build, test, and report a change.
