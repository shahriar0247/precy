# PrecisionKVM — Rust Rewrite Prompt

You are an expert Rust + systems engineer. Rewrite **PrecisionKVM**, an existing
Python software-KVM, as a fast, crash-resistant Rust application. Work in the
already-scaffolded workspace `precision-kvm-rs/`. Do not re-architect away from
the instructions below — they are deliberate.

## Read first (the spec is the existing code)

Reference implementation — treat it as the functional spec, port *behavior*,
not line-by-line code:

- `../precision-kvm/precision_kvm/transport.py` — EventBuffer semantics,
  framed transport, TLS + SHA-256 cert pinning, pairing-token auth
- `../precision-kvm/precision_kvm/session.py` — host orchestration: per-link
  buffers, alias-based peer routing, watchdog that drops a silent *active*
  link to release the grab, emergency stop, channel separation
  (input / clipboard / screen-share on separate connections)
- `../precision-kvm/precision_kvm/keymap.py` — VK/scan → macOS keycode tables,
  remapping engine, presets (`native`, `option_cmd`, `ctrl_cmd`, `mac_layout`)
- `../precision-kvm/precision_kvm/portal_bridge.py` — freedesktop InputCapture
  portal usage: `CreateSession2`, `SetPointerBarriers`, `ConnectToEIS`,
  `Activated`/`Deactivated`/`Disabled` signals, `Release` with cursor warp.
  Port this D-Bus conversation to `zbus` directly — no subprocess needed.
- `../precision-kvm/precision_kvm/linux_capture.py`, `linux_input.py`,
  `linux_inject.py` — evdev grab + uinput injection on Linux
- `../precision-kvm/precision_kvm/windows.py`, `windows_inject.py` —
  LL hooks + SendInput
- `../precision-kvm/precision_kvm/mac.py`, `mac_capture.py` — CGEventTap /
  CGEventPost
- `../precision-kvm/precision_kvm/clipboard.py`, `screenshare.py`,
  `video_udp.py`, `discovery.py`, `geometry.py`, `scroll.py`, `touchpad.py`,
  `benchmark.py`, `deploy.py`, `priority.py`
- `../precision-kvm/tests/` — port these pytest cases to `cargo test` as you
  implement each module

Also study `https://github.com/feschber/lan-mouse` — its crate split
(input-capture / input-emulation / input-event), its GTK4 frontend, and its
`test-capture`/`test-emulation` dev binaries are the model for our layout and
dev tooling.

## Why the rewrite (the problems to kill)

- Random hangs and crashes — the Python version relies on threads + blocking
  sockets + the GIL. The rewrite uses `tokio` for all I/O and scoped threads
  only where an OS API requires a blocking loop.
- Two separate apps/flows — now **one binary, one codebase**: the same app
  detects/picks its role. `Client` shows a deliberately minimal UI;
  `Host` shows the full UI.
- TCP head-of-line on the input path — input moves to **UDP + DTLS**.
- Python packing fragility — a single `cargo` workspace, `cargo run` to debug,
  no install step.

## Hard requirements

1. **Single binary** `pkvm`: `pkvm`/`pkvm gui` → GTK UI, `pkvm daemon` →
   headless, `pkvm cli` → terminal control, `pkvm test-capture` /
   `pkvm test-emulation` dev binaries like lan-mouse's. Role (host/client)
   is a runtime choice persisted in `~/.config/pkvm/config.toml` — the app
   itself is identical on every machine.
2. **Transport: UDP + DTLS.** Use `dimpl` (preferred — small, maintained
   webrtc-rs successor) or `webrtc-dtls`. Self-signed cert via `rcgen`;
   SHA-256 fingerprint pinning + pairing token, both compared with a
   constant-time function (keep the Python security model). Keep TCP only
   where reliability beats latency: **clipboard and screen-share ride their
   own separate connections** so bulk data can never starve input.
3. **UI: GTK4 + libadwaita** (same stack as lan-mouse). Design language:
   `adw::NavigationView` pages, `StatusPage` empty states, `PreferencesPage`
   for settings, `Toast` for feedback. Two views by role:
   - **Client view** (minimal): pair/import card, connection status,
     fingerprint, disconnect button. Nothing else.
   - **Host view** (full): monitor-topology canvas (drag client boxes to
     edges/corners — port the layout model from `ui.py`/`geometry.py`),
     client list with per-client settings, latency graph (port `benchmark.py`),
     keymap editor, pairing/export button, start/stop sharing.
4. **Runs in debug without install**: `cargo run -p pkvm-app` on the dev
   machine. No root, no daemon install, no packaging required to iterate.
5. **Fully cross-platform, both roles, all three OSes**: Windows, macOS and
   Linux each work as **host** (capture) *and* **client** (emulation). Every
   platform-specific dep is `#[cfg(target_os = ...)]`-gated;
   `cargo check --workspace` must succeed on each OS for the others' backends
   untouched. CI matrix: `cargo check/clippy/test` on windows, macos, ubuntu.
6. **Native key layout per OS** — this is deeper than "swap Alt and Win":
   transmit *physical position*, not characters. Canonical key ids are
   normalized scancodes (evdev-position on Linux, set-1 scan/VK on Windows,
   virtual keycodes on macOS); the **receiver** maps them into its own
   native layout — so "the key left of Space" lands on ⌘ on a Mac and Alt
   on Windows. Port and generalize `keymap.py` to *all three* directions
   (Win→Mac, Win→Linux, Mac→Win, …), with per-client presets
   (`native`, `option_cmd`, `ctrl_cmd`, `mac_layout`) and the free-form
   `scan:`/`mac:` override table. Modifier conventions per OS are a
   first-class concept, not a hack.
7. **Native-feeling UI per platform**: GTK4/libadwaita everywhere (the
   lan-mouse stack — GTK runs natively on Win/macOS), but respect each OS's
   conventions: platform window decorations, dark-mode following, sensible
   defaults for shortcuts/menus, and icons that exist on that platform.
   (If a future maintainer wants *truly* native widgets, the swap point is
   isolated to `pkvm-app` — Slint's fluent/cupertino styles are the
   fallback; its GPLv3 license is a hard constraint to weigh then.)
8. **Watchdog + grab safety**: an active link silent >5s must be dropped and
   local input released (port `_watchdog`); `release_all` on disconnect so no
   client is left with stuck modifiers; hold-Esc emergency stop (1.5s,
   configurable); Ctrl+Alt+F12 local return.

## Crate map (workspace, already scaffolded)

| Crate | Responsibility | Key deps |
|---|---|---|
| `pkvm-protocol` | Wire types, encode/decode (postcard), PeerSettings, `keymap` module (per-OS tables + presets, ported from `keymap.py`) | serde, postcard |
| `pkvm-net` | UDP transport, DTLS handshake, framing, EventBuffer, ping/pong, reconnect, metrics | tokio, dimpl, rcgen, thiserror |
| `pkvm-capture` | `Capture` trait + backends: `input-capture-portal` (zbus/ashpd), `evdev`, `layer-shell` (wlroots), `windows`, `macos` | zbus/ashpd, evdev, gtk4-layer-shell, windows, core-graphics |
| `pkvm-emulate` | `Emulate` trait + backends: `uinput`, `libei`, `windows` (SendInput), `macos` (CGEvent) | evdev/uinput, windows, core-graphics |
| `pkvm-app` | clap subcommands, GTK4/adw UI, session orchestration (port HostSession/ClientSession), config.toml, mDNS discovery (`mdns-sd`), systemd user service | gtk4, libadwaita, tokio, toml, mdns-sd |

Feature gates per-platform deps with `#[cfg(target_os = ...)]` —
`cargo check` must pass on every OS without missing-system-lib errors for
other platforms' crates.

### Per-platform backend matrix (every OS can host *and* client)

| OS | Capture (host) | Emulation (client) | Notes |
|---|---|---|---|
| Linux (GNOME/KDE Wayland) | InputCapture portal → evdev grab | uinput → libei | portal needs GNOME ≥45 / Plasma ≥6.1 |
| Linux (wlroots: Sway/Hyprland) | `wlr-layer-shell` edge bars + evdev | `wlr-virtual-pointer`/`virtual-keyboard` or uinput | uinput is the compositor-agnostic fallback |
| Linux (X11) | XInput2 (WIP upstream too) | uinput / XTest | capture on X11 may defer |
| Windows | `WH_KEYBOARD_LL`/`WH_MOUSE_LL` + raw input | `SendInput` | high-res timer for send pacing |
| macOS | `CGEventTapCreate` | `CGEventPost` HID tap | needs Accessibility; re-grant after rebuilds |

## Milestones (exit criteria — don't move on until each passes)

- **M0 — scaffold**: done (workspace + traits + protocol + EventBuffer + role-picker UI). `cargo build` clean, `cargo run -p pkvm-app` opens the window.
- **M1 — transport**: done. `pkvm-net` UDP socket (UdpHub demux), DTLS handshake with fingerprint pinning + token auth (dimpl, rust-crypto backend), frame encode/decode, ping/pong liveness in the driver + RTT/`last_seen`. 19 tests green (auth reject/mismatch + buffer ports from `test_transport.py`).
- **M2 — emulate (Linux first)**: done — uinput virtual keyboard+mouse in `pkvm-emulate` (pointing-stick property skips libinput accel, edge-slam cursor entry, press-accumulation return, key autorepeat, scroll gain/invert/hi-res); `pkvm test-emulation` injects a canned sequence (verified: device appears, events land, return edge fires).
- **M3 — capture (Linux first)**: done — `pkvm-capture` ports `linux_capture.py` + `portal_bridge.py` to zbus: InputCapture session (CreateSession2 → barriers → Activated/Deactivated → Release-with-warp), evdev-grab pressure-edge fallback (240-count press model), EVIOCGRAB on cross, EmergencyMonitor (Esc-hold/taps), Ctrl+Alt+F12 return. Verified live: portal negotiated to `CreateSession2` (this box's portal is too old → 3 re-arms → evdev edges took over → `ACTIVATE` fired on real push, grabbed events streamed). `pkvm test-capture` prints events.
- **M4 — session + daemon**: done — `pkvm-app/session.rs` ports `session.py`: `UdpHub` accept loop, per-peer links (writer thread = EventBuffer pump with control barriers preserving FIFO order; reader + 5s-silence watchdog tasks), `_link_for` alias/addr/unclaimed-link routing, `_emit` activate-stamping, emergency_stop, `run_client`/`run_client_forever` with exponential backoff. `pkvm daemon --role host|client` (+`--token --fingerprint --host --side` flag overrides, `~/.config/pkvm/config.toml` persistence). Verified live on loopback: real cross→activate→grab→move→return→release cycle, watchdog dropped a silent active link, bad token rejected.
- **M5 — host UI**: done — five-page GTK panel (Connection/Inputs/Keys/Tweaks/Sharing): draggable topology canvas (snap-to-edge, rename popover, right-click remove, scroll zoom + Fit), connected-clients list, full Python option surface persisted to TOML (inputs/keys/tweaks/sharing/connection), pairing export+import (JSON file + paste), role ComboRow with live host/client widget split, Start/Stop/Apply & reconnect lifecycle (pending_start sequences port release), status strip + RTT latency graph fed by `SessionMsg::Links` (1Hz snapshots). Fingerprint authorize list deferred to pairing-flow polish.
- **M6 — macOS + Windows backends (full parity)**: CGEvent tap/inject + LL hooks/SendInput; the keymap module covers every direction (`test_mac_mapping.py` → Rust tests, plus new Win↔Linux/Mac→Win cases). `cargo check` passes on all three OSes.
- **M7 — extras**: clipboard channel (separate TCP conn), screen share (separate conn, hardware encode; JPEG fallback), lock sync, gestures, SSH deploy (`deploy.py`), smooth scrolling, per-OS tweaks, mDNS advertise/browse, tray/status icon, systemd user unit.

## Engineering rules

- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check` must pass at every milestone; treat warnings as failures.
- `thiserror` in libraries, `anyhow` at the app boundary; no `unwrap`/`expect` outside tests unless invariant is proven right there.
- `tracing` for logs (`RUST_LOG=pkvm=debug`); no `println!` outside dev binaries.
- No `unsafe` except the platform-FFI crates, and wrap it.
- Port the pytest cases module-by-module into `#[cfg(test)]` + `tests/` —
  same coverage, better where cheap.
- Small, reviewable commits per milestone.
- Match or beat the Python design's comments-density only where a *why* is
  non-obvious — keep the good docstrings (`EventBuffer`, portal bridge).

## Definition of done for v1 (parity)

Every bullet in the old README's "Built for deep work" list works on
Linux→macOS and Windows→macOS at minimum, `pkvm` is one binary, and the
real latency graph shows the same ~1ms-class RTT on gigabit.
