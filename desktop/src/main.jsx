import React, { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import Dropdown from "./Dropdown";
import ClipboardSettings from "./ClipboardSettings";
import VideoPanel from "./VideoPanel";
import LayoutEditor from "./LayoutEditor";
import ScreenDialog from "./ScreenDialog";
import InputPage from "./InputPage";
import LogsPage from "./LogsPage";
import { KeySelect, Modal, Toggle } from "./controls";
import { keyLabel, keyName, keyValue } from "./keys";
import logo from "./logo.svg";
import "./style.css";

const control = (command, arguments_ = {}) =>
  invoke("control", { command, arguments: arguments_ });

const AUTHOR = "Ahmed Shahriar";
const navigation = [
  ["Workspace", ["Overview", "Layout", "Remote screen", "Files"]],
  ["Configure", ["Input", "Keyboard", "Clipboard", "Connection"]],
  ["Support", ["Logs", "About"]],
];
const icons = {
  Overview: "◎",
  Layout: "▦",
  "Remote screen": "▣",
  Files: "⇅",
  Input: "➚",
  Keyboard: "⌘",
  Clipboard: "❐",
  Connection: "⇄",
  Logs: "≡",
  About: "ⓘ",
};
const pageDescriptions = {
  Overview: "Your computers and the input session",
  Layout: "Arrange screens and tune each computer",
  "Remote screen": "See another computer's display",
  Files: "Send files over your encrypted link",
  Input: "Edges, hotkeys and touchpad gestures",
  Keyboard: "How incoming keys are translated here",
  Clipboard: "Share copied text and files",
  Connection: "Pairing, permissions and transport",
  Logs: "Live engine events",
  About: "Precy virtual KVM",
};

const displayName = (screen) => screen.options?.label || screen.name.replace(/\.$/, "");

/** Best address for a configured computer. */
function addressFor(state, name) {
  const connection = state?.connections?.find((c) => c.name === name);
  const discovered = state?.discovered?.find(
    (peer) =>
      peer.hostname === name ||
      peer.hostname.replace(/\.$/, "").toLowerCase() === name.replace(/\.$/, "").toLowerCase(),
  );
  return connection?.address?.replace(/:\d+$/, "") || discovered?.addresses?.[0] || name;
}
const peerFor = (state, name) =>
  state?.discovered?.find(
    (peer) => peer.hostname.replace(/\.$/, "").toLowerCase() === name.replace(/\.$/, "").toLowerCase(),
  );

const detachedWindow = new URLSearchParams(location.search).get("viewer") === "1";

function App() {
  const [page, setPage] = useState(detachedWindow ? "Remote screen" : "Overview");
  const [detached, setDetached] = useState(false);
  const handoff = useRef(false);
  const [videoHost, setVideoHost] = useState("");
  const [state, setState] = useState(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [draft, setDraft] = useState([]);
  const [dirty, setDirty] = useState(false);
  const [role, setRole] = useState("host");
  const [newName, setNewName] = useState("");
  const [selected, setSelected] = useState(null);
  const [editing, setEditing] = useState(null);
  const [transfers, setTransfers] = useState([]);
  const [received, setReceived] = useState([]);
  const [filesError, setFilesError] = useState("");
  const [filePath, setFilePath] = useState("");
  const [fileHost, setFileHost] = useState("");
  const [dropping, setDropping] = useState(null);
  const [pendingDrop, setPendingDrop] = useState(null);
  const [follow, setFollow] = useState(() => localStorage.getItem("precy-follow") === "1");
  const [focus, setFocus] = useState(null);
  const videoWasActive = useRef({ view: false, share: false });
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;

  useEffect(() => {
    if (detachedWindow) return;
    const check = () =>
      handoff.current ? undefined : invoke("viewer_detached").then(setDetached).catch(() => {});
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

  useEffect(() => {
    const view = ["connecting", "waiting", "receiving", "reconnecting"].includes(state?.video?.view?.state);
    const share = ["waiting", "sharing"].includes(state?.video?.share?.state);
    if (!follow && ((view && !videoWasActive.current.view) || (share && !videoWasActive.current.share)))
      setPage(view || detachedWindow ? "Remote screen" : "Layout");
    videoWasActive.current = { view, share };
  }, [state?.video?.view?.state, state?.video?.share?.state]);

  async function refresh() {
    try {
      const next = await control("status");
      setState(next);
      if (!dirtyRef.current) setDraft(next.screens);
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
          if (!dirtyRef.current) setDraft(next.screens);
          setError((current) => (current === "Precy engine is closed" ? "" : current));
        }
      } catch (e) {
        if (active) setError(String(e));
      }
    }
    poll();
    const timer = setInterval(poll, 1000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, []);

  // Fast pointer-focus polling: header indicator and "follow pointer" mode.
  const followTarget = useRef(null);
  useEffect(() => {
    if (detachedWindow) return;
    let alive = true;
    const interval = follow ? 40 : 400;
    const timer = setInterval(async () => {
      try {
        const reply = await control("focus");
        if (!alive) return;
        const screen = reply.focus?.screen || null;
        setFocus(reply.focus);
        if (!follow || reply.role !== "host" || screen === followTarget.current) return;
        followTarget.current = screen;
        if (screen) {
          const host = addressFor(state, screen);
          if (state?.video?.view?.host !== host || !["receiving", "connecting", "waiting", "reconnecting"].includes(state?.video?.view?.state)) {
            setVideoHost(host);
            await control("video_view", { host }).catch(() => {});
          }
          await invoke("viewer_window", { action: "open", fullscreen: true }).catch(() => {});
        } else {
          await invoke("viewer_window", { action: "hide", fullscreen: false }).catch(() => {});
        }
      } catch {
        /* engine busy */
      }
    }, interval);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [follow, state?.video?.view?.host, state?.video?.view?.state, state?.connections?.length]);
  useEffect(() => {
    localStorage.setItem("precy-follow", follow ? "1" : "0");
    if (!follow) followTarget.current = null;
  }, [follow]);

  // Drag-and-drop files anywhere. Dropping on a computer sends straight to it.
  useEffect(() => {
    if (detachedWindow) return;
    let unlisten;
    let disposed = false;
    getCurrentWebview()
      .onDragDropEvent((event) => {
        const { type } = event.payload;
        if (type === "enter" || type === "over") {
          const target = targetAt(event.payload.position);
          setDropping({ target });
        } else if (type === "leave") {
          setDropping(null);
        } else if (type === "drop") {
          setDropping(null);
          const paths = event.payload.paths || [];
          if (!paths.length) return;
          const target = targetAt(event.payload.position);
          if (target) sendFiles(target, paths);
          else setPendingDrop(paths);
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
  function targetAt(position) {
    if (!position) return null;
    const ratio = window.devicePixelRatio || 1;
    const element = document.elementFromPoint(position.x / ratio, position.y / ratio);
    return element?.closest?.("[data-drop-host]")?.dataset.dropHost || null;
  }
  async function sendFiles(host, paths) {
    setError("");
    setPage("Files");
    setFileHost(host);
    try {
      for (const path of paths) await control("send_file", { host, path });
    } catch (e) {
      setError(String(e));
    }
  }

  async function act(command, args = {}) {
    setBusy(true);
    setError("");
    try {
      const reply = await control(command, args);
      await refresh();
      return reply;
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function pasteFiles() {
    if (!fileHost.trim()) {
      setError("Choose the receiving computer before pasting files.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const paths = await invoke("pasted_files");
      if (!paths.length) throw Error("The clipboard does not contain copied files.");
      for (const path of paths) await control("send_file", { host: fileHost.trim(), path });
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
      if (event.target.closest?.("input, textarea, [contenteditable=true]")) return;
      event.preventDefault();
      if (!busy) pasteFiles();
    }
    document.addEventListener("paste", paste);
    return () => document.removeEventListener("paste", paste);
  }, [page, fileHost, busy]);

  async function saveLayout(screens = draft) {
    setBusy(true);
    setError("");
    try {
      await control("set_layout", { screens });
      setDirty(false);
      const next = await control("status");
      setState(next);
      setDraft(next.screens);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const running = state?.running;
  const targets = [
    ...(state?.screens || []).map((s) => ({ label: displayName(s), host: addressFor(state, s.name) })),
    ...(state?.discovered || [])
      .filter((p) => !(state?.screens || []).some((s) => s.name === p.hostname))
      .map((p) => ({ label: p.hostname.replace(/\.$/, ""), host: p.addresses[0] })),
  ].filter((t, i, all) => t.host && all.findIndex((o) => o.host === t.host) === i);

  const focusLabel = focus?.screen
    ? "Pointer on " + displayName(state?.screens?.find((s) => s.name === focus.screen) || { name: focus.screen })
    : running && state?.role === "host"
      ? "Pointer on this computer"
      : null;

  return (
    <div className={detachedWindow ? "app detached-feed" : "app"}>
      <aside>
        <div className="brand">
          <img src={logo} alt="" className="brand-logo" />
          <div>
            Precy
            <small>Virtual KVM</small>
          </div>
        </div>
        {navigation.map(([group, items]) => (
          <div key={group}>
            <div className="nav-label">{group.toUpperCase()}</div>
            <nav>
              {items.map((item) => (
                <button className={page === item ? "selected" : ""} onClick={() => setPage(item)} key={item}>
                  <span className="nav-icon" aria-hidden="true">
                    {icons[item]}
                  </span>
                  {item}
                </button>
              ))}
            </nav>
          </div>
        ))}
        <div className="sidebar-bottom">
          <div>
            <span className={state ? "dot good" : "dot"} />
            {state ? `Engine ${state.version || ""}` : "Connecting to engine"}
          </div>
          <small>by {AUTHOR}</small>
        </div>
      </aside>
      <main>
        <header>
          <div>
            <div className="eyebrow">{pageDescriptions[page]?.toUpperCase()}</div>
            <h1>{page}</h1>
          </div>
          <div className="session-label">
            {focusLabel && (
              <span className={"focus-pill" + (focus?.screen ? " remote" : "")}>
                {focus?.locked ? "🔒 " : ""}
                {focusLabel}
              </span>
            )}
            <span className={running ? "dot good" : "dot"} />
            {running ? (state.role === "host" ? "Host running" : "Client running") : "Stopped"}
            {["waiting", "sharing"].includes(state?.video?.share?.state) && (
              <button onClick={() => act("video_stop_share")}>Stop sharing screen</button>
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
            <p>Open the Precy engine on this computer to manage your session.</p>
            <button onClick={refresh}>Try again</button>
          </section>
        )}
        {state && page === "Overview" && (
          <>
            <section className="session card hero">
              <div>
                <div className="eyebrow">THIS COMPUTER</div>
                <h2>
                  {running
                    ? state.role === "host"
                      ? "Sharing your keyboard and mouse"
                      : "Receiving keyboard and mouse"
                    : "Ready when you are"}
                </h2>
                <p>{state.status || "Choose this computer's role to begin."}</p>
              </div>
              <div className="session-actions">
                {!running && (
                  <Dropdown aria-label="Computer role" value={role} onChange={(e) => setRole(e.target.value)}>
                    <option value="host">Host · share input</option>
                    <option value="client">Client · receive input</option>
                  </Dropdown>
                )}
                <button className="primary" disabled={busy} onClick={() => act(running ? "stop" : "start", { role })}>
                  {running ? "Stop session" : "Start session"}
                </button>
              </div>
            </section>
            <div className="section-heading">
              <h2>Your computers</h2>
              <button onClick={() => setPage("Layout")}>Arrange layout ↗</button>
            </div>
            <div className="computer-grid">
              {state.screens.map((screen, index) => {
                const connection = state.connections?.find((peer) => peer.name === screen.name);
                const host = addressFor(state, screen.name);
                const status = connection?.online
                  ? connection.can_inject
                    ? "Ready"
                    : "Input permission required"
                  : running && state.role === "host"
                    ? "Offline"
                    : "Not connected";
                return (
                  <section
                    className={"card computer" + (focus?.screen === screen.name ? " focused" : "")}
                    key={index}
                    data-drop-host={host}
                  >
                    <div className="computer-head">
                      <div className="monitor-icon">
                        <span />
                      </div>
                      <span className={"status-dot " + (connection?.online ? (connection.can_inject ? "online" : "warning") : "offline")} />
                    </div>
                    <h3>{displayName(screen)}</h3>
                    <p>
                      {Math.round(screen.w)} × {Math.round(screen.h)} · {host}
                    </p>
                    <div className="detail-row">
                      <span>Input</span>
                      <span>
                        {status}
                        {connection?.rtt_ms != null ? ` · ${connection.rtt_ms.toFixed(1)} ms` : ""}
                      </span>
                    </div>
                    <div className="button-row">
                      <button
                        disabled={busy || !connection?.online}
                        onClick={() => act("input_action", { action: { type: "switch_to", screen: screen.name } })}
                      >
                        Move pointer here
                      </button>
                      <button
                        disabled={busy}
                        onClick={() => {
                          setVideoHost(host);
                          setPage("Remote screen");
                          act("video_view", { host });
                        }}
                      >
                        View screen
                      </button>
                      <button
                        className="ghost"
                        onClick={() => {
                          setPage("Layout");
                          setEditing(index);
                        }}
                      >
                        Options
                      </button>
                    </div>
                    <small className="drop-hint">Drop files here to send</small>
                  </section>
                );
              })}
            </div>
            {!state.screens.length && (
              <section className="card empty">
                <h3>Add your other computer</h3>
                <p>Start Precy as a client on that computer. It appears below automatically, or add its address in Layout.</p>
                <button onClick={() => setPage("Layout")}>Add a computer</button>
              </section>
            )}
            {state.discovered?.length > 0 && (
              <>
                <div className="section-heading">
                  <h2>Nearby computers</h2>
                </div>
                <div className="computer-grid">
                  {state.discovered.map((peer) => {
                    const added = state.screens.some((screen) => screen.name === peer.hostname && screen.port === peer.port);
                    return (
                      <section className="card" key={peer.hostname} data-drop-host={peer.addresses[0]}>
                        <h3>{peer.hostname.replace(/\.$/, "")}</h3>
                        <p>
                          {[peer.platform, `${peer.width} × ${peer.height}`, peer.addresses.join(", "), `UDP ${peer.port}`]
                            .filter(Boolean)
                            .join(" · ")}
                        </p>
                        <div className="button-row">
                          <button
                            disabled={busy || added}
                            onClick={() => {
                              const host = state.local_display;
                              setDraft([
                                ...(dirty ? draft : state.screens),
                                { name: peer.hostname, port: peer.port, x: host.w, y: 0, w: peer.width, h: peer.height, options: {} },
                              ]);
                              setDirty(true);
                              setPage("Layout");
                            }}
                          >
                            {added ? "In layout" : "Add to layout"}
                          </button>
                          <button
                            disabled={busy || !peer.addresses.length}
                            onClick={() => {
                              const host = peer.addresses[0];
                              setVideoHost(host);
                              setPage("Remote screen");
                              act("video_view", { host });
                            }}
                          >
                            View screen
                          </button>
                        </div>
                      </section>
                    );
                  })}
                </div>
              </>
            )}
          </>
        )}
        {state && page === "Layout" && (
          <>
            <div className="section-heading">
              <p>Arrange computers around this one. Double-click a screen for pointer, scrolling, size and keyboard options.</p>
              <div className="button-row">
                <button
                  disabled={busy || !dirty}
                  onClick={() => {
                    setDraft(state.screens);
                    setDirty(false);
                  }}
                >
                  Discard
                </button>
                <button className="primary" disabled={busy || !dirty} onClick={() => saveLayout()}>
                  Save layout
                </button>
              </div>
            </div>
            <LayoutEditor
              screens={draft}
              local={state.local_display}
              connections={state.connections}
              focus={focus}
              selected={selected}
              onSelect={setSelected}
              onOpen={setEditing}
              onChange={(screens) => {
                setDraft(screens);
                setDirty(true);
              }}
            />
            <div className="computer-list">
              {draft.map((screen, index) => (
                <button
                  key={index}
                  className={"list-item" + (selected === index ? " selected" : "")}
                  onClick={() => setSelected(index)}
                  onDoubleClick={() => setEditing(index)}
                >
                  <strong>{displayName(screen)}</strong>
                  <small>
                    {Math.round(screen.w)} × {Math.round(screen.h)} at {Math.round(screen.x)}, {Math.round(screen.y)}
                    {screen.options?.speed && screen.options.speed !== 1 ? ` · speed ${screen.options.speed}×` : ""}
                    {screen.options?.enabled === false ? " · switching off" : ""}
                  </small>
                  <span className="list-action" onClick={(e) => { e.stopPropagation(); setEditing(index); }}>
                    Options…
                  </span>
                </button>
              ))}
            </div>
            <section className="card add-computer">
              <label>
                Add a computer by address
                <input placeholder="192.168.50.2 or name.local" value={newName} onChange={(e) => setNewName(e.target.value)} />
              </label>
              <button
                disabled={!newName.trim() || busy}
                onClick={() => {
                  const peer = peerFor(state, newName.trim());
                  setDraft([
                    ...draft,
                    {
                      name: newName.trim(),
                      port: 42427,
                      x: state.local_display?.w || 1920,
                      y: 0,
                      w: peer?.width || 1920,
                      h: peer?.height || 1080,
                      options: {},
                    },
                  ]);
                  setNewName("");
                  setDirty(true);
                }}
              >
                Add computer
              </button>
            </section>
            <VideoPanel mode="share" state={state} act={act} busy={busy} host={videoHost} setHost={setVideoHost} />
            {editing !== null && draft[editing] && (
              <ScreenDialog
                screen={draft[editing]}
                peer={peerFor(state, draft[editing].name)}
                local={state.local_display}
                connection={state.connections?.find((c) => c.name === draft[editing].name)}
                onClose={() => setEditing(null)}
                onRemove={() => {
                  const next = draft.filter((_, i) => i !== editing);
                  setEditing(null);
                  setSelected(null);
                  setDraft(next);
                  saveLayout(next);
                }}
                onSave={(screen) => {
                  const next = draft.map((s, i) => (i === editing ? screen : s));
                  setEditing(null);
                  setDraft(next);
                  saveLayout(next);
                }}
              />
            )}
          </>
        )}
        {state && page === "Remote screen" && (
          <>
            {!detachedWindow && (
              <section className="card settings-row">
                <div>
                  <h2>Follow pointer</h2>
                  <p>
                    Like a native remote desktop: when your pointer crosses to another computer, its screen
                    opens fullscreen here; crossing back hides it. That computer must be sharing its screen
                    (Layout → Share this screen).
                  </p>
                </div>
                <Toggle label={follow ? "On" : "Off"} checked={follow} onChange={setFollow} />
              </section>
            )}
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
          </>
        )}
        {state && page === "Files" && (
          <div>
            <section className={"card dropzone" + (dropping ? " active" : "")}>
              <div className="dropzone-art" aria-hidden="true">
                ⇪
              </div>
              <h2>Drop files to send</h2>
              <p>
                Drop files anywhere in Precy, or onto a computer below to send straight to it. Files are
                encrypted with your pairing key, saved in Downloads/Precy on the receiver, and resume if
                interrupted.
              </p>
              <div className="add-computer">
                <label>
                  Send to
                  <input list="precy-targets" placeholder="192.168.50.2" value={fileHost} onChange={(e) => setFileHost(e.target.value)} />
                  <datalist id="precy-targets">
                    {targets.map((t) => (
                      <option key={t.host} value={t.host}>
                        {t.label}
                      </option>
                    ))}
                  </datalist>
                </label>
                <label>
                  File path
                  <input value={filePath} onChange={(e) => setFilePath(e.target.value)} placeholder="/path/to/file" />
                </label>
                <button
                  className="primary"
                  disabled={busy || !fileHost.trim() || !filePath.trim()}
                  onClick={() => act("send_file", { host: fileHost.trim(), path: filePath.trim() })}
                >
                  Send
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
                  Choose…
                </button>
                <button disabled={busy} onClick={pasteFiles}>
                  Paste copied files
                </button>
              </div>
              {(state.file_service_error || filesError) && <p role="alert">{state.file_service_error || filesError}</p>}
            </section>
            {targets.length > 0 && (
              <div className="drop-targets">
                {targets.map((t) => (
                  <div
                    key={t.host}
                    className={"drop-target" + (dropping?.target === t.host ? " hot" : "")}
                    data-drop-host={t.host}
                    onClick={() => setFileHost(t.host)}
                  >
                    <div className="monitor-icon small">
                      <span />
                    </div>
                    <strong>{t.label}</strong>
                    <small>{t.host}</small>
                  </div>
                ))}
              </div>
            )}
            {transfers.length > 0 && (
              <div className="section-heading">
                <h2>Transfers</h2>
              </div>
            )}
            {[...transfers].reverse().map((file) => (
              <section className="card transfer" key={file.id}>
                <div className="section-heading">
                  <div>
                    <h3>{file.name}</h3>
                    <p>
                      {file.direction === "send" ? "Sending" : "Receiving"} · {file.state}
                    </p>
                  </div>
                  {["preparing", "transferring", "verifying"].includes(file.state) && (
                    <button onClick={() => act("cancel_file", { id: file.id })}>Cancel</button>
                  )}
                </div>
                <progress value={file.bytes} max={file.total || 1} />
                <p>
                  {(file.bytes / 1048576).toFixed(1)} / {(file.total / 1048576).toFixed(1)} MiB
                </p>
                {file.error && <p role="alert">{file.error}</p>}
              </section>
            ))}
            <div className="section-heading">
              <h2>Received files</h2>
              <button onClick={() => act("open_received_folder")}>Open folder</button>
            </div>
            {received.map((file) => (
              <section className="card compact-row" key={file.name}>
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
          </div>
        )}
        {state && page === "Input" && <InputPage state={state} act={act} busy={busy} />}
        {state && page === "Keyboard" && <KeyboardPage state={state} act={act} busy={busy} running={running} />}
        {state && page === "Clipboard" && <ClipboardSettings state={state} act={act} busy={busy} />}
        {state && page === "Connection" && (
          <ConnectionPage state={state} act={act} busy={busy} running={running} role={role} setError={setError} />
        )}
        {page === "Logs" && <LogsPage control={control} />}
        {page === "About" && <AboutPage state={state} />}
      </main>
      {dropping && !detachedWindow && page !== "Files" && (
        <div className="drop-overlay">
          <div>
            <h2>{dropping.target ? `Send to ${dropping.target}` : "Drop to send files"}</h2>
            <p>Release over a computer card to send directly.</p>
          </div>
        </div>
      )}
      {pendingDrop && (
        <Modal
          title={`Send ${pendingDrop.length} file${pendingDrop.length === 1 ? "" : "s"}`}
          subtitle={pendingDrop.map((p) => p.split(/[\\/]/).pop()).join(", ")}
          onClose={() => setPendingDrop(null)}
        >
          {!targets.length && <p>No computers found. Add one in Layout or start Precy on the other computer.</p>}
          <div className="drop-targets in-modal">
            {targets.map((t) => (
              <button
                key={t.host}
                className="drop-target"
                onClick={() => {
                  const paths = pendingDrop;
                  setPendingDrop(null);
                  sendFiles(t.host, paths);
                }}
              >
                <div className="monitor-icon small">
                  <span />
                </div>
                <strong>{t.label}</strong>
                <small>{t.host}</small>
              </button>
            ))}
          </div>
        </Modal>
      )}
    </div>
  );
}

function KeyboardPage({ state, act, busy, running }) {
  const [fromKey, setFromKey] = useState("KeyC");
  const [toKey, setToKey] = useState("KeyV");
  return (
    <>
      <section className="card settings-row">
        <div>
          <h2>Incoming shortcuts</h2>
          <p>How this computer translates keys it receives as a client. Stop the session to change it.</p>
        </div>
        <Dropdown
          disabled={busy || running}
          aria-label="Shortcut profile"
          value={state.shortcuts}
          onChange={(e) => act("settings", { shortcuts: e.target.value })}
        >
          <option value="automatic">Automatic for this platform</option>
          <option value="native">Preserve incoming modifiers</option>
          <option value="alt_command">Swap Alt and Command / Super</option>
          <option value="alt_control">Swap Alt and Control</option>
        </Dropdown>
      </section>
      <section className="card">
        <h2>Incoming key overrides</h2>
        <p>
          Overrides take priority over the profile. For per-computer remapping on the host, double-click a
          screen in Layout → Keyboard.
        </p>
        {(state.shortcut_rules || []).map((rule, index) => (
          <div className="section-heading" key={index}>
            <span>
              {keyLabel(rule.from)} → {keyLabel(rule.to)}
            </span>
            <button
              disabled={busy || running}
              onClick={() => act("settings", { shortcut_rules: state.shortcut_rules.filter((_, i) => i !== index) })}
            >
              Remove
            </button>
          </div>
        ))}
        <div className="button-row">
          <KeySelect label="Source key" disabled={busy || running} value={fromKey} onChange={(k) => setFromKey(keyName(k))} />
          <span>→</span>
          <KeySelect label="Target key" disabled={busy || running} value={toKey} onChange={(k) => setToKey(keyName(k))} />
          <button
            disabled={busy || running || (state.shortcut_rules || []).some((rule) => keyLabel(rule.from) === keyLabel(keyValue(fromKey)))}
            onClick={() =>
              act("settings", {
                shortcut_rules: [...(state.shortcut_rules || []), { from: keyValue(fromKey), to: keyValue(toKey) }],
              })
            }
          >
            Add override
          </button>
        </div>
      </section>
    </>
  );
}

function ConnectionPage({ state, act, busy, running, role, setError }) {
  const [pairing, setPairing] = useState("");
  const [revealedKey, setRevealedKey] = useState("");
  return (
    <>
      <section className="card settings-row">
        <div>
          <h2>Input permissions</h2>
          <p>{state.permissions}</p>
          {state.signing_adhoc === true && (
            <p role="alert">
              This Mac build is ad-hoc signed. Updates can invalidate permission grants. Set up a reusable local
              signing identity before reinstalling.
            </p>
          )}
          {state.wayland && <p>Wayland access lasts for a running session. Requesting it starts the role selected in Overview.</p>}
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
            onClick={() => (state.wayland && !running ? act("start", { role }) : act("request_permissions"))}
          >
            {state.wayland && !running ? `Start ${role} and request access` : "Request access"}
          </button>
        </div>
      </section>
      <section className="card settings-row">
        <div>
          <h2>Mouse transfer rate</h2>
          <p>
            Pointer updates per second over encrypted UDP. Higher is smoother; 1,000 Hz matches gaming mice.
            Stop the session to change it.
          </p>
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
      <section className="card">
        <h2>Connections</h2>
        {!state.connections?.length && <p className="muted">No active input links.</p>}
        {state.connections?.map((c) => (
          <div className="detail-row" key={c.name}>
            <span>{c.name.replace(/\.$/, "")}</span>
            <span>
              {c.online ? "Online" : "Offline"} · {c.address || "unresolved"}
              {c.rtt_ms != null ? ` · ${c.rtt_ms.toFixed(2)} ms RTT` : ""}
            </span>
          </div>
        ))}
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
              setPairing([...crypto.getRandomValues(new Uint8Array(32))].map((b) => b.toString(16).padStart(2, "0")).join(""))
            }
          >
            Generate a new key
          </button>
        </div>
        {revealedKey && (
          <label className="pairing-reveal">
            Current pairing key · select and copy to your other computer
            <input readOnly autoComplete="off" spellCheck={false} value={revealedKey} onFocus={(e) => e.target.select()} />
          </label>
        )}
        <p>Enter the same 64-character key on both computers. Stop the session before replacing it.</p>
        <div className="add-computer">
          <label>
            New pairing key
            <input autoComplete="off" type="password" value={pairing} onChange={(e) => setPairing(e.target.value)} maxLength={64} />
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
  );
}

function AboutPage({ state }) {
  return (
    <section className="card about">
      <img src={logo} alt="Precy logo" className="about-logo" />
      <h2>Precy</h2>
      <p className="about-tagline">One keyboard and mouse for all your computers.</p>
      <p>
        Version {state?.version || "—"} · {state?.platform || ""}
      </p>
      <p>
        Created by <strong>{AUTHOR}</strong>
      </p>
      <div className="feature-list">
        {[
          "Encrypted UDP input with seamless edge crossing",
          "Per-computer pointer, scroll and key mapping",
          "Hotkeys, pointer lock and touchpad gestures",
          "Native H.264 screen viewing with follow-pointer",
          "Encrypted resumable file transfer and clipboard",
          "Lives in your tray; closing the window keeps it running",
        ].map((f) => (
          <span key={f}>✓ {f}</span>
        ))}
      </div>
      <p className="muted">MIT licensed.</p>
    </section>
  );
}

createRoot(document.getElementById("root")).render(<App />);
