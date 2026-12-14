# Changelog

Precy is currently a development release. Entries describe the repository state; they do not imply a signed, stable binary release.

## 0.3.2 — 2026-12-14

### Fixes
- Linux: crossing to another computer no longer fails with "Bad file descriptor (os error 9)". Input capture closed each device's file descriptor while setting up the grab, so the first read after a crossing failed and capture kept restarting.

## 0.3.1 — 2026-12-14

### Latency and feel
- Pointer updates are sent the moment they happen instead of on the next 1 ms tick; idle links only send a 40 ms keepalive.
- Network receive, encryption and sending no longer hold the lock the input path uses, removing random stalls during fast movement.
- Clients block on the socket instead of sleep-polling, and display-geometry checks moved off the injection path (on macOS these WindowServer calls periodically paused input).
- Cursor position for edge detection is polled off the input path and only rapidly near screen edges, so forwarding a mouse frame never waits on the X server.
- libinput settings (speed, acceleration profile, natural scrolling, tapping…) are copied onto the forwarding devices immediately at session start, so sensitivity no longer jumps to defaults.

### Reliability
- Saving the layout, per-computer options and input settings apply live to a running host with no reconnect (~40 ms).
- Fixed the host losing input capture after a save: the new grab raced the previous session's virtual devices ("No such device"). Device setup now skips vanishing devices and Precy's own clones, and capture recovers automatically.
- Clients accept a restarted host immediately; hosts probe every candidate address every 50 ms while reconnecting.

### Docs
- README documents everything new in 0.3 (layout editor, switching, hotkeys, gestures, follow pointer, logs, tray behavior).

## 0.3.0 — 2026-12-14

Created by Ahmed Shahriar.

### Seamless crossing, rebuilt

- New layout-space crossing engine: the pointer only switches at a real screen edge, carries its overshoot across, and returns without the old 180 ms lockout, so fast circles between computers work.
- Linux X11 capture now reads the compositor's real (accelerated) cursor position. The previous raw-count estimate drifted from the visible cursor, which made fast moves miss the edge and slow moves cross mid-screen.
- Mouse motion is batched per evdev frame, so diagonal movement arrives together.
- The host cursor is hidden and parked while another computer has control (X11 pointer grab).
- High-resolution wheel events no longer leak to the host, so scrolling on a client no longer scrolls the host too.
- Direct client-to-client switching when two clients touch in the layout.
- Touchpad support on X11 hosts: one-finger movement, tap-to-click and two-finger scrolling are forwarded while remote; three- and four-finger swipes can run actions.
- Hot-plugged input devices are grabbed correctly.

### Per-computer options (double-click a screen)

- Pointer speed and acceleration, scroll speed, natural/inverted scrolling, horizontal inversion.
- Key remapping per computer with presets (Ctrl ↔ ⌘, Alt ↔ ⌘, Caps Lock → Ctrl).
- Size by native resolution, DPI scaling or physical millimetres, detected automatically from the client.
- Enable/disable switching, display names, address and port.

### Input switching

- Switch delay, double-tap-to-switch, dead corners, edge gap tolerance, optional Esc×5 return.
- Hotkeys: move pointer to a computer, return home, cycle, lock pointer (Scroll Lock by default), send key combos.
- Touchpad gesture bindings with macOS-style presets.

### Desktop

- New logo and icon set used for the app, tray and installers.
- Reorganized navigation: Overview, Layout, Remote screen, Files, Input, Keyboard, Clipboard, Connection, Logs, About.
- Advanced layout editor: fixed view while dragging, right/middle-drag panning, wheel and pinch zoom, two-finger pan, edge snapping with guides, resize handles with aspect lock, fit-to-view.
- Follow pointer: the remote screen opens fullscreen when the pointer crosses to that computer and hides when it returns.
- Drag and drop files anywhere, or onto a computer to send directly; multiple files at once.
- Live log viewer with filters, pause, copy and clear.
- Closing the window keeps Precy running in the tray; tray left-click reopens it and "Return pointer here" is available from the tray.
- Per-link round-trip time display.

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
