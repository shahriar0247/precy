# Completion evidence

Each requirement remains open until its normal user workflow is verified.

| Requirement | Current evidence | Remaining verification |
|---|---|---|
| Input and recovery | Encrypted loopback, duplicate suppression, timeout release tests pass | Physical click, drag, scroll and input recovery on both machines |
| Three OSes, both roles | Native Linux/macOS build and Windows cross-check previously passed | Real Windows test machine and both-role tests |
| Permissions | GUI can request permissions | Denial, grant and revocation tests |
| Shutdown | Socket release regression test | Repeated GUI lifecycle and portal teardown |
| Icons | Bundled icon and native tray code | Visual review on all OSes |
| Frontend | React/Vite/Tauri built and UI navigation/settings workflow passed on Linux and Mac | Visual review, complete discovery and streaming controls |
| Diagnostics | Bounded JSONL events | Actionable error classification and latency metrics |
| MCP | Authenticated live engine IPC; invalid token rejected; permissions, layout add/edit/remove, three client and two host cycles passed on both machines | Sustained session tests and full capability coverage |
| Shortcuts | Stateful modifier profiles, individual key overrides, canonical media keys and collision-release test | Individual chord overrides and physical media-key verification |
| Files | Encrypted resumable channel, SHA-256, cancellation, persistent received list; live 1 MiB Linux→Mac transfer passed | Reverse transfer, live interruption, native file clipboard paste |
| Streaming | Not implemented | Native capture, codecs, encrypted transport and benchmarks |
| Virtual displays | Not implemented | Supported platform implementation and cleanup |
| Reliability suite | 13 Linux and 12 Mac tests passed; UI workflow passed on both | Sustained physical two-machine suite |
| Packaging | React desktop installed Linux/Mac; Windows engine cross-check passed; Windows install script added | Windows native package/runtime verification |
| Repository | Clean at audit, commit 3c07592 | Push reviewed increments |

Audit on 2026-12-01: both apps were closed. Mac reachable over SSH at
192.168.50.2. Its attached display reports 3872×2420 pixels, 1936×1210 logical
coordinates at 120 Hz. A 144 Hz presentation target cannot be physically
verified on that display in its current mode.

## Live evidence, 2026-12-01

- Both installed React desktops passed `--ui-check`: navigation through all four
  pages and shortcut-profile mutation reached the real engine, then restored it.
- `scripts/check-control.py` passed on both running desktops: endpoint mode 0600,
  invalid-token rejection, permission inspection, layout add/edit/remove, three
  client cycles and two host cycles. Original layout and role were restored.
- Mac engine reports Accessibility and Input Monitoring granted. Permission
  denial/revocation and human physical-input recovery remain unverified.
- `scripts/check-files.py` sent a generated 1 MiB file through the running Linux
  engine to the installed Mac engine. Remote SHA-256 matched; fixture removed.
- Authenticated UDP Hello/Ready RTT, Linux→Mac Ethernet, 100/100 responses:
  median 2.555791 ms, p95 2.870113 ms, p99 3.354783 ms, maximum 3.521256 ms.
  This excludes OS input injection and all video work. It is not a video-latency
  or physical-input latency measurement.
- `cargo test --locked`: 13/13 Linux and 12/12 Mac tests passed, including production receiver
  deduplication, timeout release/reconnect, listener cleanup, file resume and
  integrity, wrong-key rejection, session-key isolation, shortcut collision
  release, and portable Linux media codes. The receiver test now also covers a
  missing transition, out-of-order delivery and retransmission. Unsafe names
  receive an authenticated actionable rejection.
- `cargo check --locked --target x86_64-pc-windows-msvc` passed for the engine.
  This does not verify linking, Windows desktop shell, hooks, or runtime behavior.

The current build, including scaled draggable display layout, media-key override
choices, and TCP_NODELAY, was installed on both machines. The expanded UI test
passed on both installations: it saved/restored a layout edit, exercised client
Start/Stop buttons and closed the window normally. No Precy processes or TCP
42428 listeners remained afterward. Linux is stopped again.

Reverse file transfer remains open: the Mac app gets error 65, "No route to host",
connecting to Linux while `nc` from the same Mac succeeds. Requested the user
check macOS Local Network access for Precy. A generated fixture remains at
`/tmp/precy-reverse-check.bin` on Mac for a retry. No contents or secrets logged.

Streaming and virtual displays are not implemented. No physical verification is
claimed by automated or SSH tests. Native CI for all three platforms was added;
results have not yet been observed.
