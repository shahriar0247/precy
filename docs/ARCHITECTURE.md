# How Precy fits together

The desktop is React/Vite inside Tauri. Its Rust engine runs in the same process so normal Quit can end capture hooks, sessions, listeners, and tray work together. A local authenticated control endpoint exposes the same running state to the UI, CLI, and MCP.

```mermaid
flowchart LR
  subgraph Host[Keyboard and mouse computer]
    UI[React desktop]
    Engine[Rust engine]
    Input[Native input capture]
    UI --> Engine
    Input --> Engine
  end
  subgraph Peer[Other computer]
    Remote[Peer Rust engine]
    Inject[Native input injection]
    Capture[Native display capture and H.264 encoder]
    Remote --> Inject
    Capture --> Remote
  end
  Engine <-->|Encrypted input · UDP 42427| Remote
  Engine <-->|Encrypted files · TCP 42428| Remote
  Remote -->|Encrypted video · TCP 42429| Engine
  Engine --> Decode[WebCodecs decode and video presentation]
  Engine --> Record[Bounded MKV recording]
  MCP[Local MCP client] -->|Authenticated local IPC| Engine
```

## Paths and boundaries

| Path | Responsibility |
|---|---|
| `src/lib.rs` | Engine lifecycle, configuration, and application commands |
| `src/engine.rs`, `src/platform.rs` | Input sessions, transitions, native platform behavior |
| `src/video.rs`, `src/capture.rs`, `native/` | Encrypted video transport and native capture/encoding |
| `src/capture_windows.rs` | Windows capture/encode implementation |
| `src/recording.rs`, `src/video_mux.rs` | Bounded received-stream recording and Matroska muxing |
| `src/files.rs` | Encrypted resumable file transfer and integrity checks |
| `src/diagnostics.rs` | Bounded diagnostics and MCP interface |
| `desktop/src/` | Desktop UI, viewer presentation, and controls |
| `desktop/src-tauri/` | Native window, tray, dialogs, and engine bridge |
| `scripts/check-*.py` | Live control, transfer, and input fixtures |

Input transitions and video run on separate transports. The feed intentionally does not capture viewer keyboard/mouse events; normal screen-edge input remains independent of video. Local control is authenticated, not an unauthenticated remote administration service.

## Sharing consent and quality

The source computer explicitly enables capture and chooses the display. A viewer can request a lower frame rate or bitrate within that source grant. macOS sources also accept an aspect-preserving resolution limit. Unsupported source-side scaling is reported instead of silently pretending to resize.

The viewer uses hardware-decoding preferences where WebCodecs exposes them. That preference is not proof of hardware decoding. Canvas is the tested default presenter; WebGL2 is an experimental option. Source hardware encoding, received bandwidth, presented fps, and capture-to-canvas estimates help distinguish bottlenecks.

## Evidence and open work

Use [VERIFICATION.md](../VERIFICATION.md) to assess each path. Linux/macOS live evidence does not establish Windows runtime behavior. The available Mac display is 120 Hz, and current video measurements remain below the high-refresh goal. A future native GPU viewer, fewer copies, tighter queues, and controlled hardware profiling are directions to investigate, not features claimed by this document.

For the trust model and reporting process, see [SECURITY.md](../SECURITY.md). For build and regression expectations, see [CONTRIBUTING.md](../CONTRIBUTING.md).
