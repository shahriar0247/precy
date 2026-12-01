# Screenshot gallery and capture guide

The [README gallery](../README.md#screenshots) shows the real Linux desktop frontend connected to the Rust engine and a paired Mac. Images are native WebKit snapshots, not design mockups. Machine names and addresses are normalized in the documentation window before capture. No pairing keys are revealed.

The video image shows a generated scene streamed from the Mac's physical display. It demonstrates a real video path without publishing a personal desktop or implying a virtual display is necessary. The scene is not a performance benchmark; see [measured results](../VERIFICATION.md#motion-benchmarks-and-limits).

## Files

| File | View |
|---|---|
| `assets/screenshots/computers.png` | Connected computer and input session |
| `assets/screenshots/displays.png` | Real display layout and sharing controls |
| `assets/screenshots/video-feed.png` | Fullscreen physical Mac display feed |
| `assets/screenshots/files.png` | Native file-transfer entry points |
| `assets/screenshots/settings.png` | Permissions and shortcut settings, with the pairing key hidden |

## Regenerate on Linux

This maintainer flow opens a real desktop window and closes its engine afterward. Save your work, stop the installed app first, and plan to restore its role and stream after capture. Use only your own computers and a source display with no private content.

1. Build the desktop with `cargo build --locked --release --manifest-path desktop/src-tauri/Cargo.toml` after building the frontend.
2. On the paired computer, explicitly enable display sharing. For a non-personal Mac scene, compile `scripts/mac-readme-scene.swift` with `swiftc`, then run the resulting program immediately before capture. It covers the display with generated artwork and exits after 35 seconds; Escape closes it earlier.
3. Run the native capture mode:

   ```sh
   desktop/src-tauri/target/release/precy-desktop --readme-screenshots assets/screenshots
   ```

4. Capture mode starts a temporary host session if none is running, then waits briefly for the real engine and discovery. Accept its normal OS permission request if needed. A paired computer must be discoverable for the feed image. Capture refuses to start while another Precy engine is still running, so wait for Quit to finish before launching it.
5. Review **every** PNG. Check names, addresses, file metadata, pairing fields, permission dialogs, notifications, and the streamed screen. A generated scene does not automatically hide unrelated system overlays. Do not publish an image that exposes private information.
6. Restart the installed desktop, restore its session, and reopen the normal feed. The capture helper does not change layouts or pairing keys.

`--readme-screenshots` currently supports Linux. The capture command rejects normal application sessions and accepts only the five fixed gallery names. The capture directory is explicitly supplied by the maintainer; no screenshot server is exposed.

The banner is a separate vector brand illustration in `assets/readme-banner.svg`. It is not presented as a screenshot of the application.
