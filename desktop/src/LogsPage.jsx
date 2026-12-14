import { useEffect, useMemo, useRef, useState } from "react";

const time = (ms) =>
  new Date(ms).toLocaleTimeString([], { hour12: false }) +
  "." +
  String(ms % 1000).padStart(3, "0");

export default function LogsPage({ control }) {
  const [rows, setRows] = useState([]);
  const [paused, setPaused] = useState(false);
  const [filter, setFilter] = useState("");
  const [level, setLevel] = useState("all");
  const [follow, setFollow] = useState(true);
  const cursor = useRef(0);
  const list = useRef(null);
  useEffect(() => {
    if (paused) return;
    let alive = true;
    async function poll() {
      try {
        const { logs } = await control("logs", { after: cursor.current, limit: 1000 });
        if (!alive || !logs.length) return;
        cursor.current = logs[logs.length - 1].time_ms;
        setRows((current) => [...current, ...logs].slice(-3000));
      } catch {
        /* engine restarting */
      }
    }
    poll();
    const timer = setInterval(poll, 700);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [paused]);
  const shown = useMemo(() => {
    const needle = filter.toLowerCase();
    return rows.filter(
      (row) =>
        (level === "all" || row.level === level) &&
        (!needle || JSON.stringify(row).toLowerCase().includes(needle)),
    );
  }, [rows, filter, level]);
  useEffect(() => {
    if (follow && list.current) list.current.scrollTop = list.current.scrollHeight;
  }, [shown, follow]);
  const counts = rows.reduce((acc, row) => ({ ...acc, [row.level]: (acc[row.level] || 0) + 1 }), {});
  return (
    <section className="card logs">
      <div className="logs-toolbar">
        <input
          aria-label="Filter logs"
          placeholder="Filter events…"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        <div className="segmented">
          {["all", "error", "info", "trace"].map((name) => (
            <button key={name} className={level === name ? "selected" : ""} onClick={() => setLevel(name)}>
              {name}
              {name !== "all" && counts[name] ? <small>{counts[name]}</small> : null}
            </button>
          ))}
        </div>
        <label className="toggle compact">
          <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} />
          Follow
        </label>
        <button onClick={() => setPaused(!paused)}>{paused ? "Resume" : "Pause"}</button>
        <button
          onClick={() =>
            navigator.clipboard?.writeText(shown.map((row) => JSON.stringify(row)).join("\n"))
          }
        >
          Copy
        </button>
        <button
          onClick={async () => {
            await control("clear_logs");
            setRows([]);
          }}
        >
          Clear
        </button>
      </div>
      <div className="log-list" ref={list} onWheel={() => setFollow(false)}>
        {!shown.length && <p className="muted">No events yet. Crossings, connections and errors appear here live.</p>}
        {shown.map((row, index) => (
          <div className={"log-row " + row.level} key={index}>
            <time>{time(row.time_ms)}</time>
            <span className="log-level">{row.level}</span>
            <span className="log-event">{row.event}</span>
            <code>{row.details && Object.keys(row.details).length ? JSON.stringify(row.details) : ""}</code>
          </div>
        ))}
      </div>
    </section>
  );
}
