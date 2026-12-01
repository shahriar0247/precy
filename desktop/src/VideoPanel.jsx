import React, { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import ViewerInput from "./ViewerInput";
import Dropdown from "./Dropdown";
import { avcConfig, avcSample } from "./h264";
const control = (command, arguments_ = {}) =>
  invoke("control", { command, arguments: arguments_ });

function Viewer({ report, host }) {
  const canvas = useRef(null);
  const [metrics, setMetrics] = useState(null);
  const [inputRegion, setInputRegion] = useState(null);
  useEffect(() => {
    let stopped = false,
      decoder,
      pending,
      raf;
    let presented = 0,
      first = performance.now(),
      lastReport = first,
      latency = [];
    const metadata = new Map();
    let streamId,
      streamWidth,
      streamHeight,
      decodedId = 0;
    let regionKey;
    const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    function fail(error) {
      if (!stopped) {
        report(String(error));
        control("video_stop_view").catch(() => {});
      }
      stopped = true;
    }
    function draw() {
      if (stopped) return;
      if (pending) {
        const frame = pending;
        pending = null;
        const info = metadata.get(frame.timestamp);
        metadata.delete(frame.timestamp);
        const target = canvas.current;
        if (target) {
          const aspect = frame.displayWidth / frame.displayHeight;
          const width = Math.max(
            1,
            Math.min(
              target.parentElement.clientWidth,
              window.innerHeight * 0.65 * aspect,
            ),
          );
          const height = width / aspect;
          const pixels = window.devicePixelRatio || 1;
          const paintWidth = Math.max(
            1,
            Math.min(frame.displayWidth, Math.round(width * pixels)),
          );
          const paintHeight = Math.max(
            1,
            Math.min(frame.displayHeight, Math.round(height * pixels)),
          );
          const cssWidth = `${width}px`,
            cssHeight = `${height}px`;
          if (target.style.width !== cssWidth) target.style.width = cssWidth;
          if (target.style.height !== cssHeight)
            target.style.height = cssHeight;
          if (target.width !== paintWidth || target.height !== paintHeight) {
            target.width = paintWidth;
            target.height = paintHeight;
          }
          target
            .getContext("2d", { alpha: false, desynchronized: true })
            .drawImage(frame, 0, 0, paintWidth, paintHeight);
          target.dataset.sourceWidth = String(frame.displayWidth);
          target.dataset.sourceHeight = String(frame.displayHeight);
          presented++;
          target.dataset.presented = String(presented);
          if (info?.local_captured_us > 0) {
            const age =
              performance.timeOrigin +
              performance.now() -
              info.local_captured_us / 1000;
            if (age >= 0 && age < 10000) latency.push(age);
            if (latency.length > 240) latency.shift();
          }
          const now = performance.now();
          if (now - lastReport > 1000) {
            const sorted = [...latency].sort((a, b) => a - b);
            setMetrics({
              fps: (presented * 1000) / (now - first),
              age: sorted[Math.floor(sorted.length / 2)],
              p95: sorted[Math.floor((sorted.length - 1) * 0.95)],
              uncertainty: (info?.clock_uncertainty_us || 0) / 1000,
            });
            target.dataset.metrics = JSON.stringify({
              presented_fps: (presented * 1000) / (now - first),
              median_capture_to_canvas_ms:
                sorted[Math.floor(sorted.length / 2)] ?? null,
              p95_capture_to_canvas_ms:
                sorted[Math.floor((sorted.length - 1) * 0.95)] ?? null,
              clock_uncertainty_ms: (info?.clock_uncertainty_us || 0) / 1000,
            });
            lastReport = now;
          }
        }
        frame.close();
      }
      raf = requestAnimationFrame(draw);
    }
    async function run() {
      if (!window.VideoDecoder)
        throw Error(
          "This system webview does not support WebCodecs video decoding. Update the OS/WebKit runtime to view streams.",
        );
      decoder = new VideoDecoder({
        output(frame) {
          if (stopped) {
            frame.close();
            return;
          }
          pending?.close();
          pending = frame;
        },
        error: fail,
      });
      raf = requestAnimationFrame(draw);
      while (!stopped) {
        // Backpressure preserves encoded reference frames and bounds decode work.
        if (decoder.decodeQueueSize > 2) {
          await wait(2);
          continue;
        }
        const binary = await invoke("video_frame");
        if (stopped) break;
        if (!binary.byteLength) {
          await wait(4);
          continue;
        }
        const headerLength = new DataView(binary).getUint32(0);
        if (headerLength > 8192 || headerLength + 4 > binary.byteLength)
          throw Error("Invalid video frame metadata");
        const info = JSON.parse(
          new TextDecoder().decode(new Uint8Array(binary, 4, headerLength)),
        );
        const nextRegion = JSON.stringify(info.input_region ?? null);
        if (nextRegion !== regionKey) {
          regionKey = nextRegion;
          setInputRegion(info.input_region ?? null);
        }
        const data = new Uint8Array(binary, 4 + headerLength);
        if (
          streamId !== info.stream_id ||
          streamWidth !== info.width ||
          streamHeight !== info.height
        ) {
          decoder.reset();
          pending?.close();
          pending = null;
          metadata.clear();
          streamId = info.stream_id;
          streamWidth = info.width;
          streamHeight = info.height;
          latency = [];
          presented = 0;
          first = performance.now();
        }
        if (decoder.state === "unconfigured") {
          if (!info.keyframe) continue;
          const config = {
            ...avcConfig(data),
            codedWidth: info.width,
            codedHeight: info.height,
            optimizeForLatency: true,
            hardwareAcceleration: "prefer-hardware",
          };
          let supported = await VideoDecoder.isConfigSupported(config);
          if (!supported.supported) {
            config.hardwareAcceleration = "no-preference";
            supported = await VideoDecoder.isConfigSupported(config);
          }
          if (!supported.supported)
            throw Error(
              "This webview cannot decode the remote display's H.264 mode. Select a supported display mode on the sender.",
            );
          decoder.configure(config);
        }
        // Timestamp is a unique frame ID here; capture time is stored separately.
        decodedId++;
        metadata.set(decodedId, info);
        while (metadata.size > 12)
          metadata.delete(metadata.keys().next().value);
        decoder.decode(
          new EncodedVideoChunk({
            type: info.keyframe ? "key" : "delta",
            timestamp: decodedId,
            data: avcSample(data),
          }),
        );
      }
    }
    run().catch(fail);
    return () => {
      stopped = true;
      cancelAnimationFrame(raf);
      pending?.close();
      if (decoder?.state !== "closed") decoder?.close();
      control("video_stop_view").catch(() => {});
    };
  }, []);
  return (
    <>
      <div className="video-viewport">
        <canvas
          className="video-canvas"
          ref={canvas}
          aria-label="Remote display"
        />
      </div>
      <ViewerInput
        canvas={canvas}
        host={host}
        region={inputRegion}
        report={report}
      />
      {metrics && (
        <p>
          {metrics.fps.toFixed(1)} presented fps ·{" "}
          {metrics.age?.toFixed(1) || "—"} ms median capture-to-canvas
          scheduling · p95 {metrics.p95?.toFixed(1) || "—"} ms · clock
          uncertainty ±{metrics.uncertainty.toFixed(1)} ms. This estimate
          excludes scanout and panel response. Hardware decoding is requested;
          the webview chooses its implementation.
        </p>
      )}
    </>
  );
}

export default function VideoPanel({ state, act, busy, host, setHost, mode }) {
  const [fps, setFps] = useState(60);
  const [bitrate, setBitrate] = useState(60);
  const [virtualDisplay, setVirtualDisplay] = useState(false);
  const [displayId, setDisplayId] = useState("0");
  const [virtualWidth, setVirtualWidth] = useState(1920);
  const [virtualHeight, setVirtualHeight] = useState(1080);
  const [error, setError] = useState("");
  const video = state.video;
  useEffect(() => {
    if (!host) {
      const connected = state.connections?.find((peer) => peer.online);
      const address =
        connected?.address?.replace(/:\d+$/, "") ||
        state.discovered?.[0]?.addresses?.[0];
      if (address) setHost(address);
    }
  }, [host, setHost, state.connections, state.discovered]);
  useEffect(() => {
    if (video?.view?.error) setError(video.view.error);
  }, [video?.view?.error]);
  if (!video) return null;
  const sharing = video.share.state !== "stopped";
  const viewing = [
    "connecting",
    "waiting",
    "receiving",
    "reconnecting",
  ].includes(video.view.state);
  return (
    <section className="card">
      <h2>{mode === "view" ? "Video feed" : "Display streaming"}</h2>
      <p>
        Stream a real display or an optional virtual display. Both computers
        must use the same pairing key. Sharing requires Screen Recording
        permission on macOS. Input sharing remains a separate session.
      </p>
      <p>
        To watch a shared display here, choose View display on its computer
        card, or open Video feed and enter the sharing computer’s address.
        Enable sharing in Precy on the other computer first. Stop viewing leaves
        input sharing running.
      </p>
      {mode !== "view" && (
        <>
          {video.error && <p role="alert">{video.error}</p>}
          {video.capabilities?.error && (
            <p role="alert">{video.capabilities.error}</p>
          )}
          {video.capabilities?.screen_recording === false && (
            <p role="alert">
              Screen Recording access is not granted. Use the permission control
              below, then reopen Precy if macOS requests it.
            </p>
          )}
          {video.capabilities?.monitor === false && (
            <p role="alert">
              The desktop portal currently reports no monitor capture support.
              Check its compositor backend; after a backend crash, the user
              portal may need a restart.
            </p>
          )}
          <div className="add-computer">
            {video.displays?.length > 0 && (
              <label>
                Display to share
                <Dropdown
                  aria-label="Capture display"
                  value={displayId}
                  disabled={sharing}
                  onChange={(event) => setDisplayId(event.target.value)}
                >
                  <option value="0">Primary display</option>
                  {video.displays.map((display) => (
                    <option key={display.id} value={String(display.id)}>
                      Display {display.id} · {display.width} × {display.height}
                    </option>
                  ))}
                </Dropdown>
              </label>
            )}
            <label>
              Target frame rate
              <input
                type="number"
                min="1"
                max="144"
                value={fps}
                disabled={sharing}
                onChange={(event) => setFps(Number(event.target.value))}
              />
            </label>
            <label>
              Bitrate · Mbps
              <input
                type="number"
                min="1"
                max="500"
                value={bitrate}
                disabled={sharing}
                onChange={(event) => setBitrate(Number(event.target.value))}
              />
            </label>
            <button
              disabled={busy || (!sharing && !video.capture_supported)}
              onClick={() =>
                act(sharing ? "video_stop_share" : "video_share", {
                  fps,
                  bitrate: Math.round(bitrate * 1000000),
                  display: virtualDisplay ? 4294967295 : Number(displayId),
                })
              }
            >
              {sharing ? "Stop sharing display" : "Share this display"}
            </button>
          </div>
          <p>
            {video.capture_backend} · {video.share.state}
            {video.share.hardware_encoder !== undefined &&
              ` · ${video.share.hardware_encoder ? "Hardware" : "Software"} encoder`}
          </p>
          {video.capture_backend?.includes("ScreenCaptureKit") && (
            <button onClick={() => act("request_screen_permission")}>
              Check or request Screen Recording access
            </button>
          )}
          {video.capture_backend?.includes("PipeWire") && (
            <div>
              <label>
                <input
                  type="checkbox"
                  checked={virtualDisplay}
                  disabled={
                    sharing || video.capabilities?.virtual_monitor === false
                  }
                  onChange={(event) => setVirtualDisplay(event.target.checked)}
                />
                Create a virtual monitor through the desktop portal
              </label>
              <p>
                The desktop portal asks you to choose a display when a viewer
                connects. Virtual monitors require compositor support; an
                unsupported request reports an error. Stopping sharing closes
                the portal session and removes its virtual monitor.
              </p>
            </div>
          )}
          {!video.capture_supported && (
            <p>
              Native capture is unavailable in this platform build. Viewing
              remains available where the system webview supports H.264
              WebCodecs.
            </p>
          )}
          {video.share.frames > 0 && (
            <p>
              {video.share.width} × {video.share.height} ·{" "}
              {video.share.changed_frames_fps?.toFixed(1)} changed frames/s ·{" "}
              {video.share.average_encode_ms?.toFixed(2)} ms average encode ·{" "}
              {video.share.encoded_mbps?.toFixed(1)} Mbps. Static screens
              produce fewer changed frames. A requested 144 fps is a target,
              subject to display and encoder limits.
            </p>
          )}
          {video.share.last_error && (
            <p role="alert">{video.share.last_error}</p>
          )}
        </>
      )}
      {mode !== "share" && (
        <>
          <div className="add-computer">
            <label>
              Remote computer address
              <input
                aria-label="Remote computer address"
                value={host}
                disabled={viewing}
                onChange={(event) => setHost(event.target.value)}
                placeholder="192.168.50.2"
              />
            </label>
            <button
              disabled={busy || (!viewing && !host.trim())}
              onClick={() => {
                setError("");
                act(viewing ? "video_stop_view" : "video_view", {
                  host: host.trim(),
                });
              }}
            >
              {viewing ? "Stop viewing" : "View display"}
            </button>
          </div>
          <p>
            {video.view.state} {video.view.message}
          </p>
          {video.view.last_error && (
            <p role="status">
              {video.view.last_error} · Retrying automatically
            </p>
          )}
          {(error || video.view.error) && (
            <p role="alert" className="video-error">
              {error || video.view.error}
            </p>
          )}
          {viewing && <Viewer report={setError} host={host.trim()} />}
        </>
      )}
      {mode !== "view" && (
        <>
          <h3>Virtual display</h3>
          <p>{state.virtual_display?.message}</p>
          {state.virtual_display?.error && (
            <p role="alert">{state.virtual_display.error}</p>
          )}
          {state.virtual_display?.provider_installed && (
            <div className="add-computer">
              <label>
                {state.platform === "macos" ? "Logical width" : "Width"}
                <input
                  type="number"
                  min="320"
                  max="8192"
                  value={virtualWidth}
                  disabled={Boolean(state.virtual_display.active)}
                  onChange={(event) =>
                    setVirtualWidth(Number(event.target.value))
                  }
                />
              </label>
              <label>
                {state.platform === "macos" ? "Logical height" : "Height"}
                <input
                  type="number"
                  min="200"
                  max="8192"
                  value={virtualHeight}
                  disabled={Boolean(state.virtual_display.active)}
                  onChange={(event) =>
                    setVirtualHeight(Number(event.target.value))
                  }
                />
              </label>
              <button
                disabled={busy}
                onClick={() =>
                  act(
                    state.virtual_display.active
                      ? "virtual_display_remove"
                      : "virtual_display_create",
                    { width: virtualWidth, height: virtualHeight, fps },
                  )
                }
              >
                {state.virtual_display.active
                  ? "Remove Precy virtual display"
                  : "Create virtual display"}
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}
