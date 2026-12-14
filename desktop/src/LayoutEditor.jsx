import React, { useEffect, useLayoutEffect, useRef, useState } from "react";

const SNAP_PX = 10;
const MIN_SIZE = 100;

const rectOf = (screen) => ({ x: screen.x, y: screen.y, w: screen.w, h: screen.h });
const overlaps = (a, b) =>
  a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
const touches = (a, b, gap = 24) =>
  overlaps(
    { x: a.x - gap, y: a.y - gap, w: a.w + gap * 2, h: a.h + gap * 2 },
    b,
  ) && !overlaps(a, b);

/** Snap a moving rectangle's edges to the edges of `others`. */
function snapMove(rect, others, threshold) {
  let best = { dx: null, dy: null, gx: null, gy: null };
  for (const other of others) {
    const xs = [
      [rect.x, other.x + other.w],
      [rect.x + rect.w, other.x],
      [rect.x, other.x],
      [rect.x + rect.w, other.x + other.w],
    ];
    const ys = [
      [rect.y, other.y + other.h],
      [rect.y + rect.h, other.y],
      [rect.y, other.y],
      [rect.y + rect.h, other.y + other.h],
    ];
    for (const [from, to] of xs) {
      const d = to - from;
      if (Math.abs(d) <= threshold && (best.dx === null || Math.abs(d) < Math.abs(best.dx))) {
        best.dx = d;
        best.gx = to;
      }
    }
    for (const [from, to] of ys) {
      const d = to - from;
      if (Math.abs(d) <= threshold && (best.dy === null || Math.abs(d) < Math.abs(best.dy))) {
        best.dy = d;
        best.gy = to;
      }
    }
  }
  return {
    x: rect.x + (best.dx ?? 0),
    y: rect.y + (best.dy ?? 0),
    guides: { x: best.gx, y: best.gy },
  };
}

/** Place a floating screen against the nearest host edge. */
function dock(rect, host) {
  const cx = (rect.x + rect.w / 2 - host.w / 2) / host.w;
  const cy = (rect.y + rect.h / 2 - host.h / 2) / host.h;
  const keep = 32;
  if (Math.abs(cx) >= Math.abs(cy)) {
    return {
      x: cx < 0 ? -rect.w : host.w,
      y: Math.min(Math.max(rect.y, keep - rect.h), host.h - keep),
    };
  }
  return {
    x: Math.min(Math.max(rect.x, keep - rect.w), host.w - keep),
    y: cy < 0 ? -rect.h : host.h,
  };
}

export default function LayoutEditor({
  screens,
  local,
  connections = [],
  focus,
  selected,
  onSelect,
  onChange,
  onOpen,
}) {
  const element = useRef(null);
  const drag = useRef(null);
  const [size, setSize] = useState({ w: 800, h: 420 });
  const [view, setView] = useState(null);
  const [guides, setGuides] = useState({ x: null, y: null });
  const [snapping, setSnapping] = useState(true);
  const host = { x: 0, y: 0, w: local?.w || 1920, h: local?.h || 1080 };

  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) =>
      setSize({ w: entry.contentRect.width, h: entry.contentRect.height }),
    );
    observer.observe(element.current);
    return () => observer.disconnect();
  }, []);

  function fit() {
    const all = [host, ...screens];
    const left = Math.min(...all.map((s) => s.x));
    const top = Math.min(...all.map((s) => s.y));
    const right = Math.max(...all.map((s) => s.x + s.w));
    const bottom = Math.max(...all.map((s) => s.y + s.h));
    const scale = Math.min(
      (size.w - 80) / (right - left),
      (size.h - 80) / (bottom - top),
    );
    setView({
      scale,
      ox: (left + right) / 2 - size.w / 2 / scale,
      oy: (top + bottom) / 2 - size.h / 2 / scale,
    });
  }
  // Fit once when the canvas first has a size; never while editing.
  useEffect(() => {
    if (!view && size.w > 100) fit();
  }, [size.w, size.h, view]);

  const v = view || { scale: 0.1, ox: 0, oy: 0 };
  const toScreen = (x, y) => [(x - v.ox) * v.scale, (y - v.oy) * v.scale];
  const style = (r) => {
    const [left, top] = toScreen(r.x, r.y);
    return { left, top, width: r.w * v.scale, height: r.h * v.scale };
  };

  function zoomAt(factor, px, py) {
    setView((current) => {
      const c = current || v;
      const scale = Math.min(Math.max(c.scale * factor, 0.005), 2);
      const [lx, ly] = [px / c.scale + c.ox, py / c.scale + c.oy];
      return { scale, ox: lx - px / scale, oy: ly - py / scale };
    });
  }

  function onWheel(event) {
    event.preventDefault();
    const bounds = element.current.getBoundingClientRect();
    const px = event.clientX - bounds.left;
    const py = event.clientY - bounds.top;
    const touchpadPan =
      !event.ctrlKey &&
      event.deltaMode === 0 &&
      (Math.abs(event.deltaX) > 0.5 || !Number.isInteger(event.deltaY));
    if (touchpadPan) {
      setView((c) => ({
        ...c,
        ox: c.ox + event.deltaX / c.scale,
        oy: c.oy + event.deltaY / c.scale,
      }));
      return;
    }
    const amount = event.ctrlKey ? event.deltaY * 0.01 : Math.sign(event.deltaY) * 0.12;
    zoomAt(Math.exp(-amount), px, py);
  }
  useEffect(() => {
    const node = element.current;
    node.addEventListener("wheel", onWheel, { passive: false });
    return () => node.removeEventListener("wheel", onWheel);
  });

  function update(index, patch) {
    onChange(screens.map((s, i) => (i === index ? { ...s, ...patch } : s)));
  }

  function pointerDown(event, index, mode) {
    if (event.button === 2 || event.button === 1) {
      startPan(event);
      return;
    }
    if (event.button !== 0 || index === null) return;
    event.stopPropagation();
    event.currentTarget.setPointerCapture(event.pointerId);
    onSelect?.(index);
    const screen = screens[index];
    drag.current = {
      kind: mode,
      index,
      x: event.clientX,
      y: event.clientY,
      start: rectOf(screen),
      aspect: screen.w / screen.h,
      moved: false,
    };
  }

  function startPan(event) {
    event.preventDefault();
    event.stopPropagation();
    element.current.setPointerCapture(event.pointerId);
    drag.current = { kind: "pan", x: event.clientX, y: event.clientY, view: v };
  }

  function pointerMove(event) {
    const d = drag.current;
    if (!d) return;
    const dx = (event.clientX - d.x) / (d.view?.scale || v.scale);
    const dy = (event.clientY - d.y) / (d.view?.scale || v.scale);
    if (d.kind === "pan") {
      setView({ ...d.view, ox: d.view.ox - dx, oy: d.view.oy - dy });
      return;
    }
    if (Math.abs(event.clientX - d.x) + Math.abs(event.clientY - d.y) > 2) d.moved = true;
    const others = [host, ...screens.filter((_, i) => i !== d.index)];
    const threshold = snapping && !event.altKey ? SNAP_PX / v.scale : 0;
    if (d.kind === "move") {
      const moved = { ...d.start, x: d.start.x + dx, y: d.start.y + dy };
      const snapped = threshold ? snapMove(moved, others, threshold) : { ...moved, guides: {} };
      setGuides(snapped.guides);
      update(d.index, { x: Math.round(snapped.x), y: Math.round(snapped.y) });
      return;
    }
    let w = d.start.w;
    let h = d.start.h;
    if (d.kind.includes("e")) w = Math.max(MIN_SIZE, d.start.w + dx);
    if (d.kind.includes("s")) h = Math.max(MIN_SIZE, d.start.h + dy);
    if (d.kind === "se" && !event.shiftKey) {
      // Corner resizing keeps the screen's shape; hold Shift for free resize.
      const scale = Math.max(w / d.start.w, h / d.start.h);
      w = Math.max(MIN_SIZE, d.start.w * scale);
      h = Math.max(MIN_SIZE, w / d.aspect);
    }
    update(d.index, { w: Math.round(w), h: Math.round(h) });
  }

  function pointerUp() {
    const d = drag.current;
    drag.current = null;
    setGuides({ x: null, y: null });
    if (!d || d.kind === "pan" || !d.moved) return;
    const screen = screens[d.index];
    const others = [host, ...screens.filter((_, i) => i !== d.index)];
    const rect = rectOf(screen);
    if (others.some((o) => overlaps(rect, o)) || !others.some((o) => touches(rect, o))) {
      update(d.index, dock(rect, host));
    }
  }

  const zoomButton = (factor) => () => zoomAt(factor, size.w / 2, size.h / 2);
  const percent = Math.round((v.scale / 0.1) * 100);
  const [gx] = guides.x != null ? toScreen(guides.x, 0) : [null];
  const [, gy] = guides.y != null ? toScreen(0, guides.y) : [null, null];

  return (
    <section className="card layout-editor">
      <div className="layout-toolbar">
        <span className="hint">
          Drag to arrange · drag corners to resize · double-click for options ·
          right-drag to pan · scroll to zoom
        </span>
        <div className="toolbar-group">
          <label className="toggle compact">
            <input
              type="checkbox"
              checked={snapping}
              onChange={(e) => setSnapping(e.target.checked)}
            />
            Snap
          </label>
          <button aria-label="Zoom out" onClick={zoomButton(1 / 1.25)}>−</button>
          <span className="zoom-label">{percent}%</span>
          <button aria-label="Zoom in" onClick={zoomButton(1.25)}>+</button>
          <button onClick={fit}>Fit</button>
        </div>
      </div>
      <div
        ref={element}
        className="layout-canvas"
        aria-label="Display layout"
        onPointerDown={(e) => {
          if (e.button === 0) onSelect?.(null);
          if (e.button === 1 || e.button === 2) startPan(e);
        }}
        onPointerMove={pointerMove}
        onPointerUp={pointerUp}
        onPointerCancel={pointerUp}
        onContextMenu={(e) => e.preventDefault()}
        style={{
          backgroundSize: `${Math.max(8, 160 * v.scale)}px ${Math.max(8, 160 * v.scale)}px`,
          backgroundPosition: `${-v.ox * v.scale}px ${-v.oy * v.scale}px`,
        }}
      >
        {gx != null && <div className="guide vertical" style={{ left: gx }} />}
        {gy != null && <div className="guide horizontal" style={{ top: gy }} />}
        <div
          className={"layout-screen host" + (focus?.screen ? "" : " focused")}
          style={style(host)}
          onPointerDown={(e) => e.button !== 0 && startPan(e)}
        >
          <strong>This computer</strong>
          <small>
            {host.w} × {host.h}
          </small>
        </div>
        {screens.map((screen, index) => {
          const connection = connections.find((c) => c.name === screen.name);
          const state = connection?.online
            ? connection.can_inject
              ? "online"
              : "warning"
            : "offline";
          const classes = [
            "layout-screen",
            "map-screen",
            selected === index && "selected",
            focus?.screen === screen.name && "focused",
            screen.options?.enabled === false && "disabled",
          ]
            .filter(Boolean)
            .join(" ");
          return (
            <div
              key={index}
              role="button"
              tabIndex={0}
              className={classes}
              style={style(screen)}
              aria-label={`Move ${screen.name}. Drag to a host edge or use arrow keys.`}
              onPointerDown={(e) => pointerDown(e, index, "move")}
              onDoubleClick={() => onOpen?.(index)}
              onKeyDown={(event) => {
                if (event.key === "Enter") return onOpen?.(index);
                const step = event.shiftKey ? 1 : 10;
                const delta = {
                  ArrowLeft: [-step, 0],
                  ArrowRight: [step, 0],
                  ArrowUp: [0, -step],
                  ArrowDown: [0, step],
                }[event.key];
                if (delta) {
                  event.preventDefault();
                  update(index, { x: screen.x + delta[0], y: screen.y + delta[1] });
                }
              }}
            >
              <span className={"status-dot " + state} />
              <strong>
                {screen.options?.label || screen.name.replace(/\.$/, "")}
              </strong>
              <small>
                {Math.round(screen.w)} × {Math.round(screen.h)}
              </small>
              {["e", "s", "se"].map((handle) => (
                <span
                  key={handle}
                  className={"resize-handle " + handle}
                  onPointerDown={(e) => pointerDown(e, index, handle)}
                  aria-hidden="true"
                />
              ))}
            </div>
          );
        })}
      </div>
    </section>
  );
}
