import React, { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import Dropdown from "./Dropdown";
import ClipboardSettings from "./ClipboardSettings";
import VideoPanel from "./VideoPanel";
import "./style.css";

const control = (command, arguments_ = {}) =>
  invoke("control", { command, arguments: arguments_ });

const mediaCodes = {
  VolumeUp: 65536,
  VolumeDown: 65537,
  BrightnessUp: 65538,
  BrightnessDown: 65539,
  Mute: 65543,
  PlayPause: 65552,
  NextTrack: 65553,
  PreviousTrack: 65554,
};
const keyValue = (name) =>
  mediaCodes[name] === undefined ? name : { Unknown: mediaCodes[name] };
const keyLabel = (key) =>
  typeof key === "string"
    ? key
    : Object.keys(mediaCodes).find(
        (name) => mediaCodes[name] === key.Unknown,
      ) || `Unsupported key ${key.Unknown}`;
const keyNames = [
  ...Array.from(
    { length: 26 },
    (_, index) => "Key" + String.fromCharCode(65 + index),
  ),
  ...Array.from({ length: 12 }, (_, index) => "F" + (index + 1)),
  "Alt",
  "AltGr",
  "ControlLeft",
  "ControlRight",
  "MetaLeft",
  "MetaRight",
  "ShiftLeft",
  "ShiftRight",
  "Escape",
  "Tab",
  "Return",
  "Backspace",
  "Space",
  "LeftArrow",
  "RightArrow",
  "UpArrow",
  "DownArrow",
  "Home",
  "End",
  "Delete",
  ...Object.keys(mediaCodes),
];

function DisplayMap({ screens, local, onChange }) {
  const element = useRef(null);
  const drag = useRef(null);
  const [width, setWidth] = useState(700);
  useEffect(() => {
    const observer = new ResizeObserver(([entry]) =>
      setWidth(entry.contentRect.width),
    );
    observer.observe(element.current);
    return () => observer.disconnect();
  }, []);
  const host = { x: 0, y: 0, w: local?.w || 1920, h: local?.h || 1080 };
  const all = [host, ...screens];
  const left = Math.min(...all.map((screen) => screen.x));
  const top = Math.min(...all.map((screen) => screen.y));
  const right = Math.max(...all.map((screen) => screen.x + screen.w));
  const bottom = Math.max(...all.map((screen) => screen.y + screen.h));
  const scale = Math.min((width - 60) / (right - left), 210 / (bottom - top));
  const style = (screen) => ({
    left: 30 + (screen.x - left) * scale,
    top: 25 + (screen.y - top) * scale,
    width: screen.w * scale,
    height: screen.h * scale,
  });
  function move(index, x, y, snap) {
    const screen = screens[index];
    if (snap) {
      const edges = [
        { x: -screen.w, y, distance: Math.abs(x + screen.w) },
        { x: host.w, y, distance: Math.abs(x - host.w) },
        { x, y: -screen.h, distance: Math.abs(y + screen.h) },
        { x, y: host.h, distance: Math.abs(y - host.h) },
      ].sort((a, b) => a.distance - b.distance);
      ({ x, y } = edges[0]);
    }
    onChange(
      screens.map((item, i) =>
        i === index ? { ...item, x: Math.round(x), y: Math.round(y) } : item,
      ),
    );
  }
  return (
    <section
      ref={element}
      className="card screen-map"
      aria-label="Display layout"
    >
      <div className="map-origin" style={style(host)}>
        This computer
        <small>
          {host.w} × {host.h}
        </small>
      </div>
      {screens.map((screen, index) => (
        <button
          key={index}
          className="map-screen"
          style={style(screen)}
          aria-label={`Move ${screen.name}. Drag to a host edge or use arrow keys.`}
          onPointerDown={(event) => {
            event.currentTarget.setPointerCapture(event.pointerId);
            drag.current = {
              index,
              pointer: event.pointerId,
              x: event.clientX,
              y: event.clientY,
              startX: screen.x,
              startY: screen.y,
              scale,
            };
          }}
          onPointerMove={(event) => {
            const start = drag.current;
            if (start?.index !== index) return;
            move(
              index,
              start.startX + (event.clientX - start.x) / start.scale,
              start.startY + (event.clientY - start.y) / start.scale,
              false,
            );
          }}
          onPointerUp={(event) => {
            const start = drag.current;
            if (start?.index !== index) return;
            drag.current = null;
            move(
              index,
              start.startX + (event.clientX - start.x) / start.scale,
              start.startY + (event.clientY - start.y) / start.scale,
              true,
            );
          }}
          onPointerCancel={() => {
            drag.current = null;
          }}
          onKeyDown={(event) => {
            const delta = {
              ArrowLeft: [-10, 0],
              ArrowRight: [10, 0],
              ArrowUp: [0, -10],
              ArrowDown: [0, 10],
            }[event.key];
            if (delta) {
              event.preventDefault();
              move(index, screen.x + delta[0], screen.y + delta[1], false);
            }
          }}
        >
          {screen.name}
          <small>
            {screen.w} × {screen.h}
          </small>
        </button>
      ))}
    </section>
  );
}

const detachedWindow =
  new URLSearchParams(location.search).get("viewer") === "1";
function App() {
  const [page, setPage] = useState(detachedWindow ? "Video feed" : "Computers");
  const [detached, setDetached] = useState(false);
  const handoff = useRef(false);
  useEffect(() => {
    if (detachedWindow) return;
    const check = () =>
      handoff.current
        ? undefined
        : invoke("viewer_detached")
            .then(setDetached)
            .catch(() => {});
    check();
    const timer = setInterval(check, 500);
    return () => clearInterval(timer);
  }, []);
  async function detachFeed() {
    handoff.current = true;
    setDetached(true);
    await new Promise((resolve) => setTimeout(resolve, 60));
    try {
      await invoke("viewer_window", { action: "open", fullscreen: true });
    } catch (error) {
      setDetached(false);
      setError(String(error));
    } finally {
      handoff.current = false;
    }
  }
  const [videoHost, setVideoHost] = useState("");
  const [state, setState] = useState(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [draft, setDraft] = useState([]);
  const [dirty, setDirty] = useState(false);
  const [role, setRole] = useState("host");
  const [newName, setNewName] = useState("");
  const [pairing, setPairing] = useState("");
  const [revealedKey, setRevealedKey] = useState("");
  const [transfers, setTransfers] = useState([]);
  const [received, setReceived] = useState([]);
  const [filesError, setFilesError] = useState("");
  const [filePath, setFilePath] = useState("");
  const [fileHost, setFileHost] = useState("");
  const [fromKey, setFromKey] = useState("KeyC");
  const [toKey, setToKey] = useState("KeyV");
  const videoWasActive = useRef({ view: false, share: false });
  useEffect(() => {
    const view = [
      "connecting",
      "waiting",
      "receiving",
      "reconnecting",
    ].includes(state?.video?.view?.state);
    const share = ["waiting", "sharing"].includes(state?.video?.share?.state);
    if (
      (view && !videoWasActive.current.view) ||
      (share && !videoWasActive.current.share)
    )
      setPage(view || detachedWindow ? "Video feed" : "Displays");
    videoWasActive.current = { view, share };
  }, [state?.video?.view?.state, state?.video?.share?.state]);
  useEffect(() => {
    if (page !== "Settings") setRevealedKey("");
  }, [page]);
  useEffect(() => {
    let unlisten;
    let disposed = false;
    getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === "drop" && event.payload.paths.length) {
          setFilePath(event.payload.paths[0]);
          setPage("Files");
        }
      })
      .then((dispose) => {
        if (disposed) dispose();
        else unlisten = dispose;
      })
      .catch((error) => setError(String(error)));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
  async function refresh() {
    try {
      const next = await control("status");
      setState(next);
      if (!dirty) setDraft(next.screens);
    } catch (e) {
      setError(String(e));
    }
  }
  useEffect(() => {
    let active = true;
    async function poll() {
      try {
        const next = await control("status");
        const files = await control("files");
        if (active) {
          setState(next);
          setTransfers(files.transfers);
          setReceived(files.received || []);
          setFilesError(files.error || "");
          if (!dirty) setDraft(next.screens);
        }
      } catch (e) {
        if (active) setError(String(e));
      }
    }
    poll();
    const timer = setInterval(poll, 1500);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [dirty]);
  async function act(command, args = {}) {
    setBusy(true);
    setError("");
    try {
      await control(command, args);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function pasteFiles() {
    if (!fileHost.trim()) {
      setError("Enter the receiving computer address before pasting files.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const paths = await invoke("pasted_files");
      if (!paths.length)
        throw Error("The clipboard does not contain copied files.");
      for (const path of paths)
        await control("send_file", { host: fileHost.trim(), path });
      await refresh();
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => {
    if (page !== "Files") return;
    function paste(event) {
      if (event.target.closest?.("input, textarea, [contenteditable=true]"))
        return;
      event.preventDefault();
      if (!busy) pasteFiles();
    }
    document.addEventListener("paste", paste);
    return () => document.removeEventListener("paste", paste);
  }, [page, fileHost, busy]);
  function edit(index, field, value) {
    setDirty(true);
    setDraft(
      draft.map((screen, i) =>
        i === index ? { ...screen, [field]: value } : screen,
      ),
    );
  }
  async function saveLayout() {
    setBusy(true);
    setError("");
    try {
      await control("set_layout", { screens: draft });
      setDirty(false);
      setState(await control("status"));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const running = state?.running;
  return (
    <div className={detachedWindow ? "app detached-feed" : "app"}>
      <aside>
        <div className="brand">
          <span className="brand-symbol">↔</span> Precy
        </div>
        <div className="nav-label">YOUR WORKSPACE</div>
        <nav>
          {["Computers", "Displays", "Video feed", "Files", "Settings"].map(
            (item) => (
              <button
                className={page === item ? "selected" : ""}
                onClick={() => setPage(item)}
                key={item}
              >
                {item}
              </button>
            ),
          )}
        </nav>
        <div className="sidebar-bottom">
          <span className={state ? "dot good" : "dot"} />
          {state
            ? `Engine ${state.version || ""} available`
            : "Connecting to engine"}
        </div>
      </aside>
      <main>
        <header>
          <div>
            <div className="eyebrow">LOCAL NETWORK</div>
            <h1>{page}</h1>
          </div>
          <div className="session-label">
            <span className={running ? "dot good" : "dot"} />
            {running ? "Input session running" : "Input session stopped"}
            {["waiting", "sharing"].includes(state?.video?.share?.state) && (
              <button onClick={() => act("video_stop_share")}>
                Stop display sharing
              </button>
            )}
          </div>
        </header>
        {error && (
          <div role="alert" className="error">
            {error}
            <button onClick={() => setError("")} aria-label="Dismiss error">
              ×
            </button>
          </div>
        )}
        {state?.notice && (
          <div role="alert" className="error">
            {state.notice}
          </div>
        )}
        {!state && (
          <section className="card">
            <h2>Connecting to Precy</h2>
            <p>
              Open the Precy engine on this computer to manage your session.
            </p>
            <button onClick={refresh}>Try again</button>
          </section>
        )}
        {state && page === "Computers" && (
          <>
            <section className="session card">
              <div>
                <div className="eyebrow">THIS COMPUTER</div>
                <h2>
                  {running
                    ? state.role === "host"
                      ? "Sharing your input"
                      : "Receiving shared input"
                    : "Ready when you are"}
                </h2>
                <p>{state.status || "Choose this computer’s role to begin."}</p>
              </div>
              <div className="session-actions">
                {!running && (
                  <Dropdown
                    aria-label="Computer role"
                    value={role}
                    onChange={(e) => setRole(e.target.value)}
                  >
                    <option value="host">Host · share input</option>
                    <option value="client">Client · receive input</option>
                  </Dropdown>
                )}
                <button
                  className="primary"
                  disabled={busy}
                  onClick={() => act(running ? "stop" : "start", { role })}
                >
                  {running ? "Stop session" : "Start session"}
                </button>
              </div>
            </section>
            <div className="section-heading">
              <h2>Your computers</h2>
              <button onClick={() => setPage("Displays")}>
                Manage displays ↗
              </button>
            </div>
            <div className="computer-grid">
              {state.screens.map((screen, index) => (
                <section className="card computer" key={index}>
                  <div className="monitor-icon">
                    <span />
                  </div>
                  <h3>{screen.name.replace(/\.$/, "")}</h3>
                  <p>
                    {screen.w} × {screen.h}
                  </p>
                  <div className="detail-row">
                    <span>Input connection</span>
                    <span>
                      {(() => {
                        const peer = state.connections?.find(
                          (peer) => peer.name === screen.name,
                        );
                        return peer?.online
                          ? peer.can_inject
                            ? "Ready"
                            : "Input permission required"
                          : "Offline";
                      })()}{" "}
                      · UDP {screen.port}
                    </span>
                  </div>
                  <button
                    disabled={busy}
                    onClick={() => {
                      const discovered = state.discovered?.find(
                        (peer) => peer.hostname === screen.name,
                      );
                      const connection = state.connections?.find(
                        (peer) => peer.name === screen.name,
                      );
                      const host =
                        connection?.address?.replace(/:\d+$/, "") ||
                        discovered?.addresses?.[0] ||
                        screen.name;
                      setVideoHost(host);
                      setPage("Video feed");
                      act("video_view", { host });
                    }}
                  >
                    View display
                  </button>
                </section>
              ))}
            </div>
            {!state.screens.length && (
              <section className="card empty">
                <h3>Add your other computer</h3>
                <p>
                  Start Precy as a client on that computer, then add its address
                  in Displays.
                </p>
                <button onClick={() => setPage("Displays")}>
                  Add a computer
                </button>
              </section>
            )}
            {state.discovered?.length > 0 && (
              <>
                <div className="section-heading">
                  <h2>Nearby computers</h2>
                </div>
                <div className="computer-grid">
                  {state.discovered.map((peer) => (
                    <section className="card" key={peer.hostname}>
                      <h3>{peer.hostname.replace(/\.$/, "")}</h3>
                      <p>
                        {peer.width} × {peer.height} ·{" "}
                        {peer.addresses.join(", ")} · UDP {peer.port}
                      </p>
                      <button
                        disabled={
                          busy ||
                          state.screens.some(
                            (screen) =>
                              screen.name === peer.hostname &&
                              screen.port === peer.port,
                          )
                        }
                        onClick={() => {
                          setDraft([
                            ...(dirty ? draft : state.screens),
                            {
                              name: peer.hostname,
                              port: peer.port,
                              x: state.local_display.w,
                              y: 0,
                              w: peer.width,
                              h: peer.height,
                            },
                          ]);
                          setDirty(true);
                          setPage("Displays");
                        }}
                      >
                        Add to layout
                      </button>
                      <button
                        disabled={busy || !peer.addresses.length}
                        onClick={() => {
                          const host = peer.addresses[0];
                          setVideoHost(host);
                          setPage("Video feed");
                          act("video_view", { host });
                        }}
                      >
                        View display
                      </button>
                    </section>
                  ))}
                </div>
              </>
            )}
          </>
        )}
        {state && page === "Displays" && (
          <>
            <div className="section-heading">
              <p>
                Arrange remote screens around this computer. Changes apply to
                the active host.
              </p>
              <button
                className="primary"
                disabled={busy || !dirty}
                onClick={saveLayout}
              >
                Save layout
              </button>
            </div>
            <DisplayMap
              screens={draft}
              local={state.local_display}
              onChange={(screens) => {
                setDraft(screens);
                setDirty(true);
              }}
            />
            {draft.map((screen, index) => (
              <section className="card screen-editor" key={index}>
                <label className="address">
                  Address
                  <input
                    value={screen.name}
                    onChange={(e) => edit(index, "name", e.target.value)}
                  />
                </label>
                {["port", "x", "y", "w", "h"].map((field) => (
                  <label key={field}>
                    {
                      { port: "Port", x: "X", y: "Y", w: "Width", h: "Height" }[
                        field
                      ]
                    }
                    <input
                      type="number"
                      value={screen[field]}
                      onChange={(e) =>
                        edit(index, field, Number(e.target.value))
                      }
                    />
                  </label>
                ))}
                <button
                  className="danger"
                  disabled={busy}
                  onClick={() => {
                    setDraft(draft.filter((_, i) => i !== index));
                    setDirty(true);
                  }}
                >
                  Remove
                </button>
              </section>
            ))}
            <section className="card add-computer">
              <label>
                Computer address
                <input
                  placeholder="192.168.50.2"
                  value={newName}
                  onChange={(e) => setNewName(e.target.value)}
                />
              </label>
              <button
                disabled={!newName.trim() || busy}
                onClick={() => {
                  setDraft([
                    ...draft,
                    {
                      name: newName.trim(),
                      port: 42427,
                      x: state.local_display?.w || 1920,
                      y: 0,
                      w: 1920,
                      h: 1080,
                    },
                  ]);
                  setNewName("");
                  setDirty(true);
                }}
              >
                Add computer
              </button>
            </section>
            <VideoPanel
              mode="share"
              state={state}
              act={act}
              busy={busy}
              host={videoHost}
              setHost={setVideoHost}
            />
          </>
        )}
        {state && page === "Video feed" && (
          <VideoPanel
            mode="view"
            detached={detached}
            detach={detachedWindow ? undefined : detachFeed}
            detachedWindow={detachedWindow}
            state={state}
            act={act}
            busy={busy}
            host={videoHost}
            setHost={setVideoHost}
          />
        )}
        {state && page === "Files" && (
          <div>
            <section className="card">
              <h2>Send a file</h2>
              <p>
                Files are encrypted with your pairing key and saved in
                Downloads/Precy on the receiver. Drop a file here or enter its
                full path. Files up to 1 GiB are supported. Send the same file
                again to resume an interrupted transfer.
              </p>
              <div className="add-computer">
                <label>
                  Destination address
                  <input
                    placeholder="192.168.50.2"
                    value={fileHost}
                    onChange={(e) => setFileHost(e.target.value)}
                  />
                </label>
                <label>
                  Full file path
                  <input
                    value={filePath}
                    onChange={(e) => setFilePath(e.target.value)}
                    placeholder="/path/to/file"
                  />
                </label>
                <button
                  disabled={busy || !fileHost.trim() || !filePath.trim()}
                  onClick={() =>
                    act("send_file", {
                      host: fileHost.trim(),
                      path: filePath.trim(),
                    })
                  }
                >
                  Send file
                </button>
                <button
                  disabled={busy}
                  onClick={async () => {
                    try {
                      const path = await invoke("pick_file");
                      if (path) setFilePath(path);
                    } catch (error) {
                      setError(String(error));
                    }
                  }}
                >
                  Choose file…
                </button>
                <button disabled={busy} onClick={pasteFiles}>
                  Paste copied files
                </button>
              </div>
              {(state.file_service_error || filesError) && (
                <p role="alert">{state.file_service_error || filesError}</p>
              )}
            </section>
            <div className="section-heading">
              <h2>Received files</h2>
              <button onClick={() => act("open_received_folder")}>
                Open folder
              </button>
            </div>
            {received.map((file) => (
              <section className="card" key={file.name}>
                <h3>{file.name}</h3>
                <p>{(file.bytes / 1048576).toFixed(1)} MiB</p>
              </section>
            ))}
            {!transfers.length && !received.length && (
              <section className="card empty">
                <h3>No transfers yet</h3>
                <p>Incoming and outgoing files will appear here.</p>
              </section>
            )}
            {transfers.map((file) => (
              <section className="card" key={file.id}>
                <div className="section-heading">
                  <div>
                    <h3>{file.name}</h3>
                    <p>
                      {file.direction === "send" ? "Sending" : "Receiving"} ·{" "}
                      {file.state}
                    </p>
                  </div>
                  {["preparing", "transferring", "verifying"].includes(
                    file.state,
                  ) && (
                    <button onClick={() => act("cancel_file", { id: file.id })}>
                      Cancel
                    </button>
                  )}
                </div>
                <progress
                  value={file.bytes}
                  max={file.total || 1}
                  style={{ width: "100%" }}
                />
                <p>
                  {(file.bytes / 1048576).toFixed(1)} /{" "}
                  {(file.total / 1048576).toFixed(1)} MiB
                </p>
                {file.error && <p role="alert">{file.error}</p>}
              </section>
            ))}
          </div>
        )}
        {state && page === "Settings" && (
          <>
            <ClipboardSettings state={state} act={act} busy={busy} />
            <section className="card settings-row">
              <div>
                <h2>Input permissions</h2>
                <p>{state.permissions}</p>
                {state.signing_adhoc === true && (
                  <p role="alert">
                    This Mac build is ad-hoc signed. Updates can invalidate
                    permission grants. Set up a reusable local signing identity
                    before reinstalling.
                  </p>
                )}
                {state.wayland && (
                  <p>
                    Wayland access lasts for a running session. Requesting it
                    starts the role selected in Computers.
                  </p>
                )}
              </div>
              <div className="button-row">
                {state.signing_adhoc === true && (
                  <button
                    onClick={async () => {
                      try {
                        await invoke("setup_signing");
                      } catch (error) {
                        setError(String(error));
                      }
                    }}
                  >
                    Set up stable local signing
                  </button>
                )}
                <button disabled={busy} onClick={() => act("permissions")}>
                  Check access
                </button>
                <button
                  disabled={busy}
                  onClick={() =>
                    state.wayland && !running
                      ? act("start", { role })
                      : act("request_permissions")
                  }
                >
                  {state.wayland && !running
                    ? `Start ${role} and request access`
                    : "Request access"}
                </button>
              </div>
            </section>
            <section className="card settings-row">
              <div>
                <h2>Mouse transfer rate</h2>
                <p>Native edge sharing. Stop the session to change the rate.
                  Actual delivery depends on input capture and system scheduling.</p>
              </div>
              <Dropdown
                disabled={busy || running}
                aria-label="Mouse transfer rate"
                value={String(state.mouse_hz ?? 1000)}
                onChange={(e) => act("settings", { mouse_hz: Number(e.target.value) })}
              >
                <option value="125">125 Hz</option>
                <option value="250">250 Hz</option>
                <option value="500">500 Hz</option>
                <option value="1000">1,000 Hz</option>
              </Dropdown>
            </section>
            <section className="card settings-row">
              <div>
                <h2>Incoming shortcuts</h2>
                <p>
                  Stop the session to change the receiving keyboard profile.
                </p>
              </div>
              <Dropdown
                disabled={busy || running}
                aria-label="Shortcut profile"
                value={state.shortcuts}
                onChange={(e) => act("settings", { shortcuts: e.target.value })}
              >
                <option value="automatic">Automatic for this platform</option>
                <option value="native">Preserve incoming modifiers</option>
                <option value="alt_command">
                  Swap Alt and Command / Super
                </option>
                <option value="alt_control">Swap Alt and Control</option>
              </Dropdown>
            </section>
            <section className="card">
              <h2>Individual key overrides</h2>
              <p>
                Overrides take priority over the shortcut profile. Stop the
                session to edit them.
              </p>
              {(state.shortcut_rules || []).map((rule, index) => (
                <div className="section-heading" key={index}>
                  <span>
                    {keyLabel(rule.from)} → {keyLabel(rule.to)}
                  </span>
                  <button
                    disabled={busy || running}
                    onClick={() =>
                      act("settings", {
                        shortcut_rules: state.shortcut_rules.filter(
                          (_, i) => i !== index,
                        ),
                      })
                    }
                  >
                    Remove
                  </button>
                </div>
              ))}
              <div className="button-row">
                <Dropdown
                  aria-label="Source key"
                  disabled={busy || running}
                  value={fromKey}
                  onChange={(e) => setFromKey(e.target.value)}
                >
                  {keyNames.map((key) => (
                    <option key={key}>{key}</option>
                  ))}
                </Dropdown>
                <span>→</span>
                <Dropdown
                  aria-label="Target key"
                  disabled={busy || running}
                  value={toKey}
                  onChange={(e) => setToKey(e.target.value)}
                >
                  {keyNames.map((key) => (
                    <option key={key}>{key}</option>
                  ))}
                </Dropdown>
                <button
                  disabled={
                    busy ||
                    running ||
                    (state.shortcut_rules || []).some(
                      (rule) => keyLabel(rule.from) === fromKey,
                    )
                  }
                  onClick={() =>
                    act("settings", {
                      shortcut_rules: [
                        ...(state.shortcut_rules || []),
                        { from: keyValue(fromKey), to: keyValue(toKey) },
                      ],
                    })
                  }
                >
                  Add override
                </button>
              </div>
            </section>
            <section className="card">
              <h2>Pairing key</h2>
              <div className="button-row">
                <button
                  onClick={async () => {
                    if (revealedKey) {
                      setRevealedKey("");
                      return;
                    }
                    try {
                      setRevealedKey((await control("pairing_key")).key);
                    } catch (error) {
                      setError(String(error));
                    }
                  }}
                >
                  {revealedKey ? "Hide key" : "Reveal current key"}
                </button>
                <button
                  disabled={busy || running}
                  onClick={() =>
                    setPairing(
                      [...crypto.getRandomValues(new Uint8Array(32))]
                        .map((byte) => byte.toString(16).padStart(2, "0"))
                        .join(""),
                    )
                  }
                >
                  Generate a new key
                </button>
              </div>
              {revealedKey && (
                <label className="pairing-reveal">
                  Current pairing key · select and copy to your other computer
                  <input
                    readOnly
                    autoComplete="off"
                    spellCheck={false}
                    value={revealedKey}
                    onFocus={(event) => event.target.select()}
                  />
                </label>
              )}
              <p>
                Enter the same 64-character key on both computers. Stop the
                session before replacing it.
              </p>
              <div className="add-computer">
                <label>
                  New pairing key
                  <input
                    autoComplete="off"
                    type="password"
                    value={pairing}
                    onChange={(e) => setPairing(e.target.value)}
                    maxLength={64}
                  />
                </label>
                <button
                  disabled={busy || running || !/^[a-f0-9]{64}$/i.test(pairing)}
                  onClick={async () => {
                    await act("settings", { key: pairing });
                    setPairing("");
                    setRevealedKey("");
                  }}
                >
                  Save key
                </button>
              </div>
            </section>
          </>
        )}
      </main>
    </div>
  );
}

createRoot(document.getElementById("root")).render(<App />);
