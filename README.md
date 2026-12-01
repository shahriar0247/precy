# Precy

Precy shares one keyboard and mouse across Linux, macOS, and Windows computers on a local network. Choose **Host** on the computer whose keyboard and mouse you want to use. Choose **Client** on each computer you want to control. Each computer keeps its own display.

## Set up your screens

1. Set the same 64-character **Pairing key** on the host and each client.
2. Start each client. On the host, select a discovered computer or enter its hostname or IPv4 address and UDP port.
3. Drag each client to the left, right, top, or bottom of the host monitor. It snaps to that edge on drop, even while the host is running. Its offset determines which part of the edge switches control and where the pointer enters the other screen.
4. Start the host and move the pointer across a shared edge. Press **Escape five times quickly** to take control back. Losing the connection also returns control automatically.

Use **Computers** to start or stop your session, **Displays** on the host to add and arrange other computers, and **Settings** for pairing, input permissions, and incoming shortcut profiles. Save layout changes to apply them. The original Rust panel also supports zooming and panning.

## Build and run

The React/Vite desktop interface runs in Tauri and controls the native Rust engine over an authenticated local connection. Run `sh scripts/install-desktop.sh` on Linux or macOS to install it. Node.js, npm and the Rust toolchain are required to build. Linux also needs WebKitGTK 4.1 development libraries.

The desktop launcher starts its engine automatically. Closing the desktop window or choosing Quit closes the engine and its sessions. `precy-engine --mcp` exposes control of that running engine. The original Rust panel remains available when launching the engine directly without `--backend`.

Run `cargo build --locked --release`. On Linux, the X11 backend needs the X11, XInput, XRecord/Xtst, and libevdev development libraries. On macOS, run `scripts/install-macos.sh` to build and install the app in `~/Applications`.

On Linux, run `sh scripts/install-linux.sh` to install the binary and application launcher locally. The tray menu is available on macOS, Windows, and Linux desktops that support StatusNotifierItem. Closing the window or choosing **Quit Precy** stops the session and closes Precy.

- `precy` opens the role chooser.
- `precy --client` starts the client and advertises it via mDNS. Use `--port PORT` to override the default UDP port of 42427.
- `precy --host` starts the host with its saved layout.
- `precy --probe HOST [--port PORT]` checks for an authenticated response from an idle client without sending input.

## Input permissions

On macOS, grant permission in **System Settings → Privacy & Security → Accessibility** and **Input Monitoring**. The **Input permissions** button can prompt again. If macOS requires a restart after granting Input Monitoring, quit and reopen Precy. The macOS client exchanges Option and Command for incoming modifier keys.

On GNOME or KDE Wayland, start the host and grant the desktop portal’s input-capture permission. Wayland clients use the remote-desktop input portal. Under Xorg, the host needs access to the session display, input devices, and `/dev/uinput`. The Windows desktop backend uses native input hooks.

## Diagnostics and MCP

Precy writes rotating JSON Lines diagnostics alongside `config.json`. The log contains session, crash-location, connection, and input-permission events. It excludes pairing keys, keystrokes, and user content.

Register `precy-engine --mcp` as a local stdio MCP server on either machine (on Mac, `~/Applications/Precy.app/Contents/MacOS/precy-engine`). `app_control` talks to the running engine through authenticated localhost IPC. It supports status, start/stop, roles, permissions and permission requests, layout edits, settings, files, sending and cancellation. The endpoint token is stored in a private control file and is never a pairing key. `recent_events`, `saved_layout`, and `input_permissions` remain available while the desktop is closed; the latter checks the MCP process. Use `app_control` permissions to inspect the running app's grants.

`benchmark_link` measures authenticated UDP Hello/Ready RTT to an idle client. It excludes injection and video and does not touch desktop input. Stop the host before running it.

`check_loopback` runs the actual encrypted client receiver on temporary loopback sockets and verifies authentication, duplicate suppression, timeout recovery, and socket release. It uses a fake input sink and does not need a display or inject any input.

## Incoming shortcuts

On the client, stop the session to change the **Shortcut profile** in Settings, then start it again. **Automatic** swaps Alt and Command on macOS and preserves the sent modifiers elsewhere. Choose **Swap Alt and Control** to use Alt+C, Alt+V, Alt+T, Alt+Shift+T, or Alt+P in applications that expect Control shortcuts. These profiles swap complete modifier keys, including both key-down and key-up. Individual key overrides take priority and track held targets to avoid premature releases when two source keys map to one target. Individual chord overrides are not available yet.

## Transport

The host targets one UDP datagram per connected client per millisecond, including when idle. XChaCha20-Poly1305 authenticates and encrypts the datagrams using the shared pairing key. Pointer positions are sent as snapshots. Key, button, and scroll transitions are sent in order and repeated until acknowledged. The client releases held inputs after a lost connection. Actual packet timing depends on the OS scheduler and network. Discovery advertises only the client name, port, and display dimensions.

The editor models one host screen and one screen per remote client. Each computer displays its own desktop locally. Screen streaming and virtual displays remain under development.

## Files

Use the desktop Files page to send a local file to another running Precy app. Drop the file onto the window or enter its full path and the receiving computer's address. Both apps must use the same pairing key. Transfers use a separate TCP connection on port 42428, with XChaCha20-Poly1305 encryption and a fresh HKDF-derived key for each session.

Received files are saved in Downloads/Precy. Files up to 1 GiB are supported. Existing different files are never overwritten. Retry an interrupted transfer with the same source file to resume its partial copy. A file becomes visible under its final name only after SHA-256 verification. Transfer progress and completion appear on both apps while they are open.
