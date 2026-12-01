# Precy

Precy shares one keyboard and mouse across Linux, macOS, and Windows computers on a local network. Choose **Host** on the computer whose keyboard and mouse you want to use. Choose **Client** on each computer you want to control. Each computer keeps its own display.

## Set up your screens

1. Set the same 64-character **Pairing key** on the host and each client.
2. Start each client. On the host, select a discovered computer or enter its hostname or IPv4 address and UDP port.
3. Drag each client to the left, right, top, or bottom of the host monitor. It snaps to that edge on drop, even while the host is running. Its offset determines which part of the edge switches control and where the pointer enters the other screen.
4. Start the host and move the pointer across a shared edge. Press **Escape five times quickly** to take control back. Losing the connection also returns control automatically.

Scroll to zoom the diagram, middle-drag to pan, or use **Reset view** to recenter it.

## Build and run

Run `cargo build --locked --release`. On Linux, the X11 backend needs the X11, XInput, XRecord/Xtst, and libevdev development libraries. On macOS, run `scripts/install-macos.sh` to build and install the app in `~/Applications`.

On Linux, run `sh scripts/install-linux.sh` to install the binary and application launcher locally. The tray menu is available on macOS, Windows, and Linux desktops that support StatusNotifierItem. Closing the window or choosing **Quit Precy** stops the session and closes Precy.

- `precy` opens the role chooser.
- `precy --client` starts the client and advertises it via mDNS. Use `--port PORT` to override the default UDP port of 42427.
- `precy --host` starts the host with its saved layout.
- `precy --probe HOST [--port PORT]` checks for an authenticated response from an idle client without sending input.

## Input permissions

On macOS, grant permission in **System Settings → Privacy & Security → Accessibility** and **Input Monitoring**. The **Input permissions** button can prompt again. If macOS requires a restart after granting Input Monitoring, quit and reopen Precy. The macOS client exchanges Option and Command for incoming modifier keys.

On GNOME or KDE Wayland, start the host and grant the desktop portal’s input-capture permission. Wayland clients use the remote-desktop input portal. Under Xorg, the host needs access to the session display, input devices, and `/dev/uinput`. The Windows desktop backend uses native input hooks.

## Transport

The host targets one UDP datagram per connected client per millisecond, including when idle. XChaCha20-Poly1305 authenticates and encrypts the datagrams using the shared pairing key. Pointer positions are sent as snapshots. Key, button, and scroll transitions are sent in order and repeated until acknowledged. The client releases held inputs after a lost connection. Actual packet timing depends on the OS scheduler and network. Discovery advertises only the client name, port, and display dimensions.

The editor models one host screen and one screen per remote client. Precy shares input only. Each computer displays its own desktop locally.
