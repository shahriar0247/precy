import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import Dropdown from "./Dropdown";

export default function FeedToolbar({
  fullscreen,
  setFullscreen,
  fit,
  setFit,
  stats,
  setStats,
  detach,
  report,
  recording,
  renderer,
  setRenderer,
}) {
  const [saving, setSaving] = useState(false);
  const active = recording?.state === "recording";
  async function toggleFullscreen() {
    try {
      await invoke("viewer_window", {
        action: "fullscreen",
        fullscreen: !fullscreen,
      });
      setFullscreen(!fullscreen);
    } catch (error) {
      report(String(error));
    }
  }
  useEffect(() => {
    const key = (event) => {
      if (event.key === "Escape" && fullscreen) {
        event.preventDefault();
        toggleFullscreen();
      }
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, [fullscreen]);
  async function toggleRecording() {
    setSaving(true);
    try {
      if (active)
        await invoke("control", {
          command: "video_stop_record",
          arguments: {},
        });
      else await invoke("record_feed");
    } catch (error) {
      report(String(error));
    } finally {
      setSaving(false);
    }
  }
  return (
    <div className="feed-toolbar">
      <button onClick={toggleFullscreen}>
        {fullscreen ? "Exit fullscreen · Esc" : "Fullscreen"}
      </button>
      {detach && (
        <button onClick={detach}>Open separate fullscreen window</button>
      )}
      <label>
        Presentation{" "}
        <Dropdown
          aria-label="Feed presentation"
          value={fit}
          onChange={(event) => setFit(event.target.value)}
        >
          <option value="fit">Fit screen</option>
          <option value="native">1:1 pixels · scroll to pan</option>
        </Dropdown>
      </label>
      <label>
        Renderer{" "}
        <Dropdown
          aria-label="Feed renderer"
          value={renderer}
          onChange={(event) => setRenderer(event.target.value)}
        >
          <option value="canvas">Canvas · compatible</option>
          <option value="gpu">WebGL2 · experimental</option>
        </Dropdown>
      </label>
      <label>
        <input
          type="checkbox"
          checked={stats}
          onChange={(event) => setStats(event.target.checked)}
        />{" "}
        Show performance
      </label>
      <button disabled={saving} onClick={toggleRecording}>
        {saving
          ? "Please wait…"
          : active
            ? "Stop & save recording"
            : "Record video"}
      </button>
      <small>
        {active
          ? `Recording ${(recording.bytes / 1048576).toFixed(1)} MiB${recording.waiting_keyframe ? " · waiting for keyframe" : ""}`
          : "Records the received stream without re-encoding; no audio. MKV file, up to 30 minutes / 4 GiB."}
      </small>
      {recording?.error && <p role="alert">{recording.error}</p>}
      {!active && recording?.bytes > 0 && (
        <small>Saved {(recording.bytes / 1048576).toFixed(1)} MiB</small>
      )}
    </div>
  );
}
