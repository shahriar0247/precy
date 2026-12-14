<p align="center"><img src="assets/readme-banner.svg" width="100%" alt="Precy — one desk, every computer. Open-source KVM for Linux, macOS and Windows."></p>

<p align="center">
  <a href="https://github.com/shahriar0247/precy/actions/workflows/build.yml"><img src="https://github.com/shahriar0247/precy/actions/workflows/build.yml/badge.svg?branch=main" alt="Desktop build status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-87dfbb?style=flat-square" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/status-0.3.1%20development-e9c46a?style=flat-square" alt="0.3.1 development release">
  <img src="https://img.shields.io/badge/engine-Rust-dea584?style=flat-square&amp;logo=rust" alt="Rust engine">
  <img src="https://img.shields.io/badge/desktop-Tauri%20%2B%20React-70c8d7?style=flat-square" alt="Tauri and React desktop">
</p>

<p align="center"><strong>A private workspace across your computers.</strong><br>Encrypted input sharing, direct files, and native display streaming over your LAN.</p>
<p align="center"><a href="#get-started">Get started</a> · <a href="#screenshots">Screenshots</a> · <a href="#feature-status">Platform &amp; feature status</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="CONTRIBUTING.md">Contribute</a></p>

Use your laptop's keyboard on your Mac, move the pointer back to Linux, or send a file without uploading it to a cloud service. Precy brings computers, display layouts, files, permissions and diagnostics together in a React desktop interface backed by one Rust engine.

> **Development release, with evidence.** Linux and macOS have live input, file-transfer, and video tests. Windows has an implemented backend and build checks; native Windows acceptance remains open. High-refresh streaming is still a performance goal. [See exactly what is verified →](VERIFICATION.md)

[![Precy Computers page showing an active input session and a connected Mac](assets/screenshots/computers.png)](assets/screenshots/computers.png)
<p align="center"><sub>Real Linux desktop build connected to a Mac. Publication-only machine names and addresses are normalized.</sub></p>

<p align="center"><img src="assets/precy.svg" width="96" alt="Precy logo"><br><sub>Created by <strong>Ahmed Shahriar</strong></sub></p>

## What's new in 0.3

- **Crossing you can draw circles with.** A rebuilt crossing engine switches only at a real screen edge, carries your motion across the edge, returns instantly (no lockout), and can hop directly between two clients that touch. On Linux X11 it follows the real accelerated cursor, so fast flicks never miss the edge and slow moves never cross mid-screen.
- **Nothing leaks back to the host.** While you are on another computer the host cursor is hidden and parked, and scrolling (including high-resolution wheels and touchpads) no longer scrolls the host too.
- **Low-latency input path.** Pointer updates are sent the instant they happen (not on a timer), network I/O and encryption never block local input, the client blocks on its socket instead of sleep-polling, and display-geometry checks run off the input path. Idle links send only a light keepalive.
- **Exactly your mouse feel.** Precy copies your libinput settings (speed, acceleration profile, natural scrolling, tapping…) onto its forwarding devices the moment a session starts, so the host pointer never jumps to default sensitivity.
- **Instant saves.** Saving the layout or changing a computer's options applies live to the running host — no reconnect. Restarted hosts are re-accepted by clients immediately, and input capture recovers automatically from device hot-plug or teardown races.
- **Input Leap–style options per computer.** Double-click a screen for pointer speed and acceleration, scroll speed, natural/horizontal inversion, key remapping (Ctrl↔⌘, Alt↔⌘, Caps→Ctrl presets), sizing and enable/disable.
- **Sizing by DPI or millimetres.** Clients advertise their scale factor and physical panel size; one click sizes a screen to match its native pixels, DPI scaling or real-world size.
- **Switching controls.** Switch delay, double-tap edges, dead corners, edge-gap tolerance, Esc×5 return, and hotkeys: lock pointer (Scroll Lock by default), move to a computer, return home, cycle, send key combos.
- **Touchpads.** On Linux X11 hosts, one-finger movement, tap-to-click and two-finger scrolling go to the active computer; three- and four-finger swipes can trigger actions (macOS-style preset included).
- **Follow pointer.** The remote screen opens fullscreen on the host when the pointer crosses to that computer and hides when it returns — a native, Parsec-like feel.
- **New desktop.** New logo and icons, grouped navigation (Overview, Layout, Remote screen, Files, Input, Keyboard, Clipboard, Connection, Logs, About), an advanced layout editor (right-drag pan, wheel/pinch zoom, two-finger pan, snapping guides, resize handles, fit), drag-and-drop files onto any computer, a live log viewer, per-link round-trip times, and tray residency — closing the window keeps Precy running.

## Made for a shared desk

- **Move naturally.** Cross a shared screen edge. Keyboard, buttons, dragging and scrolling follow the pointer.
- **Stay in control.** Press Escape five times quickly to return locally. Disconnect recovery releases held remote keys and buttons.
- **Keep traffic private.** Authenticated encryption protects input, files and video. No account or relay server is required.
- **Move files directly.** Both computers show progress, cancellation and completed transfers. Interrupted copies can resume and are verified before publication.
- **Make shortcuts yours.** Choose native, Alt/Command or Alt/Control profiles and individual key overrides, including media keys.
- **Inspect the real app.** Authenticated local MCP changes the running engine rather than a disconnected simulation.

## Screenshots

<table>
  <tr>
    <td width="50%"><a href="assets/screenshots/displays.png"><img src="assets/screenshots/displays.png" alt="Precy display layout with a remote screen beside the local computer"></a><br><strong>Arrange your desk</strong><br>Place real screens around your computer and define the shared edge.</td>
    <td width="50%"><a href="assets/screenshots/video-feed.png"><img src="assets/screenshots/video-feed.png" alt="Fullscreen Precy video feed streaming generated artwork from the Mac physical display"></a><br><strong>Bring another screen closer</strong><br>Fullscreen or a dedicated window, with independent edge input.</td>
  </tr>
  <tr>
    <td><a href="assets/screenshots/files.png"><img src="assets/screenshots/files.png" alt="Precy Files page with native file picker, paste, and received-files controls"></a><br><strong>Keep files on your network</strong><br>Direct encrypted transfer with cancellation, resume, and integrity checks.</td>
    <td><a href="assets/screenshots/settings.png"><img src="assets/screenshots/settings.png" alt="Precy Settings page showing permission controls, shortcut overrides, and a hidden pairing key"></a><br><strong>See what is allowed</strong><br>Permission state, request controls, shortcuts, and pairing in one place.</td>
  </tr>
</table>

Screenshots show the 0.2 interface; 0.3 regrouped the navigation and restyled every page. These are native screenshots of the real application. The video scene is generated artwork streamed from a physical Mac display; it contains no personal desktop content and is not a benchmark. [Capture notes and reproducibility](docs/SCREENSHOTS.md).

## Get started

1. Install Precy on each computer. In **Connection**, set the same 64-character hexadecimal pairing key on both. Reveal or generate it locally and share it only with trusted peers.
2. Check input permissions and grant the requested OS access.
3. Choose **Client** on the computer you want to control and start its session.
4. Choose **Host** on the computer whose keyboard and mouse you want to use (in **Overview**). Add a discovered computer, or an IPv4 address, in **Layout**.
5. Drag its screen beside your local screen and **Save layout**. Cross their shared edge to switch control. Double-click the screen for its pointer, scrolling, size and keyboard options; saves apply instantly.

### Layout editor

- **Drag** a screen to move it; edges snap to neighbours with guides (hold **Alt** to disable snapping, or toggle **Snap**).
- **Drag the corner** to resize keeping its shape (hold **Shift** for free resize), or the right/bottom edge to resize one side.
- **Right- or middle-drag** pans; **scroll** or **pinch** zooms around the pointer; **two-finger scroll** on a touchpad pans; **Fit** frames everything. The view never re-fits while you edit.
- **Arrow keys** nudge the selected screen 10 px (Shift: 1 px); **Enter** opens its options.

Screen size is how far your pointer travels across that computer, measured in this computer's pixels — not the remote resolution. Use **Size → Match physical size** for identical real-world pointer speed on both screens.

### Switching, hotkeys and gestures

Open **Input** to set a switch delay, double-tap-to-switch, dead corners and the edge-gap tolerance, and to record hotkeys. Hotkeys run on the host even while the pointer is elsewhere; the default **Scroll Lock** keeps the pointer on its current computer. Gestures map three/four-finger swipes to actions or key combos sent to the active computer. All changes apply live.

Escape five times quickly provides an emergency return (can be disabled in **Input**). Closing the window keeps Precy running in the system tray; click the tray icon to reopen it, use **Return pointer here** to recover the pointer, and **Quit Precy** to stop everything. The Rust engine runs inside the desktop process.

### Logs

**Logs** streams engine events live — connections, crossings, actions, errors — with level filters, search, pause, copy and clear. The same events (minus high-frequency traces) are kept in rotating JSON Lines diagnostics.

**Watch a shared display:** On the sharing computer, open **Layout → Display streaming → Share display**. On the viewer, open **Overview** and click **View screen** on that computer’s card, or enter its address in **Remote screen**. Turn on **Follow pointer** in **Remote screen** to have the client's screen open fullscreen whenever your pointer crosses to it, and hide when you come back. The viewer opens in the **Remote screen** tab; **Stop viewing** ends video without stopping your input-sharing session. macOS sharing requires Screen Recording permission.

### A workspace-sized video feed

In **Remote screen**, choose **Native · fast LAN**, **Balanced · 1440p**, or **Light · 720p**, then start viewing or **Apply stream settings**. You can also set frame rate and bitrate individually. The sharing computer explicitly enables capture and sets the maximum allowed rate/bitrate; viewers can lower quality but cannot remotely enable a stopped share. Source-side scaling currently works with macOS sources; Linux/Windows sources require Native resolution and report unsupported scaling requests.

Resolution presets are bounding boxes: the Mac's 3872×2420 display becomes 1728×1080 inside a 1920×1080 limit. This changes the encoded stream, not the desktop's display mode. Settings are remembered locally.

- **Fullscreen** fills the current window; Escape exits. Controls hide after inactivity and return when you move the pointer.
- **Open separate fullscreen window** creates a dedicated feed window that can live on another Linux workspace. Close that window to return the feed to the main app. Closing the main app still stops all services.
- **Renderer** defaults to compatible Canvas presentation. WebGL2 texture presentation is experimental and was slower on the tested Linux machine; compare the performance overlay before using it.
- **Fit screen** scales presentation to the viewer; **1:1 pixels** preserves pixel size and lets you scroll to pan.
- The feed is **view-only**. Use the normal screen edge and emergency return for keyboard/mouse control; video never grabs local input.
- **Record video** saves the received H.264 stream in a timestamped MKV file without re-encoding. Choose stream resolution before recording to record that resolution. Recordings have no audio, stop on stream changes/disconnects, never overwrite an existing filename, and are bounded to 30 minutes / 4 GiB with an eight-frame disk queue. A slow/full disk reports an error rather than blocking the stream. Keep the video feed or detached window open while recording; background/minimized recording is not verified. Files are saved unencrypted on your chosen local disk; playback is linear without a seek index.

This is native-capture H.264 video over the encrypted video channel, not a sequence of screenshots. Performance overlays show measured presentation rate and capture-to-canvas estimates; a requested 144 fps is not a measured result.

## Install from source

Use a current stable Rust toolchain and Node.js 24 with npm. Native builds are defined for all three platforms in [GitHub Actions](.github/workflows/build.yml).

**Linux / macOS**

```sh
git clone https://github.com/shahriar0247/precy.git
cd precy
sh scripts/install-desktop.sh
```

Linux installs into `~/.local/bin` with a launcher and icon. macOS installs `~/Applications/Precy.app`. Source-built Mac apps are ad-hoc signed; OS permission grants may need confirmation after updates.

For repeatable Mac updates, run `sh scripts/setup-macos-signing.sh` once in the Mac's local Terminal, approve its Keychain/code-signing prompts, then reinstall. The private key stays in your login Keychain; future installs reuse the saved identity. Re-grant permissions once after switching from ad-hoc signing. Connection also exposes this setup when the installed build is ad-hoc signed. An existing signing identity can be selected with `PRECY_SIGN_IDENTITY`.

If Keychain signing is denied over SSH, open `scripts/install-macos-desktop.command` in Terminal on the Mac. This installs the same build using the local signing identity and keeps authorization on that computer.

Ubuntu build dependencies:

```sh
sudo apt-get install build-essential pkg-config libwebkit2gtk-4.1-dev \
  libgtk-3-dev librsvg2-dev libxdo-dev libx11-dev libxtst-dev libxi-dev \
  libevdev-dev libudev-dev libgbm-dev libgstreamer1.0-dev \
  libgstreamer-plugins-base1.0-dev
```

Linux streaming also needs GStreamer PipeWire, H.264 parsing and an encoder plugin: VA-API, NVIDIA or x264. Missing plugins produce a capture error. Portal capabilities depend on your compositor.

**Windows**, in PowerShell with Rust, Node.js, Visual Studio C++ build tools and WebView2:

```powershell
git clone https://github.com/shahriar0247/precy.git
cd precy
powershell -ExecutionPolicy Bypass -File scripts/install-windows.ps1
```

Installs under `%LOCALAPPDATA%\Programs\Precy` with a Start menu shortcut. Current development changes still need native Windows runtime verification.

## Permissions you can see

| Platform | Access |
|---|---|
| macOS | Accessibility and Input Monitoring for input; Local Network for peers; Screen & System Audio Recording for sharing |
| Linux Wayland | Input Capture portal on the host, Remote Desktop portal on the client, ScreenCast portal for streaming |
| Linux Xorg | Session display, input devices and `/dev/uinput` for native capture |
| Windows | Native hooks/injection and Graphics Capture availability, subject to desktop and administrator policies |

Use **Connection → Input permissions** to check or request access. Streaming has a separate Mac Screen Recording control. If macOS requests Quit & Reopen after a grant, reopen Precy. Wayland grants belong to portal sessions and end when those sessions close.

## Feature status

| Area | Implementation and evidence |
|---|---|
| Input | Encrypted, acknowledged transitions; recovery tests; native Mac input fixture and Linux portal click/drag/scroll/Shift-click/key-release fixture passed |
| Desktop | React/Vite in Tauri; Linux/Mac navigation, layout, dropdown contrast and lifecycle checks passed on earlier builds |
| Files | Encrypted Linux↔Mac transfers verified; live 128 MiB cancellation, unpublished partial, resume and remote SHA-256 passed |
| Shortcuts | Modifier profiles, per-key overrides and collision-safe release tests; physical media-key tests remain |
| Streaming | Mac→Linux 3872×2420 and Linux→Mac 1920×1200 decoding/presentation passed; native Windows backend implemented but not run on Windows hardware |
| Viewer | View-only feed with independent edge input, fullscreen/detached-window integration checks, remote quality negotiation and native MKV recording; legacy focus-control engine operations remain available through local IPC |
| Virtual displays | Mac provider creation and removal on Quit verified; Linux portal and Windows provider paths implemented, live verification pending |
| Packaging | 0.2 installed on Linux/Mac; current native UI and lifecycle checks passed on both; Mac certificate signature verified; native Windows runtime remains unverified |

Full-resolution 144 Hz is a target, bounded by capture, encoding, decoding, networking and display hardware. The available Mac display is currently 120 Hz. **No 144 Hz result or 1 ms video-latency claim is made.**

Latest approximately 20-second Ethernet motion tests measured **15.6 presented fps / 104.5 ms median capture-to-canvas at 3872×2420**, and **33.8 fps / 28.8 ms at 1728×1080** using Canvas presentation. These are development measurements, not Parsec-class performance claims; further capture/decode/presentation work remains. [Full benchmark evidence](VERIFICATION.md#motion-benchmarks-and-limits).

The viewer reports capture-to-canvas scheduling estimates separately from input RTT, including clock uncertainty. These exclude scanout and panel response. Static screens may produce fewer changed frames. Native backends report hardware encoding; requesting hardware decoding does not prove the webview selected it.

The first 20-second 3872×2420 generated-pattern baseline presented **30.23 fps**, with **124.65 ms median** capture-to-canvas scheduling and ±0.23 ms clock uncertainty. A 144 fps request did not achieve 144 fps. Later low-latency encoder and viewport rendering changes still need a comparable benchmark. Linux's native input test measured **1.17 ms median acknowledgment RTT** across 11 generated transitions, including injection calls; it is a different measurement from video latency.

### Files

Drag files anywhere onto Precy: drop them on a computer card (in **Overview** or **Files**) to send straight to it, or anywhere else to pick a receiver. Multiple files are sent in one go. You can also choose a receiver, then select a file, or use **Paste copied files** after copying files in your file manager. Clipboard reads occur only on explicit paste. Use the picker if the desktop denies clipboard access. New picker/paste workflows await live regression.

Received files go to `Downloads/Precy`, with a 1 GiB limit per regular file. Existing different files are never overwritten. Retry the same source to resume a partial copy. The final filename appears only after SHA-256 verification.

### Virtual displays

Linux requires compositor support for the ScreenCast portal's VIRTUAL source. An unsupported request reports that limitation. Closing the owned portal session removes its monitor.

Mac integration uses [BetterDisplay's CLI](https://betterdisplay.pro/guide/integration/cli-reference/); install BetterDisplay and enable CLI integration. Its licensing and mode limits apply. Windows requires the [virtual-display-rs driver and CLI](https://github.com/MolotovCherry/virtual-display-rs), installed with administrator access. Precy tracks its own display identity and journals cleanup for restart.

Mac's tested preset uses logical dimensions: 1920×1080 can have a 3840×2160 HiDPI backing surface. Forced non-HiDPI mode selection was rejected by the tested provider and is not enabled in this release. Mac creation/removal has live evidence; Linux/Windows provider workflows remain unverified.

## Clipboard sharing

Clipboard sharing is off by default. In **Clipboard**, enter
one trusted peer's IPv4 address and enable sharing on **both computers**, using
the same pairing key. Copy new plain text to share it automatically, or click
**Share clipboard now** to send the existing clipboard. Text is limited to 1 MiB.
Sharing stays active while Precy is open, independently of the input session.
Disable it before copying anything you do not want shared.

Enable **Also share copied files** on both computers for file-manager copy/paste.
Up to 16 regular files totaling 1 GiB transfer into
`Downloads/Precy/Clipboard/<batch>/`. The receiving clipboard gets local file
references only after every file passes SHA-256 verification. Interrupted files
resume on retry; originals are never removed, including for a Cut operation.
Folders, clipboard images, rich text formatting, and multi-peer sharing are not
supported. Downloaded files remain on disk until you remove them.

Clipboard traffic uses TCP **42431**, fresh session keys, acknowledgments,
retries, duplicate suppression, and deterministic ordering for concurrent copies.
The settings page shows delivery/access errors and sent/received counts without
clipboard contents. Both peers must run a build with clipboard sharing support.

On Linux Wayland, data-control is used where available. GNOME instead uses the
**Clipboard portal** with a user-approved RemoteDesktop session requesting no
keyboard or pointer devices. Approve the desktop sharing/clipboard dialog.
Denial, revocation, or an unsupported portal produces an access error; disable
and enable sharing to request permission again. Switching to X11 is not required.
The Files tab's **Paste copied files** can request the same portal access without
enabling network sharing; after approving its first prompt, press Paste again.

Automated tests cover protocol and recovery behavior. Live GNOME permission and
physical two-computer paste verification are tracked in [VERIFICATION.md](VERIFICATION.md).

## Privacy and diagnostics

Input uses UDP 42427, files TCP 42428, video TCP 42429, and opt-in clipboard sharing TCP 42431. Discovery advertises computer name, port and display dimensions. Allow these ports on your trusted LAN; do not expose them to the public Internet.

XChaCha20-Poly1305 authenticates and encrypts traffic. Files, video, and clipboard sharing use fresh, domain-separated HKDF session keys. Anyone with your pairing key is trusted to connect; protect and rotate it. Pairing uses a shared key rather than identity certificates.

Rotating JSON Lines diagnostics live alongside `config.json`: a 2 MiB current log and one previous file. They record lifecycle, permissions, connections, failures and bounded performance metadata. They exclude pairing secrets, typed input, clipboard contents and file contents. Crash records include location and a bounded backtrace without the panic payload.

## MCP and command line

Register `precy-engine --mcp` as a local stdio server. On Mac use `~/Applications/Precy.app/Contents/MacOS/precy-engine`; on Windows use the installed `precy-engine.exe`.

`app_control` inspects and changes the running app: sessions, roles, permissions, layouts, settings, files, streaming and virtual displays. Its private localhost token is separate from the pairing key. Standalone `input_permissions` checks the MCP process; use `app_control` to inspect running-app grants.

- `recent_events`: bounded, content-free diagnostics.
- `check_loopback`: encrypted receiver/recovery tests with a fake input sink.
- `benchmark_link`: authenticated UDP response RTT to an idle client, excluding injection and video. Stop the host first.
- `precy-engine --probe HOST`: authenticated idle-client check.
- `precy-engine --host` / `--client`: original Rust panel with that role; `--port PORT` overrides the input port.

## Development and verification

```sh
cargo test --locked
npm ci --prefix desktop
npm run build --prefix desktop
cargo build --locked --release --manifest-path desktop/src-tauri/Cargo.toml
```

`precy-desktop --ui-check` exercises normal UI workflows against the real engine and closes afterward. Scripts under `scripts/check-*.py` check control, transfers and the dedicated Mac input fixture. Input fixtures generate input; run them only in an announced test session.

[VERIFICATION.md](VERIFICATION.md) distinguishes implementation, testing, deployment and physical verification. Human recovery, permission revocation, sleep/wake, hotplug, streaming performance and real Windows operation remain explicit checks. A successful build does not replace them.

Contributions should include a reproducible user workflow, meaningful tests and platform limitations. Never attach pairing keys, clipboard data or private files to issues.

## What is left

- Human physical-input recovery and edge-crossing tests in both roles, plus permission denial/revocation, sleep/wake and long repeated-session runs.
- A real Windows machine for hooks, injection, capture, tray and installer testing. Cross-compilation and an earlier native CI build do not prove those workflows.
- Live viewer-control and expanded monitor-mapping tests, including negative coordinates, changing displays and virtual-monitor control.
- Physical volume, brightness, playback and function-key checks across operating systems.
- Native file-picker/clipboard-paste workflow checks; more interrupted-transfer cases.
- Linux/Windows virtual-display creation, removal and crash recovery; selectable pixel-exact Mac modes.
- A controlled benchmark of the newer video pipeline and broader permission-preservation checks. Accessibility remained granted across the tested certificate-signed Mac update; Screen Recording is granted on the tested Mac; permission preservation across more machines and updates still needs coverage.

These remain open; they are not hidden behind a completed checkbox.

## Where Precy goes next

### Everyday reliability

Make connecting feel routine: a clearer first-run pairing flow, trusted-computer identity, permission guidance, connection health and a repeatable two-machine test suite. Build a regression lab around disconnects, lost packets, screen changes and sleep/wake, then validate the same workflows on Windows hardware.

### Faster remote displays

Profile capture, encoding, transport, decoding and presentation separately. Reduce copies and queues, compare hardware paths with a native GPU viewer where the webview limits throughput, and adapt quality to the network. Pursue full-resolution 144 Hz on hardware that can actually capture and present it, backed by measurements rather than a frame-rate setting.

### One workspace across machines

Grow the display canvas into a complete monitor workspace with dependable virtual-display lifecycle management. Expand Files into a transfer queue with folder support and better recovery. Validate opt-in encrypted clipboard sharing across desktops, improve pairing and a content-free diagnostic export that makes bugs reproducible without exposing what you type or copy.

This is product direction, not a promise that these features already exist or a dated delivery schedule.

## Project guide

| Looking for… | Start here |
|---|---|
| Build and permission setup | [Install from source](#install-from-source) · [Permissions](#permissions-you-can-see) |
| Current behavior and limitations | [Feature status](#feature-status) · [Verification log](VERIFICATION.md) |
| What changed | [Changelog](CHANGELOG.md) |
| How the engine fits together | [Architecture](docs/ARCHITECTURE.md) |
| Help fixing or testing Precy | [Contributing](CONTRIBUTING.md) · [Open issues](https://github.com/shahriar0247/precy/issues) |
| A security concern | [Security policy and private reporting](SECURITY.md) |
| Future direction | [What is left](#what-is-left) · [Roadmap](ROADMAP.md) |

Bug reports are most useful with both OS versions, roles, permission state, a reproducible trigger, and redacted diagnostics. Please keep pairing keys, private files, clipboard data, and personal desktop captures out of public issues.

## License

[MIT](LICENSE) — use, modify and share Precy with attribution. Third-party dependencies retain their own licenses; optional virtual-display providers have separate terms.
