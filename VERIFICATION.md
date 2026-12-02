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
| Files | Encrypted resumable channel, SHA-256, cancellation, persistent received list; live 1 MiB transfer passed in both directions | Live interruption, new file-picker and native file-clipboard workflow |
| Streaming | Native capture/encode code for three platforms; real Mac→Linux 3872×2420 and Linux→Mac 1920×1200 decode/presentation passed; baseline benchmark recorded | Low-latency comparison, viewer input, native Windows execution and sustained regression |
| Virtual displays | Mac live creation/quit cleanup passed; Linux portal VIRTUAL source; Windows owned-provider integration | Pixel-exact mode retest, crash recovery, Linux and Windows live creation/cleanup |
| Reliability suite | 20 Linux and 19 Mac tests passed; 0.2 native UI/lifecycle checks passed on both; Linux/Mac native input targets passed | New viewer/multi-monitor workflows and sustained physical two-machine suite |
| Packaging | React desktop installed Linux/Mac; Windows engine cross-check passed; Windows install script added | Windows native package/runtime verification |
| Repository | 0.2 checkpoint includes MIT licensing, product README, tests and evidence; first increment 37d16c2 already published | Future work tracked in README; Git history records the published checkpoint |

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

## In progress after 37d16c2

The first reviewed increment was pushed to `origin/current` as `37d16c2`.
GitHub Actions run 46629994088 passed the native engine test step on Windows and
Linux and is still building packages. macOS-14 job was cancelled before steps;
investigation pending.

User confirmed all Mac grants. Reverse TCP transfer still fails with error 65
from the engine helper while the Mac's separate `nc` succeeds. Apple Developer
Forums thread 855251 reports macOS 27 helpers failing to inherit Local Network
access. Removing the helper-process boundary: engine code moved to `src/lib.rs`
and the Tauri desktop now links it directly. Linux's 13 library tests pass.
Native desktop builds, Mac reverse-transfer retry, and lifecycle regression are
in progress. Current working changes are not yet deployed or committed.

Follow-up evidence: with the engine inside the Mac desktop process, a 1 MiB
Mac→Linux transfer completed and its SHA-256 matched exactly. Both fixtures were
removed. Mac reports Accessibility and Input Monitoring granted. macOS helper
inheritance is therefore avoided in the new architecture. Root tray-icon was
updated to 0.27 to match Tauri and remove duplicate Objective-C class symbols.
CI's cancelled Mac job reported unsupported `macos-14-arm64-us-default`; runner
changed to `macos-latest`.

User reported white-on-white native dropdown options. All four dropdowns now
use shared Radix controls with explicit dark foreground/background, keyboard
navigation and focus handling. Native UI test now opens each and checks 4.5:1
contrast and selection; its current build is not yet verified/deployed.

Live input fixture `scripts/mac-input-target.swift` receives only generated
test events and records counts, never text. Keyboard down/up, timeout key
release and scroll passed; click/drag did not reach its window. Input-ack RTT
for seven transitions was median 2.189727 ms, max 3.242466 ms (including receiver
injection calls, not display latency). Investigating AppKit mouse-state caching
on the engine thread. New `src/macos_mouse.rs` posts Quartz mouse events using
tracked synthetic position/button state; native build and retest pending.

Latest input retest passed: native target counted one down, one up, one drag,
one scroll, two generated key-downs and two key-ups. Neither key nor button was
held after timeout. Median input-ack RTT 2.19205 ms, max 3.193722 ms for seven
transitions. Fixture coordinates now wait 1.5 seconds for AeroSpace tiling; the
earlier click/drag failures were caused by publishing coordinates before that
window move. This is injected-input verification, not human physical-input
recovery or host edge-crossing verification.

Shared dropdown selection and contrast checks passed on both native desktops.
GitHub run 46629994088 completed native Windows and Linux tests, release builds
and package artifact upload successfully for 37d16c2. Current in-process changes
still need their own final CI run.

In progress: replacing Linux Wayland Enigo initialization (which synchronously
waits on a portal and cannot be cancelled) with an owned, cancellable portal/EIS
driver in `src/wayland_inject.rs`. It advertises input readiness only after the
desktop grants keyboard and pointer devices. Live denial/closing-prompt,
grant, input and teardown tests are pending; keep Linux stopped except tests.

Wayland follow-up: the native Linux UI regression passed with the owned portal
driver, including client cancellation and window close. Removed Enigo's older
libei backend/dependency path. Grant and actual Linux EIS injection still need
live verification. Added nearby-computer discovery and explicit local pairing
key reveal/generation to React; status omits secrets. These additions need their
normal-workflow UI checks.

## Streaming implementation in progress (not verified)

- `native/capture_macos.m`: ScreenCaptureKit at display-mode pixel dimensions,
  VideoToolbox H.264, hardware encoder detection, 1–144 fps request, bounded
  capture/encode queue, no dependent encoded-frame drops. Native Objective-C
  compile and Rust link passed on the Mac. Screen Recording grant and real
  capture/playback remain untested.
- `src/video.rs`: authenticated TCP 42429, fresh domain-separated video-session
  key, encrypted metadata/chunks, strict sequence/offset and 8 MiB frame bounds,
  three-frame receiver queue and clock-offset estimate. Requires local sharing
  to be explicitly enabled before capture. Video bytes use binary webview IPC,
  never MCP or diagnostics.
- `desktop/src/VideoPanel.jsx`: sharing/viewing controls, WebCodecs decoder,
  canvas and measured frame/latency counters. This build's Linux/macOS webview
  decoder support is not yet checked. Capture-to-canvas scheduling is an
  estimate and excludes display scanout/panel response. No 144 fps or video
  latency result has been claimed.
- Linux/Windows native capture are still unimplemented and explicitly reported
  as unsupported by the current video backend. Virtual displays are still
  unimplemented. Continue implementing; these are not completion blockers by
  themselves.
- `cargo test --locked`: latest Linux suite 14/14 passed, including encrypted
  video reaching binary IPC and invalid chunk-offset rejection. Mac release and
  UI rebuild are running. Final three-platform regression and publishing are
  deferred until the remaining development, per the user's latest instruction.

### Current development state (supersedes earlier streaming notes)

- Linux capture now owns a cancellable ScreenCast portal/PipeWire session and
  bounded GStreamer H.264 pipeline, preferring VA-API/NVIDIA hardware encoding
  with a software fallback. Rust and native C compilation pass. Actual portal
  grant, capture and playback are not verified.
- Windows capture now uses Windows Graphics Capture, D3D11 BGRA→NV12 conversion
  and Media Foundation hardware encoder discovery with a software fallback.
  Windows Rust target check passes; native Windows runtime is not verified.
- Both installed native webviews report WebCodecs support. This proves API
  availability, not actual stream decode or hardware decoding.
- Video reconnect now creates a new decoder for each authenticated stream ID,
  retries with bounded backoff, and recreates capture after display-mode changes.
  Live reconnect remains unverified.
- Linux virtual-monitor selection uses the portal's VIRTUAL source capability.
  Unsupported compositors return an explicit error; owned portal-session close
  removes its virtual monitor. Code check passes; live creation/cleanup pending.
  Mac/Windows virtual-display integration remains unfinished.
- Mac Screen Recording preflight still reports false on the running app.
  Accessibility/Input Monitoring remain independently verified as granted.
- Latest Linux suite: 14/14 pass. Added config unknown-field preservation,
  UI engine-error notices, numeric discovery endpoint preference over DNS and
  Mac mouse modifier propagation; cross-platform regression is in progress.

Final review, README rewrite, final commit/push, and installation regression are
pending completion of remaining development. No final completion is claimed.

### Viewer control and virtual-display follow-up

- Viewer controller uses the real encrypted input packets, ordered transition
  retries and receiver logical dimensions. Lost-ACK retransmission and focus
  lease expiry pass without OS injection. Keyboard/pointer/wheel UI handlers
  stop on focus loss, hidden page, pointer cancellation or queue overflow.
  Native viewer interaction remains unverified.
- Optional Mac BetterDisplay and Windows virtual-display-rs providers now have
  bounded helper execution, unique owned names, persistent cleanup intent and
  shutdown/startup removal. Windows removes only a matching ID/name; no global
  remove-all command exists. Provider absence is visible. Neither provider is
  installed or live verified on available machines.
- Native file picker and explicit copied-file paste use desktop APIs. Clipboard
  contents are never logged or polled. Files still use the encrypted transfer
  engine. Build checks pass; actual picker/paste workflow remains unverified.
- Frontend control IPC now runs on a blocking worker rather than the UI thread.
- User asked to request Mac Screen Recording again; request was retriggered and
  System Settings reopened. Preflight remains false pending user grant.

### Live integration findings

- Latest Linux native `--ui-check` passed after picker/clipboard integration:
  navigation, four dropdowns' contrast/selection, settings, layout and client
  Start/Stop; WebCodecs reports available. Picker and clipboard actions are not
  covered by this existing test yet.
- Found/fixed an engine-only Quit leaving a desktop window behind. Retest of
  current Linux build: MCP Quit exited the desktop process, with no TCP 42428
  or 42429 listeners afterward. The desktop now observes owned-engine exit.
- Linux GNOME portal backend had segfaulted (journal showed deleted libgio).
  Restarted backend advertised ScreenCast source bits 7, while the frontend
  retained 0. After stopping test sessions and restarting the user portal,
  frontend source bits recovered to 7. Added periodic bounded capability checks
  and actionable UI errors. No user settings changed.
- Mac Screen Recording preflight now reports true. Its current input grants
  unexpectedly report required again; recheck before the next input test.
- First Mac→Linux real-video attempt failed in WebCodecs. GST_DEBUG=2 isolated
  `h264parse`: WebKit negotiated AVC without codec_data for Annex B samples.
  Implemented explicit AVC configuration and length-prefixed conversion, with
  two passing JS format tests. Full-resolution live retry is in progress.
- BetterDisplay 5.3.3 installed in Mac user Applications; CLI responds. No
  provider virtual display has been created yet. Creation now uses the default
  preset plus ordinary mode selection to avoid requiring custom-mode licensing.
- Capture failure now disables local sharing until the user re-enables it,
  preventing reconnect loops from repeatedly prompting after a denied portal.
  Display-configuration changes remain eligible for automatic reconnect.

Mac→Linux video retest after explicit AVC configuration passed at 3872×2420,
seven frames decoded and drawn. First sustained generated-pattern baseline,
144 fps requested at 60 Mbps, about 20 seconds: 639 presented frames,
30.22596 presented fps, median capture-to-canvas 124.653 ms, p95 182.183 ms,
clock uncertainty ±0.228 ms. Source sampled after 219 frames reported hardware
encoding, 42.686 changed frames/s and 59.367 ms average capture-to-encoded age.
These are software timestamps, excluding scanout/panel response. Baseline does
not meet the 144 fps target. Added VideoToolbox low-latency rate-control
selection, bounded frame-delay hints and periodic forced IDRs; new native Mac
tests/build pass, deployment and comparison benchmark pending.

Mac virtual-display integration passed through the running app: create returned
an owned identifier; CoreGraphics reported the original 3872×2420@120 display
plus a 3840×2160@60 backing surface for the requested 1920×1080 HiDPI mode.
MCP Quit removed the owned display and exited the updated desktop; CoreGraphics
then reported one active display. Added explicit non-HiDPI mode selection for
pixel-exact requests and native capture-display lists/selection; those newer
changes still need verification. Unrelated displays were not removed.

Live `check-file-recovery.py` passed: 128 MiB generated fixture, cancellation
after 6,488,064 bytes, receiver partial existed with no published destination,
retry completed and remote SHA-256 matched. Generated files were cleaned up.
Hashing and verification now support cancellation as well as data transfer.

Confirmed Mac ad-hoc signing changes invalidate OS grants after updates. No
valid signing identity exists. Added per-user local development identity setup
and installer reuse (or explicit PRECY_SIGN_IDENTITY). Keychain import over SSH
failed twice with "User interaction is not allowed". User must run the prepared
script locally; private key remains in login Keychain, temporary PEM is removed,
and no password is requested in commands. Stable-identity update preservation
is not yet tested. Do not repeatedly re-grant against different ad-hoc builds.

Found an independent Linux lifecycle bug: ashpd caches a global D-Bus connection
but workers used short-lived Tokio runtimes. After a runtime dropped, a later
worker could reuse a connection whose I/O task was dead. All Input Capture,
Remote Desktop, ScreenCast and capability paths now create explicit owned
connections via with_connection. `cargo run -- --check-portals` passed three
successive independent runtime cycles with source bits [7,7,7] and no permission
prompt. Full GUI/role/capture regression of this fix remains in progress.

User selected MIT. Added LICENSE and package metadata. README product rewrite
is drafted with truthful feature/verification limits; final screenshots/evidence
and final review/push remain pending.

Linux capture subsequently passed its native Mac playback test at 1920×1200,
four frames drawn. Fix: let PipeWire negotiate native variable frame rate,
then use raw-frame videorate before the encoder. Fixed-rate caps immediately
after pipewiresrc had caused "no more input formats". Live bidirectional video
smoke tests now pass; sustained Linux-source benchmark remains pending.

Latest geometry work: receiver uses the union of native desktop bounds,
including negative Mac/Windows origins and Wayland EIS regions. Geometry
changes release held input, invalidate the challenge and require reconnect.
Production-receiver synthetic hotplug/release/negative-origin regression
passes. Viewer control is mapped to the captured display's logical rectangle;
unknown/mismatched mappings are rejected. Windows absolute pointer now uses
SetCursorPos rather than Enigo's primary-only coordinate conversion. Native
Mac/Windows/Wayland multi-monitor verification remains pending.

EIS frame timestamps corrected from session-relative elapsed time to
CLOCK_MONOTONIC as required by the protocol. Added a native cross-platform
generated input target and Shift-click checks. Actual Linux injection through
this target is still pending portal grant and the current build.

Prepared stable-signing setup was opened in the Mac's Terminal so OS Keychain
authorization can occur in a GUI session. Waiting for the user's result. No
private signing key or password was added to the repository.

## Host feed controls, fullscreen and recording checkpoint

- [x] Authenticated per-viewer frame-rate/bitrate requests, bounded by the source's explicit sharing grant; macOS aspect-preserving source scaling.
- [x] View-only feed, normal edge input remains independent; fullscreen and detachable fullscreen window, fit or 1:1 pixel presentation.
- [x] Initial live integration: source 3872×2420; requested 1920×1080 bounding box rendered 1728×1080 at negotiated 30 fps; fullscreen activated; detached window presented frames; closing it preserved session state.
- [x] Timestamped Matroska recording: native feed-check wrote 1,558,552 bytes, ffprobe identified H.264 1728×1080 at 30 fps with 1.666333-second duration, FFmpeg decoded with millisecond timebase and no decode errors. Private file mode 0600; temporary live recordings removed after validation. Raw H.264 was replaced because it lacked reliable container timing.
- [x] Repeated integration with an active host: 1/1 client online, Wayland edge capture enabled; changing stream quality, fullscreen, recording, detached presentation and closing its window preserved the active input role/session. Linux native UI check and Mac installed native UI check passed. Engine tests: Linux 23/23, Mac 22/22; Windows engine cross-target check passed (runtime unverified).
- [x] Final Linux/Mac packages installed; final Linux feed smoke check passed with an active host (Canvas renderer, native 3872×2420 playback, requested 1728×1080 / 30 fps, detached presentation, native fullscreen, 1,818,135-byte MKV decoded at 30 fps / 1.841333-second duration). Linux host and Mac client restored, with the Mac feed reopened. Publication is recorded by this checkpoint’s Git commit.

Final smoke testing exposed a receiver-status regression: a no-change heartbeat discarded negotiated dimensions/rate fields on static screens. The receiver now retains those fields and distinguishes a started stream awaiting changes from initial capture startup. The smoke check waits for the negotiated status after reconnect before asserting it.

Recording save-picker interaction, background/minimized recording behavior and broader physical acceptance remain for the later manual testing session. Keep the video feed (or its detached window) open while recording.

### Motion benchmarks and limits

Generated moving pattern, encrypted Ethernet Mac→Linux, source grant 144 fps / 100 Mbps, fullscreen presentation for approximately 20 seconds:

| Source stream / renderer | Presented fps | Median capture-to-canvas | p95 |
|---|---:|---:|---:|
| 3872×2420 / Canvas 2D | 15.60 | 104.50 ms | 389.80 ms |
| 3872×2420 / WebGL2 experimental | 9.19 | 208.95 ms | 902.40 ms |
| 1728×1080 / Canvas 2D | 33.78 | 28.80 ms | 145.26 ms |

These are scheduling estimates, not physical panel measurements. Available Mac display: 120 Hz. Linux display: 1920×1200 at 144.003 Hz. A native-source sample reported hardware encoding, 46.20 changed frames/s and 36.11 ms mean capture-to-encoded age; rendering/decoding and capture remain bottlenecks. WebGL was slower here and is an experimental opt-in; Canvas remains the default. This checkpoint does not achieve native 144 Hz or 1 ms video latency. Longer stress tests and deeper pipeline optimization are deferred at the user's request.

## Dedicated Video feed tab and Mac capture recovery

Added a dedicated Video feed tab for viewing physical or virtual displays; Displays retains local sharing/layout/provider controls. Computer cards open the viewer tab, the connected route is preferred over discovery order, and the viewer prefills an available peer address. Native UI checks now navigate tabs by name where their indexes changed.

Live Linux viewer checks initially connected but presented no frames from the Mac despite Screen Recording being granted; reopening and waking the Mac did not resolve this. Switched VideoToolbox from the optional low-latency rate-control mode to the standard hardware-accelerated real-time path with a one-frame delay bound. Rebuilt, signed, installed and reopened the Mac app. The installed Linux `--video-check 192.168.50.2` then passed: four encrypted frames decoded/drawn, source 3872×2420, viewport 774×484, from the single real display. Native Linux `--ui-check`, frontend tests 2/2, production builds and format/diff checks passed. This verifies playback, not sustained throughput or physical presentation latency.

## Display viewer shortcut follow-up

Added View display actions to saved and nearby computer cards, opening Displays and starting the real viewer with the discovered address. Viewer address state survives tab navigation. README and inline instructions explain sharing and viewing separately.

Validation: frontend tests 2/2, Vite production build, Linux release desktop build, and installed native `--ui-check` passed (navigation, dropdown contrast/selection, settings/layout, client lifecycle, WebCodecs availability). This follow-up did not repeat Mac screen-capture permission grants or end-to-end video playback testing.

## 0.2 development release checkpoint

User explicitly requested shipping the completed work for now, with unfinished
work and future direction in README. This is a development release checkpoint,
not completion of all 15 original requirements.

- Linux 20/20 and Mac 19/19 engine tests pass; JavaScript AVC-format tests 2/2
  pass. Windows x86_64 MSVC target check passes for current 0.2 source.
- 0.2 installed on Linux and Mac. Native `--ui-check` passes on both, including
  dropdown contrast, settings/layout mutations and client Start/Stop.
- `check-control.py` passes on both current installations: private endpoint,
  invalid token, permissions, layout add/edit/remove, three Client cycles and
  two Host cycles. User layouts/roles restored by the scripts.
- Linux native portal input target passed click, drag, scroll, Shift-click,
  key-up and disconnect release: 11 generated transitions, median ack RTT
  1.168417 ms, max 3.199786 ms, including injection calls.
- Current Mac native target passed: two mouse downs/ups, two drag callbacks,
  one scroll, one Shift-click, two test-key downs/ups, no held button or test
  key afterward. Eleven transition acknowledgments: median 1.116918 ms,
  max 5.507828 ms. Neither result is human physical-input verification.
- Mac local signing setup now uses one valid per-user code-signing identity.
  Self-signed certificate trust uses trustRoot restricted to codeSign; setup
  reuses an existing identity. Private key stays in login Keychain. Installation
  and signing succeed in the Mac's Terminal; SSH signing can still be denied by
  Keychain security-session policy, so a local installer launcher is provided.
- Current Mac certificate signature verifies with `codesign --verify --deep
  --strict`. Accessibility stayed granted across the certificate-signed update
  to 0.2. Input Monitoring is now granted. Screen Recording currently reports
  false and remains a user grant before further Mac-source streaming tests.
- Credential-pattern scan found no private keys, access tokens, sshpass or
  password assignments in source/scripts/frontend/docs. Configuration and
  signing material are outside the repository.
- README contains tested capabilities, actual performance baseline, explicit
  unfinished work and proposed next milestones; MIT license added per user.

Final Mac pixel-exact mode test was rejected by BetterDisplay. Its failure path
removed the owned display (CoreGraphics active count returned to one). Removed
the unverified non-HiDPI flag, retaining the previously verified logical/HiDPI
preset and labeling Mac virtual dimensions accordingly. Pixel-exact mode
selection remains unfinished.

This checkpoint retains explicit Windows hardware/runtime and physical-test
limitations regardless of build success. README is the current remaining-work
and proposed-development list.

## Public repository presentation checkpoint

- Captured and visually reviewed five real Linux native WebKit PNGs: Computers, Displays, Files, Settings, and a fullscreen feed from the paired Mac physical display.
- Publication-only names and network addresses are normalized before native snapshots. Pairing fields remain hidden. The video image uses generated AppKit artwork with no personal desktop content; screenshots are not performance evidence.
- Added a separate SVG brand banner, gallery, navigation, contribution/security guidance, changelog, architecture diagram, issue forms, PR template, and a status-based roadmap.
- Added an explicit Linux maintainer capture mode with fixed output names. It refuses to attach to another running engine, and restores viewer preferences before exiting. Normal sessions cannot invoke capture without the CLI-configured directory.
- Validation: Linux release desktop build and full native gallery capture passed; macOS desktop `cargo check --locked` passed. Documentation link/anchor and image checks passed; new YAML files parsed successfully; Rust formatting and diff checks passed. All five published images were inspected for private information.
- Linux was restored as host with its Mac feed reopened after capture. Application feature development and broader physical acceptance remain tracked separately above.

## Clipboard reliability work, 2026-12-02

The earlier build had no text clipboard synchronization. Its only clipboard
feature was explicit file-list paste in Files. This Linux session is GNOME on
Wayland; `wayland-info` exposes data-device and primary-selection interfaces but
no data-control manager. The existing clipboard library's data-control path
therefore cannot provide GNOME-native background clipboard access.

Added opt-in sharing with one IPv4 peer on TCP 42431, using a fresh receiver
challenge, a clipboard-specific HKDF domain, encrypted bounded frames, final
clipboard-application acknowledgments, retries, and duplicate suppression.
Logical revisions plus a deterministic tie-breaker resolve concurrent copies;
local changes observed during a transfer are retained. File batches use the
existing resumable, SHA-256-verified transfer payload before publishing local
clipboard paths. Data-control is used where available; other Wayland sessions
use the Clipboard portal with a RemoteDesktop session requesting no input
devices. Config, IPC status, and diagnostics do not include clipboard text.

Verification in this workspace:

- `cargo test --locked --lib`: **38 passed**, one human-interactive test ignored
  in the normal suite. Clipboard coverage includes Unicode/empty/1 MiB text,
  copied-file bytes and URI decoding, partial-file resume, wrong keys, replayed
  sessions, malformed/truncated frames, rejected formats and limits, failed OS
  writes, duplicate retries, local-copy races (including between polling ticks),
  concurrent-copy convergence, echo suppression, and bounded portal pipes.
  These tests use synthetic clipboard access and temporary fixture directories.
- The separate ignored `live_portal_permission_and_shutdown` test **passed** on
  this real GNOME session after human approval. It verified granted clipboard
  access and prompt session shutdown, without reading selection bytes or
  replacing the user's clipboard. A prior attempt timed out waiting for approval;
  an initial readiness assertion was corrected to distinguish permission from
  the explicit-paste selection state. Neither earlier attempt is claimed as a
  passing clipboard workflow.
- React production build and both existing frontend tests passed. The Firefox
  `scripts/check-clipboard-ui.js` check passed required-peer, file opt-in,
  enable/disable, active-setting locks, status counters, and manual-send controls
  using mock Tauri IPC; no browser page errors occurred during that check.
- Linux desktop `cargo check --locked --manifest-path desktop/src-tauri/Cargo.toml`
  and Windows engine `cargo check --locked --target x86_64-pc-windows-msvc`
  passed. Existing vendored rdev mutable-static warnings remain.

- Native macOS `cargo test --locked --lib`: **36 passed**, using an isolated
  source copy reached through the saved SSH alias. The native macOS desktop
  `cargo check --locked --manifest-path desktop/src-tauri/Cargo.toml` also passed.
  These are synthetic tests and compile checks, not Finder/NSPasteboard
  acceptance. The installed Mac app was not changed.

Still unverified: physical text and file-manager paste in both directions,
Finder/Explorer interoperability, actual GNOME selection reads/writes,
permission revocation during transfer, and sustained native clipboard activity.
The permission test is not evidence that remote paste works. Installation and
launch verification are recorded below.

Reproduce the synthetic checks with `cargo test --locked --lib`. Run the ignored
permission test only in an interactive Wayland desktop and approve its dialog.
For the UI fixture, start the Vite dev server, open it in an isolated Firefox
`playwright-cli` session, and run
`playwright-cli -s=<session> run-code --filename=scripts/check-clipboard-ui.js`.
Keep real clipboard contents out of bug reports and test logs.


### Installation follow-up, 2026-12-02

- Pushed feature commit `2645902` to `origin/current`.
- Built and installed Linux release engine and React desktop with
  `scripts/install-desktop.sh`. Installed binary SHA-256 values match the release
  build outputs.
- Built the same committed source natively on the Mac and reinstalled
  `~/Applications/Precy.app`. Reused the existing local signing identity through
  the Mac's local Terminal; `codesign --verify --deep --strict` passed. The Mac
  and Linux release frontend JavaScript/CSS hashes match.
- Both installed apps passed their real `--ui-check`: engine connection,
  navigation, dropdown contrast/selection, settings/layout save and restore, and
  client Start/Stop. These checks exited successfully before normal relaunch.
- Reopened both updated apps. Linux reports host running, `1/1 clients online`,
  Mac endpoint `192.168.50.2:42427`, and `can_inject=true`. Mac reports client
  running, connected to the Linux host, with Accessibility and Input Monitoring
  granted. Both expose the new clipboard configuration and a 1,000 Hz mouse
  setting through the installed engine's status command.
- Clipboard sharing remains disabled by default on both machines. No personal
  clipboard was replaced or sent during installation. Physical text/file paste
  acceptance remains separate from installed-app and connection verification.
